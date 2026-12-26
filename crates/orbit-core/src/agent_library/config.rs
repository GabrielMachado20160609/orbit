//! Servidores MCP e hooks lidos dos arquivos de configuração de cada agente.
//!
//! Estes arquivos guardam senhas em `env`, `headers`, na linha de comando e até no endereço.
//! Daqui só saem nomes: o do servidor, o do programa e o das variáveis.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::meta::tidy;
use super::{leads_to_network, Homes, Item, Kind, Scope};
use crate::secrets::mask_secrets;
use crate::AgentKind::{self, Agy, Claude, Codex};

/// O `.claude.json` cresce com o histórico de cada projeto.
const MAX_CONFIG_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// `{ "mcpServers": …, "hooks": … }`.
    Json,
    /// `[mcp_servers.x]` e `[hooks]` do Codex.
    CodexToml,
    /// Só os hooks do Antigravity: `{ "nome": { "Evento": [...] } }`.
    AgyHooks,
    /// `.claude.json`: os servidores do usuário e os que ele pôs só num projeto.
    ClaudeGlobal,
}

pub(super) fn read(
    dirs: &[PathBuf],
    homes: &Homes,
    items: &mut Vec<Item>,
    unreadable: &mut Vec<PathBuf>,
) {
    use Shape::{AgyHooks, ClaudeGlobal, CodexToml, Json};
    let mut file = |scope, agent, path: PathBuf, shape, base: Option<&Path>| {
        if base.is_some_and(|base| leads_to_network(&path, base)) {
            return;
        }
        match load(&path, shape) {
            Loaded::Missing => {}
            Loaded::Bad => unreadable.push(path),
            Loaded::Value(value) => {
                let source = Source { scope, agent, path };
                source.collect(&value, shape, dirs, items);
            }
        }
    };
    for dir in dirs {
        let mut project = |agent, path: &str, shape| {
            file(Scope::Project, agent, dir.join(path), shape, Some(dir));
        };
        project(Claude, ".mcp.json", Json);
        project(Claude, ".claude/settings.json", Json);
        project(Claude, ".claude/settings.local.json", Json);
        project(Codex, ".codex/config.toml", CodexToml);
        project(Codex, ".codex/hooks.json", Json);
        project(Agy, ".agents/mcp_config.json", Json);
        project(Agy, ".agents/hooks.json", AgyHooks);
    }
    let mut user = |agent, path, shape| file(Scope::User, agent, path, shape, None);
    user(Claude, homes.claude_json.clone(), ClaudeGlobal);
    user(Claude, homes.claude.join("settings.json"), Json);
    user(Codex, homes.codex.join("config.toml"), CodexToml);
    user(Codex, homes.codex.join("hooks.json"), Json);
    user(Agy, homes.gemini.join("config/mcp_config.json"), Json);
    user(Agy, homes.gemini.join("config/hooks.json"), AgyHooks);
}

enum Loaded {
    Missing,
    Bad,
    Value(Value),
}

fn load(path: &Path, shape: Shape) -> Loaded {
    let Ok(meta) = path.metadata() else {
        return Loaded::Missing;
    };
    if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
        return Loaded::Bad;
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return Loaded::Bad;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.trim().is_empty() {
        return Loaded::Missing;
    }
    let value = if shape == Shape::CodexToml {
        toml::from_str(text).ok()
    } else {
        // Aceita comentários em JSON (JSONC).
        serde_json::from_str(text)
            .or_else(|_| serde_json::from_str(&without_comments(text)))
            .ok()
    };
    value.map_or(Loaded::Bad, Loaded::Value)
}

struct Source {
    scope: Scope,
    agent: AgentKind,
    path: PathBuf,
}

impl Source {
    fn collect(&self, value: &Value, shape: Shape, dirs: &[PathBuf], items: &mut Vec<Item>) {
        match shape {
            Shape::Json => {
                self.servers(&value["mcpServers"], items);
                self.events(&value["hooks"], None, false, items);
            }
            Shape::CodexToml => {
                self.servers(&value["mcp_servers"], items);
                self.events(&value["hooks"], None, false, items);
            }
            Shape::AgyHooks => {
                for (name, events) in value.as_object().into_iter().flatten() {
                    let off = events["enabled"] == Value::Bool(false);
                    self.events(events, Some(name), off, items);
                }
            }
            Shape::ClaudeGlobal => {
                self.servers(&value["mcpServers"], items);
                for (folder, project) in value["projects"].as_object().into_iter().flatten() {
                    if dirs.iter().any(|dir| same_folder(folder, dir)) {
                        let local = Source {
                            scope: Scope::Project,
                            agent: self.agent,
                            path: self.path.clone(),
                        };
                        local.servers(&project["mcpServers"], items);
                    }
                }
            }
        }
    }

