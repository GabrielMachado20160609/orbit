//! Hidden projects: out of the project list, with nothing lost.
//!
//! Hiding only sets [`Workspace::hidden`]. The folder, tabs, links, vaults, queue and history stay,
//! and whatever is running keeps running, so a hidden project with something going on is still
//! listed under **Hidden** while that section is closed. Opening a project, from anywhere, brings
//! it back to the list: the project on screen is never a hidden one.
//!
//! Projects of an Orbit Server are hidden only on this computer
//! ([`crate::servers::ServerEntry::hidden_projects`]).

use super::*;
use iced::widget::{column, row};
use orbit_core::remote::RemoteWorkspaceSummary;

/// A project of the sidebar: one of this computer or one of a paired Orbit Server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProjectRef {
    Local(WorkspaceId),
    Server { server: String, project: String },
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Hide(ProjectRef),
    /// Back to the list, without opening it.
    Show(ProjectRef),
    Hover(Option<ProjectRef>),
    /// Opens or closes the section of this computer's hidden projects.
    Toggle,
    ToggleServers,
}

/// What the sidebar remembers while the app is open.
#[derive(Debug, Default)]
pub(super) struct HiddenProjects {
    open: bool,
    servers_open: bool,
    hovered: Option<ProjectRef>,
}

/// The visible project that takes the screen when the one at `leaving` goes away: the next one,
/// else the previous one.
fn next_visible(workspaces: &[Workspace], leaving: usize) -> Option<WorkspaceId> {
    let after = workspaces.iter().skip(leaving + 1);
    let before = workspaces[..leaving.min(workspaces.len())].iter().rev();
    after.chain(before).find(|w| !w.hidden).map(|w| w.id)
}

/// A server project that is doing something, waits for the person or just finished.
fn server_project_busy(project: &RemoteWorkspaceSummary) -> bool {
    project.sessions.iter().any(|s| {
        s.finished
            || matches!(
                s.status,
                RemoteAgentStatus::Running
                    | RemoteAgentStatus::AwaitingInput
                    | RemoteAgentStatus::AwaitingApproval
            )
    })
}

fn message(msg: Msg) -> Message {
    Message::HiddenProjects(msg)
}

impl OrbitApp {
    pub(super) fn handle_hidden_projects(&mut self, msg: Msg) -> Task<Message> {
        match msg {
            Msg::Hide(ProjectRef::Local(id)) => return self.hide_project(id),
            Msg::Show(ProjectRef::Local(id)) => {
                if self.unhide_project(id) {
                    self.persist_state();
                }
            }
            Msg::Hide(ProjectRef::Server { server, project }) => {
                self.hidden_projects.hovered = None;
                self.servers.set_project_hidden(&server, &project, true);
            }
            Msg::Show(ProjectRef::Server { server, project }) => {
                self.servers.set_project_hidden(&server, &project, false);
            }
            Msg::Hover(project) => self.hidden_projects.hovered = project,
            Msg::Toggle => self.hidden_projects.open = !self.hidden_projects.open,
            Msg::ToggleServers => {
                self.hidden_projects.servers_open = !self.hidden_projects.servers_open;
            }
        }
        Task::none()
    }

    /// At least one project has to stay in the list.
    fn can_hide_projects(&self) -> bool {
        self.workspaces.iter().filter(|w| !w.hidden).count() > 1
    }

    pub(super) fn hide_project(&mut self, id: WorkspaceId) -> Task<Message> {
        let Some(at) = self.workspaces.iter().position(|w| w.id == id && !w.hidden) else {
            return Task::none();
        };
        let Some(next) = next_visible(&self.workspaces, at) else {
            self.block_notice = Some(
                tr("Este é o único projeto à vista. Abra outro antes de ocultar este.").to_string(),
            );
            return Task::none();
        };
        self.workspaces[at].hidden = true;
        self.hidden_projects.hovered = None;
        if self.icon_menu == Some(id) {
            self.icon_menu = None;
        }
        let ws = &self.workspaces[at];
        let name: [(&str, &dyn std::fmt::Display); 1] = [("name", &ws.name)];
        let notice = if self.project_in_use(ws) {
            trf(
                "{name} está oculto, mas ainda tem algo em andamento. Ele aparece em Ocultos até terminar.",
                &name,
            )
        } else {
            trf(
                "{name} está oculto. Ele fica em Ocultos, no fim da lista de projetos.",
                &name,
            )
        };
        self.sync_hidden_in_palette();
        let task = if self.active_workspace == id {
            self.update(Message::SelectWorkspace(next))
        } else {
            self.persist_state();
            Task::none()
        };
        self.block_notice = Some(notice);
        task
    }

