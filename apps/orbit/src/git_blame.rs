//! Git Blame sob demanda no editor nativo.
//!
//! O blame roda numa thread propria (`orbit_core::git::blame_file`) e o resultado fica em
//! cache por caminho + mtime: enquanto o arquivo em disco nao muda, o editor reaproveita as
//! linhas sem chamar o git de novo. Cada pedido ganha uma geracao; respostas de pedidos
//! antigos sao descartadas, entao trocar de aba rapido nao mostra blame do arquivo errado.
//! Fora de um repositorio, ou num arquivo nao rastreado, o editor simplesmente nao mostra
//! nada.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use orbit_core::git::BlameLine;

use crate::i18n::{tr, trf};

/// Arquivos guardados no cache antes de ele ser esvaziado.
const MAX_CACHED_FILES: usize = 32;

/// Pedido de blame que deve rodar numa thread propria.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameRequest {
    pub generation: u64,
    pub path: PathBuf,
    pub mtime: Option<SystemTime>,
}

struct CachedBlame {
    mtime: Option<SystemTime>,
    /// `None` quando o git falhou: nada e exibido e o pedido nao se repete ate o mtime mudar.
    lines: Option<Arc<Vec<BlameLine>>>,
}

/// Estado do Git Blame: ligado ou nao, cache e pedido em andamento.
#[derive(Default)]
pub struct GitBlame {
    enabled: bool,
    generation: u64,
    pending: Option<(PathBuf, Option<SystemTime>)>,
    cache: HashMap<PathBuf, CachedBlame>,
}

impl GitBlame {
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Liga ou desliga. Desligar esquece o cache e invalida pedidos em andamento.
    pub fn toggle(&mut self) -> bool {
        self.enabled = !self.enabled;
        if !self.enabled {
            self.generation += 1;
            self.pending = None;
            self.cache.clear();
        }
        self.enabled
    }

    /// Decide se `path`, com o `mtime` atual em disco, precisa de um novo blame.
    pub fn request(&mut self, path: &Path, mtime: Option<SystemTime>) -> Option<BlameRequest> {
        if !self.enabled {
            return None;
        }
        if self.cache.get(path).is_some_and(|c| c.mtime == mtime) {
            return None;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|(p, m)| p == path && *m == mtime)
        {
            return None;
        }
        self.generation += 1;
        self.pending = Some((path.to_path_buf(), mtime));
        Some(BlameRequest {
            generation: self.generation,
            path: path.to_path_buf(),
            mtime,
        })
    }

    /// Guarda o resultado de um pedido. Respostas de geracoes antigas sao ignoradas.
    pub fn finish(&mut self, request: BlameRequest, result: Option<Vec<BlameLine>>) -> bool {
        if !self.enabled || request.generation != self.generation {
            return false;
        }
        self.pending = None;
        if self.cache.len() >= MAX_CACHED_FILES && !self.cache.contains_key(&request.path) {
            self.cache.clear();
        }
        self.cache.insert(
            request.path,
            CachedBlame {
                mtime: request.mtime,
                lines: result.map(Arc::new),
            },
        );
        true
    }

    /// Autoria da linha `line` (0-based) de `path`, se o blame ja chegou.
    pub fn line(&self, path: &Path, line: usize) -> Option<&BlameLine> {
        if !self.enabled {
            return None;
        }
        self.cache.get(path)?.lines.as_ref()?.get(line)
    }
}

/// Data relativa curta: "agora", "há 5 min", "há 3 h", "há 3 d", "há 2 meses", "há 1 ano".
pub fn relative_age(then_unix: i64, now_unix: i64) -> String {
    let secs = now_unix.saturating_sub(then_unix).max(0);
    const DAY: i64 = 86_400;
    match secs {
        0..=59 => tr("agora").to_string(),
        60..=3_599 => trf("há {n} min", &[("n", &(secs / 60))]),
        3_600..=86_399 => trf("há {n} h", &[("n", &(secs / 3_600))]),
        _ if secs < 30 * DAY => trf("há {n} d", &[("n", &(secs / DAY))]),
        _ if secs < 365 * DAY => {
            let months = secs / (30 * DAY);
            if months == 1 {
                tr("há 1 mês").to_string()
            } else {
                trf("há {months} meses", &[("months", &months)])
            }
        }
        _ => {
            let years = secs / (365 * DAY);
            if years == 1 {
                tr("há 1 ano").to_string()
            } else {
                trf("há {years} anos", &[("years", &years)])
            }
        }
    }
}

