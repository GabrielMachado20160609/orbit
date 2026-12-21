//! Abas de terminal destacadas em janelas proprias ("Mover aba para nova janela").
//!
//! A aba continua no `TabManager` do seu workspace: sessoes, PTYs, persistencia e o
//! encerramento do shell seguem pelo mesmo caminho de sempre. A janela destacada so
//! desenha a grade de paineis da aba e recebe o teclado quando esta em foco; na janela
//! principal a aba fica marcada e mostra um aviso com "Trazer de volta".

use super::*;
use iced::widget::{column, row};

/// Tamanho inicial de uma janela destacada.
const DETACHED_WINDOW_SIZE: Size = Size::new(960.0, 640.0);
/// Altura da barra fina no topo da janela destacada.
const DETACHED_BAR_HEIGHT: f32 = 34.0;

#[derive(Debug, Clone)]
pub(crate) enum DetachedMsg {
    FocusPane(window::Id, pane_grid::Pane),
    ResizePane(window::Id, pane_grid::ResizeEvent),
    ClosePane(window::Id, pane_grid::Pane),
    /// Devolve a aba para a janela principal e fecha a janela destacada.
    Return(window::Id),
    /// Leva o foco para a janela que hospeda a aba (aviso na janela principal).
    Raise(window::Id),
    Shortcut(window::Id, AppShortcut),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DetachedWindow {
    pub workspace: WorkspaceId,
    pub tab: TabId,
    pub focused: bool,
}

/// Registro das janelas destacadas abertas.
#[derive(Debug, Default)]
pub(crate) struct DetachedWindows {
    windows: Vec<(window::Id, DetachedWindow)>,
}

impl DetachedWindows {
    pub fn insert(&mut self, id: window::Id, workspace: WorkspaceId, tab: TabId) {
        self.windows.retain(|(_, w)| w.tab != tab);
        self.windows.push((
            id,
            DetachedWindow {
                workspace,
                tab,
                focused: false,
            },
        ));
    }

    /// Janelas destacadas abertas, na ordem em que foram abertas.
    pub fn ids(&self) -> impl Iterator<Item = window::Id> + '_ {
        self.windows.iter().map(|(id, _)| *id)
    }

    pub fn get(&self, id: window::Id) -> Option<&DetachedWindow> {
        self.windows.iter().find(|(w, _)| *w == id).map(|(_, d)| d)
    }

    pub fn remove(&mut self, id: window::Id) -> Option<DetachedWindow> {
        let idx = self.windows.iter().position(|(w, _)| *w == id)?;
        Some(self.windows.remove(idx).1)
    }

    pub fn window_for_tab(&self, tab: TabId) -> Option<window::Id> {
        self.windows
            .iter()
            .find(|(_, d)| d.tab == tab)
            .map(|(id, _)| *id)
    }

    /// Marca o foco de uma janela destacada. Devolve `false` quando `id` nao e uma delas
    /// (o evento entao pertence a janela principal).
    pub fn set_focused(&mut self, id: window::Id, focused: bool) -> bool {
        let Some((_, window)) = self.windows.iter_mut().find(|(w, _)| *w == id) else {
            return false;
        };
        window.focused = focused;
        true
    }

    pub fn focused(&self) -> Option<(window::Id, DetachedWindow)> {
        self.windows.iter().find(|(_, d)| d.focused).copied()
    }

    /// Janelas cuja aba deixou de existir (shell encerrado, aba fechada pela janela
    /// principal ou workspace removido).
    pub fn stale(&self, alive: impl Fn(WorkspaceId, TabId) -> bool) -> Vec<window::Id> {
        self.windows
            .iter()
            .filter(|(_, d)| !alive(d.workspace, d.tab))
            .map(|(id, _)| *id)
            .collect()
    }
}

/// Teclado das janelas destacadas: atalhos do app viram `DetachedMsg::Shortcut`, e o
/// handler so aceita os que fazem sentido para a sessao focada nessa janela.
pub(super) fn listen_detached_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            ..
        }) => match_shortcut(&key, &modified_key, modifiers)
            .map(|sc| Message::Detached(DetachedMsg::Shortcut(window, sc))),
        _ => None,
    }
}

