//! Seleção rápida por teclado no terminal: acha alvos visíveis (hashes git, `path:linha`,
//! URLs, IPs, GUIDs, work items) e dá a cada um um rótulo curto de 1-2 letras.
//!
//! Tudo aqui é lógica pura; o app desenha os rótulos e trata as teclas.

use std::ops::Range;
use std::sync::OnceLock;

use regex::Regex;

use crate::links::{LinkDetector, LinkTarget, WorkspaceLinkContext};

/// Letras usadas nos rótulos, das mais fáceis de alcançar (linha central) para as outras.
pub const QUICK_SELECT_ALPHABET: &str = "asdfghjklqwertyuiopzxcvbnm";

/// Tipo do alvo encontrado; a ordem é a prioridade quando dois alvos se sobrepõem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum QuickTargetKind {
    Url,
    Guid,
    Ip,
    Path,
    WorkItem,
    Issue,
    Hash,
}

/// Um alvo numa linha da tela. `col_range` é em colunas (um `char` por célula).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickTarget {
    pub col_range: Range<usize>,
    pub text: String,
    pub kind: QuickTargetKind,
}

/// Um alvo posicionado na tela e ligado ao seu rótulo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickHit {
    pub abs_line: i64,
    pub col_range: Range<usize>,
    /// Índice em [`QuickSelectPlan::entries`].
    pub entry: usize,
}

/// Um texto distinto a copiar e o rótulo que o escolhe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickEntry {
    pub label: String,
    pub text: String,
    pub kind: QuickTargetKind,
}

/// Rótulos e posições calculados ao abrir a seleção rápida.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuickSelectPlan {
    pub entries: Vec<QuickEntry>,
    pub hits: Vec<QuickHit>,
}

/// Resultado de comparar o que foi digitado com os rótulos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickMatch {
    /// Um rótulo inteiro: índice da entrada escolhida.
    Exact(usize),
    /// Começo de pelo menos um rótulo: espera a próxima letra.
    Prefix,
    /// Nenhum rótulo começa assim.
    None,
}

impl QuickSelectPlan {
    /// Monta o plano a partir das linhas visíveis (`(linha absoluta, texto)`, de cima para
    /// baixo). Os alvos mais perto do fim da tela, onde costuma estar o prompt, ganham os
    /// rótulos mais curtos; textos repetidos dividem o mesmo rótulo.
    pub fn build(rows: &[(i64, String)], detector: &LinkDetector) -> Self {
        let mut found: Vec<(i64, QuickTarget)> = Vec::new();
        for (abs_line, text) in rows.iter().rev() {
            for target in extract_targets(text, detector) {
                found.push((*abs_line, target));
            }
        }

        let mut texts: Vec<(String, QuickTargetKind)> = Vec::new();
        let mut hits = Vec::with_capacity(found.len());
        for (abs_line, target) in found {
            let entry = match texts.iter().position(|(t, _)| *t == target.text) {
                Some(i) => i,
                None => {
                    if texts.len() >= max_labels(QUICK_SELECT_ALPHABET) {
                        continue;
                    }
                    texts.push((target.text.clone(), target.kind));
                    texts.len() - 1
                }
            };
            hits.push(QuickHit {
                abs_line,
                col_range: target.col_range,
                entry,
            });
        }
        hits.sort_by_key(|h| (h.abs_line, h.col_range.start));

        let labels = generate_labels(texts.len(), QUICK_SELECT_ALPHABET);
        let entries = texts
            .into_iter()
            .zip(labels)
            .map(|((text, kind), label)| QuickEntry { label, text, kind })
            .collect();
        Self { entries, hits }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Compara o que foi digitado (sem diferenciar maiúsculas) com os rótulos.
    pub fn resolve(&self, typed: &str) -> QuickMatch {
        let typed = typed.to_ascii_lowercase();
        if typed.is_empty() {
            return QuickMatch::Prefix;
        }
        if let Some(i) = self.entries.iter().position(|e| e.label == typed) {
            return QuickMatch::Exact(i);
        }
        if self.entries.iter().any(|e| e.label.starts_with(&typed)) {
            QuickMatch::Prefix
        } else {
            QuickMatch::None
        }
    }

    /// Rótulo que deve aparecer em `(abs_line, col)`, com a letra daquela célula. Rótulos que
    /// não começam com o que já foi digitado somem.
    pub fn label_char_at(&self, abs_line: i64, col: usize, typed: &str) -> Option<char> {
        let typed = typed.to_ascii_lowercase();
        self.hits.iter().find_map(|hit| {
            if hit.abs_line != abs_line || col < hit.col_range.start {
                return None;
            }
            let label = &self.entries.get(hit.entry)?.label;
            if !label.starts_with(&typed) {
                return None;
            }
            label.chars().nth(col - hit.col_range.start)
        })
    }
}

/// Quantos rótulos de até duas letras sem prefixo comum cabem no alfabeto.
pub fn max_labels(alphabet: &str) -> usize {
    let n = alphabet.chars().count();
    n * n
}

/// Gera `count` rótulos de 1 ou 2 letras em que nenhum é começo de outro, para que cada
/// letra digitada já decida. Os primeiros rótulos da lista são os mais curtos.
pub fn generate_labels(count: usize, alphabet: &str) -> Vec<String> {
    let letters: Vec<char> = alphabet.chars().collect();
    let n = letters.len();
    if count == 0 || n == 0 {
        return Vec::new();
    }
    let count = count.min(n * n);
    if count <= n {
        return letters[..count].iter().map(|c| c.to_string()).collect();
    }
    if n == 1 {
        return vec![letters[0].to_string()];
    }
    // `singles` letras sozinhas + (n - singles) prefixos com n letras cada >= count.
    let singles = (n * n - count) / (n - 1);
    let mut out: Vec<String> = letters[..singles].iter().map(|c| c.to_string()).collect();
    'outer: for &first in &letters[singles..] {
        for &second in &letters {
            if out.len() == count {
                break 'outer;
            }
            out.push(format!("{first}{second}"));
        }
    }
    out
}

