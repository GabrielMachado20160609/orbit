//! Remote tabs (Orbit Server Phase 2b): sessions of a paired Orbit Server opened
//! as tabs in the desktop. Each remote tab gets a local [`SessionId`] so the
//! regular terminal widget and its key handling work unchanged; only the two
//! places that touch a PTY (write and resize) go through [`SessionTransport`].
//!
//! The remote side follows the Orbit Remote protocol: `Subscribe` with a credit
//! window, in-order `TerminalOutput` (snapshot first) acknowledged with `Ack`,
//! keystrokes as `Input` and size changes as `Resize` (when the server has the
//! `resize` capability).

use std::collections::{BTreeMap, HashSet};

use base64::Engine;
use orbit_core::remote::{
    RemoteMessage, RemoteWorkspaceSummary, DEFAULT_TERMINAL_WINDOW, MAX_REMOTE_COLS,
    MAX_REMOTE_ROWS, MIN_REMOTE_COLS, MIN_REMOTE_ROWS,
};
use orbit_core::SessionId;
use orbit_host::SessionHost;

use crate::palette::Command;

/// Largest `Input` payload sent at once (servers accept up to 64 KiB).
pub const MAX_INPUT_CHUNK: usize = 32 * 1024;
/// Out-of-order chunks kept while waiting for a gap to fill.
const MAX_PENDING_CHUNKS: usize = 256;

/// What a command does while a server tab is in front of the local tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnRemoteTab {
    /// Does not act on "this tab": runs as always.
    Run,
    /// Closes the server tab (the session keeps running there).
    CloseTab,
    /// Ctrl+C goes to the server session.
    Interrupt,
    /// Goes back to the local tab behind it.
    BackToLocal,
    /// Would act on the hidden local tab: refused with a notice.
    LocalOnly,
}

pub fn on_remote_tab(command: &Command) -> OnRemoteTab {
    match command {
        Command::ClosePane => OnRemoteTab::CloseTab,
        Command::SendInterrupt => OnRemoteTab::Interrupt,
        Command::NextTab | Command::PrevTab => OnRemoteTab::BackToLocal,
        Command::CompactAgentContext
        | Command::ContinueClean
        | Command::AgentVoice
        | Command::AgentDictateAgy
        | Command::SplitVertical
        | Command::SplitHorizontal
        | Command::SplitTabIntoTabs
        | Command::FocusNextPane
        | Command::MoveTabToWindow
        | Command::ToggleBlocksMode
        | Command::ShareTabByLink
        | Command::EnableShellBlocksHere
        | Command::SelectPrevBlock
        | Command::SelectNextBlock
        | Command::ToggleBlockBookmark
        | Command::SelectPrevBookmarkedBlock
        | Command::SelectNextBookmarkedBlock
        | Command::CopyBlockCmd
        | Command::CopyBlockOutput
        | Command::FilterBlockOutput
        | Command::CopyBlockMarkdown
        | Command::CopyBlockMarkdownRaw
        | Command::OpenBlockOutputInEditor
        | Command::OpenSelectionInEditor
        | Command::RerunBlock
        | Command::ExplainBlockError
        | Command::AiExplainShell
        | Command::AnalyzeBlockOutput
        | Command::AiGenerateShell
        | Command::LspFixDiagnostics
        | Command::ReviewFileWithAgent
        | Command::GenerateTestsForFile
        | Command::ReviewGitChangesWithAgent
        | Command::GenerateTestsForGitDiff
        | Command::ClearTerminal
        | Command::ToggleBroadcastInput
        | Command::RenameTab
        | Command::HistorySearch
        | Command::SaveScrollback
        | Command::RunSnippet { .. } => OnRemoteTab::LocalOnly,
        _ => OnRemoteTab::Run,
    }
}

/// Where the bytes typed in a session go and who resizes it.
pub trait SessionTransport {
    /// `true` when this transport owns the session.
    fn owns(&self, id: SessionId) -> bool;
    /// Sends input to the session. `Err` carries a short message for the tab.
    fn write(&mut self, id: SessionId, bytes: &[u8]) -> Result<(), String>;
    /// Resizes the session (no-op when unchanged or unsupported).
    fn resize(&mut self, id: SessionId, cols: u16, rows: u16) -> Result<(), String>;
}

