//! Quando guardar os arquivos para desfazer um pedido, e a janela que desfaz.
//!
//! Cada aba de agente tem uma thread que tira as fotos ([`orbit_core::request_undo`]), para a
//! tela nunca esperar o disco. O Claude Code avisa por hook antes de começar um pedido, e a
//! resposta espera a foto ficar pronta. Nos outros agentes o pedido começa no Enter e acaba
//! quando a tela para; o texto dele vem da conversa que a própria CLI grava.

use std::sync::mpsc::{channel, Receiver, Sender};

use super::*;
use crate::undo_panel::{self, Live, Outcome};
use iced::widget::column;
use orbit_core::agent_conversations::{self, Sources};
use orbit_core::request_undo::{self as store, Asked, UndoRepo};
use orbit_host::activity::{ActivityFact, ActivityHandle};

/// Quanto o Claude espera a foto antes de começar. O hook dele desiste em 5 segundos.
const WAIT_FOR_SNAPSHOT: StdDuration = StdDuration::from_secs(3);
/// O arquivo da conversa precisa mudar isto depois do último aviso para contar como trabalho.
const WORKED_AFTER_MS: i64 = 1_000;
/// Folga entre o relógio da CLI e o começo da foto.
const CLOCK_SLACK_MS: i64 = 2_000;

enum Job {
    Begin {
        title: Option<String>,
        done: Option<Sender<()>>,
    },
    Finish {
        conversation: Option<String>,
        more: bool,
    },
    Saved(PathBuf),
}

struct Tab {
    jobs: Sender<Job>,
    /// Os pedidos chegam por hook; o Enter não conta. No Copilot só se sabe que eles chegam
    /// depois do primeiro: a pessoa pode ter desligado os hooks dele.
    hooked: bool,
}

type Tabs = Arc<Mutex<HashMap<SessionId, Tab>>>;

/// As abas de agente acompanhadas.
#[derive(Default)]
pub(super) struct RequestUndo {
    tabs: Tabs,
}

/// O que o ouvinte dos hooks usa, na thread dele.
pub(super) struct Link(Tabs);

impl Link {
    pub(super) fn begin_and_wait(&self, sid: SessionId, text: &str) {
        let (done, ready) = channel();
        let sent = lock(&self.0).get_mut(&sid).is_some_and(|tab| {
            tab.hooked = true;
            let job = Job::Begin {
                title: Some(text.to_string()),
                done: Some(done),
            };
            tab.jobs.send(job).is_ok()
        });
        if sent {
            let _ = ready.recv_timeout(WAIT_FOR_SNAPSHOT);
        }
    }
}

fn lock(tabs: &Tabs) -> std::sync::MutexGuard<'_, HashMap<SessionId, Tab>> {
    tabs.lock().unwrap_or_else(|e| e.into_inner())
}

/// Enter puro no fim do que foi escrito: texto colado com quebras de linha não conta.
pub(super) fn is_enter(bytes: &[u8]) -> bool {
    bytes.ends_with(b"\r") || bytes.ends_with(b"\x1b[13u")
}

impl RequestUndo {
    pub(super) fn link(&self) -> Link {
        Link(Arc::clone(&self.tabs))
    }

    fn send(&self, sid: SessionId, job: Job) {
        if let Some(tab) = lock(&self.tabs).get(&sid) {
            let _ = tab.jobs.send(job);
        }
    }
}

/// A thread de uma aba. Termina quando a aba fecha.
struct Worker {
    base: PathBuf,
    cwd: PathBuf,
    sid: SessionId,
    kind: AgentKind,
    repo: Option<UndoRepo>,
    activity: ActivityHandle,
    /// Começo do último pedido visto por esta thread.
    began_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
}

impl Worker {
    fn run(mut self, jobs: &Receiver<Job>) {
        self.repo = UndoRepo::open(&self.base, &self.cwd).ok();
        if let Some(repo) = &self.repo {
            let _ = repo.open_tab(self.sid);
        }
        while let Ok(job) = jobs.recv() {
            self.handle(job);
        }
        // A aba fechou: o que ficou aberto acaba aqui.
        self.finish(Asked::Unknown, false);
    }