/// Acha os alvos de uma linha, sem sobreposição; em conflito vence o tipo de maior
/// prioridade e, no empate, o que começa antes.
pub fn extract_targets(line: &str, detector: &LinkDetector) -> Vec<QuickTarget> {
    if line.trim().is_empty() {
        return Vec::new();
    }
    let mut candidates: Vec<(QuickTargetKind, Range<usize>)> = Vec::new();

    // URLs e caminhos vêm dos mesmos regex dos links inteligentes.
    for link in detector.detect_in_line(line, &WorkspaceLinkContext::default()) {
        let kind = match &link.target {
            LinkTarget::Url(_) if line[link.byte_range.clone()].contains("://") => {
                QuickTargetKind::Url
            }
            LinkTarget::File { .. } => QuickTargetKind::Path,
            _ => continue,
        };
        candidates.push((kind, link.byte_range));
    }
    for m in guid_regex().find_iter(line) {
        candidates.push((QuickTargetKind::Guid, m.range()));
    }
    for m in ipv4_regex().find_iter(line) {
        if is_valid_ipv4(line, m.range()) {
            candidates.push((QuickTargetKind::Ip, m.range()));
        }
    }
    for m in work_item_regex().find_iter(line) {
        candidates.push((QuickTargetKind::WorkItem, m.range()));
    }
    for m in issue_regex().find_iter(line) {
        let before = line[..m.start()].chars().next_back();
        if before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '#' | '&' | '/')) {
            continue;
        }
        candidates.push((QuickTargetKind::Issue, m.range()));
    }
    for m in hash_regex().find_iter(line) {
        let s = m.as_str();
        if s.bytes().any(|b| b.is_ascii_digit()) && s.bytes().any(|b| b.is_ascii_lowercase()) {
            candidates.push((QuickTargetKind::Hash, m.range()));
        }
    }

    candidates.sort_by_key(|(kind, range)| (*kind, range.start));
    let mut taken: Vec<(QuickTargetKind, Range<usize>)> = Vec::new();
    for (kind, range) in candidates {
        if range.is_empty() {
            continue;
        }
        if taken
            .iter()
            .any(|(_, r)| r.start < range.end && range.start < r.end)
        {
            continue;
        }
        taken.push((kind, range));
    }
    taken.sort_by_key(|(_, r)| r.start);
    taken
        .into_iter()
        .map(|(kind, range)| {
            let start = line[..range.start].chars().count();
            let text = line[range.clone()].to_string();
            let end = start + text.chars().count();
            QuickTarget {
                col_range: start..end,
                text,
                kind,
            }
        })
        .collect()
}