impl OrbitApp {
    fn detached_tab(&self, window: window::Id) -> Option<&TerminalTab> {
        let detached = self.detached.get(window)?;
        self.workspace_tabs
            .get(&detached.workspace)?
            .tab_by_id(detached.tab)
    }

    /// Sessão focada da janela destacada `window`, se for uma.
    pub(super) fn detached_window_session(&self, window: window::Id) -> Option<SessionId> {
        self.detached_tab(window)?.focused_session()
    }

    fn detached_tab_mut(&mut self, window: window::Id) -> Option<&mut TerminalTab> {
        let detached = *self.detached.get(window)?;
        self.workspace_tabs
            .get_mut(&detached.workspace)?
            .tab_mut_by_id(detached.tab)
    }

    /// Sessao que recebe o teclado quando uma janela destacada esta em foco.
    pub(super) fn detached_focused_session(&self) -> Option<SessionId> {
        let (window, _) = self.detached.focused()?;
        self.detached_tab(window)?.focused_session()
    }

    pub(super) fn detached_title(&self, window: window::Id) -> Option<String> {
        self.detached.get(window)?;
        let tab_title = self
            .detached_tab(window)
            .map(|tab| self.tab_display_title(tab))
            .unwrap_or_else(|| "Terminal".to_string());
        let workspace = self
            .detached
            .get(window)
            .and_then(|d| self.workspaces.iter().find(|w| w.id == d.workspace))
            .map(|w| w.name.as_str());
        Some(format_window_title(workspace, Some(&tab_title)))
    }

    /// Destaca a aba de terminal ativa numa janela nova. Se ela ja estiver destacada, so
    /// leva o foco para a janela dela.
    pub(super) fn move_active_tab_to_window(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        if !tab.is_terminal() {
            self.block_notice = Some(
                tr("Só abas de terminal podem ir para outra janela por enquanto.").to_string(),
            );
            return Task::none();
        }
        let tab_id = tab.id;
        if let Some(window) = self.detached.window_for_tab(tab_id) {
            return window::gain_focus(window);
        }

        let (window_id, open) = window::open(window::Settings {
            size: DETACHED_WINDOW_SIZE,
            min_size: Some(Size::new(420.0, 260.0)),
            icon: crate::load_window_icon(),
            exit_on_close_request: false,
            // Mesma transparencia da janela principal: os tokens de cor sao compartilhados.
            transparent: self.window_transparent,
            platform_specific: crate::linux_platform_specific(),
            ..Default::default()
        });
        self.detached
            .insert(window_id, self.active_workspace, tab_id);

        // A janela principal passa para a aba vizinha que ainda nao foi destacada.
        let detached = &self.detached;
        if let Some(tabs) = self.workspace_tabs.get_mut(&self.active_workspace) {
            for _ in 0..tabs.len() {
                tabs.next_tab();
                let Some(current) = tabs.active_tab().map(|t| t.id) else {
                    break;
                };
                if detached.window_for_tab(current).is_none() {
                    break;
                }
            }
        }
        self.sync_active_tool_tab();
        self.sync_terminal_focus();
        open.map(|_| Message::Noop)
    }

    /// Fecha a janela destacada e devolve a aba para a janela principal, ja selecionada.
    pub(super) fn reattach_window(&mut self, window: window::Id) -> Task<Message> {
        let Some(detached) = self.detached.remove(window) else {
            return Task::none();
        };
        if let Some(tabs) = self.workspace_tabs.get_mut(&detached.workspace) {
            tabs.select_tab(detached.tab);
        }
        self.sync_active_tool_tab();
        self.sync_terminal_focus();
        self.persist_state();
        let focus_main = self
            .main_window_id
            .map_or_else(Task::none, window::gain_focus);
        Task::batch([window::close(window), focus_main])
    }

    /// Fecha janelas cuja aba sumiu.
    pub(super) fn prune_detached_windows(&mut self) -> Task<Message> {
        let stale = self.detached.stale(|workspace, tab| {
            self.workspace_tabs
                .get(&workspace)
                .is_some_and(|tabs| tabs.tab_by_id(tab).is_some())
        });
        if stale.is_empty() {
            return Task::none();
        }
        let mut tasks = Vec::with_capacity(stale.len());
        for window in stale {
            self.detached.remove(window);
            tasks.push(window::close(window));
        }
        self.sync_terminal_focus();
        Task::batch(tasks)
    }