/// Local PTYs owned by the desktop's [`SessionHost`].
impl SessionTransport for SessionHost {
    fn owns(&self, id: SessionId) -> bool {
        self.contains(id)
    }

    fn write(&mut self, id: SessionId, bytes: &[u8]) -> Result<(), String> {
        match SessionHost::write(self, id, bytes) {
            Some(Err(err)) => Err(err.to_string()),
            _ => Ok(()),
        }
    }

    fn resize(&mut self, id: SessionId, cols: u16, rows: u16) -> Result<(), String> {
        match SessionHost::resize(self, id, cols, rows) {
            Some(Err(err)) => Err(err.to_string()),
            _ => Ok(()),
        }
    }
}

/// One server session shown as a desktop tab.
#[derive(Debug, Clone)]
pub struct RemoteTab {
    /// Local id used by the terminal widget and `terminals` map.
    pub id: SessionId,
    pub server_id: String,
    pub session_id: String,
    pub title: String,
    /// The session is gone from the server's list.
    pub ended: bool,
    last_ack: u64,
    pending: BTreeMap<u64, Vec<u8>>,
    last_size: Option<(u16, u16)>,
    /// Another device changed the size on the server.
    size_taken: bool,
}

/// The size a host announces at the start of a chunk (`CSI 8 ; rows ; cols t`).
fn announced_size(bytes: &[u8]) -> Option<(u16, u16)> {
    let rest = bytes.strip_prefix(b"\x1b[8;")?;
    let end = rest.iter().take(12).position(|b| *b == b't')?;
    let (rows, cols) = std::str::from_utf8(&rest[..end]).ok()?.split_once(';')?;
    Some((cols.parse().ok()?, rows.parse().ok()?))
}

/// Open remote tabs plus the messages waiting to go to each server.
#[derive(Debug, Default)]
pub struct RemoteTabs {
    tabs: Vec<RemoteTab>,
    /// Remote tab shown in the main pane (`None` = local tabs).
    pub active: Option<SessionId>,
    outbox: Vec<(String, RemoteMessage)>,
    /// Servers where the user asked for a new shell; the next
    /// `SessionOpened`/`SessionStarted` from them opens a tab.
    awaiting_open: HashSet<String>,
}

/// Clamps a terminal size to the protocol limits.
pub fn clamp_remote_size(cols: u16, rows: u16) -> (u16, u16) {
    (
        cols.clamp(MIN_REMOTE_COLS, MAX_REMOTE_COLS),
        rows.clamp(MIN_REMOTE_ROWS, MAX_REMOTE_ROWS),
    )
}

/// Splits input into UTF-8 chunks no larger than `max` bytes.
pub fn input_chunks(bytes: &[u8], max: usize) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if current.len() + ch.len_utf8() > max && !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
        current.push(ch);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

impl RemoteTabs {
    pub fn tabs(&self) -> &[RemoteTab] {
        &self.tabs
    }

    pub fn get(&self, id: SessionId) -> Option<&RemoteTab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn find(&self, server_id: &str, session_id: &str) -> Option<&RemoteTab> {
        self.tabs
            .iter()
            .find(|t| t.server_id == server_id && t.session_id == session_id)
    }

    /// `true` when `id` is a remote tab.
    pub fn owns_tab(&self, id: SessionId) -> bool {
        self.get(id).is_some()
    }

    /// Queues a `ListWorkspaces` so the sidebar picks up a new session.
    pub fn queue_list_workspaces(&mut self, server_id: &str) {
        self.outbox
            .push((server_id.to_string(), RemoteMessage::ListWorkspaces));
    }

    pub fn active_tab(&self) -> Option<&RemoteTab> {
        self.active.and_then(|id| self.get(id))
    }

    /// Messages to send, in order, as `(server id, message)`.
    pub fn take_outbox(&mut self) -> Vec<(String, RemoteMessage)> {
        std::mem::take(&mut self.outbox)
    }

