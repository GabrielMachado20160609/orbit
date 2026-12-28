//! Context radar of an agent tab: the card shown when the context gets long, the state of
//! Claude's prompt cache in the status bar, and the two ways out, Compact and Continue clean.
//!
//! The levels and the handover come from [`orbit_core::context_guard`]. Nothing here runs on its
//! own: compacting and opening a clean session only happen when the user asks.

use super::*;
use iced::widget::column;
use orbit_core::agent_conversations::{self, Sources};
use orbit_core::agent_costs::CacheState;
use orbit_core::agent_usage::ContextUse;
use orbit_core::context_guard::{continue_prompt, screen_excerpt, Handover};
use orbit_host::queue::Hold;

/// Handover copies older than this are deleted when a new one is written.
const KEEP_HANDOVERS: StdDuration = StdDuration::from_secs(7 * 24 * 60 * 60);

#[derive(Debug, Clone)]
pub enum Msg {
    Compact,
    CompactSession(SessionId),
    ContinueClean(SessionId),
    /// The handover is written: open the clean tab.
    Ready(Box<CleanStart>),
    Dismiss(SessionId),
}

/// What the clean tab starts with.
#[derive(Debug, Clone)]
pub struct CleanStart {
    from: SessionId,
    workspace: WorkspaceId,
    kind: AgentKind,
    cwd: PathBuf,
    options: AgentRunOptions,
    topic: Option<String>,
    prompt: String,
}

/// What was already pointed out in each tab.
#[derive(Debug, Clone, Default)]
pub(super) struct ContextGuard {
    /// Highest level announced since the context was last healthy.
    announced: HashMap<SessionId, ContextHealth>,
    /// Tabs whose card was not dismissed.
    cards: HashSet<SessionId>,
    /// Tabs with a handover being written.
    preparing: HashSet<SessionId>,
}

impl ContextGuard {
    /// Each level opens the card once, until the context is healthy again.
    fn observe(&mut self, sid: SessionId, health: ContextHealth) {
        if health == ContextHealth::Healthy {
            self.announced.remove(&sid);
            self.cards.remove(&sid);
            return;
        }
        if self.announced.get(&sid).is_none_or(|seen| *seen < health) {
            self.announced.insert(sid, health);
            self.cards.insert(sid);
        }
    }

    pub(super) fn retain(&mut self, open: impl Fn(&SessionId) -> bool) {
        self.announced.retain(|sid, _| open(sid));
        self.cards.retain(|sid| open(sid));
    }
}

/// `cache 42m` for the status bar, and whether to highlight it.
pub(super) fn cache_label(cache: &CacheState, now: DateTime<Utc>) -> (String, bool) {
    match cache.time_left(now) {
        Some(left) => (
            format!("cache {left}"),
            cache.is_expiring_soon(now, cache.expiry_notice_secs()),
        ),
        None => ("cache cold".to_string(), is_costly(cache)),
    }
}

/// Whether losing this cache is worth a highlight.
fn is_costly(cache: &CacheState) -> bool {
    cache.cached_tokens >= agent_usage::DEFAULT_CONTEXT_WINDOW / 2
}

/// The same in a sentence, for the tooltip and the card.
pub(super) fn cache_detail(cache: &CacheState, now: DateTime<Utc>) -> String {
    let tokens = agent_usage::compact_count(cache.cached_tokens);
    match cache.time_left(now) {
        Some(left) => format!("Cache: {tokens} tokens, expires in {left}"),
        None => format!("Cache expired: the next message writes about {tokens} tokens again"),
    }
}

/// Command that compacts the conversation in the agent's own CLI.
fn compact_command(kind: AgentKind) -> Option<&'static str> {
    match kind {
        AgentKind::Claude | AgentKind::Codex | AgentKind::Copilot | AgentKind::OpenCode => {
            Some("/compact")
        }
        AgentKind::Qwen => Some("/compress"),
        AgentKind::Agy => None,
    }
}

