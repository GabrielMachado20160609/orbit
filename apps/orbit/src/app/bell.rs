//! Sino do terminal (`BEL`, `\x07`), em Configurações > Notificações.
//!
//! Desligado por padrão, como antes. Com "Marcar a aba", o sino de uma sessão fora de
//! vista põe um sino na aba até ela ser vista. Com "Marcar e notificar", a primeira vez
//! que a aba toca fora de vista também sai um aviso do sistema; os toques seguintes
//! esperam a aba ser vista de novo, para um programa que toca sem parar não encher a tela.

use super::*;
use orbit_core::TerminalBell;

/// Marca nova ou não: o aviso do sistema só sai quando a aba ainda não estava marcada.
pub(super) fn should_notify(mode: TerminalBell, in_view: bool, newly_marked: bool) -> bool {
    mode == TerminalBell::Notify && !in_view && newly_marked
}

impl OrbitApp {
    pub(super) fn ring_bell(&mut self, sid: SessionId) {
        let mode = self.config.terminal_bell;
        if mode == TerminalBell::Off {
            return;
        }
        let in_view = self.session_in_view(sid);
        if in_view {
            return;
        }
        let newly_marked = self.bell_marks.insert(sid);
        if should_notify(mode, in_view, newly_marked) {
            let tab_title = self.session_tab_title(sid);
            if let Some(n) = self.notifier.terminal_message(
                sid,
                Some(tr("O terminal tocou o sino")),
                "",
                &tab_title,
                in_view,
                Instant::now(),
            ) {
                crate::notify::deliver(n);
            }
        }
    }

    /// Tira o sino das abas que voltaram à vista.
    pub(super) fn clear_seen_bells(&mut self) {
        if self.bell_marks.is_empty() {
            return;
        }
        let seen: Vec<SessionId> = self
            .bell_marks
            .iter()
            .copied()
            .filter(|sid| self.session_in_view(*sid))
            .collect();
        for sid in seen {
            self.bell_marks.remove(&sid);
        }
    }

    pub(super) fn tab_rang_bell(&self, tab: &TerminalTab) -> bool {
        !self.bell_marks.is_empty()
            && tab
                .session_ids()
                .iter()
                .any(|sid| self.bell_marks.contains(sid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifies_only_once_per_unseen_tab_and_only_in_notify_mode() {
        assert!(should_notify(TerminalBell::Notify, false, true));
        assert!(!should_notify(TerminalBell::Notify, false, false));
        assert!(!should_notify(TerminalBell::Notify, true, true));
        assert!(!should_notify(TerminalBell::Mark, false, true));
        assert!(!should_notify(TerminalBell::Off, false, true));
    }
}