    /// Opens (or focuses) the tab of a server session. Returns its local id and
    /// whether it is new (the caller creates the terminal emulator).
    pub fn open(&mut self, server_id: &str, session_id: &str, title: &str) -> (SessionId, bool) {
        if let Some(tab) = self.find(server_id, session_id) {
            let id = tab.id;
            self.active = Some(id);
            return (id, false);
        }
        let id = SessionId::new_v4();
        self.tabs.push(RemoteTab {
            id,
            server_id: server_id.to_string(),
            session_id: session_id.to_string(),
            title: title.to_string(),
            ended: false,
            last_ack: 0,
            pending: BTreeMap::new(),
            last_size: None,
            size_taken: false,
        });
        self.active = Some(id);
        self.subscribe(server_id, session_id);
        (id, true)
    }

    fn subscribe(&mut self, server_id: &str, session_id: &str) {
        self.outbox.push((
            server_id.to_string(),
            RemoteMessage::Subscribe {
                session_id: session_id.to_string(),
                window: DEFAULT_TERMINAL_WINDOW,
            },
        ));
    }

    /// Remembers that a new shell was requested on `server_id`.
    pub fn expect_open(&mut self, server_id: &str) {
        self.awaiting_open.insert(server_id.to_string());
    }

    /// `true` once per requested shell: the caller then opens its tab.
    pub fn take_expected_open(&mut self, server_id: &str) -> bool {
        self.awaiting_open.remove(server_id)
    }

    /// After a reconnect: subscribe again to every tab of the server. The
    /// server replays a fresh snapshot, so the caller clears these terminals.
    pub fn resubscribe_server(&mut self, server_id: &str) -> Vec<SessionId> {
        let mut cleared = Vec::new();
        let mut subs = Vec::new();
        for tab in self.tabs.iter_mut().filter(|t| t.server_id == server_id) {
            tab.last_ack = 0;
            tab.pending.clear();
            tab.last_size = None;
            tab.size_taken = false;
            if !tab.ended {
                subs.push(tab.session_id.clone());
                cleared.push(tab.id);
            }
        }
        for session_id in subs {
            self.subscribe(server_id, &session_id);
        }
        cleared
    }

    /// Accepts one output chunk. Returns the local tab id and the bytes that are
    /// now in order (possibly several buffered chunks), queueing the `Ack`.
    pub fn accept_output(
        &mut self,
        server_id: &str,
        session_id: &str,
        seq: u64,
        data: &str,
        is_base64: bool,
    ) -> Option<(SessionId, Vec<u8>)> {
        let tab = self
            .tabs
            .iter_mut()
            .find(|t| t.server_id == server_id && t.session_id == session_id)?;
        if seq <= tab.last_ack {
            return None;
        }
        let bytes = if is_base64 {
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .ok()?
        } else {
            data.as_bytes().to_vec()
        };
        if tab.pending.len() >= MAX_PENDING_CHUNKS && !tab.pending.contains_key(&seq) {
            return None;
        }
        tab.pending.insert(seq, bytes);
        let mut out = Vec::new();
        while let Some(chunk) = tab.pending.remove(&(tab.last_ack + 1)) {
            // The first one has the size from before this tab asked for its own.
            if let Some(size) = announced_size(&chunk).filter(|_| tab.last_ack > 0) {
                tab.size_taken = tab.last_size.is_some_and(|own| own != size);
            }
            out.extend_from_slice(&chunk);
            tab.last_ack += 1;
        }
        if out.is_empty() {
            return None;
        }
        let (id, ack) = (tab.id, tab.last_ack);
        self.outbox.push((
            server_id.to_string(),
            RemoteMessage::Ack {
                session_id: session_id.to_string(),
                seq: ack,
            },
        ));
        Some((id, out))
    }

