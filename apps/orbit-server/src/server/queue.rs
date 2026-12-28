//! The server request queue: sends the next one when an agent becomes free, with nobody around. The
//! rules are the app's (`orbit_host::queue`); here are the agents of this process and the
//! `agent_queue.json` file, which also remembers the requests already received from phones.

use std::collections::HashSet;

use chrono::Local;
use orbit_core::agent_queue::{AgentQueue, Pause, SavedQueue, TaskId, TaskState};
use orbit_core::credential_prompt::detect_credential_prompt;
use orbit_core::remote::{queue_errors, RemoteQueueAgent};
use orbit_core::usage_stop::{self, UsageStops};
use orbit_host::queue::{
    draft_in_doubt, number_repeated, prompt_is_empty, remote_state, Agent, Hold, Outcome,
};
use serde::{Deserialize, Serialize};

use super::*;
use crate::state::{load_queue, save_queue};

/// Interval between two looks at the queue.
const QUEUE_INTERVAL: Duration = Duration::from_millis(250);

/// Wait after a failed save, as with a full disk. Nothing goes out to an agent meanwhile: without
/// the file, a crash would send the request twice.
const SAVE_RETRY: Duration = Duration::from_secs(10);

#[derive(Debug, Default)]
pub(super) struct ServerQueue {
    pub list: AgentQueue,
    stops: UsageStops,
    /// Agents that have drawn something since they opened. Before that the text would be lost.
    drawn: HashSet<SessionId>,
    next_look: Option<Instant>,
    /// Mudou desde a ultima gravacao.
    unsaved: bool,
}

/// `agent_queue.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct StoredQueue {
    #[serde(default)]
    queue: SavedQueue,
    /// Phone requests already accepted (device, `request_id`): one of them may arrive again after
    /// the server restarts.
    #[serde(default)]
    received: Vec<(String, String)>,
}

impl RuntimeCore {
    pub(super) fn restore_queue(&mut self) {
        let stored = load_queue(&self.state_dir);
        let known: Vec<WorkspaceId> = self
            .workspaces
            .iter()
            .map(|w| w.id)
            .chain(self.unavailable.iter().map(|w| w.id))
            .collect();
        let keep_going = self.config.resume_queue_after_restart;
        self.queue.list = AgentQueue::restored(stored.queue, &known, keep_going);
        self.proto.restore_received(stored.received);
        let waiting = self.queue.list.waiting_count();
        if waiting > 0 {
            let how = self.queue.list.pause().map_or("running", Pause::code);
            info!(waiting, state = how, "request queue restored");
            self.access_log
                .record("queue_restored", &format!("waiting={waiting} state={how}"));
        }
    }

    /// Saves the queue, if it changed. It comes before a text goes to the agent and before the
    /// phone learns the request was accepted: a crash between the two neither repeats nor loses a
    /// request.
    pub(super) fn store_queue(&mut self) {
        if !std::mem::take(&mut self.queue.unsaved) {
            return;
        }
        let stored = StoredQueue {
            queue: self.queue.list.saved(),
            received: self.proto.received().cloned().collect(),
        };
        if let Err(err) = save_queue(&self.state_dir, &stored) {
            warn!(%err, "failed to save the request queue");
            self.queue.unsaved = true;
            self.queue.next_look = Some(Instant::now() + SAVE_RETRY);
        }
    }

    /// Closes what finished, sends the next one to whoever is free and tells those watching.
    pub(super) fn tick_queue(&mut self, now: Instant) -> Vec<(String, RemoteMessage)> {
        if self.queue.next_look.is_some_and(|at| now < at) {
            return Vec::new();
        }
        self.queue.next_look = Some(now + QUEUE_INTERVAL);
        self.settle_queue();
        self.store_queue();
        if !self.queue.unsaved {
            self.send_queued();
        }
        if !self.proto.queue_is_watched() {
            return Vec::new();
        }
        let state = self.queue_state();
        self.proto.queue_notifications(&state)
    }

    fn settle_queue(&mut self) {
        let now = Utc::now();
        let mut ended = Vec::new();
        for task in self.queue.list.tasks() {
            if let TaskState::Running { session, since } = task.state {
                let outcome = self
                    .with_agent(session, |agent| agent.outcome(&task.text, since, now))
                    .unwrap_or(Outcome::Stopped);
                ended.push((task.id, session, outcome));
            }
        }
        for (id, session, outcome) in ended {
            match outcome {
                Outcome::Going => continue,
                Outcome::Done => self.queue.list.finish(session, now),
                Outcome::Stopped => {
                    self.queue.list.stop(session);
                    self.access_log.record(
                        "queue_interrupted",
                        &format!("session={session} request={id}"),
                    );
                }
            }
            self.queue.unsaved = true;
        }
    }