    fn handle(&mut self, job: Job) {
        match job {
            Job::Begin { title, done } => {
                // O projeto pode ter virado um repositório depois que a aba abriu.
                if self.repo.is_none() {
                    self.repo = UndoRepo::open(&self.base, &self.cwd).ok();
                }
                self.began_at = Some(Utc::now());
                self.finished_at = None;
                if let Some(repo) = &self.repo {
                    if let Err(err) = repo.begin(self.sid, self.kind.tab_title(), title.as_deref())
                    {
                        eprintln!("orbit: request undo: {err}");
                    }
                }
                if let Some(done) = done {
                    let _ = done.send(());
                }
            }
            Job::Finish { conversation, more } => {
                let (asked, worked) = self.read_conversation(conversation);
                self.finish(asked, more || worked);
            }
            Job::Saved(path) => {
                if let Some(repo) = &self.repo {
                    let _ = repo.saved_by_user(&path);
                }
            }
        }
    }

    fn finish(&mut self, asked: Asked, more: bool) {
        // A tela que para logo que a aba abre não é o fim de um pedido.
        if self.began_at.is_none() {
            return;
        }
        self.finished_at = Some(Utc::now());
        if let Some(repo) = &self.repo {
            if let Err(err) = repo.finish(self.sid, asked, more) {
                eprintln!("orbit: request undo: {err}");
            }
            self.record_delta(repo);
        }
    }

    /// Tells the recorder what the agent changed and committed.
    fn record_delta(&self, repo: &UndoRepo) {
        if !self.activity.enabled() {
            return;
        }
        match repo.take_agent_delta(self.sid) {
            Ok(Some(delta)) if !(delta.files.is_empty() && delta.commits.is_empty()) => {
                self.activity.record(ActivityFact::AgentDelta {
                    session: self.sid,
                    root: delta.root,
                    files: delta.files,
                    commits: delta.commits,
                });
            }
            Ok(_) => {}
            Err(err) => eprintln!("orbit: activity: {err}"),
        }
    }

    /// Qual foi o pedido, e se o agente escreveu na conversa depois do último aviso de fim.
    fn read_conversation(&self, id: Option<String>) -> (Asked, bool) {
        let sources = Sources {
            codex: orbit_core::codex_usage::codex_home(),
            qwen: agent_conversations::qwen_home(),
            ..Sources::default()
        };
        self.read_conversation_in(&sources, id)
    }

    fn read_conversation_in(&self, sources: &Sources, id: Option<String>) -> (Asked, bool) {
        let Some(file) =
            id.and_then(|id| agent_conversations::conversation_file(sources, self.kind, &id))
        else {
            return (Asked::Unknown, false);
        };
        let written = std::fs::metadata(&file)
            .and_then(|m| m.modified())
            .map(DateTime::<Utc>::from)
            .ok();
        let active_file = self.began_at.is_some_and(|began| {
            written.is_some_and(|at| (began - at).num_milliseconds() <= CLOCK_SLACK_MS)
        });
        let worked = self.finished_at.is_some_and(|last| {
            written.is_some_and(|at| (at - last).num_milliseconds() > WORKED_AFTER_MS)
        });
        let asked = match agent_conversations::latest_prompt(self.kind, &file) {
            Some((_, at))
                if self
                    .began_at
                    .is_some_and(|began| (began - at).num_milliseconds() > CLOCK_SLACK_MS) =>
            {
                if active_file {
                    Asked::Same
                } else {
                    Asked::Unknown
                }
            }
            Some((text, _)) => Asked::New(text),
            None => Asked::Unknown,
        };
        (asked, worked)
    }
}

impl OrbitApp {
    /// Começa a acompanhar a aba do agente, se a opção está ligada.
    pub(super) fn watch_requests(
        &mut self,
        sid: SessionId,
        kind: AgentKind,
        cwd: PathBuf,
        hooked: bool,
    ) {
        if !self.config.request_undo {
            return;
        }
        let (jobs, inbox) = channel();
        let worker = Worker {
            base: store::undo_dir(self.storage.config_dir()),
            cwd,
            sid,
            kind,
            repo: None,
            activity: self.activity.handle(),
            began_at: None,
            finished_at: None,
        };
        let started = std::thread::Builder::new()
            .name("orbit-undo".into())
            .spawn(move || worker.run(&inbox));
        if started.is_ok() {
            lock(&self.request_undo.tabs).insert(sid, Tab { jobs, hooked });
        }
    }

    pub(super) fn unwatch_requests(&mut self, sid: SessionId) {
        lock(&self.request_undo.tabs).remove(&sid);
    }