    /// The user is on this tab: the session goes back to its size, if another device (a phone)
    /// changed it.
    pub fn take_size_back(&mut self, id: SessionId) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        if std::mem::take(&mut tab.size_taken) {
            if let Some((cols, rows)) = tab.last_size.take() {
                let _ = SessionTransport::resize(self, id, cols, rows);
            }
        }
    }

    /// Marks tabs whose session no longer exists on the server and refreshes titles.
    pub fn sync_sessions(&mut self, server_id: &str, workspaces: &[RemoteWorkspaceSummary]) {
        for tab in self.tabs.iter_mut().filter(|t| t.server_id == server_id) {
            match workspaces
                .iter()
                .flat_map(|w| w.sessions.iter())
                .find(|s| s.id == tab.session_id)
            {
                Some(session) => {
                    tab.ended = false;
                    tab.title.clone_from(&session.title);
                }
                None => tab.ended = true,
            }
        }
    }

    /// Closes the desktop tab (the server session keeps running).
    pub fn close(&mut self, id: SessionId) -> Option<RemoteTab> {
        let index = self.tabs.iter().position(|t| t.id == id)?;
        let tab = self.tabs.remove(index);
        if self.active == Some(id) {
            self.active = self
                .tabs
                .get(index)
                .or_else(|| self.tabs.get(index.wrapping_sub(1)))
                .map(|t| t.id);
        }
        Some(tab)
    }

    /// Ends the session on the server (`CloseSession`) and closes the tab.
    pub fn end_on_server(&mut self, id: SessionId) -> Option<RemoteTab> {
        let tab = self.close(id)?;
        self.outbox.push((
            tab.server_id.clone(),
            RemoteMessage::CloseSession {
                session_id: tab.session_id.clone(),
            },
        ));
        Some(tab)
    }

    /// Drops every tab of a removed server.
    pub fn forget_server(&mut self, server_id: &str) -> Vec<SessionId> {
        let ids: Vec<SessionId> = self
            .tabs
            .iter()
            .filter(|t| t.server_id == server_id)
            .map(|t| t.id)
            .collect();
        for id in &ids {
            self.close(*id);
        }
        self.outbox.retain(|(server, _)| server != server_id);
        ids
    }
}

impl SessionTransport for RemoteTabs {
    fn owns(&self, id: SessionId) -> bool {
        self.owns_tab(id)
    }

    fn write(&mut self, id: SessionId, bytes: &[u8]) -> Result<(), String> {
        let Some(tab) = self.get(id) else {
            return Ok(());
        };
        if tab.ended {
            return Err(crate::i18n::tr("A sessão terminou no servidor.").to_string());
        }
        let (server_id, session_id) = (tab.server_id.clone(), tab.session_id.clone());
        for data in input_chunks(bytes, MAX_INPUT_CHUNK) {
            self.outbox.push((
                server_id.clone(),
                RemoteMessage::Input {
                    session_id: session_id.clone(),
                    data,
                },
            ));
        }
        Ok(())
    }

