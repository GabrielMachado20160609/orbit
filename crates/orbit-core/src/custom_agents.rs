//! Agentes CLI cadastrados pelo usuário em Configurações > Agentes.
//!
//! Cada um tem um nome e uma linha de comando (programa e argumentos). Ficam em `config.toml`
//! como `[[custom_agents]]` e aparecem no iniciador de agentes ao lado dos detectados no PATH.
//! O comando roda direto, sem shell, então `|`, `&&` e variáveis não são interpretados.

use crate::i18n::{tr, trf};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::agent::{parse_windows_pathext, resolve_binary_in_dirs, split_path_entries};
use crate::agent_options::{claude_default_args, AgentRunOptions, ClaudeDefaults};
use crate::AgentKind;

/// Agentes cadastrados no máximo.
pub const MAX_CUSTOM_AGENTS: usize = 20;
pub const MAX_NAME_CHARS: usize = 32;
pub const MAX_COMMAND_CHARS: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomAgent {
    /// Identificador estável (derivado do nome), guardado nas sessões.
    pub id: String,
    pub name: String,
    pub command: String,
    /// O comando abre o Claude Code (ex.: `claude-personal`): recebe os padrões do Claude.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub claude: bool,
}

impl CustomAgent {
    /// Programa e argumentos; `None` para um comando vazio ou com aspas abertas.
    pub fn program_and_args(&self) -> Option<(String, Vec<String>)> {
        let mut parts = split_command(&self.command)?;
        if parts.is_empty() {
            return None;
        }
        let program = parts.remove(0);
        Some((program, parts))
    }

    /// Argumentos da aba: os do comando e, se ele é o Claude Code, os padrões do Claude que o
    /// comando não define.
    pub fn launch_args(&self, defaults: &ClaudeDefaults) -> Option<Vec<String>> {
        let (_, mut args) = self.program_and_args()?;
        if self.claude {
            let sets = |flag: &str| {
                args.iter().any(|a| {
                    a.strip_prefix(flag)
                        .is_some_and(|r| r.is_empty() || r.starts_with('='))
                })
            };
            let mut defaults = defaults.clone();
            if sets("--model") {
                defaults.model = None;
            }
            if sets("--advisor") {
                defaults.advisor = None;
            }
            args.extend(claude_default_args(&defaults, &AgentRunOptions::default()));
        }
        Some(args)
    }

    /// Caminho do programa: absoluto/relativo como está, ou procurado no PATH.
    pub fn resolve(&self) -> Option<PathBuf> {
        let (program, _) = self.program_and_args()?;
        let path_var = std::env::var_os("PATH");
        let pathext_var = std::env::var_os("PATHEXT");
        resolve_program(
            &program,
            path_var.as_deref(),
            pathext_var.as_deref(),
            cfg!(windows),
        )
    }
}

/// Resolve `program`: com separador de pasta, vale o próprio caminho se existir; senão, PATH.
pub fn resolve_program(
    program: &str,
    path_var: Option<&OsStr>,
    pathext_var: Option<&OsStr>,
    is_windows: bool,
) -> Option<PathBuf> {
    if program.contains('/') || (is_windows && program.contains('\\')) {
        let path = Path::new(program);
        return path.is_file().then(|| path.to_path_buf());
    }
    let dirs = path_var
        .and_then(|v| v.to_str())
        .map(|raw| split_path_entries(raw, is_windows))
        .unwrap_or_default();
    let exts = if is_windows {
        parse_windows_pathext(pathext_var.and_then(|v| v.to_str()))
    } else {
        Vec::new()
    };
    resolve_binary_in_dirs(program, &dirs, &exts, is_windows)
}

/// Divide uma linha de comando em palavras, respeitando aspas simples e duplas e `\` antes de
/// aspas. Devolve `None` com aspas sem fechar.
pub fn split_command(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' && matches!(chars.peek(), Some('"') | Some('\\')) => {
                current.push(chars.next().unwrap_or_default());
            }
            Some(_) => current.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                in_word = true;
            }
            None if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            None => {
                current.push(c);
                in_word = true;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if in_word {
        words.push(current);
    }
    Some(words)
}