    /// Algo foi escrito no terminal da aba: um Enter pode ser o começo de um pedido.
    pub(super) fn request_typed(&self, sid: SessionId, bytes: &[u8]) {
        if !is_enter(bytes) {
            return;
        }
        if let Some(tab) = lock(&self.request_undo.tabs).get(&sid) {
            if !tab.hooked {
                let _ = tab.jobs.send(Job::Begin {
                    title: None,
                    done: None,
                });
            }
        }
    }

    /// O agente da aba parou. `more`: ele mesmo avisou, então o que mudou até aqui é dele.
    pub(super) fn request_finished(&mut self, sid: SessionId, more: bool) {
        self.count_turn(sid);
        let conversation = self
            .session_ref(sid)
            .and_then(|s| self.session_conversation(s));
        self.request_undo
            .send(sid, Job::Finish { conversation, more });
    }

    /// Um arquivo salvo no editor do Orbit não é mudança do agente.
    pub(super) fn note_editor_save(&self, path: Option<PathBuf>) {
        let Some(path) = path else { return };
        for tab in lock(&self.request_undo.tabs).values() {
            let _ = tab.jobs.send(Job::Saved(path.clone()));
        }
    }

    /// Abre (ou fecha) a janela de desfazer, na pasta do agente em foco.
    pub(super) fn open_undo_panel(&mut self) -> Task<Message> {
        if self.undo_panel.is_open() {
            self.undo_panel.close();
            self.sync_terminal_focus();
            return Task::none();
        }
        let agent_cwd = self
            .active_session_id()
            .and_then(|sid| self.session_ref(sid))
            .filter(|s| s.agent_kind.is_some())
            .map(|s| s.cwd.clone());
        let Some(cwd) = agent_cwd.or_else(|| self.active_workspace_root()) else {
            self.block_notice = Some(tr("Abra um projeto para desfazer um pedido").to_string());
            return Task::none();
        };
        if self.palette.is_open() {
            self.palette.close();
        }
        let base = store::undo_dir(self.storage.config_dir());
        let live = self.live_agents();
        let task = self
            .undo_panel
            .open(base, cwd, live, self.config.request_undo);
        self.sync_terminal_focus();
        task.map(Message::UndoPanel)
    }

    /// Abas de agente abertas e se cada uma está trabalhando agora.
    fn live_agents(&self) -> Live {
        self.agent_trackers
            .iter()
            .map(|(sid, tracker)| {
                let asking = tracker.wait_reason().is_ask();
                (*sid, asking || tracker.status() == AgentStatus::Running)
            })
            .collect()
    }

    pub(super) fn handle_undo_panel(&mut self, msg: undo_panel::Msg) -> Task<Message> {
        let live = self.live_agents();
        let (outcome, task) = self.undo_panel.update(msg, live);
        match outcome {
            Outcome::None => {}
            Outcome::Closed => self.sync_terminal_focus(),
            Outcome::FilesChanged => {
                if self.explorer.is_open() {
                    self.explorer.refresh_git_status();
                }
            }
        }
        task.map(Message::UndoPanel)
    }

    pub(super) fn set_request_undo(&mut self, on: bool) {
        self.config.request_undo = on;
        if !on {
            lock(&self.request_undo.tabs).clear();
        }
        self.persist_config();
    }

    /// Apaga os arquivos guardados de todos os projetos.
    pub(super) fn forget_requests(&mut self) -> Task<Message> {
        let base = store::undo_dir(self.storage.config_dir());
        Task::perform(
            git_panel::run_blocking(move || store::forget_all(&base).map_err(|e| e.to_string())),
            |result| Message::RequestUndoForgotten(result.unwrap_or(Ok(()))),
        )
    }