/// Texto exibido no cabeçalho do editor: `Caio · há 3 d · a1b2c3d título`.
pub fn blame_label(line: &BlameLine, now_unix: i64) -> String {
    if line.is_uncommitted() {
        return tr("Não commitado").to_string();
    }
    let author = if line.author.trim().is_empty() {
        tr("Autor desconhecido")
    } else {
        line.author.trim()
    };
    let mut label = format!(
        "{author} · {} · {}",
        relative_age(line.author_time, now_unix),
        line.short_hash()
    );
    let summary = line.summary.trim();
    if !summary.is_empty() {
        label.push(' ');
        label.push_str(summary);
    }
    label
}

/// Segundos Unix atuais.
pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn line(hash: &str, author: &str, time: i64, summary: &str) -> BlameLine {
        BlameLine {
            hash: hash.to_string(),
            author: author.to_string(),
            author_time: time,
            summary: summary.to_string(),
        }
    }

    #[test]
    fn relative_ages() {
        let now = 1_000_000_000;
        assert_eq!(relative_age(now, now), "agora");
        assert_eq!(relative_age(now + 50, now), "agora");
        assert_eq!(relative_age(now - 5 * 60, now), "há 5 min");
        assert_eq!(relative_age(now - 3 * 3_600, now), "há 3 h");
        assert_eq!(relative_age(now - 3 * 86_400, now), "há 3 d");
        assert_eq!(relative_age(now - 40 * 86_400, now), "há 1 mês");
        assert_eq!(relative_age(now - 100 * 86_400, now), "há 3 meses");
        assert_eq!(relative_age(now - 400 * 86_400, now), "há 1 ano");
        assert_eq!(relative_age(now - 800 * 86_400, now), "há 2 anos");
        // Datas no futuro (relogio adiantado) e extremos nao causam panico.
        assert_eq!(relative_age(now + 10_000, now), "agora");
        assert!(relative_age(i64::MIN, now).ends_with("anos"));
    }

    #[test]
    fn labels() {
        let now = 1_000_000_000;
        let l = line(
            "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678",
            "Caio",
            now - 3 * 86_400,
            "título",
        );
        assert_eq!(blame_label(&l, now), "Caio · há 3 d · a1b2c3d título");
        let l = line(&"0".repeat(40), "Not Committed Yet", now, "x");
        assert_eq!(blame_label(&l, now), "Não commitado");
        let l = line("abcdef0123456789abcdef0123456789abcdef01", " ", now, "");
        assert_eq!(blame_label(&l, now), "Autor desconhecido · agora · abcdef0");
    }

    #[test]
    fn cache_by_path_and_mtime() {
        let mut blame = GitBlame::default();
        let path = Path::new("/r/a.rs");
        let t1 = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(10));
        let t2 = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(20));
        // Desligado por padrao: nada e pedido nem exibido.
        assert!(!blame.enabled());
        assert!(blame.request(path, t1).is_none());

        assert!(blame.toggle());
        let req = blame.request(path, t1).unwrap();
        // Pedido igual em andamento nao duplica.
        assert!(blame.request(path, t1).is_none());
        assert!(blame.finish(req, Some(vec![line("f".repeat(40).as_str(), "A", 0, "s")])));
        assert_eq!(blame.line(path, 0).unwrap().author, "A");
        assert!(blame.line(path, 1).is_none());
        // Mesmo mtime: cache. Mtime novo: novo pedido.
        assert!(blame.request(path, t1).is_none());
        assert!(blame.request(path, t2).is_some());
    }

    #[test]
    fn stale_generations_are_dropped() {
        let mut blame = GitBlame::default();
        blame.toggle();
        let a = Path::new("/r/a.rs");
        let b = Path::new("/r/b.rs");
        let old = blame.request(a, None).unwrap();
        let new = blame.request(b, None).unwrap();
        assert!(!blame.finish(old, Some(Vec::new())));
        assert!(blame.line(a, 0).is_none());
        // Falha do git fica em cache como "nada a mostrar", sem repetir o pedido.
        assert!(blame.finish(new, None));
        assert!(blame.line(b, 0).is_none());
        assert!(blame.request(b, None).is_none());
        // Desligar invalida tudo.
        let pending = blame.request(a, None).unwrap();
        assert!(!blame.toggle());
        assert!(!blame.finish(pending, Some(Vec::new())));
        assert!(blame.line(b, 0).is_none());
    }
}