    fn send_queued(&mut self) {
        if self.queue.list.pause().is_some() || self.queue.list.waiting_count() == 0 {
            return;
        }
        let agents: Vec<(WorkspaceId, SessionId)> = self
            .workspaces
            .iter()
            .flat_map(|w| w.sessions.iter().map(move |s| (w.id, s.id)))
            .filter(|(_, session)| self.trackers.contains_key(session))
            .collect();
        for (workspace, session) in agents {
            let Some(next) = self.queue.list.next_for(workspace, session) else {
                continue;
            };
            let (id, text) = (next.id, next.text.clone());
            self.check_draft(session);
            let free = self.with_agent(session, |agent| agent.hold(Utc::now()).is_none());
            if free != Some(true) {
                continue;
            }
            self.queue.list.start(id, session, Utc::now());
            self.queue.unsaved = true;
            self.store_queue();
            if self.queue.unsaved {
                self.queue.list.put_back(id);
                return;
            }
            self.access_log
                .record("queue_start", &format!("session={session} request={id}"));
            self.submit(session, &text);
        }
    }

    /// Pastes a request into the agent and presses Enter.
    fn submit(&mut self, session: SessionId, text: &str) {
        let mode = self
            .emulators
            .get(&session)
            .map(TerminalEmulator::mode)
            .unwrap_or_default();
        let pasted = orbit_term::encode_paste(text, mode);
        self.write_input(session, &String::from_utf8_lossy(&pasted));
        self.write_input(session, "\r");
    }

    pub(super) fn agent_screen(&self, session: SessionId) -> String {
        self.emulators
            .get(&session)
            .map(|emulator| emulator.screen_snapshot(0))
            .unwrap_or_default()
    }

    /// A password or confirmation prompt on the cursor line, outside the full screen.
    fn asks_credential(&self, session: SessionId) -> bool {
        self.emulators
            .get(&session)
            .filter(|emulator| !emulator.is_alt_screen())
            .and_then(|emulator| {
                let line = emulator.cursor_abs_line();
                emulator.extract_lines_text(line, 0, line + 1)
            })
            .is_some_and(|line| detect_credential_prompt(&line).is_some())
    }

    /// What is known about the agent, for the queue rules. `None` if it exited.
    fn with_agent<T>(&self, session: SessionId, ask: impl FnOnce(Agent) -> T) -> Option<T> {
        let tracker = self
            .trackers
            .get(&session)
            .filter(|t| !t.status().is_exited() && self.host.contains(session))?;
        let claude = tracker.kind == AgentKind::Claude;
        Some(ask(Agent {
            tracker,
            asking: self.approvals.first_of(session).is_some() || self.asks_credential(session),
            usage: claude
                .then(|| self.queue.stops.holding(session, Utc::now()))
                .flatten(),
            busy: !self.queue.drawn.contains(&session)
                || self.pending_prompts.contains_key(&session)
                || self.enter_due.contains_key(&session),
            screen: &|| self.agent_screen(session),
        }))
    }

    /// Checks on screen a text the key count still reports as typed.
    fn check_draft(&mut self, session: SessionId) {
        let doubt = self
            .trackers
            .get(&session)
            .is_some_and(|t| draft_in_doubt(t, Utc::now()));
        if doubt && prompt_is_empty(&self.agent_screen(session)) {
            if let Some(tracker) = self.trackers.get_mut(&session) {
                tracker.forget_draft();
            }
        }
    }

    pub(super) fn queue_drawn(&mut self, session: SessionId) {
        self.queue.drawn.insert(session);
    }

    pub(super) fn queue_resumed(&mut self, session: SessionId) {
        self.queue.stops.resumed(session);
    }

    /// The agent reported that it finished.
    pub(super) fn queue_finished(&mut self, session: SessionId) {
        if self.queue.list.running_on(session).is_some() {
            self.queue.list.finish(session, Utc::now());
            self.queue.unsaved = true;
        }
        self.queue.stops.worked(session);
    }

    /// The agent stopped on an error. On a usage limit it comes back by itself, so the request
    /// stays with it; otherwise the queue pauses next, as on an interruption.
    pub(super) fn queue_failed(&mut self, session: SessionId, message: Option<&str>) {
        let Some((message, scope)) =
            message.and_then(|m| usage_stop::limit_scope(m).map(|scope| (m, scope)))
        else {
            return;
        };
        self.queue.stops.stopped(session, scope, Utc::now());
        if let Some(reset) = usage_stop::reset_in_message(message, &Local::now()) {
            self.queue.stops.set_reset(reset);
        }
        self.access_log
            .record("usage_limit", &format!("session={session}"));
    }