    /// Cartão em Configurações > Agentes.
    pub(super) fn view_request_undo_settings(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let help = |label: &'static str| ui_text(label, tokens).size(11).color(tokens.text_muted);
        container(
            column![
                ui_text(tr("DESFAZER PEDIDOS"), tokens)
                    .size(11)
                    .font(tokens.font_medium())
                    .color(tokens.text_muted),
                row![
                    ui_text(tr("Guardar antes de cada pedido"), tokens)
                        .size(12)
                        .color(tokens.text_secondary),
                    iced::widget::toggler(self.config.request_undo)
                        .size(18)
                        .on_toggle(Message::RequestUndoSet),
                    horizontal_space(),
                    button(ui_text(tr("Apagar o que está guardado"), tokens).size(12))
                        .padding([6, 10])
                        .style(theme::secondary_button)
                        .on_press(Message::RequestUndoForget),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                help(tr("Antes de cada pedido a um agente, o Orbit guarda os arquivos do repositório para você poder desfazer só o que aquele pedido mudou. Vale para abas novas de agentes.")),
                help(tr("As cópias ficam só neste computador, por 7 dias. Arquivos que o git ignora, como o .env, e os maiores que 10 MB ficam de fora.")),
            ]
            .spacing(8),
        )
        .width(Length::Fill)
        .padding(12)
        .style(theme::settings_section_card)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_final_enter_starts_a_request() {
        assert!(is_enter(b"\r") && is_enter(b"\x1b[200~a\rb\x1b[201~\r"));
        assert!(is_enter(b"\x1b[13u"));
        assert!(!is_enter(b"a") && !is_enter(b"\x1b[200~a\r\x1b[201~"));
        // Shift+Enter quebra a linha.
        assert!(!is_enter(b"\x1b[13;2u") && !is_enter(b"\n"));
    }

    #[test]
    fn the_hook_waits_for_the_snapshot_of_its_tab() {
        let dir = std::env::temp_dir().join(format!("orbit-undo-aba-{}", uuid::Uuid::new_v4()));
        let root = dir.join("projeto");
        std::fs::create_dir_all(&root).unwrap();
        let made = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&root)
            .status();
        assert!(made.unwrap().success());
        let (undo, sid) = (RequestUndo::default(), SessionId::new_v4());
        let (jobs, inbox) = channel();
        let worker = Worker {
            base: dir.join("fotos"),
            cwd: root.clone(),
            sid,
            kind: AgentKind::Claude,
            repo: None,
            activity: Default::default(),
            began_at: None,
            finished_at: None,
        };
        let thread = std::thread::spawn(move || worker.run(&inbox));
        lock(&undo.tabs).insert(sid, Tab { jobs, hooked: true });
        let link = undo.link();
        // Uma aba que o Orbit não acompanha não segura o agente.
        link.begin_and_wait(SessionId::new_v4(), "outra");
        link.begin_and_wait(sid, "crie um arquivo");
        std::fs::write(root.join("novo.txt"), "oi\n").unwrap();
        lock(&undo.tabs).clear();
        thread.join().unwrap();
        let repo = UndoRepo::open(&dir.join("fotos"), &root).unwrap();
        let list = repo.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].record.title.as_deref(), Some("crie um arquivo"));
        assert_eq!((list[0].files, list[0].record.after.is_some()), (1, true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn qwen_worker_reads_latest_prompt_from_conversation_file() {
        let dir = std::env::temp_dir().join(format!("orbit-undo-qwen-{}", uuid::Uuid::new_v4()));
        let sid = SessionId::new_v4();
        let chats = dir
            .join("qwen")
            .join("projects")
            .join("-work")
            .join("chats");
        std::fs::create_dir_all(&chats).unwrap();
        let now = Utc::now();
        let line = serde_json::json!({
            "sessionId": sid.to_string(),
            "type": "user",
            "cwd": "/work",
            "timestamp": now.to_rfc3339(),
            "message": {"role": "user", "parts": [{"text": "refatore o modulo"}]}
        });
        std::fs::write(chats.join(format!("{sid}.jsonl")), format!("{line}\n")).unwrap();
        let worker = Worker {
            base: dir.join("fotos"),
            cwd: dir.clone(),
            sid,
            kind: AgentKind::Qwen,
            repo: None,
            activity: Default::default(),
            began_at: Some(now - chrono::Duration::seconds(1)),
            finished_at: None,
        };
        let sources = Sources {
            qwen: Some(dir.join("qwen")),
            ..Sources::default()
        };
        let (asked, worked) = worker.read_conversation_in(&sources, Some(sid.to_string()));
        assert!(!worked);
        assert!(matches!(asked, Asked::New(ref text) if text == "refatore o modulo"));

        // Conversa antiga e parada (ex.: após /clear ou /new no Qwen): não funde como `Same`.
        let old_time = now - chrono::Duration::seconds(60);
        let old_line = serde_json::json!({
            "sessionId": sid.to_string(),
            "type": "user",
            "cwd": "/work",
            "timestamp": old_time.to_rfc3339(),
            "message": {"role": "user", "parts": [{"text": "pedido velho"}]}
        });
        let path = chats.join(format!("{sid}.jsonl"));
        std::fs::write(&path, format!("{old_line}\n")).unwrap();
        let stale = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(stale)
            .unwrap();
        let (asked_stale, _) = worker.read_conversation_in(&sources, Some(sid.to_string()));
        assert!(matches!(asked_stale, Asked::Unknown));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