fn is_valid_ipv4(line: &str, range: Range<usize>) -> bool {
    let text = &line[range.clone()];
    let addr = text.split(':').next().unwrap_or(text);
    let octets_ok = addr
        .split('.')
        .all(|o| o.parse::<u16>().is_ok_and(|v| v <= 255) && (o.len() == 1 || !o.starts_with('0')));
    let port_ok = text
        .split_once(':')
        .is_none_or(|(_, p)| p.parse::<u32>().is_ok_and(|v| (1..=65535).contains(&v)));
    // Fora de versões longas como `1.2.3.4.5`.
    let before = line[..range.start].chars().next_back();
    let after = line[range.end..].chars().take(2).collect::<Vec<_>>();
    let glued_before = before.is_some_and(|c| c == '.' || c.is_ascii_alphanumeric());
    let glued_after = matches!(after.as_slice(), ['.', d, ..] if d.is_ascii_digit());
    octets_ok && port_ok && !glued_before && !glued_after
}

fn guid_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b",
        )
        .expect("valid guid regex")
    })
}

fn ipv4_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\b\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}(?::\d{1,5})?\b").expect("valid ip regex")
    })
}

fn work_item_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bAB#\d+\b").expect("valid work item regex"))
}

fn issue_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"#\d+\b").expect("valid issue regex"))
}

