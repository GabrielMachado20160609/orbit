//! Layouts nomeados (launch configurations): conjuntos de abas, com os painéis divididos,
//! a pasta de cada painel e os comandos que ele roda ao abrir. Ficam em `layouts.toml`
//! na pasta de configuração e abrem pela paleta (`Layout: <nome>`).
//!
//! ```toml
//! [[layout]]
//! name = "Backend"
//!
//! [[layout.tab]]
//! title = "API"
//! layout = { type = "split", axis = "vertical", ratio_milli = 500, a = { type = "pane", session_index = 0 }, b = { type = "pane", session_index = 1 } }
//!
//! [[layout.tab.pane]]
//! cwd = "api"
//! commands = ["cargo watch -x run"]
//!
//! [[layout.tab.pane]]
//! cwd = "web"
//! agent = "claude"
//! ```
//!
//! `cwd` relativo parte da pasta do workspace; `~` é a pasta pessoal. Sem `layout`, os
//! painéis da aba ficam lado a lado.

use crate::i18n::trf;
use crate::{AgentKind, PersistedPaneNode};
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const LAUNCH_CONFIGS_FILE_NAME: &str = "layouts.toml";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchConfig {
    pub name: String,
    #[serde(default, rename = "tab")]
    pub tabs: Vec<LaunchTab>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LaunchTab {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, rename = "pane")]
    pub panes: Vec<LaunchPane>,
    /// Desenho dos painéis; `session_index` aponta para a posição em `panes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<PersistedPaneNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LaunchPane {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Comandos digitados no shell ao abrir, um por linha.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    /// Agente aberto no painel no lugar do shell (`claude`, `codex`, `agy`, `copilot`, `opencode`, `qwen`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

impl LaunchPane {
    /// Agente conhecido pelo nome; `None` para shell ou nome desconhecido.
    pub fn agent_kind(&self) -> Option<AgentKind> {
        let name = self.agent.as_deref()?.trim().to_ascii_lowercase();
        AgentKind::ALL.iter().copied().find(|k| k.id() == name)
    }

    /// Comandos sem linhas vazias.
    pub fn startup_commands(&self) -> impl Iterator<Item = &str> {
        self.commands
            .iter()
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct LaunchFile {
    #[serde(default, rename = "layout")]
    layouts: Vec<LaunchConfig>,
}

/// Lê `layouts.toml`. Arquivo ausente é lista vazia; arquivo inválido é uma mensagem
/// para o usuário. Layouts sem nome ou sem painéis ficam de fora.
pub fn load(path: &Path) -> Result<Vec<LaunchConfig>, String> {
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

pub fn parse(raw: &str) -> Result<Vec<LaunchConfig>, String> {
    let file: LaunchFile = toml::from_str(raw)
        .map_err(|err| trf("layouts.toml inválido: {err}", &[("err", &err.message())]))?;
    Ok(file
        .layouts
        .into_iter()
        .filter_map(|mut config| {
            config.name = config.name.trim().to_string();
            config.tabs.retain(|tab| !tab.panes.is_empty());
            (!config.name.is_empty() && !config.tabs.is_empty()).then_some(config)
        })
        .collect())
}

/// Header written when the file does not exist yet.
pub const FILE_HEADER: &str = r#"# Orbit layouts: open them from the palette (Ctrl+K) by typing "Layout".
# Each [[layout]] has tabs ([[layout.tab]]) and panes ([[layout.tab.pane]]).
# In a pane: cwd (relative to the workspace, or ~/...), commands = ["..."] run on open,
# agent = "claude" | "codex" | "agy" | "copilot" | "opencode" | "qwen" to open an agent instead of the shell.
"#;

/// Nome livre: `base`, ou `base 2`, `base 3`... se já existir.
pub fn unique_name(existing: &[LaunchConfig], base: &str) -> String {
    let base = base.trim();
    let base = if base.is_empty() { "Layout" } else { base };
    let taken = |name: &str| existing.iter().any(|c| c.name.eq_ignore_ascii_case(name));
    if !taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|name| !taken(name))
        .unwrap_or_else(|| base.to_string())
}

/// Acrescenta o layout ao fim do arquivo, sem reescrever o que o usuário já editou.
pub fn append(path: &Path, config: &LaunchConfig) -> Result<(), String> {
    let write_err = |err: &dyn std::fmt::Display| {
        trf(
            "Não foi possível salvar {path}: {err}",
            &[("path", &path.display()), ("err", err)],
        )
    };
    let block = toml::to_string(&LaunchFile {
        layouts: vec![config.clone()],
    })
    .map_err(|err| write_err(&err))?;
    let mut text = match std::fs::read_to_string(path) {
        Ok(existing) => existing,
        Err(err) if err.kind() == io::ErrorKind::NotFound => FILE_HEADER.to_string(),
        Err(err) => return Err(write_err(&err)),
    };
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push('\n');
    text.push_str(&block);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| write_err(&err))?;
    }
    std::fs::write(path, text).map_err(|err| write_err(&err))
}

/// Pasta de um painel: vazia é o workspace, `~` é a pasta pessoal, relativa parte do
/// workspace.
pub fn resolve_cwd(raw: Option<&str>, workspace_root: &Path, home: Option<&Path>) -> PathBuf {
    let raw = raw.map(str::trim).unwrap_or("");
    if raw.is_empty() || raw == "." {
        return workspace_root.to_path_buf();
    }
    if let Some(home) = home {
        if raw == "~" {
            return home.to_path_buf();
        }
        if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
            return home.join(rest);
        }
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace_root.join(path)
    }
}

