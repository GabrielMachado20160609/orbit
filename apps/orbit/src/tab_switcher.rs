//! Alternador de abas com Ctrl+Tab: ordem das abas mais recentes (MRU) por workspace e
//! o estado da sobreposicao (toque rapido troca direto; segurar abre a lista).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::tabs::TabId;
use orbit_core::WorkspaceId;

/// Tempo segurando Ctrl+Tab ate a lista aparecer.
pub const OPEN_DELAY: Duration = Duration::from_millis(150);

/// Abas usadas por ultimo em cada workspace, da mais recente para a mais antiga.
#[derive(Debug, Default)]
pub struct MruOrder {
    per_workspace: HashMap<WorkspaceId, Vec<TabId>>,
}

impl MruOrder {
    /// Marca `tab` como a aba em uso agora. Devolve `true` se a ordem mudou.
    pub fn touch(&mut self, workspace: WorkspaceId, tab: TabId) -> bool {
        let order = self.per_workspace.entry(workspace).or_default();
        if order.first() == Some(&tab) {
            return false;
        }
        order.retain(|t| *t != tab);
        order.insert(0, tab);
        true
    }

    /// Abas do workspace na ordem de uso; abas nunca usadas vem depois, na ordem da barra,
    /// e abas fechadas somem.
    pub fn ordered(&self, workspace: WorkspaceId, tabs: &[TabId]) -> Vec<TabId> {
        let mut out: Vec<TabId> = self
            .per_workspace
            .get(&workspace)
            .map(|order| order.iter().copied().filter(|t| tabs.contains(t)).collect())
            .unwrap_or_default();
        for tab in tabs {
            if !out.contains(tab) {
                out.push(*tab);
            }
        }
        out
    }
}

/// Fase do alternador.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Ctrl+Tab pressionado ha menos de `OPEN_DELAY`: nada na tela ainda.
    Pending { since: Instant },
    /// Lista visivel.
    Open,
}

/// Alternador ativo (enquanto Ctrl esta pressionado).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switcher {
    pub items: Vec<TabId>,
    pub selected: usize,
    pub phase: Phase,
}

/// Estado do alternador.
#[derive(Debug, Default)]
pub struct TabSwitcher {
    active: Option<Switcher>,
}

impl TabSwitcher {
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// A lista aparece so depois de segurar Ctrl+Tab.
    pub fn is_visible(&self) -> bool {
        self.active.as_ref().is_some_and(|s| s.phase == Phase::Open)
    }

    pub fn current(&self) -> Option<&Switcher> {
        self.active.as_ref()
    }

    /// Ctrl+Tab (ou Ctrl+Shift+Tab, `backwards`) com as abas em ordem MRU, a atual primeiro.
    /// Ja ativo, so avanca a selecao. Sem pelo menos duas abas nao ha o que alternar.
    pub fn press(&mut self, items: Vec<TabId>, backwards: bool, now: Instant) {
        if self.active.is_some() {
            // Segundo Tab antes do atraso: a pessoa quer ver a lista.
            self.step(backwards);
            return;
        }
        if items.len() < 2 {
            return;
        }
        let selected = if backwards { items.len() - 1 } else { 1 };
        self.active = Some(Switcher {
            items,
            selected,
            phase: Phase::Pending { since: now },
        });
    }

    /// Passo do relogio: abre a lista depois de `OPEN_DELAY`. Devolve `true` se mudou.
    pub fn tick(&mut self, now: Instant) -> bool {
        match self.active.as_mut() {
            Some(active) => match active.phase {
                Phase::Pending { since } if now.duration_since(since) >= OPEN_DELAY => {
                    active.phase = Phase::Open;
                    true
                }
                _ => false,
            },
            None => false,
        }
    }

    /// Tab/Shift+Tab com Ctrl ainda pressionado; antes do atraso, ja abre a lista.
    pub fn step(&mut self, backwards: bool) {
        if let Some(active) = self.active.as_mut() {
            active.step(backwards);
            active.phase = Phase::Open;
        }
    }

    /// Clique numa linha da lista.
    pub fn select(&mut self, tab: TabId) {
        if let Some(active) = self.active.as_mut() {
            if let Some(index) = active.items.iter().position(|t| *t == tab) {
                active.selected = index;
            }
        }
    }