/// Id a partir do nome: minúsculas ASCII, dígitos e hífens.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        let c = match c {
            'á' | 'à' | 'â' | 'ã' | 'Á' | 'À' | 'Â' | 'Ã' => 'a',
            'é' | 'ê' | 'É' | 'Ê' => 'e',
            'í' | 'Í' => 'i',
            'ó' | 'ô' | 'õ' | 'Ó' | 'Ô' | 'Õ' => 'o',
            'ú' | 'Ú' => 'u',
            'ç' | 'Ç' => 'c',
            other => other.to_ascii_lowercase(),
        };
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// Confere nome e comando antes de cadastrar; o erro já vem pronto para a interface.
pub fn validate_new(
    name: &str,
    command: &str,
    existing: &[CustomAgent],
) -> Result<CustomAgent, String> {
    let name = name.trim();
    let command = command.trim();
    if name.is_empty() {
        return Err(tr("Dê um nome ao agente.").to_string());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(trf(
            "Use até {max} caracteres no nome.",
            &[("max", &MAX_NAME_CHARS)],
        ));
    }
    let id = slug(name);
    if id.is_empty() {
        return Err(tr("Use letras ou números no nome.").to_string());
    }
    if AgentKind::from_id(&id).is_some() {
        return Err(tr("Esse nome já é de um agente embutido.").to_string());
    }
    if existing.iter().any(|a| a.id == id) {
        return Err(tr("Já existe um agente com esse nome.").to_string());
    }
    if existing.len() >= MAX_CUSTOM_AGENTS {
        return Err(trf(
            "O limite é de {max} agentes.",
            &[("max", &MAX_CUSTOM_AGENTS)],
        ));
    }
    if command.is_empty() {
        return Err(tr("Informe o comando que abre o agente.").to_string());
    }
    if command.chars().count() > MAX_COMMAND_CHARS || command.contains(['\n', '\r']) {
        return Err(tr("O comando deve ser uma única linha curta.").to_string());
    }
    match split_command(command) {
        None => Err(tr("Há aspas sem fechar no comando.").to_string()),
        Some(words) if words.is_empty() => {
            Err(tr("Informe o comando que abre o agente.").to_string())
        }
        Some(words) => Ok(CustomAgent {
            id,
            name: name.to_string(),
            command: command.to_string(),
            claude: AgentKind::from_command_line(&words[0]) == Some(AgentKind::Claude),
        }),
    }
}

/// Mantém só cadastros válidos e sem id repetido (um `config.toml` editado à mão).
pub fn sanitize(list: Vec<CustomAgent>) -> Vec<CustomAgent> {
    let mut out: Vec<CustomAgent> = Vec::new();
    for agent in list {
        if let Ok(valid) = validate_new(&agent.name, &agent.command, &out) {
            out.push(CustomAgent {
                claude: agent.claude,
                ..valid
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(name: &str, command: &str) -> CustomAgent {
        CustomAgent {
            id: slug(name),
            name: name.to_string(),
            command: command.to_string(),
            claude: false,
        }
    }

    #[test]
    fn claude_wrapper_gets_the_claude_defaults() {
        let defaults = ClaudeDefaults {
            skip_permissions: false,
            model: Some("sonnet".into()),
            advisor: Some("opus".into()),
        };
        let own = validate_new("Pessoal", "claude-personal --model opus", &[]).unwrap();
        assert!(own.claude);
        assert_eq!(
            own.launch_args(&defaults).unwrap(),
            ["--model", "opus", "--advisor", "opus"]
        );
        let off = CustomAgent {
            claude: false,
            ..own
        };
        assert_eq!(off.launch_args(&defaults).unwrap(), ["--model", "opus"]);
        // A escolha salva vence o palpite.
        assert!(!sanitize(vec![off])[0].claude);
        assert!(!validate_new("Aider", "aider", &[]).unwrap().claude);
    }

    #[test]
    fn split_command_handles_quotes_and_escapes() {
        assert_eq!(
            split_command(r#"aider --model "gpt 5" --yes 'a b' x\y"#).unwrap(),
            ["aider", "--model", "gpt 5", "--yes", "a b", r"x\y"]
        );
        assert_eq!(
            split_command(r#"tool "say \"hi\"" """#).unwrap(),
            ["tool", r#"say "hi""#, ""]
        );
        assert_eq!(split_command("   ").unwrap(), Vec::<String>::new());
        assert!(split_command("tool \"open").is_none());
    }

    #[test]
    fn slug_and_validation() {
        assert_eq!(slug("  Aider Ação! "), "aider-acao");
        let existing = vec![agent("Aider", "aider")];
        assert!(validate_new("aider", "aider", &existing).is_err());
        assert!(validate_new("Claude", "x", &[]).is_err());
        assert!(validate_new("!!!", "x", &[]).is_err());
        assert!(validate_new("Ok", "", &[]).is_err());
        assert!(validate_new("Ok", "x \"y", &[]).is_err());
        assert!(validate_new("Ok", "a\nb", &[]).is_err());
        let ok = validate_new(" Open Interpreter ", " interpreter -y ", &existing).unwrap();
        assert_eq!(ok.id, "open-interpreter");
        assert_eq!(ok.command, "interpreter -y");
        assert_eq!(
            ok.program_and_args().unwrap(),
            ("interpreter".to_string(), vec!["-y".to_string()])
        );
    }

    #[test]
    fn sanitize_drops_invalid_and_duplicates() {
        let list = vec![
            agent("Aider", "aider"),
            agent("aider", "aider2"),
            agent("", "x"),
            agent("Goose", "goose session"),
        ];
        let clean = sanitize(list);
        assert_eq!(
            clean.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["aider", "goose"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolve_program_uses_path_or_explicit_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("orbit-custom-agent-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("myagent");
        std::fs::write(&bin, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = dir.as_os_str();
        assert_eq!(
            resolve_program("myagent", Some(path), None, false),
            Some(bin.clone())
        );
        assert_eq!(resolve_program("other", Some(path), None, false), None);
        assert_eq!(
            resolve_program(bin.to_str().unwrap(), None, None, false),
            Some(bin)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