    pub(super) fn queue_forget(&mut self, session: SessionId) {
        self.queue.stops.forget(session);
        self.queue.drawn.remove(&session);
    }

    pub(super) fn queue_state(&self) -> RemoteMessage {
        let mut agents = Vec::new();
        for ws in &self.workspaces {
            // Tabs of the same agent have the same title.
            let mut titles: Vec<String> = ws.sessions.iter().map(|s| s.title.clone()).collect();
            number_repeated(&mut titles);
            for (session, title) in ws.sessions.iter().zip(titles) {
                // Whoever holds a request is working on it, even if the screen stops for a moment.
                let running = self.queue.list.running_on(session.id).is_some();
                let Some(hold) = self.with_agent(session.id, |agent| match agent.usage {
                    Some(held) if running => Some(Hold::UsageLimit(held.reset)),
                    _ if running => Some(Hold::Working),
                    _ => agent.hold(Utc::now()),
                }) else {
                    continue;
                };
                agents.push(RemoteQueueAgent {
                    session_id: session.id.to_string(),
                    workspace_id: ws.id.to_string(),
                    title,
                    hold: hold.map(|hold| hold.code().to_string()),
                    hold_until: hold.and_then(Hold::until).map(|at| at.timestamp()),
                });
            }
        }
        remote_state(&self.queue.list, agents)
    }

