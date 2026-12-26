//! Subcomando `orbit ask`: lê entrada do pipe (opcional), mascara segredos e consulta a CLI
//! local de IA sem abrir janela gráfica e sem permitir execução de ferramentas.
//!
//! Exemplos:
//!   `git diff | orbit ask "resuma as mudanças"`
//!   `kubectl get pods | orbit ask --format json "liste os pods com erro"`
//!   `orbit ask --no-stdin --format markdown "explique git rebase --onto"`

use std::io::{self, IsTerminal, Read, Write};
use std::path::PathBuf;

use orbit_core::{env_profiles, AgentKind, OrbitStorage};

use crate::block_ai;
use crate::block_markdown::mask_secrets;
use crate::i18n;

/// Limite de leitura bruta do stdin (256 KiB) antes de mascarar e manter o final.
const MAX_READ_BYTES: usize = 256 * 1024;
/// Limite de caracteres mantidos do fim do stdin no prompt (onde costumam estar os erros).
const MAX_PROMPT_STDIN_CHARS: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Text,
    Markdown,
    Json,
}

impl OutputFormat {
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" | "txt" | "plain" => Some(Self::Text),
            "markdown" | "md" => Some(Self::Markdown),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskArgs {
    pub help: bool,
    pub no_stdin: bool,
    pub format: OutputFormat,
    pub provider: Option<AgentKind>,
    pub question: String,
}

pub fn parse_args(args: &[String]) -> Result<Option<AskArgs>, String> {
    if args.get(1).map(String::as_str) != Some("ask") {
        return Ok(None);
    }
    let mut format = OutputFormat::Text;
    let mut provider: Option<AgentKind> = None;
    let mut help = false;
    let mut no_stdin = false;
    let mut rest: Vec<&str> = Vec::new();
    let mut i = 2;
    let mut after_double_dash = false;
    while i < args.len() {
        let arg = args[i].as_str();
        if !after_double_dash {
            match arg {
                "--" => {
                    after_double_dash = true;
                    i += 1;
                    continue;
                }
                "-h" | "--help" => {
                    help = true;
                    i += 1;
                    continue;
                }
                "--no-stdin" => {
                    no_stdin = true;
                    i += 1;
                    continue;
                }
                "-f" | "--format" => {
                    let val = args.get(i + 1).ok_or_else(|| {
                        "falta valor para --format (text|markdown|json)".to_string()
                    })?;
                    format = OutputFormat::parse(val).ok_or_else(|| {
                        format!("formato inválido '{val}'; use text, markdown ou json")
                    })?;
                    i += 2;
                    continue;
                }
                "-p" | "--provider" => {
                    let val = args.get(i + 1).ok_or_else(|| {
                        "falta valor para --provider (claude|gemini|codex)".to_string()
                    })?;
                    provider = Some(parse_provider(val)?);
                    i += 2;
                    continue;
                }
                _ if arg.starts_with("--format=") => {
                    let val = &arg["--format=".len()..];
                    format = OutputFormat::parse(val).ok_or_else(|| {
                        format!("formato inválido '{val}'; use text, markdown ou json")
                    })?;
                    i += 1;
                    continue;
                }
                _ if arg.starts_with("--provider=") => {
                    let val = &arg["--provider=".len()..];
                    provider = Some(parse_provider(val)?);
                    i += 1;
                    continue;
                }
                _ if arg.starts_with('-') => {
                    return Err(format!(
                        "opção desconhecida '{arg}' (use `orbit ask --help`)"
                    ));
                }
                _ => {}
            }
        }
        rest.push(arg);
        i += 1;
    }
    Ok(Some(AskArgs {
        help,
        no_stdin,
        format,
        provider,
        question: rest.join(" ").trim().to_string(),
    }))
}

fn parse_provider(raw: &str) -> Result<AgentKind, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "claude" => Ok(AgentKind::Claude),
        "gemini" => Ok(AgentKind::Gemini),
        "codex" => Ok(AgentKind::Codex),
        other => Err(format!(
            "provedor '{other}' não suportado; use claude, gemini ou codex"
        )),
    }
}

pub fn usage() -> &'static str {
    "Usage: orbit ask [--format text|markdown|json] [--provider claude|gemini|codex] [--no-stdin] <question>\n\
     Reads piped stdin when present (e.g. `git diff | orbit ask \"summarize\"`), masks secrets,\n\
     and queries the local AI CLI in read-only mode without opening the Orbit window."
}