    fn item(&self, kind: Kind, name: String, description: String, off: bool) -> Item {
        Item {
            kind,
            scope: self.scope,
            agents: vec![self.agent],
            name,
            description,
            file: self.path.clone(),
            root: None,
            link: None,
            extra: Vec::new(),
            problem: None,
            shadowed: false,
            off,
        }
    }

    fn servers(&self, servers: &Value, items: &mut Vec<Item>) {
        for (name, server) in servers.as_object().into_iter().flatten() {
            let mut facts = vec![server_label(server)];
            for key in ["env", "headers", "http_headers"] {
                let names = server[key].as_object().into_iter().flatten();
                facts.extend(names.map(|(name, _)| safe(name)));
            }
            facts.retain(|fact| !fact.is_empty());
            let off =
                server["disabled"] == Value::Bool(true) || server["enabled"] == Value::Bool(false);
            items.push(self.item(Kind::Mcp, safe(name), facts.join(" · "), off));
        }
    }

    /// `group` é o nome que o Antigravity dá ao conjunto.
    fn events(&self, events: &Value, group: Option<&str>, off: bool, items: &mut Vec<Item>) {
        for (event, entries) in events.as_object().into_iter().flatten() {
            for entry in entries.as_array().into_iter().flatten() {
                let matcher = entry["matcher"].as_str().unwrap_or_default();
                let nested = entry["hooks"].as_array();
                let handlers: Vec<&Value> = match nested {
                    Some(list) => list.iter().collect(),
                    None => vec![entry],
                };
                for handler in handlers {
                    let facts = [group.unwrap_or_default(), matcher]
                        .map(safe)
                        .into_iter()
                        .chain([handler_label(handler)])
                        .filter(|fact| !fact.is_empty())
                        .collect::<Vec<_>>();
                    items.push(self.item(Kind::Hook, safe(event), facts.join(" · "), off));
                }
            }
        }
    }
}

/// Texto de um arquivo de terceiros numa linha só, com o que parecer senha escondido.
fn safe(text: &str) -> String {
    mask_secrets(&tidy(text)).0
}

fn server_label(server: &Value) -> String {
    if let Some(command) = server["command"].as_str() {
        let args = server["args"].as_array().into_iter().flatten();
        let words = std::iter::once(command).chain(args.filter_map(Value::as_str));
        return program_label(words);
    }
    ["url", "serverUrl", "httpUrl"]
        .iter()
        .find_map(|key| server[*key].as_str())
        .map(host)
        .unwrap_or_default()
}

fn handler_label(handler: &Value) -> String {
    if let Some(command) = handler["command"].as_str() {
        return program_label(shell_words(command).iter().map(String::as_str));
    }
    if let Some(url) = handler["url"].as_str() {
        return host(url);
    }
    // `prompt`, `agent` ou `mcp_tool`.
    handler["type"].as_str().map(safe).unwrap_or_default()
}

/// Só o servidor do endereço: usuário, senha e chave podem vir no resto.
fn host(url: &str) -> String {
    let after = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = after.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    if is_plain(host) {
        host.to_string()
    } else {
        "…".to_string()
    }
}

/// Programas que recebem o de verdade no argumento seguinte.
const LAUNCHERS: &[&str] = &[
    "bash",
    "bun",
    "bunx",
    "deno",
    "node",
    "npx",
    "pnpm",
    "powershell",
    "pwsh",
    "py",
    "python",
    "python3",
    "sh",
    "uv",
    "uvx",
    "zsh",
];
/// Opções sem valor que aparecem antes dele. Uma opção desconhecida pode levar uma chave.
const PLAIN_FLAGS: &[&str] = &[
    "-y",
    "--yes",
    "-u",
    "-m",
    "run",
    "exec",
    "dlx",
    "tool",
    "-File",
    "-NoProfile",
];

