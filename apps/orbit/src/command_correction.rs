//! Correção de comando digitado errado ("gti status" -> "git status").
//!
//! Quando o shell responde "comando não encontrado" (código 127), procura o programa
//! mais parecido entre os executáveis do PATH e o que já foi usado no histórico. A
//! correção só é escrita no prompt; quem decide rodar é a pessoa (Enter).

use std::collections::HashMap;
use std::path::Path;

/// Código de saída de bash, zsh, sh e fish para "comando não encontrado".
pub const NOT_FOUND_EXIT_CODE: i32 = 127;

/// Sugere o comando corrigido, trocando só a primeira palavra.
///
/// `known` são os executáveis disponíveis; `history` são comandos já rodados (os mais
/// usados desempatam). Devolve `None` quando a palavra não parece um nome de programa
/// ou quando nenhum candidato fica perto o bastante.
pub fn suggest(command: &str, known: &[String], history: &[String]) -> Option<String> {
    let trimmed = command.trim_start();
    let word_len = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    let word = &trimmed[..word_len];
    if !is_program_name(word) {
        return None;
    }
    let rest = &trimmed[word_len..];

    let mut uses: HashMap<&str, usize> = HashMap::new();
    for line in history {
        if let Some(first) = line.split_whitespace().next() {
            if is_program_name(first) {
                *uses.entry(first).or_default() += 1;
            }
        }
    }

    let limit = if word.chars().count() <= 4 { 1 } else { 2 };
    let mut best: Option<(usize, std::cmp::Reverse<usize>, bool, usize, &str)> = None;
    let candidates = known.iter().map(String::as_str).chain(uses.keys().copied());
    for candidate in candidates {
        if candidate == word {
            // O próprio nome existe: o 127 veio de outra coisa (script, PATH do shell).
            return None;
        }
        let Some(distance) = osa_distance(word, candidate, limit) else {
            continue;
        };
        let used = uses.get(candidate).copied().unwrap_or(0);
        let key = (
            distance,
            std::cmp::Reverse(used),
            !same_letters(word, candidate),
            candidate.len(),
            candidate,
        );
        if best.as_ref().is_none_or(|current| key < *current) {
            best = Some(key);
        }
    }
    best.map(|(_, _, _, _, name)| format!("{name}{rest}"))
}

/// Nome simples de programa: sem caminho, sem atribuição `VAR=x` e sem símbolos do shell.
fn is_program_name(word: &str) -> bool {
    word.chars().count() >= 2
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'))
        && !word.starts_with(['-', '.'])
}

fn same_letters(a: &str, b: &str) -> bool {
    let mut x: Vec<char> = a.chars().collect();
    let mut y: Vec<char> = b.chars().collect();
    x.sort_unstable();
    y.sort_unstable();
    x == y
}

/// Distância de edição com transposição de vizinhos (Damerau restrita), parando cedo
/// quando passa de `limit`.
fn osa_distance(a: &str, b: &str, limit: usize) -> Option<usize> {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > limit {
        return None;
    }
    let width = b.len() + 1;
    let mut prev2 = vec![0usize; width];
    let mut prev: Vec<usize> = (0..width).collect();
    let mut cur = vec![0usize; width];
    for i in 1..=a.len() {
        cur[0] = i;
        let mut row_min = cur[0];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut value = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                value = value.min(prev2[j - 2] + 1);
            }
            cur[j] = value;
            row_min = row_min.min(value);
        }
        if row_min > limit {
            return None;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut cur);
    }
    let distance = prev[b.len()];
    (distance <= limit).then_some(distance)
}

/// Nomes dos executáveis nas pastas do PATH (sem extensão no Windows).
pub fn path_executables() -> Vec<String> {
    let Some(path) = std::env::var_os("PATH") else {
        return Vec::new();
    };
    let mut names: Vec<String> = std::env::split_paths(&path)
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flat_map(|entries| entries.flatten())
        .filter_map(|entry| executable_name(&entry.path()))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

#[cfg(unix)]
fn executable_name(path: &Path) -> Option<String> {
    use std::os::unix::fs::PermissionsExt as _;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
        return None;
    }
    path.file_name()?.to_str().map(str::to_string)
}

#[cfg(not(unix))]
fn executable_name(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "exe" | "cmd" | "bat" | "com" | "ps1") {
        return None;
    }
    path.file_stem()?.to_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn fixes_swapped_letters_and_keeps_arguments() {
        let known = names(&["git", "grep", "gzip"]);
        assert_eq!(
            suggest("gti status --short", &known, &[]),
            Some("git status --short".to_string())
        );
    }

    #[test]
    fn history_breaks_ties() {
        let known = names(&["ls", "sh"]);
        assert_eq!(suggest("sl -la", &known, &[]), Some("ls -la".to_string()));
        let history = names(&["sh -c true", "sh x", "ls"]);
        assert_eq!(
            suggest("sl -la", &known, &history),
            Some("sh -la".to_string())
        );
    }

    #[test]
    fn longer_names_allow_two_edits() {
        let known = names(&["docker", "dockerd"]);
        assert_eq!(
            suggest("dcoker ps", &known, &[]),
            Some("docker ps".to_string())
        );
        assert_eq!(
            suggest("dokcr ps", &known, &[]),
            Some("docker ps".to_string())
        );
        assert_eq!(suggest("dkr ps", &known, &[]), None);
    }

    #[test]
    fn leaves_paths_assignments_and_known_names_alone() {
        let known = names(&["git", "make"]);
        assert_eq!(suggest("./gti", &known, &[]), None);
        assert_eq!(suggest("/usr/bin/gti", &known, &[]), None);
        assert_eq!(suggest("FOO=1 mkae", &known, &[]), None);
        assert_eq!(suggest("git status", &known, &[]), None);
        assert_eq!(suggest("x", &known, &[]), None);
        assert_eq!(suggest("", &known, &[]), None);
    }

    #[test]
    fn nothing_close_returns_none() {
        let known = names(&["cargo", "rustc"]);
        assert_eq!(suggest("python3 app.py", &known, &[]), None);
    }

    #[test]
    fn distance_with_limit() {
        assert_eq!(osa_distance("gti", "git", 1), Some(1));
        assert_eq!(osa_distance("kitten", "sitting", 2), None);
        assert_eq!(osa_distance("abc", "abc", 0), Some(0));
    }
}