    /// Ctrl solto: devolve a aba escolhida e encerra.
    pub fn release(&mut self) -> Option<TabId> {
        let active = self.active.take()?;
        active.items.get(active.selected).copied()
    }

    /// Esc ou perda de foco: encerra sem trocar.
    pub fn cancel(&mut self) {
        self.active = None;
    }
}

impl Switcher {
    fn step(&mut self, backwards: bool) {
        let len = self.items.len();
        if len == 0 {
            return;
        }
        self.selected = if backwards {
            (self.selected + len - 1) % len
        } else {
            (self.selected + 1) % len
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn ids(n: usize) -> Vec<TabId> {
        (0..n).map(|_| Uuid::new_v4()).collect()
    }

    #[test]
    fn mru_puts_recent_tabs_first_and_drops_closed_ones() {
        let ws = Uuid::new_v4();
        let tabs = ids(4);
        let mut mru = MruOrder::default();
        // Sem historico: ordem da barra.
        assert_eq!(mru.ordered(ws, &tabs), tabs);
        assert!(mru.touch(ws, tabs[0]));
        assert!(mru.touch(ws, tabs[2]));
        assert!(!mru.touch(ws, tabs[2]), "ja era a mais recente");
        assert!(mru.touch(ws, tabs[1]));
        assert_eq!(
            mru.ordered(ws, &tabs),
            vec![tabs[1], tabs[2], tabs[0], tabs[3]]
        );
        // Aba fechada some; outro workspace tem a propria ordem.
        let open = vec![tabs[0], tabs[1], tabs[3]];
        assert_eq!(mru.ordered(ws, &open), vec![tabs[1], tabs[0], tabs[3]]);
        assert_eq!(mru.ordered(Uuid::new_v4(), &open), open);
    }

    #[test]
    fn quick_tap_goes_back_to_previous_tab_without_showing_the_list() {
        let tabs = ids(3);
        let t0 = Instant::now();
        let mut sw = TabSwitcher::default();
        sw.press(tabs.clone(), false, t0);
        assert!(sw.is_active());
        assert!(!sw.is_visible());
        assert!(!sw.tick(t0 + Duration::from_millis(80)));
        assert_eq!(sw.release(), Some(tabs[1]));
        assert!(!sw.is_active());
    }

    #[test]
    fn holding_opens_the_list_and_tab_moves_the_selection() {
        let tabs = ids(3);
        let t0 = Instant::now();
        let mut sw = TabSwitcher::default();
        sw.press(tabs.clone(), false, t0);
        assert!(sw.tick(t0 + OPEN_DELAY));
        assert!(sw.is_visible());
        assert!(!sw.tick(t0 + OPEN_DELAY * 2), "ja aberta");
        sw.step(false);
        assert_eq!(sw.current().unwrap().selected, 2);
        sw.step(false);
        assert_eq!(sw.current().unwrap().selected, 0, "volta ao comeco");
        sw.step(true);
        assert_eq!(sw.current().unwrap().selected, 2);
        sw.select(tabs[1]);
        assert_eq!(sw.release(), Some(tabs[1]));
    }

    #[test]
    fn second_tab_opens_the_list_at_once_and_esc_cancels() {
        let tabs = ids(3);
        let t0 = Instant::now();
        let mut sw = TabSwitcher::default();
        sw.press(tabs.clone(), false, t0);
        sw.press(tabs.clone(), false, t0 + Duration::from_millis(40));
        assert!(sw.is_visible());
        assert_eq!(sw.current().unwrap().selected, 2);
        sw.cancel();
        assert!(!sw.is_active());
        assert_eq!(sw.release(), None);
    }

    #[test]
    fn backwards_starts_at_the_oldest_tab_and_single_tab_does_nothing() {
        let tabs = ids(3);
        let t0 = Instant::now();
        let mut sw = TabSwitcher::default();
        sw.press(tabs.clone(), true, t0);
        assert_eq!(sw.release(), Some(tabs[2]));
        sw.press(ids(1), false, t0);
        assert!(!sw.is_active());
        sw.press(Vec::new(), false, t0);
        assert!(!sw.is_active());
    }
}