    pub(super) fn handle_detached(&mut self, msg: DetachedMsg) -> Task<Message> {
        match msg {
            DetachedMsg::FocusPane(window, pane) => {
                if let Some(tab) = self.detached_tab_mut(window) {
                    tab.focus_pane(pane);
                }
                self.sync_terminal_focus();
                self.persist_state();
            }
            DetachedMsg::ResizePane(window, event) => {
                if let Some(tab) = self.detached_tab_mut(window) {
                    tab.resize_pane(event);
                }
                self.persist_state();
            }
            DetachedMsg::ClosePane(window, pane) => {
                let session = self
                    .detached_tab(window)
                    .and_then(|tab| tab.terminal_parts())
                    .and_then(|(panes, _, _)| panes.get(pane).copied());
                if let Some(session) = session {
                    return self.close_detached_session(window, session);
                }
            }
            DetachedMsg::Return(window) => return self.reattach_window(window),
            DetachedMsg::Raise(window) => return window::gain_focus(window),
            DetachedMsg::Shortcut(window, shortcut) => {
                return self.handle_detached_shortcut(window, shortcut);
            }
        }
        Task::none()
    }

    fn close_detached_session(&mut self, window: window::Id, session: SessionId) -> Task<Message> {
        let Some(detached) = self.detached.get(window).copied() else {
            return Task::none();
        };
        let outcome = self
            .workspace_tabs
            .get_mut(&detached.workspace)
            .and_then(|tabs| tabs.close_session(session));
        if let Some(outcome) = outcome {
            self.cleanup_sessions(&outcome.closed_sessions);
            self.persist_state();
        }
        let prune = self.prune_detached_windows();
        self.sync_terminal_focus();
        prune
    }

    /// Atalhos aceitos numa janela destacada; os de abas, paleta e paineis ficam na
    /// janela principal.
    fn handle_detached_shortcut(
        &mut self,
        window: window::Id,
        shortcut: AppShortcut,
    ) -> Task<Message> {
        let Some(session) = self
            .detached_tab(window)
            .and_then(TerminalTab::focused_session)
        else {
            return Task::none();
        };
        match shortcut {
            AppShortcut::ClosePane => return self.close_detached_session(window, session),
            AppShortcut::ToggleBlocksMode => {
                let next = self.session_display_mode(session).toggle();
                self.session_display_modes.insert(session, next);
                if let Some(term) = self.terminals.get_mut(&session) {
                    term.invalidate_cache();
                }
            }
            AppShortcut::SelectPrevBlock | AppShortcut::SelectNextBlock
                if self.session_blocks_enabled(session) =>
            {
                if let Some(term) = self.terminals.get_mut(&session) {
                    if shortcut == AppShortcut::SelectPrevBlock {
                        term.select_prev_block();
                    } else {
                        term.select_next_block();
                    }
                }
            }
            _ => {}
        }
        Task::none()
    }

    /// Conteudo de uma janela destacada: barra fina com o titulo e "Devolver", e a grade
    /// de paineis da aba. `None` quando `window` e a janela principal.
    pub(super) fn view_detached_window(&self, window: window::Id) -> Option<Element<'_, Message>> {
        self.detached.get(window)?;
        let tokens = self.active_tokens;

