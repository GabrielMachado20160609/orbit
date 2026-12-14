//! Comandos `!` no compositor de uma sessao de agente.
//!
//! `!git status` roda no shell do workspace, sem ir ao modelo; a saida fica num cartao acima
//! do compositor e entra como contexto na proxima mensagem enviada. `\!` no inicio envia um
//! `!` literal ao agente.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::i18n::{tr, trf};

/// Tempo maximo de um comando local antes de ser encerrado.
pub const LOCAL_COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
/// Saida guardada por comando (o resto e cortado com aviso).
const MAX_OUTPUT_BYTES: usize = 16 * 1024;
/// Linhas de cada saida que vao como contexto ao agente.
const MAX_CONTEXT_LINES: usize = 200;

/// O que o texto do compositor pede.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerInput {
    /// Mensagem para o agente (com `\!` inicial ja trocado por `!`).
    Message(String),
    /// Comando para rodar localmente (texto depois do `!`).
    Local(String),
    /// So `!`: nada para rodar.
    Empty,
}

/// Interpreta o texto do compositor de uma sessao de agente.
pub fn parse_composer_input(text: &str) -> ComposerInput {
    let start = text.len() - text.trim_start().len();
    let body = &text[start..];
    if let Some(rest) = body.strip_prefix("\\!") {
        return ComposerInput::Message(format!("{}!{rest}", &text[..start]));
    }
    if let Some(rest) = body.strip_prefix('!') {
        let command = rest.trim();
        return if command.is_empty() {
            ComposerInput::Empty
        } else {
            ComposerInput::Local(command.to_string())
        };
    }
    ComposerInput::Message(text.to_string())
}

/// Um comando local e seu resultado (enquanto roda, `exit` e `None` e `running` e `true`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalRun {
    pub id: u64,
    pub command: String,
    pub output: String,
    pub exit_code: Option<i32>,
    pub running: bool,
    pub timed_out: bool,
}

impl LocalRun {
    pub fn new(id: u64, command: String) -> Self {
        Self {
            id,
            command,
            output: String::new(),
            exit_code: None,
            running: true,
            timed_out: false,
        }
    }

    /// "exit 0", "exit 1", "tempo esgotado", "executando".
    pub fn status_label(&self) -> String {
        if self.running {
            tr("executando").to_string()
        } else if self.timed_out {
            tr("tempo esgotado").to_string()
        } else {
            match self.exit_code {
                Some(code) => format!("exit {code}"),
                None => tr("encerrado").to_string(),
            }
        }
    }

    pub fn failed(&self) -> bool {
        !self.running && (self.timed_out || self.exit_code != Some(0))
    }
}

/// Resultado de [`run_local_command`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalOutput {
    pub output: String,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
}

/// Bloco de contexto com as saidas terminadas, para ir antes da mensagem.
pub fn context_block(runs: &[LocalRun]) -> String {
    let mut out = String::new();
    for run in runs.iter().filter(|r| !r.running) {
        let lines: Vec<&str> = run.output.trim_end().lines().collect();
        let cut = lines.len() > MAX_CONTEXT_LINES;
        let shown = if cut {
            &lines[lines.len() - MAX_CONTEXT_LINES..]
        } else {
            &lines[..]
        };
        out.push_str(&trf(
            "Saída do comando local `{command}` ({status}):\n",
            &[("command", &run.command), ("status", &run.status_label())],
        ));
        out.push_str("```text\n");
        if cut {
            out.push_str(&trf(
                "[... {count} linhas anteriores omitidas]\n",
                &[("count", &(lines.len() - MAX_CONTEXT_LINES))],
            ));
        }
        for line in shown {
            // Uma cerca dentro da saida fecharia o bloco antes da hora.
            out.push_str(&line.replace("```", "``\u{200b}`"));
            out.push('\n');
        }
        out.push_str("```\n\n");
    }
    out
}

/// Junta o contexto das saidas a mensagem.
pub fn message_with_context(runs: &[LocalRun], message: &str) -> String {
    let context = context_block(runs);
    if context.is_empty() {
        message.to_string()
    } else {
        format!("{context}{message}")
    }
}

/// Corta a saida em [`MAX_OUTPUT_BYTES`] num limite de caractere, avisando.
fn cap_output(mut text: String) -> String {
    if text.len() <= MAX_OUTPUT_BYTES {
        return text;
    }
    let mut end = MAX_OUTPUT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str("\n[saída truncada]");
    text
}

fn shell_command(command: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = Command::new("cmd");
        cmd.arg("/C").arg(command);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(command);
        cmd
    }
}