/// Why `/compact` cannot be typed now. Sent mid-response it would queue up or interrupt the
/// agent, and with a question on screen its Enter would answer it.
fn compact_refusal(hold: Option<Hold>) -> Option<&'static str> {
    Some(match hold? {
        Hold::Working => "The agent is busy. Compact when it finishes.",
        Hold::Asking => "The agent is waiting for your answer. Reply before compacting.",
        Hold::Draft => "There is unsent text in the agent's prompt. Send or clear it first.",
        Hold::UsageLimit(_) => "The agent is at its usage limit. Compact when it resets.",
    })
}

/// Why a clean session cannot take over now. Two agents changing the same files would clash; a
/// draft or a usage limit do not get in the way.
fn clean_refusal(hold: Option<Hold>) -> Option<&'static str> {
    match hold? {
        Hold::Working => Some("The agent is busy. Continue clean when it finishes."),
        Hold::Asking => Some("The agent is waiting for your answer. Reply before continuing."),
        Hold::Draft | Hold::UsageLimit(_) => None,
    }
}

/// Reads the transcript and Git and writes the handover. Reads files: runs off the interface
/// thread.
struct Gather {
    sources: Sources,
    conversation: Option<String>,
    screen: Option<String>,
    config_dir: PathBuf,
    start: CleanStart,
}

impl Gather {
    fn run(self) -> CleanStart {
        let mut start = self.start;
        let mut handover = Handover {
            agent: start.kind.binary().to_string(),
            folder: start.cwd.display().to_string(),
            goal: start.topic.clone(),
            ..Handover::default()
        };
        let id = self.conversation.as_deref();
        let recap =
            id.and_then(|id| agent_conversations::chat::recap(&self.sources, start.kind, id));
        if let Some(recap) = recap {
            handover = handover.with_recap(&recap, start.topic.as_deref());
        } else {
            // Antigravity, Copilot and OpenCode: the list of conversations and the screen.
            let known = id.and_then(|id| {
                agent_conversations::list(&self.sources)
                    .into_iter()
                    .find(|c| c.agent == start.kind && c.id == id)
            });
            if let Some(known) = known {
                handover.latest_request = known.last_prompt.filter(|p| *p != known.title);
                handover.goal = Some(known.title);
            }
            handover.last_reply = self.screen.as_deref().and_then(screen_excerpt);
        }
        if let Ok(status) = orbit_core::git::read_status(&start.cwd) {
            handover = handover.with_repo(&status);
        }
        let text = handover.render();
        let copy = save_copy(&self.config_dir, start.from, &text);
        let copy = copy.as_ref().map(|path| path.display().to_string());
        start.prompt = continue_prompt(&text, copy.as_deref());
        start
    }
}

/// Keeps the handover readable only by the user, in `<config>/handovers/<tab>.md`.
fn save_copy(config_dir: &Path, sid: SessionId, text: &str) -> Option<PathBuf> {
    let dir = config_dir.join("handovers");
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let age = entry.metadata().and_then(|m| m.modified()).ok();
        let old = age
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > KEEP_HANDOVERS);
        if old && path.extension().is_some_and(|e| e == "md") {
            let _ = std::fs::remove_file(path);
        }
    }
    let path = dir.join(format!("{sid}.md"));
    match orbit_core::storage::atomic_write_private(&path, text.as_bytes()) {
        Ok(()) => Some(path),
        Err(err) => {
            eprintln!("orbit: handover copy: {err}");
            None
        }
    }
}

impl OrbitApp {
    pub(super) fn context_health(&self, context: ContextUse) -> ContextHealth {
        ContextHealth::of(context, self.config.usage.context_warn_pct)
    }

    /// Follows the context of a tab after its usage was read.
    pub(super) fn note_context(&mut self, sid: SessionId, usage: &SessionUsage) {
        if let Some(context) = usage.context() {
            let health = self.context_health(context);
            self.context_guard.observe(sid, health);
        }
    }