/// Forma salva de uma pasta: relativa ao workspace quando está dentro dele, `~/...` dentro
/// da pasta pessoal, absoluta no resto. `None` quando é a própria pasta do workspace.
pub fn portable_cwd(cwd: &Path, workspace_root: &Path, home: Option<&Path>) -> Option<String> {
    if cwd == workspace_root {
        return None;
    }
    if let Ok(rel) = cwd.strip_prefix(workspace_root) {
        if rel.components().all(|c| matches!(c, Component::Normal(_))) {
            return Some(to_slash(rel));
        }
    }
    if let Some(home) = home {
        if let Ok(rel) = cwd.strip_prefix(home) {
            if rel.as_os_str().is_empty() {
                return Some("~".to_string());
            }
            return Some(format!("~/{}", to_slash(rel)));
        }
    }
    Some(cwd.display().to_string())
}

fn to_slash(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PersistedSplitAxis;

    fn split() -> PersistedPaneNode {
        PersistedPaneNode::Split {
            axis: PersistedSplitAxis::Vertical,
            ratio_milli: 500,
            a: Box::new(PersistedPaneNode::Pane { session_index: 0 }),
            b: Box::new(PersistedPaneNode::Pane { session_index: 1 }),
        }
    }

    #[test]
    fn reads_the_documented_example() {
        let raw = r#"
[[layout]]
name = "Backend"

[[layout.tab]]
title = "API"
layout = { type = "split", axis = "vertical", ratio_milli = 500, a = { type = "pane", session_index = 0 }, b = { type = "pane", session_index = 1 } }

[[layout.tab.pane]]
cwd = "api"
commands = ["cargo watch -x run", "  "]

[[layout.tab.pane]]
cwd = "web"
agent = "Claude"

[[layout]]
name = "  "

[[layout]]
name = "Sem painéis"
[[layout.tab]]
title = "vazia"
"#;
        let list = parse(raw).unwrap();
        assert_eq!(list.len(), 1);
        let tab = &list[0].tabs[0];
        assert_eq!(tab.title.as_deref(), Some("API"));
        assert_eq!(tab.layout, Some(split()));
        assert_eq!(
            tab.panes[0].startup_commands().collect::<Vec<_>>(),
            ["cargo watch -x run"]
        );
        assert_eq!(tab.panes[0].agent_kind(), None);
        assert_eq!(tab.panes[1].agent_kind(), Some(AgentKind::Claude));
    }

    #[test]
    fn invalid_file_is_an_error_and_missing_file_is_empty() {
        assert!(parse("[[layout]]\nname = 3").is_err());
        let dir = std::env::temp_dir().join(format!("orbit-layouts-{}", uuid::Uuid::new_v4()));
        assert_eq!(load(&dir.join("nada.toml")).unwrap(), Vec::new());
    }

    #[test]
    fn append_keeps_what_is_there_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("orbit-layouts-{}", uuid::Uuid::new_v4()));
        let path = dir.join(LAUNCH_CONFIGS_FILE_NAME);
        let first = LaunchConfig {
            name: "Um".into(),
            tabs: vec![LaunchTab {
                title: Some("dev".into()),
                panes: vec![
                    LaunchPane {
                        cwd: Some("api".into()),
                        commands: vec!["make run".into()],
                        agent: None,
                    },
                    LaunchPane {
                        cwd: None,
                        commands: Vec::new(),
                        agent: Some("codex".into()),
                    },
                ],
                layout: Some(split()),
            }],
        };
        append(&path, &first).unwrap();
        let mut text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(FILE_HEADER), "{text}");
        text.push_str("# comentário do usuário\n");
        std::fs::write(&path, &text).unwrap();

        let second = LaunchConfig {
            name: "Dois".into(),
            tabs: vec![LaunchTab {
                panes: vec![LaunchPane::default()],
                ..Default::default()
            }],
        };
        append(&path, &second).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# comentário do usuário"), "{text}");
        assert_eq!(load(&path).unwrap(), vec![first, second]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unique_name_adds_a_number() {
        let existing = vec![
            LaunchConfig {
                name: "orbit".into(),
                tabs: Vec::new(),
            },
            LaunchConfig {
                name: "orbit 2".into(),
                tabs: Vec::new(),
            },
        ];
        assert_eq!(unique_name(&existing, "Orbit"), "Orbit 3");
        assert_eq!(unique_name(&existing, "api"), "api");
        assert_eq!(unique_name(&[], "  "), "Layout");
    }

    #[test]
    fn folders_are_saved_relative_and_resolved_back() {
        let root = Path::new("/w/proj");
        let home = Some(Path::new("/home/ana"));
        assert_eq!(portable_cwd(root, root, home), None);
        assert_eq!(
            portable_cwd(Path::new("/w/proj/api/src"), root, home).as_deref(),
            Some("api/src")
        );
        assert_eq!(
            portable_cwd(Path::new("/home/ana/notas"), root, home).as_deref(),
            Some("~/notas")
        );
        assert_eq!(
            portable_cwd(Path::new("/srv/x"), root, home).as_deref(),
            Some("/srv/x")
        );

        assert_eq!(resolve_cwd(None, root, home), root);
        assert_eq!(resolve_cwd(Some("."), root, home), root);
        assert_eq!(
            resolve_cwd(Some("api/src"), root, home),
            root.join("api/src")
        );
        assert_eq!(
            resolve_cwd(Some("~/notas"), root, home),
            Path::new("/home/ana/notas")
        );
        assert_eq!(resolve_cwd(Some("~"), root, home), Path::new("/home/ana"));
        assert_eq!(resolve_cwd(Some("/srv/x"), root, home), Path::new("/srv/x"));
    }
}