/// Mascara segredos no texto inteiro *antes* de cortar e mantém o final (onde costumam estar os
/// erros) dentro de `max_chars`.
pub fn sanitize_and_tail(raw: &str, max_chars: usize) -> (String, bool) {
    let cleaned = block_ai::clean_text(raw);
    let (masked, _) = mask_secrets(cleaned.trim_end());
    let total = masked.chars().count();
    if total <= max_chars {
        return (masked, false);
    }
    let skip = total - max_chars;
    let cut: String = masked.chars().skip(skip).collect();
    let aligned = match cut.find('\n') {
        Some(idx) if idx + 1 < cut.len() => cut[idx + 1..].to_string(),
        _ => cut,
    };
    (aligned, true)
}

pub fn build_prompt(question: &str, stdin_text: Option<&str>, format: OutputFormat) -> String {
    let mut prompt = String::new();
    match format {
        OutputFormat::Text => prompt.push_str(
            "Reply concisely in plain text (no unnecessary code fences). Do not execute anything.\n\n",
        ),
        OutputFormat::Markdown => {
            prompt.push_str("Reply in clean, concise Markdown. Do not execute anything.\n\n")
        }
        OutputFormat::Json => prompt.push_str(
            "Reply ONLY with valid JSON, without code fences or surrounding text. Do not execute anything.\n\n",
        ),
    }
    if question.is_empty() {
        prompt.push_str(
            "Analyze and summarize the input below, highlighting any errors or next steps:\n",
        );
    } else {
        let (masked_q, _) = mask_secrets(&block_ai::clean_text(question));
        prompt.push_str("Request: ");
        prompt.push_str(&masked_q);
        prompt.push('\n');
    }
    if let Some(input) = stdin_text.filter(|s| !s.trim().is_empty()) {
        let (tail, truncated) = sanitize_and_tail(input, MAX_PROMPT_STDIN_CHARS);
        prompt.push_str(if truncated {
            "\nInput (tail of pipe; earlier lines omitted):\n```\n"
        } else {
            "\nInput (pipe):\n```\n"
        });
        prompt.push_str(&tail);
        prompt.push_str("\n```\n");
    }
    prompt
}

/// Remove eventuais cercas ` ```json ` e valida o JSON quando `--format json` foi pedido.
pub fn validate_json_reply(reply: &str) -> Result<String, String> {
    let trimmed = reply.trim();
    let candidate = if let Some(rest) = trimmed.strip_prefix("```") {
        let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or(rest);
        body.trim_end().strip_suffix("```").unwrap_or(body).trim()
    } else {
        trimmed
    };
    serde_json::from_str::<serde_json::Value>(candidate)
        .map_err(|e| format!("a resposta não é um JSON válido: {e}"))?;
    Ok(candidate.to_string())
}

fn read_piped_stdin() -> Result<Option<String>, String> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Ok(None);
    }
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut lock = stdin.lock();
    loop {
        let n = lock
            .read(&mut chunk)
            .map_err(|e| format!("não foi possível ler stdin: {e}"))?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > MAX_READ_BYTES {
            let excess = buf.len() - MAX_READ_BYTES;
            buf.drain(..excess);
        }
    }
    let text = String::from_utf8_lossy(&buf).into_owned();
    Ok((!text.trim().is_empty()).then_some(text))
}

fn resolve_provider(preferred: Option<AgentKind>) -> Result<(AgentKind, PathBuf), String> {
    let detected = orbit_core::detect_agents();
    let available: Vec<(AgentKind, PathBuf)> = detected
        .into_iter()
        .filter_map(|a| a.resolved_path.map(|p| (a.kind, p)))
        .collect();
    if let Some(want) = preferred {
        return available
            .into_iter()
            .find(|(k, _)| *k == want)
            .ok_or_else(|| format!("CLI '{}' não encontrada no PATH.", want.binary()));
    }
    block_ai::pick_provider(available.iter().map(|(k, p)| (*k, p.as_path()))).ok_or_else(|| {
        "nenhuma CLI de IA encontrada (instale claude, gemini ou codex).".to_string()
    })
}

/// Aplica o idioma e devolve as variáveis do perfil de ambiente para a CLI de IA.
fn load_orbit_runtime_prefs() -> Vec<(String, String)> {
    let config_dir = orbit_core::resolve_config_dir();
    let storage = OrbitStorage::new(&config_dir);
    let config = storage.load_config();
    i18n::apply_preference(config.language);
    // Num terminal do Orbit as variáveis do projeto já vieram herdadas: o perfil ativo
    // não passa por cima delas.
    if std::env::var_os("ORBIT_SESSION").is_some() {
        return Vec::new();
    }
    let Some(profile) = config.environment.active_profile() else {
        return Vec::new();
    };
    let secrets = crate::env_secrets::EnvSecrets::new(&config_dir);
    env_profiles::resolve(profile, |id| secrets.read(id)).vars
}