fn hash_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b[0-9a-f]{7,40}\b").expect("valid hash regex"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detector() -> LinkDetector {
        LinkDetector::default()
    }

    fn texts(line: &str) -> Vec<(String, QuickTargetKind)> {
        extract_targets(line, &detector())
            .into_iter()
            .map(|t| (t.text, t.kind))
            .collect()
    }

    fn is_prefix_free(labels: &[String]) -> bool {
        labels.iter().enumerate().all(|(i, a)| {
            labels
                .iter()
                .enumerate()
                .all(|(j, b)| i == j || !b.starts_with(a.as_str()))
        })
    }

    #[test]
    fn labels_are_single_letters_when_they_fit() {
        assert_eq!(generate_labels(3, "asd"), vec!["a", "s", "d"]);
        assert_eq!(generate_labels(0, "asd"), Vec::<String>::new());
        assert_eq!(generate_labels(2, ""), Vec::<String>::new());
    }

    #[test]
    fn labels_stay_prefix_free_and_short_first() {
        for count in [1, 25, 26, 27, 40, 100, 300, 676] {
            let labels = generate_labels(count, QUICK_SELECT_ALPHABET);
            assert_eq!(labels.len(), count, "count {count}");
            assert!(is_prefix_free(&labels), "count {count}");
            assert!(labels.iter().all(|l| (1..=2).contains(&l.len())));
            let first_long = labels.iter().position(|l| l.len() == 2);
            if let Some(i) = first_long {
                assert!(labels[i..].iter().all(|l| l.len() == 2));
            }
        }
        // 27 alvos: 25 letras sozinhas e 2 pares que começam pela letra que sobrou.
        let labels = generate_labels(27, QUICK_SELECT_ALPHABET);
        assert_eq!(labels.iter().filter(|l| l.len() == 1).count(), 25);
    }

    #[test]
    fn labels_are_capped_at_two_letters() {
        assert_eq!(generate_labels(10_000, "ab").len(), 4);
        assert_eq!(generate_labels(5, "a"), vec!["a"]);
    }

    #[test]
    fn finds_git_hashes_from_oneline_log() {
        assert_eq!(
            texts("e06d611 Protocolo de teclado Kitty (CSI u)"),
            vec![("e06d611".to_string(), QuickTargetKind::Hash)]
        );
        // Palavras só com letras ou números não são hash.
        assert!(texts("deadbeef 1234567 cafe").is_empty());
        assert!(texts("E06D611").is_empty());
    }

    #[test]
    fn finds_urls_paths_ips_and_guids() {
        let found = texts(
            "see https://example.com/a?b=1, src/main.rs:42 at 10.0.0.12:8080 id 3f2504e0-4f89-11d3-9a0c-0305e82c3301",
        );
        assert_eq!(
            found,
            vec![
                (
                    "https://example.com/a?b=1".to_string(),
                    QuickTargetKind::Url
                ),
                ("src/main.rs:42".to_string(), QuickTargetKind::Path),
                ("10.0.0.12:8080".to_string(), QuickTargetKind::Ip),
                (
                    "3f2504e0-4f89-11d3-9a0c-0305e82c3301".to_string(),
                    QuickTargetKind::Guid
                ),
            ]
        );
    }

    #[test]
    fn finds_work_items_and_issues() {
        assert_eq!(
            texts("fix AB#1234 and #56, not a&#38; or x#9"),
            vec![
                ("AB#1234".to_string(), QuickTargetKind::WorkItem),
                ("#56".to_string(), QuickTargetKind::Issue),
            ]
        );
    }

    #[test]
    fn rejects_invalid_ips_and_versions() {
        assert!(texts("version 1.2.3.4.5").is_empty());
        assert!(texts("bad 300.1.1.1 and 1.2.3.4:99999").is_empty());
        assert_eq!(
            texts("ok 192.168.0.1."),
            vec![("192.168.0.1".to_string(), QuickTargetKind::Ip)]
        );
    }

    #[test]
    fn guid_wins_over_inner_hash_and_url_wins_over_inner_parts() {
        let found = texts("https://dev.azure.com/x/_git/r/commit/e06d611abc");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, QuickTargetKind::Url);
        let guid = texts("3f2504e0-4f89-11d3-9a0c-0305e82c3301");
        assert_eq!(guid.len(), 1);
        assert_eq!(guid[0].1, QuickTargetKind::Guid);
    }

    #[test]
    fn columns_count_chars_not_bytes() {
        let targets = extract_targets("ação e06d611", &detector());
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].col_range, 5..12);
        assert!(extract_targets("   ", &detector()).is_empty());
    }

    #[test]
    fn plan_gives_shortest_labels_near_the_bottom_and_shares_duplicates() {
        let rows = vec![
            (10, "aaa1111 first".to_string()),
            (11, "bbb2222 second".to_string()),
            (12, "aaa1111 again".to_string()),
        ];
        let plan = QuickSelectPlan::build(&rows, &detector());
        assert_eq!(plan.entries.len(), 2);
        assert_eq!(plan.entries[0].text, "aaa1111");
        assert_eq!(plan.entries[0].label, "a");
        assert_eq!(plan.entries[1].text, "bbb2222");
        assert_eq!(plan.entries[1].label, "s");
        assert_eq!(plan.hits.len(), 3);
        assert_eq!(plan.hits[0].abs_line, 10);
        assert_eq!(plan.hits[0].entry, 0);
        assert_eq!(plan.hits[2].entry, 0);
        assert_eq!(plan.label_char_at(11, 0, ""), Some('s'));
        assert_eq!(plan.label_char_at(11, 1, ""), None);
        assert_eq!(plan.label_char_at(11, 0, "a"), None);
    }

    #[test]
    fn resolve_matches_exact_prefix_and_none() {
        let rows: Vec<(i64, String)> = (0..30)
            .map(|i| (i, format!("{:07x}a commit", 0x1000000 + i)))
            .collect();
        let plan = QuickSelectPlan::build(&rows, &detector());
        assert_eq!(plan.entries.len(), 30);
        let long = plan.entries.iter().find(|e| e.label.len() == 2).unwrap();
        let first = &long.label[..1];
        assert_eq!(plan.resolve(first), QuickMatch::Prefix);
        let idx = plan
            .entries
            .iter()
            .position(|e| e.label == long.label)
            .unwrap();
        assert_eq!(plan.resolve(&long.label), QuickMatch::Exact(idx));
        assert_eq!(
            plan.resolve(&long.label.to_uppercase()),
            QuickMatch::Exact(idx)
        );
        assert_eq!(plan.resolve("a"), QuickMatch::Exact(0));
        assert_eq!(plan.resolve(""), QuickMatch::Prefix);
        assert_eq!(QuickSelectPlan::default().resolve("x"), QuickMatch::None);
        // Com o prefixo digitado, a célula ainda mostra a letra do rótulo.
        let hit = plan.hits.iter().find(|h| h.entry == idx).unwrap();
        assert_eq!(
            plan.label_char_at(hit.abs_line, hit.col_range.start + 1, first),
            long.label.chars().nth(1)
        );
    }
}