/// Roda `command` no shell do sistema em `cwd`, sem entrada (nada fica esperando teclado),
/// juntando stdout e stderr. Bloqueia: chamar fora da thread da interface.
pub fn run_local_command(cwd: &Path, command: &str, timeout: Duration) -> LocalOutput {
    let mut cmd = shell_command(command);
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0");
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return LocalOutput {
                output: trf("Não foi possível rodar o comando: {err}", &[("err", &err)]),
                exit_code: None,
                timed_out: false,
            }
        }
    };
    // Leitores em threads: um filho que herdou o pipe (ex.: `sleep` depois do timeout) nao
    // pode prender a resposta.
    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut buf);
            }
            let _ = tx.send(buf);
        });
        rx
    };
    let out = reader(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = reader(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                timed_out = true;
                break child.wait().ok();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(_) => break None,
        }
    };
    let deadline = Instant::now()
        + if timed_out {
            Duration::from_millis(100)
        } else {
            Duration::from_secs(2)
        };
    let left = || deadline.saturating_duration_since(Instant::now());
    let mut bytes = out.recv_timeout(left()).unwrap_or_default();
    let stderr = err.recv_timeout(left()).unwrap_or_default();
    if !stderr.is_empty() {
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        bytes.extend_from_slice(&stderr);
    }
    // Cores e controles saem linha a linha, para manter as quebras.
    let text = String::from_utf8_lossy(&bytes)
        .lines()
        .map(crate::docker_panel::strip_ansi)
        .collect::<Vec<_>>()
        .join("\n");
    LocalOutput {
        output: cap_output(text),
        exit_code: if timed_out {
            None
        } else {
            status.and_then(|s| s.code())
        },
        timed_out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bang_lines_run_locally() {
        assert_eq!(
            parse_composer_input("!git status"),
            ComposerInput::Local("git status".into())
        );
        assert_eq!(
            parse_composer_input("  ! cargo test -q  \n"),
            ComposerInput::Local("cargo test -q".into())
        );
        assert_eq!(
            parse_composer_input("!echo a\necho b"),
            ComposerInput::Local("echo a\necho b".into())
        );
        assert_eq!(parse_composer_input("!"), ComposerInput::Empty);
        assert_eq!(parse_composer_input("!   "), ComposerInput::Empty);
    }

    #[test]
    fn escaped_bang_and_plain_text_go_to_the_model() {
        assert_eq!(
            parse_composer_input("\\!important: revise isso"),
            ComposerInput::Message("!important: revise isso".into())
        );
        assert_eq!(
            parse_composer_input("  \\!x"),
            ComposerInput::Message("  !x".into())
        );
        assert_eq!(
            parse_composer_input("explique o !git status"),
            ComposerInput::Message("explique o !git status".into())
        );
        assert_eq!(
            parse_composer_input("use \\! no meio"),
            ComposerInput::Message("use \\! no meio".into())
        );
    }

    fn done(command: &str, output: &str, code: i32) -> LocalRun {
        LocalRun {
            output: output.into(),
            exit_code: Some(code),
            running: false,
            ..LocalRun::new(1, command.into())
        }
    }

    #[test]
    fn context_goes_before_the_message_and_skips_running_commands() {
        let runs = vec![
            done("git status", "On branch main\nnothing to commit", 0),
            LocalRun::new(2, "sleep 10".into()),
        ];
        let msg = message_with_context(&runs, "por que esta limpo?");
        assert_eq!(
            msg,
            "Saída do comando local `git status` (exit 0):\n```text\nOn branch main\nnothing to commit\n```\n\npor que esta limpo?"
        );
        assert_eq!(message_with_context(&[], "oi"), "oi");
    }

    #[test]
    fn context_keeps_the_tail_of_long_output_and_breaks_fences() {
        let long: String = (1..=250).map(|i| format!("l{i}\n")).collect();
        let ctx = context_block(&[done("seq", &long, 1)]);
        assert!(ctx.contains("(exit 1)"));
        assert!(ctx.contains("[... 50 linhas anteriores omitidas]"));
        assert!(!ctx.contains("\nl50\n"));
        assert!(ctx.contains("\nl51\n") && ctx.contains("\nl250\n"));
        let fenced = context_block(&[done("cat x.md", "```rust\nfn a(){}\n```", 0)]);
        assert_eq!(fenced.matches("```").count(), 2);
    }

    #[test]
    fn labels_and_failure() {
        let mut run = LocalRun::new(1, "x".into());
        assert_eq!(run.status_label(), "executando");
        assert!(!run.failed());
        run.running = false;
        run.timed_out = true;
        assert_eq!(run.status_label(), "tempo esgotado");
        assert!(run.failed());
        assert!(!done("x", "", 0).failed());
        assert!(done("x", "", 2).failed());
    }

    #[test]
    fn output_is_capped_on_a_char_boundary() {
        let text = "ç".repeat(MAX_OUTPUT_BYTES);
        let capped = cap_output(text);
        assert!(capped.ends_with("[saída truncada]"));
        assert!(capped.len() <= MAX_OUTPUT_BYTES + 20);
    }

    #[cfg(unix)]
    #[test]
    fn runs_in_the_given_directory_without_stdin() {
        let dir = std::env::temp_dir();
        let out = run_local_command(
            &dir,
            "pwd; read x || echo sem-entrada; exit 3",
            LOCAL_COMMAND_TIMEOUT,
        );
        assert_eq!(out.exit_code, Some(3));
        assert!(out.output.lines().any(|l| l == "sem-entrada"));
        assert_eq!(out.output.lines().count(), 2);
        let short = run_local_command(&dir, "sleep 5", Duration::from_millis(200));
        assert!(short.timed_out);
        assert_eq!(short.exit_code, None);
    }
}