        let title = self
            .detached_tab(window)
            .map(|tab| self.tab_display_title(tab))
            .unwrap_or_else(|| "Terminal".to_string());
        let return_button = button(
            row![
                icons::icon(Icon::ExternalLink, 12.0, tokens.text_secondary),
                text(tr("Devolver à janela principal"))
                    .size(12)
                    .font(tokens.font_regular()),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([4, 10])
        .style(theme::secondary_button)
        .on_press(Message::Detached(DetachedMsg::Return(window)));

        let bar = container(
            row![
                icons::icon(Icon::Terminal, 13.0, tokens.text_muted),
                text(truncate_single_line(&title, 60))
                    .size(theme::type_scale::BODY)
                    .font(tokens.font_medium())
                    .color(tokens.text_secondary)
                    .wrapping(Wrapping::None),
                horizontal_space(),
                return_button,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([0, 10])
        .height(Length::Fixed(DETACHED_BAR_HEIGHT))
        .width(Length::Fill)
        .center_y(Length::Fixed(DETACHED_BAR_HEIGHT))
        .style(theme::chrome_container);

        let body: Element<'_, Message> = match self.detached_tab(window).and_then(|tab| {
            self.view_pane_grid(
                tab,
                false,
                move |pane| Message::Detached(DetachedMsg::FocusPane(window, pane)),
                move |event| Message::Detached(DetachedMsg::ResizePane(window, event)),
                move |pane| Message::Detached(DetachedMsg::ClosePane(window, pane)),
            )
        }) {
            Some(grid) => grid,
            None => container(
                ui_text(tr("Esta aba foi encerrada."), tokens)
                    .size(13)
                    .color(tokens.text_muted),
            )
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into(),
        };

        Some(
            container(
                column![bar, horizontal_rule(1).style(theme::subtle_rule), body]
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::content_panel)
            .into(),
        )
    }

    /// Aviso na janela principal quando a aba selecionada esta em outra janela.
    pub(super) fn view_detached_placeholder(&self, tab: &TerminalTab) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let Some(window) = self.detached.window_for_tab(tab.id) else {
            return self.view_empty_state();
        };
        let card = column![
            icons::icon(Icon::ExternalLink, 22.0, tokens.text_muted),
            text(tr("Esta aba está em outra janela"))
                .size(15)
                .font(tokens.font_medium())
                .color(tokens.text_primary),
            ui_text(
                tr("O terminal continua rodando lá. Traga a aba de volta para usá-la aqui."),
                tokens,
            )
            .size(12)
            .color(tokens.text_muted),
            row![
                button(
                    text(tr("Ir para a janela"))
                        .size(12)
                        .font(tokens.font_regular())
                )
                .padding([5, 12])
                .style(theme::secondary_button)
                .on_press(Message::Detached(DetachedMsg::Raise(window))),
                button(
                    text(tr("Trazer de volta"))
                        .size(12)
                        .font(tokens.font_medium())
                )
                .padding([5, 12])
                .style(theme::primary_button)
                .on_press(Message::Detached(DetachedMsg::Return(window))),
            ]
            .spacing(8),
        ]
        .spacing(8)
        .align_x(Alignment::Center);

        container(card)
            .padding(20)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn registry_tracks_tabs_focus_and_stale_windows() {
        let mut reg = DetachedWindows::default();
        let ws = Uuid::new_v4();
        let (tab_a, tab_b) = (Uuid::new_v4(), Uuid::new_v4());
        let (win_a, win_b, main) = (
            window::Id::unique(),
            window::Id::unique(),
            window::Id::unique(),
        );
        reg.insert(win_a, ws, tab_a);
        reg.insert(win_b, ws, tab_b);

        assert_eq!(reg.window_for_tab(tab_a), Some(win_a));
        assert!(reg.focused().is_none());
        // Eventos da janela principal nao sao das destacadas.
        assert!(!reg.set_focused(main, true));
        assert!(reg.set_focused(win_b, true));
        assert_eq!(
            reg.focused().map(|(id, d)| (id, d.tab)),
            Some((win_b, tab_b))
        );
        assert!(reg.set_focused(win_b, false));
        assert!(reg.focused().is_none());

        assert_eq!(reg.stale(|_, tab| tab == tab_a), vec![win_b]);
        assert_eq!(reg.remove(win_b).map(|d| d.tab), Some(tab_b));
        assert!(reg.get(win_b).is_none());
        assert!(reg.stale(|_, _| true).is_empty());
    }

    #[test]
    fn same_tab_is_never_registered_twice() {
        let mut reg = DetachedWindows::default();
        let (ws, tab) = (Uuid::new_v4(), Uuid::new_v4());
        let (first, second) = (window::Id::unique(), window::Id::unique());
        reg.insert(first, ws, tab);
        reg.insert(second, ws, tab);
        assert_eq!(reg.window_for_tab(tab), Some(second));
        assert!(reg.get(first).is_none());
    }
}