    /// Puts the project back in the list. `false` when it was already there.
    pub(super) fn unhide_project(&mut self, id: WorkspaceId) -> bool {
        let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == id && w.hidden) else {
            return false;
        };
        ws.hidden = false;
        self.sync_hidden_in_palette();
        true
    }

    /// The project to show after the one at `removed` left the list. With only hidden ones left,
    /// the nearest comes back.
    pub(super) fn project_after_removal(&mut self, removed: usize) -> WorkspaceId {
        // `removed` is now the position of the one that came after it.
        let nearest = removed.min(self.workspaces.len().saturating_sub(1));
        let id = if self.workspaces[nearest].hidden {
            next_visible(&self.workspaces, nearest).unwrap_or(self.workspaces[nearest].id)
        } else {
            self.workspaces[nearest].id
        };
        self.unhide_project(id);
        id
    }

    /// The hidden project of `folder`, so that adding the folder again brings it back instead of
    /// mapping it twice.
    pub(super) fn hidden_project_of(&self, folder: &Path) -> Option<WorkspaceId> {
        let real = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let folder = real(folder);
        self.workspaces
            .iter()
            .find(|w| w.hidden && real(&w.cwd) == folder)
            .map(|w| w.id)
    }

    pub(super) fn sync_hidden_in_palette(&mut self) {
        let hidden: Vec<(WorkspaceId, String)> = self
            .workspaces
            .iter()
            .filter(|w| w.hidden)
            .map(|w| (w.id, w.name.clone()))
            .collect();
        self.palette.set_hidden_projects(&hidden);
    }

    /// Commands running in the plain terminals of a project; agents are counted apart.
    fn running_commands(&self, ws: &Workspace) -> usize {
        ws.sessions
            .iter()
            .filter(|s| s.kind == SessionKind::Shell && !self.agent_trackers.contains_key(&s.id))
            .filter(|s| self.session_activity(s.id).is_some())
            .count()
    }

    /// Something of the project is running, waits for the person or finished without being seen.
    pub(super) fn project_in_use(&self, ws: &Workspace) -> bool {
        let agents = self.workspace_agent_counts(ws);
        agents.waiting + agents.finished + agents.running > 0
            || self.running_commands(ws) > 0
            || ws
                .sessions
                .iter()
                .any(|s| self.approvals.pending.first_of(s.id).is_some())
    }

    /// Right end of a project row: the hide button under the mouse, else `idle`.
    pub(super) fn project_row_trailing<'a>(
        &self,
        project: ProjectRef,
        idle: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let can_hide = match project {
            ProjectRef::Local(_) => self.can_hide_projects(),
            ProjectRef::Server { .. } => true,
        };
        if can_hide && self.hidden_projects.hovered.as_ref() == Some(&project) {
            self.eye_button(Icon::EyeOff, tr("Ocultar projeto"), Msg::Hide(project))
        } else {
            idle
        }
    }

    /// Tells the row that the mouse is on it.
    pub(super) fn project_row_hover<'a>(
        project: ProjectRef,
        item: impl Into<Element<'a, Message>>,
    ) -> iced::widget::MouseArea<'a, Message> {
        mouse_area(item)
            .on_enter(message(Msg::Hover(Some(project))))
            .on_exit(message(Msg::Hover(None)))
    }

    fn eye_button<'a>(&self, icon: Icon, label: &'static str, msg: Msg) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        tooltip(
            button(icons::icon(icon, 13.0, tokens.text_secondary))
                .padding([1, 4])
                .style(theme::tab_close_button)
                .on_press(message(msg)),
            container(
                text(label)
                    .size(11)
                    .font(tokens.font_medium())
                    .color(tokens.text_primary),
            )
            .padding([4, 8])
            .style(theme::tooltip_box),
            tooltip::Position::Bottom,
        )
        .gap(6)
        .into()
    }

    /// "Hidden 3", which opens and closes the section.
    fn hidden_header<'a>(&self, count: usize, open: bool, toggle: Msg) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let chevron = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        button(
            row![
                icons::icon(chevron, 11.0, tokens.text_muted),
                text(tr("Ocultos"))
                    .size(12)
                    .font(tokens.font_medium())
                    .color(tokens.text_muted)
                    .width(Length::Fill),
                container(ui_text(count.to_string(), tokens).size(10))
                    .padding([1, 6])
                    .style(theme::count_pill(false)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([5, 10])
        .style(theme::nav_item_button(false))
        .on_press(message(toggle))
        .into()
    }

    /// Hidden projects of this computer, at the end of the list. Closed, it still lists the ones
    /// with something going on.
    pub(super) fn view_hidden_projects(&self) -> Option<Element<'_, Message>> {
        let hidden: Vec<&Workspace> = self.workspaces.iter().filter(|w| w.hidden).collect();
        if hidden.is_empty() {
            return None;
        }
        let open = self.hidden_projects.open;
        let mut list = column![self.hidden_header(hidden.len(), open, Msg::Toggle)].spacing(4);
        for ws in hidden {
            if open || self.project_in_use(ws) {
                list = list.push(self.view_hidden_project(ws));
            }
        }
        Some(list.into())
    }

    fn view_hidden_project<'a>(&'a self, ws: &'a Workspace) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let commands = self.running_commands(ws);
        let attention = self.workspace_attention(ws).or_else(|| {
            (commands > 0).then(|| {
                row![
                    status_dot(tokens.accent, 6.0),
                    text(commands.to_string())
                        .size(11)
                        .font(tokens.font_medium())
                        .color(tokens.accent),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
                .into()
            })
        });
        let line = row![
            self.workspace_icon(ws, 14.0, tokens.text_muted),
            text(&ws.name)
                .size(13)
                .font(tokens.font_regular())
                .color(tokens.text_muted)
                .wrapping(Wrapping::None)
                .width(Length::Fill),
        ]
        .push_maybe(attention)
        .push(self.eye_button(
            Icon::Eye,
            tr("Mostrar na lista"),
            Msg::Show(ProjectRef::Local(ws.id)),
        ))
        .spacing(8)
        .align_y(Alignment::Center);
        let open = button(line)
            .width(Length::Fill)
            .padding([7, 10])
            .style(theme::nav_item_button(false))
            .on_press(Message::SelectWorkspace(ws.id));
        let open = mouse_area(open).on_right_press(Message::ProjectIcon(
            project_icon::ProjectIconMsg::Menu(ws.id),
        ));
        let remove = button(icons::icon(Icon::Close, 12.0, tokens.text_muted))
            .padding([6, 6])
            .style(theme::danger_ghost_button)
            .on_press(Message::RemoveWorkspace(ws.id));
        let item = row![open, remove].spacing(4).align_y(Alignment::Center);
        if self.icon_menu == Some(ws.id) {
            column![item, self.view_icon_menu(ws.id)].spacing(4).into()
        } else {
            item.into()
        }
    }

    /// "Hide project" or "Show in the list", for the right-click menu of a project.
    pub(super) fn hide_menu_entry<'a>(&self, id: WorkspaceId) -> Option<Element<'a, Message>> {
        let tokens = self.active_tokens;
        let hidden = self.workspaces.iter().any(|w| w.id == id && w.hidden);
        let project = ProjectRef::Local(id);
        let (icon, label, msg) = if hidden {
            (Icon::Eye, tr("Mostrar na lista"), Msg::Show(project))
        } else if self.can_hide_projects() {
            (Icon::EyeOff, tr("Ocultar projeto"), Msg::Hide(project))
        } else {
            return None;
        };
        Some(
            button(
                row![
                    icons::icon(icon, 12.0, tokens.text_secondary),
                    ui_text(label, tokens).size(12),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([5, 8])
            .style(theme::nav_item_button(false))
            .on_press(message(msg))
            .into(),
        )
    }

    /// Hidden projects of the paired servers. As above, busy ones and the ones with a tab open
    /// here stay in sight.
    pub(super) fn view_hidden_server_projects(&self) -> Option<Element<'_, Message>> {
        let tokens = self.active_tokens;
        let hidden: Vec<(&crate::servers::ServerEntry, &RemoteWorkspaceSummary)> = self
            .servers
            .servers()
            .iter()
            .flat_map(|server| {
                let projects = self
                    .servers
                    .runtime(&server.id)
                    .map_or(&[][..], |r| r.workspaces.as_slice());
                projects
                    .iter()
                    .filter(|p| server.hides(&p.id))
                    .map(move |p| (server, p))
            })
            .collect();
        if hidden.is_empty() {
            return None;
        }
        let open = self.hidden_projects.servers_open;
        let header = self.hidden_header(hidden.len(), open, Msg::ToggleServers);
        let mut list = column![header].spacing(4);
        for (server, project) in hidden {
            let busy = server_project_busy(project);
            let tab_open = project
                .sessions
                .iter()
                .any(|s| self.remote_tabs.find(&server.id, &s.id).is_some());
            if !(open || busy || tab_open) {
                continue;
            }
            let show = Msg::Show(ProjectRef::Server {
                server: server.id.clone(),
                project: project.id.clone(),
            });
            let line = row![
                icons::icon(Icon::Cloud, 14.0, tokens.text_muted),
                text(project.name.as_str())
                    .size(13)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None),
                text(server.name.as_str())
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None)
                    .width(Length::Fill),
            ]
            .push_maybe(busy.then(|| status_dot(tokens.accent, 6.0)))
            .push(self.eye_button(Icon::Eye, tr("Mostrar na lista"), show.clone()))
            .spacing(8)
            .align_y(Alignment::Center);
            list = list.push(
                button(line)
                    .width(Length::Fill)
                    .padding([7, 10])
                    .style(theme::nav_item_button(false))
                    .on_press(message(show)),
            );
        }
        Some(list.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::remote::{RemoteSessionKind, RemoteSessionSummary};

    struct Fixture {
        app: OrbitApp,
        ids: Vec<WorkspaceId>,
        /// Last, because dropping the app still writes its state there.
        dir: TempDir,
    }

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The project Orbit creates on its own, on screen, plus `names`.
    fn fixture(names: &[&str]) -> Fixture {
        let dir =
            TempDir(std::env::temp_dir().join(format!("orbit-hidden-{}", uuid::Uuid::new_v4())));
        let (mut app, _startup) = OrbitApp::with_storage(OrbitStorage::new(dir.0.join("config")));
        for name in names {
            let folder = dir.0.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            app.workspaces.push(Workspace::new(*name, folder));
        }
        let ids = app.workspaces.iter().map(|w| w.id).collect();
        Fixture { app, ids, dir }
    }

    impl Fixture {
        fn hide(&mut self, at: usize) {
            let msg = Msg::Hide(ProjectRef::Local(self.ids[at]));
            let _ = self.app.update(Message::HiddenProjects(msg));
        }

        fn hidden(&self) -> Vec<&str> {
            self.app
                .workspaces
                .iter()
                .filter(|w| w.hidden)
                .map(|w| w.name.as_str())
                .collect()
        }

        fn palette_offers(&self) -> Vec<WorkspaceId> {
            self.app
                .palette
                .commands()
                .iter()
                .filter_map(|c| match c.command {
                    Command::OpenHiddenProject { id, .. } => Some(id),
                    _ => None,
                })
                .collect()
        }
    }

    #[test]
    fn hiding_keeps_the_project_and_everything_it_has() {
        let mut f = fixture(&["loja", "api"]);
        let ws = &mut f.app.workspaces[1];
        ws.env_profile = Some("dev".into());
        let session = ws.add_session("Shell", SessionKind::Shell);
        let before = ws.clone();
        f.hide(1);
        assert_eq!(f.hidden(), ["loja"]);
        assert_eq!(f.palette_offers(), [f.ids[1]]);
        assert!(f.app.block_notice.is_some());
        let after = &f.app.workspaces[1];
        assert!(after.session(session).is_some());
        assert_eq!(
            &Workspace {
                hidden: false,
                ..after.clone()
            },
            &before
        );
        // It is saved hidden and comes back hidden.
        let saved = f.app.build_persisted_state();
        assert_eq!(
            saved
                .sanitized()
                .workspaces
                .iter()
                .map(|w| w.hidden)
                .collect::<Vec<_>>(),
            [false, true, false]
        );
    }

    #[test]
    fn hiding_the_project_on_screen_opens_the_next_visible_one() {
        let mut f = fixture(&["loja", "api"]);
        f.hide(1);
        f.hide(0);
        assert_eq!(f.app.active_workspace, f.ids[2]);
        // The last one in sight stays.
        f.hide(2);
        assert_eq!(f.app.active_workspace, f.ids[2]);
        assert!(!f.app.workspaces[2].hidden);
        assert_eq!(f.hidden().len(), 2);
    }

    #[test]
    fn opening_a_hidden_project_brings_it_back() {
        let mut f = fixture(&["loja", "api"]);
        f.hide(1);
        let _ = f.app.update(Message::SelectWorkspace(f.ids[1]));
        assert_eq!(f.app.active_workspace, f.ids[1]);
        assert!(f.hidden().is_empty());
        assert!(f.palette_offers().is_empty());

        // The same from a notice, the inbox or the map, which go straight to a tab.
        let sid = f.app.workspaces[2].add_session("Shell", SessionKind::Shell);
        f.hide(2);
        f.app.focus_session_anywhere(sid);
        assert_eq!(f.app.active_workspace, f.ids[2]);
        assert!(f.hidden().is_empty());
    }

    #[test]
    fn showing_does_not_change_what_is_on_screen() {
        let mut f = fixture(&["loja"]);
        f.hide(1);
        let msg = Msg::Show(ProjectRef::Local(f.ids[1]));
        let _ = f.app.update(Message::HiddenProjects(msg));
        assert!(f.hidden().is_empty());
        assert_eq!(f.app.active_workspace, f.ids[0]);
    }

    #[test]
    fn adding_the_folder_of_a_hidden_project_brings_the_same_one_back() {
        let mut f = fixture(&["loja"]);
        f.hide(1);
        f.app.new_workspace_path_input = f.dir.0.join("loja").display().to_string();
        let _ = f.app.update(Message::ConfirmNewWorkspace);
        assert_eq!(f.app.workspaces.len(), 2);
        assert_eq!(f.app.active_workspace, f.ids[1]);
        assert!(f.hidden().is_empty());
    }

    #[test]
    fn removing_never_leaves_a_hidden_project_on_screen() {
        let mut f = fixture(&["loja", "api"]);
        f.hide(1);
        f.app.remove_workspace(f.ids[0]);
        assert_eq!(f.app.active_workspace, f.ids[2]);
        assert_eq!(f.hidden(), ["loja"]);
        // Only the hidden one is left: it comes back.
        f.app.remove_workspace(f.ids[2]);
        assert_eq!(f.app.active_workspace, f.ids[1]);
        assert!(f.hidden().is_empty());
    }

    #[test]
    fn a_hidden_project_counts_as_in_use_only_with_something_going_on() {
        let mut f = fixture(&["loja"]);
        let sid = f.app.workspaces[1].add_agent_session(AgentKind::Claude);
        let now = Utc::now();
        let mut agent = AgentStateMachine::new(AgentKind::Claude, now);
        agent.on_prompt(now);
        agent.on_finished(now);
        agent.on_focus();
        f.app.agent_trackers.insert(sid, agent);
        f.hide(1);
        assert!(!f.app.project_in_use(&f.app.workspaces[1]));
        assert!(f.app.agent_inbox_entries().is_empty());

        let agent = f.app.agent_trackers.get_mut(&sid).unwrap();
        agent.on_ask(orbit_core::WaitReason::Permission, now);
        assert!(f.app.project_in_use(&f.app.workspaces[1]));
        let entries = f.app.agent_inbox_entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].session_id, sid);
    }

    #[test]
    fn the_next_visible_project_is_the_nearest_below_then_above() {
        let mut list: Vec<Workspace> = ["a", "b", "c", "d"]
            .map(|n| Workspace::new(n, PathBuf::from(n)))
            .into();
        list[2].hidden = true;
        assert_eq!(next_visible(&list, 1), Some(list[3].id));
        assert_eq!(next_visible(&list, 3), Some(list[1].id));
        list[0].hidden = true;
        list[1].hidden = true;
        assert_eq!(next_visible(&list, 3), None);
    }

    #[test]
    fn server_projects_stay_in_sight_while_an_agent_works_or_waits() {
        let project = |status, finished| RemoteWorkspaceSummary {
            id: "w".into(),
            name: "api".into(),
            path: "/srv/api".into(),
            sessions: vec![RemoteSessionSummary {
                id: "s".into(),
                title: "claude".into(),
                kind: RemoteSessionKind::Agent,
                status,
                finished,
            }],
            hidden: false,
        };
        assert!(!server_project_busy(&project(
            RemoteAgentStatus::Idle,
            false
        )));
        assert!(!server_project_busy(&project(
            RemoteAgentStatus::Done,
            false
        )));
        assert!(server_project_busy(&project(
            RemoteAgentStatus::AwaitingApproval,
            false
        )));
        assert!(server_project_busy(&project(
            RemoteAgentStatus::Running,
            false
        )));
        assert!(server_project_busy(&project(RemoteAgentStatus::Idle, true)));
    }
}