    pub(super) fn handle_context_guard(&mut self, msg: Msg) -> Task<Message> {
        match msg {
            Msg::Compact => self.compact_agent_context(),
            Msg::CompactSession(sid) => self.compact_session_context(sid),
            Msg::ContinueClean(sid) => return self.continue_clean(sid),
            Msg::Ready(start) => self.open_clean_tab(*start),
            Msg::Dismiss(sid) => {
                self.context_guard.cards.remove(&sid);
            }
        }
        Task::none()
    }

    /// Sends the active agent the compact command of its own CLI, only while it is idle.
    pub(super) fn compact_agent_context(&mut self) {
        let Some(sid) = self.active_session_id() else {
            return;
        };
        self.compact_session_context(sid);
    }

    /// Sends a specific agent session the compact command of its own CLI, only while it is idle.
    pub(super) fn compact_session_context(&mut self, sid: SessionId) {
        let Some(kind) = self.session_ref(sid).and_then(|s| s.agent_kind) else {
            self.block_notice =
                Some(tr("Abra uma aba de agente para compactar o contexto").to_string());
            return;
        };
        let Some(command) = compact_command(kind) else {
            self.block_notice =
                Some(tr("O Antigravity não tem um comando para compactar a conversa").to_string());
            return;
        };
        if !self.host.contains(sid) {
            self.block_notice = Some(tr("O agente desta aba não está rodando").to_string());
            return;
        }
        self.check_draft(sid);
        if let Some(reason) = compact_refusal(self.agent_hold(sid)) {
            self.block_notice = Some(reason.to_string());
            return;
        }
        if let Some(tracker) = self.agent_trackers.get_mut(&sid) {
            tracker.on_user_input();
        }
        self.write_to_pty(sid, format!("{command}\r").as_bytes());
        self.context_guard.cards.remove(&sid);
        self.block_notice = Some(trf(
            "Compactando a conversa ({command})",
            &[("command", &command)],
        ));
    }

    pub(super) fn continue_clean_active(&mut self) -> Task<Message> {
        match self.active_session_id() {
            Some(sid) => self.continue_clean(sid),
            None => Task::none(),
        }
    }

