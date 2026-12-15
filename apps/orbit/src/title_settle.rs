//! Título de aba vindo do terminal (OSC 0/2) só vale depois de parar de mudar.
//!
//! No Windows o ConPTY e o prompt (oh-my-posh, starship, posh-git) trocam o título da
//! janela várias vezes enquanto a aba abre e a cada prompt: o caminho do `pwsh.exe`, o
//! título do prompt, de novo o caminho... Aplicar cada troca na hora fazia o título da aba
//! piscar. Aqui o último título pedido espera [`SETTLE_AFTER`] sem mudança antes de
//! aparecer; enquanto isso a aba continua com o título que já mostrava.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

/// Tempo sem troca antes de o novo título aparecer na aba.
pub const SETTLE_AFTER: Duration = Duration::from_millis(400);

/// Intervalo do relógio que confere títulos pendentes.
pub const TICK: Duration = Duration::from_millis(150);

/// Pedidos de título ainda não aplicados, por sessão. `None` é "voltar ao título
/// automático" (o programa limpou o título).
#[derive(Debug)]
pub struct TitleSettle<K> {
    pending: HashMap<K, (Option<String>, Instant)>,
}

impl<K> Default for TitleSettle<K> {
    fn default() -> Self {
        Self {
            pending: HashMap::new(),
        }
    }
}

impl<K: Copy + Eq + Hash> TitleSettle<K> {
    /// Guarda o título pedido. Um pedido igual ao que está esperando não reinicia o prazo;
    /// um pedido igual ao título já mostrado cancela a espera.
    pub fn request(&mut self, key: K, title: Option<String>, shown: Option<&str>, now: Instant) {
        let title = title.filter(|t| !t.trim().is_empty());
        if title.as_deref() == shown {
            self.pending.remove(&key);
            return;
        }
        match self.pending.get(&key) {
            Some((same, _)) if *same == title => {}
            _ => {
                self.pending.insert(key, (title, now));
            }
        }
    }

    /// Títulos que ficaram [`SETTLE_AFTER`] sem mudar, prontos para a aba.
    pub fn settled(&mut self, now: Instant) -> Vec<(K, Option<String>)> {
        let ready: Vec<K> = self
            .pending
            .iter()
            .filter(|(_, (_, at))| now.duration_since(*at) >= SETTLE_AFTER)
            .map(|(key, _)| *key)
            .collect();
        ready
            .into_iter()
            .filter_map(|key| self.pending.remove(&key).map(|(title, _)| (key, title)))
            .collect()
    }

    /// Esquece a sessão (aba fechada ou título definido pelo Orbit).
    pub fn forget(&mut self, key: &K) {
        self.pending.remove(key);
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Option<String> {
        Some(s.to_string())
    }

    #[test]
    fn title_appears_only_after_it_stops_changing() {
        let start = Instant::now();
        let mut settle = TitleSettle::default();
        settle.request(1, t("pwsh.exe"), None, start);
        assert!(settle
            .settled(start + Duration::from_millis(100))
            .is_empty());
        // Troca de novo antes do prazo: o prazo recomeça.
        settle.request(1, t("~\\orbit"), None, start + Duration::from_millis(200));
        assert!(settle
            .settled(start + Duration::from_millis(500))
            .is_empty());
        assert_eq!(
            settle.settled(start + Duration::from_millis(650)),
            vec![(1, t("~\\orbit"))]
        );
        assert!(settle.is_empty());
    }

    #[test]
    fn alternating_titles_keep_the_shown_one() {
        let start = Instant::now();
        let mut settle = TitleSettle::default();
        let shown = Some("~\\orbit");
        for step in 0..10u64 {
            let at = start + Duration::from_millis(step * 100);
            let next = if step % 2 == 0 {
                t("C:\\Program Files\\PowerShell\\7\\pwsh.exe")
            } else {
                t("~\\orbit")
            };
            settle.request(1, next, shown, at);
            assert!(settle.settled(at).is_empty(), "passo {step}");
        }
    }

    #[test]
    fn repeating_the_pending_title_does_not_restart_the_wait() {
        let start = Instant::now();
        let mut settle = TitleSettle::default();
        settle.request(1, t("a"), None, start);
        settle.request(1, t("a"), None, start + Duration::from_millis(300));
        assert_eq!(settle.settled(start + SETTLE_AFTER), vec![(1, t("a"))]);
    }

    #[test]
    fn empty_title_means_reset_and_forget_drops_pending() {
        let start = Instant::now();
        let mut settle = TitleSettle::default();
        settle.request(1, t("  "), Some("velho"), start);
        settle.request(2, t("x"), None, start);
        settle.forget(&2);
        assert_eq!(settle.settled(start + SETTLE_AFTER), vec![(1, None)]);
        // Sem título mostrado e pedido vazio: nada a fazer.
        settle.request(3, None, None, start);
        assert!(settle.is_empty());
    }
}