    pub(super) fn queue_add(
        &mut self,
        workspace: WorkspaceId,
        text: &str,
        target: Option<SessionId>,
    ) -> Result<(), &'static str> {
        let project = self
            .workspaces
            .iter()
            .find(|w| w.id == workspace)
            .ok_or(queue_errors::WORKSPACE)?;
        let open = |id: SessionId| {
            project.sessions.iter().any(|s| s.id == id) && self.with_agent(id, |_| ()).is_some()
        };
        if target.is_some_and(|id| !open(id)) {
            return Err(queue_errors::TARGET);
        }
        let id = self
            .queue
            .list
            .add(workspace, text, target)
            .ok_or(queue_errors::EMPTY)?;
        self.queue_changed("queue_add", &format!("ws={workspace} request={id}"));
        Ok(())
    }

    pub(super) fn queue_remove(&mut self, id: TaskId) {
        let idle = |t: &orbit_core::agent_queue::QueueTask| {
            matches!(t.state, TaskState::Waiting | TaskState::Stopped { .. })
        };
        if self.queue.list.task(id).is_some_and(idle) {
            self.queue.list.remove(id);
            self.queue_changed("queue_remove", &format!("request={id}"));
        }
    }

    pub(super) fn queue_pause(&mut self, paused: bool) {
        if paused != self.queue.list.pause().is_some() {
            self.queue.list.set_pause(paused.then_some(Pause::Asked));
            self.queue_changed(
                if paused {
                    "queue_pause"
                } else {
                    "queue_resume"
                },
                "",
            );
        }
    }

    /// A device lost access: what it left in the queue does not go out without the person checking.
    pub(super) fn queue_hold_for_review(&mut self) -> bool {
        let runs = self.queue.list.pause().is_none() && self.queue.list.waiting_count() > 0;
        if runs {
            self.queue_pause(true);
            self.store_queue();
        }
        runs
    }

    /// The text of the requests never goes to the log.
    fn queue_changed(&mut self, event: &str, detail: &str) {
        self.queue.unsaved = true;
        self.queue.next_look = None;
        self.access_log.record(event, detail);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::tests::{boot, drain_until, fake_agent, hex, temp_dir};
    use super::*;

    fn dispatch(core: &mut RuntimeCore, message: RemoteMessage) -> Vec<RemoteMessage> {
        let mut proto = std::mem::take(&mut core.proto);
        let mut backend = ServerBackend { core };
        let out = dispatch_or_passthrough(&mut backend, &mut proto, "phone", None, message);
        core.proto = proto;
        core.store_queue();
        match out {
            DispatchOutcome::Handled(messages) => messages.into_iter().map(|(_, m)| m).collect(),
            DispatchOutcome::Unhandled(message) => panic!("no reply: {message:?}"),
        }
    }

    fn add(core: &mut RuntimeCore, id: &str, text: &str) {
        let workspace_id = core.workspaces[0].id.to_string();
        let out = dispatch(
            core,
            RemoteMessage::QueueAdd {
                request_id: id.to_string(),
                workspace_id,
                text: text.to_string(),
                target: None,
            },
        );
        assert!(matches!(
            &out[0],
            RemoteMessage::QueueAdded { error: None, .. }
        ));
    }

    fn waiting(core: &RuntimeCore) -> Vec<&str> {
        let tasks = core.queue.list.tasks().iter();
        tasks
            .filter(|t| t.state == TaskState::Waiting)
            .map(|t| t.text.as_str())
            .collect()
    }

    #[test]
    fn requests_go_one_at_a_time_and_a_restart_neither_repeats_nor_resumes_them() {
        let base = temp_dir("queue");
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let (script, log) = fake_agent(&base);
        let mut core = boot(&base, &project);
        core.detected_agents = vec![DetectedAgent::new(AgentKind::Claude, Some(script))];
        let ws = core.workspaces[0].id;
        let reads = || std::fs::read_to_string(&log).unwrap_or_default();
        let sent = |text: &str| {
            let hex = hex(text);
            reads().lines().filter(|line| line.contains(&hex)).count()
        };
        let watched = dispatch(&mut core, RemoteMessage::WatchQueue);
        assert!(matches!(&watched[0], RemoteMessage::QueueState { .. }));

        add(&mut core, "r1", "one");
        add(&mut core, "r1", "one");
        add(&mut core, "r2", "two");
        add(&mut core, "r3", "three");
        assert_eq!(waiting(&core), ["one", "two", "three"]);
        let sid = ServerBackend { core: &mut core }
            .start_agent(ws, AgentKind::Claude, "")
            .expect("open the agent");
        drain_until(&mut core, "first request", |_| {
            reads().lines().any(|line| line == "0d")
        });
        assert_eq!((sent("one"), sent("two")), (1, 0));

        // Finished: the next one goes out, and the person sees it working.
        let prompt = |core: &mut RuntimeCore| {
            core.apply_hook_event(HookEvent::Prompt {
                session: sid,
                text: String::new(),
            });
        };
        prompt(&mut core);
        core.apply_hook_event(HookEvent::Finished {
            session: sid,
            message: None,
        });
        drain_until(&mut core, "second request", |_| sent("two") == 1);
        prompt(&mut core);
        assert_eq!(waiting(&core), ["three"]);
        let RemoteMessage::QueueState { agents, .. } = core.queue_state() else {
            unreachable!()
        };
        assert_eq!(agents[0].hold.as_deref(), Some("working"));

        // The server goes down halfway through a request: it does not go out again and the queue
        // waits for the person, even with the option to carry on turned on.
        core.host.close_all();
        let mut config = core.config.clone();
        config.resume_queue_after_restart = true;
        core.persist_all();
        let state_dir = core.state_dir.clone();
        drop(core);
        let mut core = RuntimeCore::boot(config, state_dir).expect("back");
        assert_eq!(waiting(&core), ["three"]);
        assert_eq!(core.queue.list.pause(), Some(Pause::Interrupted));
        // What was running stays in the list until the person deletes it.
        let stopped = |core: &RuntimeCore| {
            let tasks = core.queue.list.tasks().iter();
            tasks
                .filter(|t| matches!(t.state, TaskState::Stopped { .. }))
                .map(|t| (t.id, t.text.clone()))
                .collect::<Vec<_>>()
        };
        let [(id, text)] = &stopped(&core)[..] else {
            panic!("a stopped request")
        };
        assert_eq!(text, "two");
        dispatch(&mut core, RemoteMessage::QueueRemove { id: *id });
        assert!(stopped(&core).is_empty());
        // The phone did not learn that the third one was accepted and sends it again.
        add(&mut core, "r3", "three");
        assert_eq!(waiting(&core), ["three"]);
        core.host.close_all();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn nothing_goes_out_while_the_queue_cannot_be_saved_and_a_lost_phone_pauses_it() {
        let base = temp_dir("queue-disk");
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let (script, _) = fake_agent(&base);
        let mut core = boot(&base, &project);
        core.detected_agents = vec![DetectedAgent::new(AgentKind::Claude, Some(script))];
        let ws = core.workspaces[0].id;
        let sid = ServerBackend { core: &mut core }
            .start_agent(ws, AgentKind::Claude, "")
            .expect("open the agent");
        drain_until(&mut core, "free agent", |core| {
            core.with_agent(sid, |agent| agent.hold(Utc::now())) == Some(None)
        });
        // A folder in place of the file: saving fails, as with a full disk.
        let file = core.state_dir.join(crate::state::QUEUE_FILE);
        let _ = std::fs::remove_file(&file);
        std::fs::create_dir(&file).unwrap();
        add(&mut core, "r1", "one");
        for _ in 0..3 {
            core.queue.next_look = None;
            core.drain_ptys();
            assert_eq!(waiting(&core), ["one"]);
        }
        std::fs::remove_dir(&file).unwrap();
        core.queue.next_look = None;
        core.drain_ptys();
        assert!(waiting(&core).is_empty());

        add(&mut core, "r2", "two");
        assert!(core.queue_hold_for_review());
        assert_eq!(core.queue.list.pause(), Some(Pause::Asked));
        assert!(!core.queue_hold_for_review());
        core.host.close_all();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_question_from_before_the_restart_does_not_hold_the_queue() {
        let base = temp_dir("queue-old-question");
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let (script, _) = fake_agent(&base);
        let mut core = boot(&base, &project);
        core.detected_agents = vec![DetectedAgent::new(AgentKind::Claude, Some(script))];
        let ws = core.workspaces[0].id;
        let sid = ServerBackend { core: &mut core }
            .start_agent(ws, AgentKind::Claude, "")
            .expect("open the agent");
        let hold = |core: &RuntimeCore| core.with_agent(sid, |agent| agent.hold(Utc::now()));
        drain_until(&mut core, "free agent", |core| hold(core) == Some(None));
        let question = "May I run it?\r\n❯ 1. Yes\r\n  2. No\r\n".as_bytes();
        core.emulators.get_mut(&sid).unwrap().feed(question);
        assert_eq!(hold(&core), Some(Some(Hold::Asking)));

        core.persist_all();
        let state_dir = core.state_dir.clone();
        let ansi = load_scrollback(&state_dir, sid).expect("saved screen");
        assert!(ansi.contains("1. Yes"));
        ServerBackend { core: &mut core }
            .close_session(sid)
            .unwrap();
        core.spawn_agent_session(
            ws,
            sid,
            "claude".into(),
            AgentKind::Claude,
            LaunchMode::Restore,
            None,
            StartOptions::default(),
            project.clone(),
            (80, 24),
            Some(&ansi),
        )
        .expect("back");
        drain_until(&mut core, "free again", |core| hold(core) == Some(None));
        // The old question stays in the history, for whoever wants to read it.
        let old = core.emulators[&sid].screen_snapshot(100);
        assert!(old.contains("1. Yes"));
        core.host.close_all();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_typed_draft_and_a_usage_limit_hold_the_queue() {
        let base = temp_dir("queue-hold");
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let (script, _) = fake_agent(&base);
        let mut core = boot(&base, &project);
        core.detected_agents = vec![DetectedAgent::new(AgentKind::Claude, Some(script))];
        let ws = core.workspaces[0].id;
        let sid = ServerBackend { core: &mut core }
            .start_agent(ws, AgentKind::Claude, "")
            .expect("open the agent");
        let hold = |core: &RuntimeCore| core.with_agent(sid, |agent| agent.hold(Utc::now()));
        // Ainda abrindo: o texto se perderia.
        assert_eq!(hold(&core), Some(Some(Hold::Working)));
        drain_until(&mut core, "free agent", |core| hold(core) == Some(None));

        ServerBackend { core: &mut core }.write(sid, b"my text");
        assert_eq!(hold(&core), Some(Some(Hold::Draft)));
        ServerBackend { core: &mut core }.write(sid, b"\x15");
        let message = Some("You've hit your session limit · resets 3:45pm".to_string());
        core.apply_hook_event(HookEvent::Failed {
            session: sid,
            message,
        });
        assert!(matches!(hold(&core), Some(Some(Hold::UsageLimit(Some(_))))));
        add(&mut core, "r1", "one");
        core.queue.next_look = None;
        core.drain_ptys();
        assert_eq!(waiting(&core), ["one"]);
        core.apply_hook_event(HookEvent::Finished {
            session: sid,
            message: None,
        });
        drain_until(&mut core, "back from the limit", |core| {
            waiting(core).is_empty()
        });

        // Closing the tab halfway through a request pauses what is left.
        add(&mut core, "r2", "two");
        ServerBackend { core: &mut core }
            .close_session(sid)
            .unwrap();
        core.queue.next_look = None;
        core.drain_ptys();
        assert_eq!(core.queue.list.pause(), Some(Pause::Interrupted));
        core.host.close_all();
        let _ = std::fs::remove_dir_all(&base);
    }
}