    /// Writes a handover of `sid`; [`Self::open_clean_tab`] then opens the session that takes
    /// over. The original tab stays as it is.
    fn continue_clean(&mut self, sid: SessionId) -> Task<Message> {
        let found = self.workspaces.iter().find_map(|w| {
            let session = w.session(sid)?;
            Some((w.id, session, session.agent_kind?))
        });
        let Some((workspace, session, kind)) = found else {
            self.block_notice =
                Some("Open the tab of a built-in agent to continue it clean.".to_string());
            return Task::none();
        };
        // A closed agent holds nothing: its transcript is still there.
        let hold = if self.host.contains(sid) {
            self.agent_hold(sid)
        } else {
            None
        };
        if let Some(reason) = clean_refusal(hold) {
            self.block_notice = Some(reason.to_string());
            return Task::none();
        }
        let title = self.agent_display_title(session);
        let start = CleanStart {
            from: sid,
            workspace,
            kind,
            cwd: session.cwd.clone(),
            options: session.agent_options.clone(),
            topic: (title != kind.tab_title()).then_some(title),
            prompt: String::new(),
        };
        let gather = Gather {
            sources: Sources::detect(self.storage.config_dir(), Vec::new())
                .with_claude_dir(self.claude_dirs.get(&sid).cloned()),
            conversation: self.session_conversation(session),
            screen: self
                .terminals
                .get(&sid)
                .map(|t| t.emulator().unwrapped_text()),
            config_dir: self.storage.config_dir().to_path_buf(),
            start,
        };
        if !self.context_guard.preparing.insert(sid) {
            return Task::none();
        }
        self.block_notice = Some("Writing the handover".to_string());
        let fallback = gather.start.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || gather.run())
                    .await
                    .unwrap_or(fallback)
            },
            |start| Message::ContextGuard(Msg::Ready(Box::new(start))),
        )
    }

    fn open_clean_tab(&mut self, start: CleanStart) {
        self.context_guard.preparing.remove(&start.from);
        if start.prompt.is_empty() {
            self.block_notice = Some("Could not write the handover.".to_string());
            return;
        }
        let opened =
            self.start_agent_tab_with(start.workspace, start.kind, Some(start.cwd), start.options);
        let sid = match opened {
            Ok(sid) => sid,
            Err(err) => {
                self.block_notice = Some(err);
                return;
            }
        };
        self.pending_agent_input
            .insert(sid, (bracketed_paste_submit(&start.prompt), Instant::now()));
        if let Some(topic) = start.topic {
            self.agent_topics.insert(sid, topic);
        }
        // An agent of a comparison works in its own copy of the project.
        if self.race_sessions.contains(&start.from) {
            self.race_sessions.insert(sid);
        }
        self.context_guard.cards.remove(&start.from);
        self.focus_session_anywhere(sid);
        self.block_notice =
            Some("Continuing in a clean session. The previous tab is still open.".to_string());
    }

    /// Card of the tab on screen, in the same corner as the other agent notices. `first`: no
    /// other notice is above it.
    pub(super) fn view_context_card(&self, first: bool) -> Option<Element<'_, Message>> {
        let sid = self.active_session_id()?;
        if !self.context_guard.cards.contains(&sid) {
            return None;
        }
        let kind = self.session_ref(sid)?.agent_kind?;
        let usage = self.agent_usage.get(&sid)?;
        let context = usage.context()?;
        let tokens = self.active_tokens;
        let critical = self.context_health(context) == ContextHealth::Critical;
        let action = |label: &'static str, msg: Msg| {
            button(
                text(label)
                    .size(theme::type_scale::META)
                    .font(tokens.font_medium()),
            )
            .padding([5, 12])
            .style(theme::secondary_button)
            .on_press(Message::ContextGuard(msg))
        };
        let head = row![
            icons::icon(
                icons::agent_icon(kind),
                16.0,
                if critical {
                    tokens.warning
                } else {
                    tokens.text_secondary
                }
            ),
            text(format!(
                "Context at {}% ({} of {})",
                context.percent(),
                agent_usage::compact_count(context.used),
                agent_usage::compact_count(context.window)
            ))
            .size(theme::type_scale::BODY)
            .font(tokens.font_medium())
            .color(tokens.text_primary)
            .wrapping(Wrapping::None)
            .width(Length::Fill),
            button(icons::icon(Icon::Close, 12.0, tokens.text_muted))
                .padding([5, 5])
                .style(theme::icon_ghost_button)
                .on_press(Message::ContextGuard(Msg::Dismiss(sid))),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let note = |line: String| {
            text(line)
                .size(theme::type_scale::META)
                .font(tokens.font_regular())
                .color(tokens.text_muted)
        };
        let actions = row![action("Continue clean", Msg::ContinueClean(sid))]
            .push_maybe(compact_command(kind).map(|_| action("Compact", Msg::Compact)))
            .spacing(8);
        let card = container(
            column![
                head,
                note("Every message resends the whole context. A clean session starts from a short handover.".to_string()),
            ]
            .push_maybe(
                usage
                    .cache
                    .as_ref()
                    .map(|cache| note(cache_detail(cache, Utc::now()))),
            )
            .push(actions)
            .spacing(6),
        )
        .padding([10, 12])
        .width(Length::Fixed(NOTICE_CARD_WIDTH))
        .style(theme::notice_card);
        Some(
            row![horizontal_space(), card]
                .padding(Padding {
                    top: if first { 40.0 } else { 8.0 },
                    right: 16.0,
                    bottom: 0.0,
                    left: 16.0,
                })
                .width(Length::Fill)
                .into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::{AgentStateMachine, WaitReason};
    use orbit_host::queue::Agent;

    fn hold_of(tracker: &AgentStateMachine, now: DateTime<Utc>) -> Option<Hold> {
        Agent {
            tracker,
            asking: false,
            usage: None,
            busy: false,
            screen: &String::new,
        }
        .hold(now)
    }

    #[test]
    fn compact_and_continue_clean_wait_for_an_idle_agent() {
        let start = Utc::now();
        let later = start + chrono::Duration::minutes(1);
        let mut agent = AgentStateMachine::new(AgentKind::Claude, start);
        agent.on_prompt(start);
        let hold = hold_of(&agent, later);
        assert_eq!(hold, Some(Hold::Working));
        assert!(compact_refusal(hold).unwrap().contains("busy"));
        assert!(clean_refusal(hold).unwrap().contains("busy"));

        // Its Enter would answer the permission request.
        agent.on_ask(WaitReason::Permission, start);
        let hold = hold_of(&agent, later);
        assert_eq!(hold, Some(Hold::Asking));
        assert!(compact_refusal(hold).is_some() && clean_refusal(hold).is_some());

        agent.on_ask_resolved(start);
        agent.on_finished(start);
        let hold = hold_of(&agent, later);
        assert_eq!(hold, None);
        assert!(compact_refusal(hold).is_none() && clean_refusal(hold).is_none());
    }

    #[test]
    fn a_draft_or_a_usage_limit_only_stops_compacting() {
        for hold in [Hold::Draft, Hold::UsageLimit(None)] {
            assert!(compact_refusal(Some(hold)).is_some());
            assert_eq!(clean_refusal(Some(hold)), None);
        }
    }

    #[test]
    fn each_level_opens_the_card_once() {
        let sid = SessionId::new_v4();
        let mut guard = ContextGuard::default();
        let mut shows = |health| {
            guard.observe(sid, health);
            guard.cards.remove(&sid)
        };
        assert!(!shows(ContextHealth::Healthy));
        assert!(shows(ContextHealth::Advisory));
        assert!(!shows(ContextHealth::Advisory));
        assert!(shows(ContextHealth::Critical));
        assert!(!shows(ContextHealth::Advisory));
        assert!(!shows(ContextHealth::Critical));
        // Compacted: the next climb warns again.
        assert!(!shows(ContextHealth::Healthy));
        assert!(shows(ContextHealth::Advisory));
        guard.retain(|_| false);
        assert!(guard.announced.is_empty());
    }

    #[test]
    fn cache_label_is_highlighted_when_it_matters() {
        let now = Utc::now();
        let cache = |age: i64, cached_tokens| CacheState {
            ttl_secs: 3600,
            last_activity: now - chrono::Duration::seconds(age),
            cached_tokens,
        };
        let label = |age, tokens| cache_label(&cache(age, tokens), now);
        assert_eq!(label(1_050, 150_000), ("cache 42m".to_string(), false));
        assert_eq!(label(3_350, 150_000), ("cache 4m".to_string(), true));
        assert_eq!(label(4_000, 150_000), ("cache cold".to_string(), true));
        assert_eq!(label(4_000, 20_000), ("cache cold".to_string(), false));
        assert!(cache_detail(&cache(4_000, 150_000), now).starts_with("Cache expired"));
    }

    #[test]
    fn every_agent_gets_a_handover_even_without_a_transcript() {
        let config_dir = std::env::temp_dir().join(format!("orbit-clean-{}", SessionId::new_v4()));
        for kind in [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Copilot,
            AgentKind::OpenCode,
            AgentKind::Qwen,
            AgentKind::Agy,
        ] {
            let from = SessionId::new_v4();
            let start = Gather {
                sources: Sources::default(),
                conversation: Some(from.to_string()),
                screen: Some("All tests pass\n> ".into()),
                config_dir: config_dir.clone(),
                start: CleanStart {
                    from,
                    workspace: WorkspaceId::new_v4(),
                    kind,
                    cwd: config_dir.clone(),
                    options: AgentRunOptions::default(),
                    topic: Some("Port the parser".into()),
                    prompt: String::new(),
                },
            }
            .run();
            let copy = config_dir.join("handovers").join(format!("{from}.md"));
            let text = std::fs::read_to_string(&copy).unwrap();
            assert!(text.contains("## Goal\nPort the parser\n"), "{text}");
            assert!(text.contains("All tests pass"));
            assert!(start.prompt.contains(text.trim()));
            assert!(start.prompt.contains(&copy.display().to_string()));
        }
        let _ = std::fs::remove_dir_all(&config_dir);
    }
}