    fn resize(&mut self, id: SessionId, cols: u16, rows: u16) -> Result<(), String> {
        let size = clamp_remote_size(cols, rows);
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return Ok(());
        };
        if tab.ended || tab.last_size == Some(size) {
            return Ok(());
        }
        tab.last_size = Some(size);
        tab.size_taken = false;
        let (server_id, session_id) = (tab.server_id.clone(), tab.session_id.clone());
        self.outbox.push((
            server_id,
            RemoteMessage::Resize {
                session_id,
                cols: size.0,
                rows: size.1,
            },
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::remote::{RemoteAgentStatus, RemoteSessionKind, RemoteSessionSummary};

    fn kinds(outbox: &[(String, RemoteMessage)]) -> Vec<String> {
        outbox
            .iter()
            .map(|(server, m)| {
                let json = serde_json::to_value(m).unwrap();
                format!("{server}:{}", json["type"].as_str().unwrap())
            })
            .collect()
    }

    #[test]
    fn opening_subscribes_once_and_refocuses_existing_tab() {
        let mut tabs = RemoteTabs::default();
        let (a, new_a) = tabs.open("srv", "s1", "Shell");
        let (b, new_b) = tabs.open("srv", "s2", "Agent");
        let (a2, new_a2) = tabs.open("srv", "s1", "Shell");
        assert!(new_a && new_b && !new_a2);
        assert_eq!(a, a2);
        assert_ne!(a, b);
        assert_eq!(tabs.active, Some(a));
        assert_eq!(
            kinds(&tabs.take_outbox()),
            ["srv:subscribe", "srv:subscribe"]
        );
        assert!(tabs.take_outbox().is_empty());
    }

    #[test]
    fn a_size_taken_by_a_phone_comes_back_when_the_tab_is_used() {
        let mut tabs = RemoteTabs::default();
        let (id, _) = tabs.open("srv", "s1", "Shell");
        tabs.resize(id, 100, 30).unwrap();
        tabs.take_outbox();
        let mut seq = 0;
        let mut output = |tabs: &mut RemoteTabs, data: &str| {
            seq += 1;
            tabs.accept_output("srv", "s1", seq, data, false).unwrap();
            tabs.take_outbox();
        };
        output(&mut tabs, "\x1b[8;24;80tsnapshot");
        tabs.take_size_back(id);
        assert!(tabs.take_outbox().is_empty(), "the size from before");

        output(&mut tabs, "\x1b[8;38;46t");
        tabs.take_size_back(id);
        tabs.take_size_back(id);
        let sent = tabs.take_outbox();
        assert!(
            matches!(
                sent.as_slice(),
                [(
                    _,
                    RemoteMessage::Resize {
                        cols: 100,
                        rows: 30,
                        ..
                    }
                )]
            ),
            "{sent:?}"
        );

        output(&mut tabs, "\x1b[8;38;46t");
        output(&mut tabs, "\x1b[8;30;100t");
        tabs.take_size_back(id);
        assert!(tabs.take_outbox().is_empty(), "the phone gave it back");
        assert_eq!(announced_size(b"\x1b[8;38t"), None);
        assert_eq!(announced_size(b"text\x1b[8;38;46t"), None);
    }

    #[test]
    fn output_is_reordered_deduplicated_and_acknowledged() {
        let mut tabs = RemoteTabs::default();
        let (id, _) = tabs.open("srv", "s1", "Shell");
        tabs.take_outbox();
        assert!(tabs.accept_output("srv", "s1", 2, "world", false).is_none());
        let (got_id, bytes) = tabs.accept_output("srv", "s1", 1, "hello ", false).unwrap();
        assert_eq!(got_id, id);
        assert_eq!(bytes, b"hello world");
        // Replays and unknown sessions are ignored.
        assert!(tabs.accept_output("srv", "s1", 2, "world", false).is_none());
        assert!(tabs.accept_output("srv", "other", 3, "x", false).is_none());
        assert!(tabs.accept_output("other", "s1", 3, "x", false).is_none());
        let (_, bytes) = tabs.accept_output("srv", "s1", 3, "AQI=", true).unwrap();
        assert_eq!(bytes, [1, 2]);
        let outbox = tabs.take_outbox();
        let acks: Vec<u64> = outbox
            .iter()
            .filter_map(|(_, m)| match m {
                RemoteMessage::Ack { seq, .. } => Some(*seq),
                _ => None,
            })
            .collect();
        assert_eq!(acks, [2, 3]);
        assert!(tabs.accept_output("srv", "s1", 4, "%%%", true).is_none());
    }

    #[test]
    fn transport_routes_input_and_clamped_resize_to_the_server() {
        let mut tabs = RemoteTabs::default();
        let (id, _) = tabs.open("srv", "s1", "Shell");
        tabs.take_outbox();
        assert!(tabs.owns(id));
        assert!(!tabs.owns(SessionId::new_v4()));
        tabs.write(id, b"ls\r").unwrap();
        tabs.resize(id, 1000, 2).unwrap();
        tabs.resize(id, 1000, 2).unwrap();
        let outbox = tabs.take_outbox();
        assert_eq!(outbox.len(), 2, "same size is not sent twice");
        assert_eq!(
            outbox[0].1,
            RemoteMessage::Input {
                session_id: "s1".into(),
                data: "ls\r".into()
            }
        );
        assert_eq!(
            outbox[1].1,
            RemoteMessage::Resize {
                session_id: "s1".into(),
                cols: MAX_REMOTE_COLS,
                rows: MIN_REMOTE_ROWS
            }
        );
    }

    #[test]
    fn long_input_is_split_on_char_boundaries() {
        let text = "é".repeat(40_000);
        let chunks = input_chunks(text.as_bytes(), MAX_INPUT_CHUNK);
        assert!(chunks.len() >= 3);
        assert!(chunks.iter().all(|c| c.len() <= MAX_INPUT_CHUNK));
        assert_eq!(chunks.concat(), text);
        assert!(input_chunks(b"", MAX_INPUT_CHUNK).is_empty());
    }

    #[test]
    fn ended_sessions_refuse_input_and_titles_follow_the_server() {
        let mut tabs = RemoteTabs::default();
        let (id, _) = tabs.open("srv", "s1", "Shell");
        let workspaces = vec![RemoteWorkspaceSummary {
            id: "w".into(),
            name: "api".into(),
            path: "/srv/api".into(),
            sessions: vec![RemoteSessionSummary {
                id: "s1".into(),
                title: "vim".into(),
                kind: RemoteSessionKind::Shell,
                status: RemoteAgentStatus::Idle,
                finished: false,
            }],
            hidden: false,
        }];
        tabs.sync_sessions("srv", &workspaces);
        assert_eq!(tabs.get(id).unwrap().title, "vim");
        tabs.sync_sessions("other", &[]);
        assert!(
            !tabs.get(id).unwrap().ended,
            "other servers do not touch it"
        );
        tabs.sync_sessions("srv", &[]);
        assert!(tabs.get(id).unwrap().ended);
        tabs.take_outbox();
        assert!(tabs.write(id, b"x").is_err());
        assert!(tabs.take_outbox().is_empty());
    }

    #[test]
    fn reconnect_resubscribes_and_close_moves_focus() {
        let mut tabs = RemoteTabs::default();
        let (a, _) = tabs.open("srv", "s1", "A");
        let (b, _) = tabs.open("srv", "s2", "B");
        let (c, _) = tabs.open("two", "s1", "C");
        tabs.accept_output("srv", "s1", 1, "x", false);
        tabs.take_outbox();
        let cleared = tabs.resubscribe_server("srv");
        assert_eq!(cleared, [a, b]);
        assert_eq!(
            kinds(&tabs.take_outbox()),
            ["srv:subscribe", "srv:subscribe"]
        );
        // The snapshot starts again at seq 1.
        assert!(tabs.accept_output("srv", "s1", 1, "y", false).is_some());

        tabs.active = Some(b);
        tabs.close(b);
        assert_eq!(tabs.active, Some(c));
        tabs.take_outbox();
        tabs.end_on_server(c);
        assert_eq!(tabs.active, Some(a));
        assert_eq!(kinds(&tabs.take_outbox()), ["two:close_session"]);
        tabs.write(a, b"q").unwrap();
        assert_eq!(tabs.forget_server("srv"), [a]);
        assert!(tabs.tabs().is_empty());
        assert_eq!(tabs.active, None);
        assert!(
            tabs.take_outbox().is_empty(),
            "queued messages of a removed server are dropped"
        );
    }

    #[test]
    fn expected_shell_opens_only_once() {
        let mut tabs = RemoteTabs::default();
        assert!(!tabs.take_expected_open("srv"));
        tabs.expect_open("srv");
        assert!(tabs.take_expected_open("srv"));
        assert!(!tabs.take_expected_open("srv"));
    }

    #[test]
    fn commands_never_reach_the_local_tab_hidden_behind_a_server_tab() {
        assert_eq!(on_remote_tab(&Command::ClosePane), OnRemoteTab::CloseTab);
        assert_eq!(
            on_remote_tab(&Command::SendInterrupt),
            OnRemoteTab::Interrupt
        );
        assert_eq!(on_remote_tab(&Command::NextTab), OnRemoteTab::BackToLocal);
        for command in [
            Command::RunSnippet {
                name: "deploy".into(),
            },
            Command::RerunBlock,
            Command::ClearTerminal,
            Command::SplitVertical,
        ] {
            assert_eq!(on_remote_tab(&command), OnRemoteTab::LocalOnly);
        }
        for command in [Command::NewTab, Command::OpenSettings, Command::ToggleGit] {
            assert_eq!(on_remote_tab(&command), OnRemoteTab::Run);
        }
    }
}