/// O programa e, quando ele só abre outro, o nome do outro: `npx @upstash/context7-mcp …`.
/// Os demais argumentos viram `…`, porque é onde se escreve `--api-key`.
fn program_label<'a>(words: impl Iterator<Item = &'a str>) -> String {
    let is_env = |word: &str| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    let mut words = words.skip_while(|word| is_env(word)).peekable();
    let base = |word: &str| {
        let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
        is_plain(name).then(|| name.to_string())
    };
    let Some(program) = words.next().and_then(base) else {
        return "…".to_string();
    };
    let stem = program.to_lowercase();
    let stem = [".exe", ".cmd", ".bat"]
        .iter()
        .find_map(|ext| stem.strip_suffix(ext))
        .unwrap_or(&stem);
    let mut label = program.clone();
    if LAUNCHERS.contains(&stem) {
        while words.next_if(|word| PLAIN_FLAGS.contains(word)).is_some() {}
        // Um pacote (`@upstash/context7-mcp`) aparece inteiro; de um script basta o arquivo.
        let next = words.peek().and_then(|word| {
            if word.starts_with('@') && is_plain(word) {
                Some(word.to_string())
            } else if word.starts_with('-') {
                None
            } else {
                base(word)
            }
        });
        if let Some(next) = next {
            words.next();
            label = format!("{program} {next}");
        }
    }
    if words.next().is_some() {
        label.push_str(" …");
    }
    label
}

/// Nome de arquivo, pacote ou servidor. Uma chave solta não passa: ou é longa, ou o detector de
/// segredos a reconhece.
fn is_plain(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= 60
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '@' | '/' | ':'))
        && mask_secrets(word).1 == 0
}

/// Separa por espaços respeitando aspas. Só para mostrar: nunca volta para um terminal.
fn shell_words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    for c in command.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            None => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// O Claude Code usa o caminho como chave, com `/` ou `\` conforme o terminal.
fn same_folder(key: &str, dir: &Path) -> bool {
    let normal = |text: &str| {
        let text = text.replace('\\', "/");
        let text = text.trim_end_matches('/');
        if cfg!(windows) {
            text.to_lowercase()
        } else {
            text.to_string()
        }
    };
    normal(key) == normal(&dir.display().to_string())
}

/// Tira `//` e `/* */` de fora dos textos entre aspas.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_text = false;
    while let Some(c) = chars.next() {
        if in_text {
            out.push(c);
            if c == '\\' {
                out.extend(chars.next());
            } else if c == '"' {
                in_text = false;
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_text = true;
                out.push(c);
            }
            ('/', Some('/')) => while chars.next_if(|c| *c != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(command: &str) -> String {
        program_label(shell_words(command).iter().map(String::as_str))
    }

    #[test]
    fn a_command_shows_the_program_and_never_its_arguments() {
        for (command, expected) in [
            ("npx -y @upstash/context7-mcp", "npx @upstash/context7-mcp"),
            (
                "npx -y @upstash/context7-mcp --api-key ctx7sk-abc",
                "npx @upstash/context7-mcp …",
            ),
            ("npx --token abc pacote", "npx …"),
            ("TOKEN=abc /usr/local/bin/servidor --x", "servidor …"),
            (
                "python3 \"$DIR/.claude/hooks/block-rm.py\" --senha 1",
                "python3 block-rm.py …",
            ),
            ("bash -c \"curl -H 'Authorization: Bearer x'\"", "bash …"),
            (
                "\"C:\\Program Files\\nodejs\\node.exe\" a.js",
                "node.exe a.js",
            ),
            ("curl https://u:senha@host/x", "curl …"),
            ("", "…"),
        ] {
            assert_eq!(label(command), expected, "{command}");
        }
        let key = format!("sk-ant-{}", "a1".repeat(12));
        assert_eq!(label(&format!("node {key}")), "node …");
    }

    #[test]
    fn an_address_shows_only_the_server() {
        for (url, expected) in [
            ("https://mcp.exemplo.com/mcp?api_key=abc", "mcp.exemplo.com"),
            (
                "https://ana:segredo@mcp.exemplo.com:8080/x",
                "mcp.exemplo.com:8080",
            ),
            ("${URL}/x", "…"),
        ] {
            assert_eq!(host(url), expected, "{url}");
        }
    }

    #[test]
    fn comments_leave_the_texts_alone() {
        let text = "{ // nota\n \"a\": \"http://x\", /* b */ \"c\": \"\\\"//\" }";
        let value: Value = serde_json::from_str(&without_comments(text)).unwrap();
        assert_eq!(value["a"], "http://x");
        assert_eq!(value["c"], "\"//");
    }
}