/// No Windows, o binário usa `windows_subsystem = "windows"`: anexar ao console pai garante que
/// `stdout`/`stderr` apareçam quando chamado interativamente de PowerShell/cmd.
#[cfg(windows)]
fn attach_parent_console() {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
    }
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(windows))]
fn attach_parent_console() {}

fn write_stdout_line(text: &str) -> Result<(), String> {
    let mut out = io::stdout().lock();
    match writeln!(out, "{text}") {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(err) => Err(err.to_string()),
    }
}

/// Executa `orbit ask` quando o primeiro argumento é `ask`. Devolve `None` caso contrário.
pub fn run_from_args(args: &[String]) -> Option<Result<(), String>> {
    let parsed = match parse_args(args) {
        Ok(Some(p)) => p,
        Ok(None) => return None,
        Err(err) => {
            attach_parent_console();
            return Some(Err(err));
        }
    };
    attach_parent_console();
    if parsed.help {
        return Some(write_stdout_line(usage()));
    }
    let env = load_orbit_runtime_prefs();
    let stdin_text = if parsed.no_stdin {
        None
    } else {
        match read_piped_stdin() {
            Ok(text) => text,
            Err(err) => return Some(Err(err)),
        }
    };
    if parsed.question.is_empty() && stdin_text.is_none() {
        return Some(Err(format!(
            "informe uma pergunta ou envie texto por pipe.\n{}",
            usage()
        )));
    }
    let (kind, program) = match resolve_provider(parsed.provider) {
        Ok(pair) => pair,
        Err(err) => return Some(Err(err)),
    };
    let prompt = build_prompt(&parsed.question, stdin_text.as_deref(), parsed.format);
    let cwd = std::env::current_dir().ok();
    match block_ai::run_cli_oneshot(kind, &program, &prompt, &env, cwd.as_deref()) {
        Ok(reply) => {
            let final_text = if parsed.format == OutputFormat::Json {
                match validate_json_reply(&reply) {
                    Ok(valid) => valid,
                    Err(err) => return Some(Err(err)),
                }
            } else {
                reply
            };
            Some(write_stdout_line(&final_text))
        }
        Err(err) => Some(Err(err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(list: &[&str]) -> Vec<String> {
        list.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn ignores_other_commands() {
        assert_eq!(parse_args(&s(&["orbit"])), Ok(None));
        assert_eq!(parse_args(&s(&["orbit", "mcp"])), Ok(None));
    }

    #[test]
    fn parses_format_provider_no_stdin_and_question() {
        let parsed = parse_args(&s(&[
            "orbit",
            "ask",
            "--no-stdin",
            "--format",
            "json",
            "--provider=codex",
            "liste",
            "erros",
        ]))
        .unwrap()
        .unwrap();
        assert!(!parsed.help);
        assert!(parsed.no_stdin);
        assert_eq!(parsed.format, OutputFormat::Json);
        assert_eq!(parsed.provider, Some(AgentKind::Codex));
        assert_eq!(parsed.question, "liste erros");
    }

    #[test]
    fn rejects_invalid_format_provider_or_option() {
        assert!(parse_args(&s(&["orbit", "ask", "--format", "xml", "oi"])).is_err());
        assert!(parse_args(&s(&["orbit", "ask", "--provider", "opencode", "oi"])).is_err());
        assert!(parse_args(&s(&["orbit", "ask", "--wat", "oi"])).is_err());
    }

    #[test]
    fn sanitize_and_tail_masks_before_truncating_and_keeps_tail() {
        let secret = format!("ghp_{}", "a".repeat(36));
        let mut raw = String::new();
        for i in 0..50 {
            raw.push_str(&format!("early line {i}\n"));
        }
        raw.push_str(&format!("secret={secret}\nfinal error: boom\n"));
        let (tail, truncated) = sanitize_and_tail(&raw, 120);
        assert!(truncated);
        assert!(!tail.contains(&secret));
        assert!(tail.contains("final error: boom"));
        assert!(!tail.contains("early line 0"));
    }

    #[test]
    fn validate_json_reply_handles_fences_and_rejects_invalid() {
        assert_eq!(
            validate_json_reply("```json\n{\"ok\":true}\n```").unwrap(),
            "{\"ok\":true}"
        );
        assert!(validate_json_reply("not json").is_err());
    }
}
