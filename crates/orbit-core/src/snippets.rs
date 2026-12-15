//! Reusable command snippets with `{{name}}` variables, kept in `snippets.toml` in the
//! config folder and run from the command palette.
//!
//! ```toml
//! [[snippet]]
//! name = "Logs de um pod"
//! description = "Segue os logs de um pod no namespace escolhido"
//! command = "kubectl logs -f {{pod}} -n {{namespace:default}}"
//! ```
//!
//! `{{nome:valor}}` gives the variable a default value. A variable used more than once
//! is asked once.

use crate::i18n::trf;
use std::collections::HashMap;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const SNIPPETS_FILE_NAME: &str = "snippets.toml";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    pub name: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SnippetFile {
    #[serde(default, rename = "snippet")]
    snippets: Vec<Snippet>,
}

/// One `{{name}}` placeholder, in order of first appearance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub default: Option<String>,
}

/// Reads `snippets.toml`. A missing file is an empty list; a malformed one is an error
/// message for the user. Snippets without a name or a command are skipped.
pub fn load(path: &Path) -> Result<Vec<Snippet>, String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => {
            return Err(trf(
                "Não foi possível ler {path}: {err}",
                &[("path", &path.display()), ("err", &err)],
            ))
        }
    };
    parse(&raw)
}

pub fn parse(raw: &str) -> Result<Vec<Snippet>, String> {
    let file: SnippetFile = toml::from_str(raw)
        .map_err(|err| trf("snippets.toml inválido: {err}", &[("err", &err.message())]))?;
    Ok(file
        .snippets
        .into_iter()
        .filter(|s| !s.name.trim().is_empty() && !s.command.trim().is_empty())
        .collect())
}

/// Example written the first time the user opens the file.
pub const SAMPLE_FILE: &str = r#"# Snippets do Orbit: rode pela paleta (Ctrl+K), digitando o nome.
# Variáveis: {{nome}} pede um valor; {{nome:padrão}} já vem preenchida.

[[snippet]]
name = "Procurar texto"
description = "Busca recursiva com número da linha"
command = "grep -rn \"{{texto}}\" {{pasta:.}}"

[[snippet]]
name = "Novo branch a partir da main"
command = "git fetch && git switch -c {{branch}} origin/main"
"#;

/// Writes [`SAMPLE_FILE`] unless the file exists.
pub fn ensure_file(path: &Path) -> io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, SAMPLE_FILE)
}

/// Placeholders of `command`, each name once, in order of first appearance.
pub fn variables(command: &str) -> Vec<Variable> {
    let mut out: Vec<Variable> = Vec::new();
    for (name, default) in placeholders(command).into_iter().map(|p| p.1) {
        if !out.iter().any(|v| v.name == name) {
            out.push(Variable { name, default });
        } else if let Some(default) = default {
            if let Some(existing) = out.iter_mut().find(|v| v.name == name) {
                existing.default.get_or_insert(default);
            }
        }
    }
    out
}

/// `command` with every placeholder replaced by its value (or its default, or empty).
pub fn render(command: &str, values: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(command.len());
    let mut last = 0;
    for (range, (name, default)) in placeholders(command) {
        out.push_str(&command[last..range.start]);
        let value = values
            .get(&name)
            .filter(|v| !v.is_empty())
            .cloned()
            .or(default)
            .unwrap_or_default();
        out.push_str(&value);
        last = range.end;
    }
    out.push_str(&command[last..]);
    out
}

type Placeholder = (std::ops::Range<usize>, (String, Option<String>));

fn placeholders(command: &str) -> Vec<Placeholder> {
    let mut out = Vec::new();
    let mut search = 0;
    while let Some(rel) = command[search..].find("{{") {
        let start = search + rel;
        let Some(rel_end) = command[start + 2..].find("}}") else {
            break;
        };
        let end = start + 2 + rel_end + 2;
        let inner = &command[start + 2..end - 2];
        let (name, default) = match inner.split_once(':') {
            Some((n, d)) => (n.trim(), Some(d.to_string())),
            None => (inner.trim(), None),
        };
        if is_valid_name(name) {
            out.push((start..end, (name.to_string(), default)));
            search = end;
        } else {
            search = start + 2;
        }
    }
    out
}

fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 40
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_variables_with_defaults_once_each() {
        let vars = variables("kubectl logs -f {{pod}} -n {{namespace:default}} # {{pod}}");
        assert_eq!(
            vars,
            vec![
                Variable {
                    name: "pod".into(),
                    default: None
                },
                Variable {
                    name: "namespace".into(),
                    default: Some("default".into())
                },
            ]
        );
        assert!(variables("echo ${HOME} {{}} {{a}b}} {not}").is_empty());
        assert_eq!(variables("echo {{região}}")[0].name, "região");
    }

    #[test]
    fn renders_values_defaults_and_unknown_braces() {
        let mut values = HashMap::new();
        values.insert("pod".to_string(), "api-1".to_string());
        assert_eq!(
            render("logs {{pod}} -n {{ns:prod}} {{pod}} {{}}", &values),
            "logs api-1 -n prod api-1 {{}}"
        );
        values.insert("ns".to_string(), "dev".to_string());
        assert_eq!(render("-n {{ns:prod}}", &values), "-n dev");
        values.insert("ns".to_string(), String::new());
        assert_eq!(render("-n {{ns:prod}}", &values), "-n prod");
        assert_eq!(render("{{ausente}}x", &values), "x");
    }

    #[test]
    fn parses_the_sample_and_skips_incomplete_entries() {
        let sample = parse(SAMPLE_FILE).expect("sample");
        assert_eq!(sample.len(), 2);
        assert_eq!(variables(&sample[0].command).len(), 2);

        let raw = "[[snippet]]\nname = \"\"\ncommand = \"ls\"\n\n[[snippet]]\nname = \"ok\"\ncommand = \"ls\"\n";
        assert_eq!(parse(raw).unwrap().len(), 1);
        assert!(parse("[[snippet]\n").is_err());
        assert!(parse("").unwrap().is_empty());
    }
}
