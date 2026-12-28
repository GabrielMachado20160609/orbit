//! AI on a block: explain why a command failed and generate a command from a description.
//!
//! Uses the local `claude` or `codex` CLI in non-interactive mode, on a separate thread.
//! Orbit stores no keys: the CLI uses the login already present on the machine. Output sent for
//! explanation goes through secret masking before leaving the app. Prompts are written in English
//! and ask for the answer in the interface language.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::keyboard::key::Named;
use iced::keyboard::{self, Key};
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, scrollable, text, text_input,
};
use iced::{event, Alignment, Element, Event, Font, Length, Task};
use orbit_core::{AgentKind, BlockId, SessionId};

use crate::block_markdown::mask_secrets;
use crate::i18n::{language, tr, trf, Language};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Trailing output lines sent for explanation (the error is usually at the end).
const MAX_OUTPUT_LINES: usize = 60;
/// Character limit for the output sent, also counted from the end.
const MAX_OUTPUT_CHARS: usize = 4_000;
/// Longest wait for the CLI before giving up.
const CLI_TIMEOUT: Duration = Duration::from_secs(120);

const INPUT_ID: &str = "orbit-block-ai-input";

/// Accepted CLIs, in order of preference (all run with tools disabled or a read-only sandbox).
pub const PROVIDERS: [AgentKind; 2] = [AgentKind::Claude, AgentKind::Codex];

/// Picks the first accepted CLI that is installed.
pub fn pick_provider<'a>(
    available: impl IntoIterator<Item = (AgentKind, &'a Path)>,
) -> Option<(AgentKind, PathBuf)> {
    let available: Vec<(AgentKind, &Path)> = available.into_iter().collect();
    PROVIDERS.iter().find_map(|kind| {
        available
            .iter()
            .find(|(k, _)| k == kind)
            .map(|(k, p)| (*k, p.to_path_buf()))
    })
}

/// Arguments and standard input for a one-shot question, without opening an interactive interface
/// and without letting the CLI run tools.
pub fn headless_invocation(kind: AgentKind, prompt: &str) -> (Vec<String>, Option<Vec<u8>>) {
    match kind {
        AgentKind::Claude => (
            vec![
                "-p".into(),
                "--tools".into(),
                String::new(),
                "--output-format".into(),
                "text".into(),
            ],
            Some(prompt.as_bytes().to_vec()),
        ),
        AgentKind::Codex => (
            vec![
                "exec".into(),
                "--sandbox".into(),
                "read-only".into(),
                "--skip-git-repo-check".into(),
                "-".into(),
            ],
            Some(prompt.as_bytes().to_vec()),
        ),
        _ => (vec!["-p".into(), prompt.into()], None),
    }
}

/// Arguments for a one-shot question (shortcut for tests and compatibility).
#[cfg(test)]
pub fn headless_args(kind: AgentKind, prompt: &str) -> Vec<String> {
    headless_invocation(kind, prompt).0
}

/// Runs a one-shot question on the CLI synchronously (used by the `orbit ask` subcommand).
pub fn run_cli_oneshot(
    kind: AgentKind,
    program: &Path,
    prompt: &str,
    env: &[(String, String)],
    cwd: Option<&Path>,
) -> Result<String, String> {
    let (args, stdin_bytes) = headless_invocation(kind, prompt);
    run_cli(program, &args, env, stdin_bytes.as_deref(), cwd, &|| true)
}

/// Name of the interface language, as written in the prompts.
fn reply_language() -> &'static str {
    match language() {
        Language::Portuguese => "Brazilian Portuguese",
        Language::English => "English",
    }
}

/// Prompt to explain a failed command. The output is sent with secrets masked.
pub fn explain_prompt(
    command: &str,
    output: &str,
    exit_code: Option<i32>,
    cwd: Option<&str>,
    vault_context: Option<&str>,
) -> String {
    let (masked_cmd, _) = mask_secrets(&clean_text(command.trim()));
    let (masked_out, _) = mask_secrets(&clean_text(output.trim_end()));
    let (tail, omitted) = tail_lines(&masked_out, MAX_OUTPUT_LINES, MAX_OUTPUT_CHARS);

    let mut prompt = format!(
        "Explain why this terminal command failed and what to do to fix it, in at most 6 short \
         lines and without headings. If the fix is another command, show the command on its own \
         line. Do not run anything. Reply in {}.\n\n",
        reply_language()
    );
    match exit_code {
        Some(code) => prompt.push_str(&format!("Exit code: {code}\n")),
        None => prompt.push_str("No exit code\n"),
    }
    if let Some(cwd) = cwd.map(str::trim).filter(|c| !c.is_empty()) {
        prompt.push_str(&format!("Folder: {}\n", clean_text(cwd)));
    }
    prompt.push_str("\nCommand:\n```\n");
    prompt.push_str(&masked_cmd);
    prompt.push_str("\n```\n");
    if tail.is_empty() {
        prompt.push_str("\nThe command produced no output.");
    } else {
        prompt.push_str("\nOutput");
        if omitted > 0 {
            prompt.push_str(&format!(" (last lines; {omitted} earlier lines omitted)"));
        }
        prompt.push_str(":\n```\n");
        prompt.push_str(&tail);
        prompt.push_str("\n```");
    }
    append_vault_context(&mut prompt, vault_context);
    prompt
}

/// Prompt to explain what a command does before running it (or the command of a block).
pub fn explain_command_prompt(
    command: &str,
    shell: &str,
    cwd: Option<&str>,
    vault_context: Option<&str>,
) -> String {
    let (masked_cmd, _) = mask_secrets(&clean_text(command.trim()));
    let mut prompt = format!(
        "Explain clearly and briefly (at most 8 lines, without headings) what this {shell} command \
         does, the effect of each main flag, and any risk or side effect before running it. Do not \
         run anything. Reply in {}.\n\n",
        reply_language()
    );
    if let Some(cwd) = cwd.map(str::trim).filter(|c| !c.is_empty()) {
        prompt.push_str(&format!("Folder: {}\n", clean_text(cwd)));
    }
    prompt.push_str("\nCommand:\n```\n");
    prompt.push_str(&masked_cmd);
    prompt.push_str("\n```");
    append_vault_context(&mut prompt, vault_context);
    prompt
}

/// Prompt to analyze and summarize the output of any block (failed or not) and suggest the next
/// step. The output is sent with secrets masked.
pub fn analyze_output_prompt(
    command: &str,
    output: &str,
    exit_code: Option<i32>,
    cwd: Option<&str>,
    vault_context: Option<&str>,
) -> String {
    let (masked_cmd, _) = mask_secrets(&clean_text(command.trim()));
    let (masked_out, _) = mask_secrets(&clean_text(output.trim_end()));
    let (tail, omitted) = tail_lines(&masked_out, MAX_OUTPUT_LINES, MAX_OUTPUT_CHARS);

    let mut prompt = format!(
        "Analyze and summarize the output of this terminal command in at most 7 short lines and \
         without headings: highlight the key points and possible warnings and, if there is a useful \
         next command, show it on its own line. Do not run anything. Reply in {}.\n\n",
        reply_language()
    );
    if let Some(code) = exit_code {
        prompt.push_str(&format!("Exit code: {code}\n"));
    }
    if let Some(cwd) = cwd.map(str::trim).filter(|c| !c.is_empty()) {
        prompt.push_str(&format!("Folder: {}\n", clean_text(cwd)));
    }
    prompt.push_str("\nCommand:\n```\n");
    prompt.push_str(&masked_cmd);
    prompt.push_str("\n```\n");
    if tail.is_empty() {
        prompt.push_str("\nThe command produced no output.");
    } else {
        prompt.push_str("\nOutput");
        if omitted > 0 {
            prompt.push_str(&format!(" (last lines; {omitted} earlier lines omitted)"));
        }
        prompt.push_str(":\n```\n");
        prompt.push_str(&tail);
        prompt.push_str("\n```");
    }
    append_vault_context(&mut prompt, vault_context);
    prompt
}

/// Appends the project's reference notes (mapped vaults), when there are any.
fn append_vault_context(prompt: &mut String, vault_context: Option<&str>) {
    if let Some(ctx) = vault_context.map(str::trim).filter(|c| !c.is_empty()) {
        prompt.push_str("\n\n");
        prompt.push_str(&clean_text(ctx));
    }
}

/// Prompt to turn a description into a single shell command.
pub fn generate_prompt(
    description: &str,
    shell: &str,
    cwd: Option<&str>,
    vault_context: Option<&str>,
) -> String {
    let mut prompt = format!(
        "Reply with only a single {shell} command that does the request below, on one line, with no \
         explanation, no comments and no code blocks. Do not run anything.\n"
    );
    if let Some(cwd) = cwd.map(str::trim).filter(|c| !c.is_empty()) {
        prompt.push_str(&format!("Current folder: {}\n", clean_text(cwd)));
    }
    prompt.push_str(&format!("Request: {}", clean_text(description.trim())));
    append_vault_context(&mut prompt, vault_context);
    prompt
}

/// Extracts the command from the reply: ignores code fences, backticks and a leading `$ `, and
/// keeps the first useful line. `None` if the reply has nothing usable.
pub fn parse_command(reply: &str) -> Option<String> {
    let cleaned = clean_text(reply);
    let line = cleaned
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("```"))?;
    let line = line.trim_matches('`').trim();
    let line = line.strip_prefix("$ ").unwrap_or(line).trim();
    (!line.is_empty()).then(|| line.to_string())
}

/// Removes ANSI sequences and control characters, keeping line breaks and tabs.
pub fn clean_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // CSI: ESC [ ... final letter; OSC: ESC ] ... BEL or ESC \.
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for n in chars.by_ref() {
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(n) = chars.next() {
                        if n == '\x07' {
                            break;
                        }
                        if n == '\x1b' {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {
                    chars.next();
                }
            }
            continue;
        }
        if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out.replace("\r\n", "\n")
}

/// Last `max_lines` lines (and at most `max_chars` characters); also returns how many lines
/// were left out.
fn tail_lines(text: &str, max_lines: usize, max_chars: usize) -> (String, usize) {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    let mut kept = lines[start..].join("\n");
    let mut omitted = start;
    if kept.chars().count() > max_chars {
        let skip = kept.chars().count() - max_chars;
        let cut: String = kept.chars().skip(skip).collect();
        // Start on a whole line.
        let cut = match cut.find('\n') {
            Some(i) => cut[i + 1..].to_string(),
            None => cut,
        };
        omitted += kept.lines().count() - cut.lines().count();
        kept = cut;
    }
    (kept, omitted)
}

/// What the user asked in plain language on a prompt line written as `# request`.
/// `None` for anything else, a bare `#`, a `#? command` explain request, or a shebang (`#!`).
pub fn prompt_request(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix('#')?;
    if !rest.starts_with([' ', '\t']) {
        return None;
    }
    let request = rest.trim();
    (!request.is_empty()).then(|| request.to_string())
}

/// Command to explain typed at the prompt as `#? command`.
pub fn prompt_explain_request(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix("#?")?;
    if !rest.starts_with([' ', '\t']) {
        return None;
    }
    let command = rest.trim();
    (!command.is_empty()).then(|| command.to_string())
}

/// Shell named in the generation request: the configured one, otherwise the system's.
pub fn shell_label(configured: Option<&str>) -> String {
    let raw = configured
        .map(str::to_string)
        .or_else(|| std::env::var("SHELL").ok())
        .unwrap_or_default();
    let name = Path::new(raw.trim())
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    if !name.is_empty() {
        return name;
    }
    if cfg!(windows) {
        "PowerShell".into()
    } else {
        "bash".into()
    }
}

/// Runs the CLI and returns standard output. Stops if `still_wanted` turns false or time runs out.
fn run_cli(
    program: &Path,
    args: &[String],
    env: &[(String, String)],
    stdin_bytes: Option<&[u8]>,
    cwd: Option<&Path>,
    still_wanted: &dyn Fn() -> bool,
) -> Result<String, String> {
    // npm `.cmd` shim on Windows: run Node directly, because the prompt has line breaks and
    // the standard library does not pass them to a `.cmd`.
    let (direct, direct_args) = orbit_pty::direct_program(program, args.to_vec());
    let mut cmd = Process::new(direct);
    // Project environment profile (Settings > Agents), e.g. Microsoft Foundry.
    cmd.envs(env.iter().map(|(k, v)| (k, v)));
    cmd.args(direct_args)
        .stdin(if stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd.filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| {
        trf(
            "Não foi possível iniciar {program}: {err}",
            &[("program", &program.display()), ("err", &e)],
        )
    })?;
    if let (Some(bytes), Some(mut stdin)) = (stdin_bytes, child.stdin.take()) {
        let owned = bytes.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&owned);
        });
    }
    let read_all = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_string(&mut buf);
            }
            buf
        })
    };
    let out = read_all(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = read_all(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => return Err(e.to_string()),
        }
        if !still_wanted() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cancelled".into());
        }
        if started.elapsed() > CLI_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(tr("A CLI demorou demais para responder.").into());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let stdout = clean_text(&out.join().unwrap_or_default());
    let stderr = clean_text(&err.join().unwrap_or_default());
    if status.success() && !stdout.trim().is_empty() {
        return Ok(stdout.trim().to_string());
    }
    let detail = stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string);
    Err(match (status.code(), detail) {
        (_, Some(d)) => d,
        (Some(code), None) => trf(
            "A CLI saiu com código {code} sem resposta.",
            &[("code", &code)],
        ),
        (None, None) => tr("A CLI terminou sem resposta.").into(),
    })
}

/// What the panel is doing.
#[derive(Debug, Clone)]
enum Mode {
    Explain {
        session: SessionId,
        block: BlockId,
        command: String,
    },
    Analyze {
        session: SessionId,
        block: BlockId,
        command: String,
    },
    ExplainCommand {
        session: SessionId,
    },
    Generate {
        session: SessionId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    Idle,
    Running,
    Done(String),
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum Msg {
    Input(String),
    Submit,
    Finished(u64, Result<String, String>),
    Copy,
    Insert,
    FixWithAgent,
    Close,
    Noop,
}

/// What the app must do after a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    Closed,
    Copy(String),
    Insert(SessionId, String),
    FixWithAgent(SessionId, BlockId),
    ContinueWithAgent(SessionId, BlockId),
}

#[derive(Default)]
pub struct BlockAi {
    open: bool,
    mode: Option<Mode>,
    provider: Option<(AgentKind, PathBuf)>,
    cwd: Option<PathBuf>,
    shell: String,
    /// Notes from the vaults mapped to the project, appended to prompts (optional).
    vault_context: Option<String>,
    /// Variables of the project's environment profile.
    session_env: Vec<(String, String)>,
    input: String,
    /// Description that produced the command shown; changing the text requests a new one.
    asked: String,
    phase: Option<Phase>,
    generation: u64,
    current: Arc<AtomicU64>,
}

impl BlockAi {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Sets the project reference notes used by the next question.
    pub fn set_vault_context(&mut self, context: Option<String>) {
        self.vault_context = context;
    }

    /// Sets the project environment variables used by the next question.
    pub fn set_session_env(&mut self, env: Vec<(String, String)>) {
        self.session_env = env;
    }

    /// Opens the explanation of a failed block and sends the question right away.
    #[allow(clippy::too_many_arguments)]
    pub fn open_explain(
        &mut self,
        provider: Option<(AgentKind, PathBuf)>,
        session: SessionId,
        block: BlockId,
        command: &str,
        output: &str,
        exit_code: Option<i32>,
        cwd: Option<String>,
    ) -> Task<Msg> {
        self.reset(provider);
        self.cwd = cwd.as_deref().map(PathBuf::from);
        self.mode = Some(Mode::Explain {
            session,
            block,
            command: clean_text(command.trim()),
        });
        let prompt = explain_prompt(
            command,
            output,
            exit_code,
            cwd.as_deref(),
            self.vault_context.as_deref(),
        );
        self.ask(prompt)
    }

    /// Opens the analysis and summary of any block's output and sends the question right away.
    #[allow(clippy::too_many_arguments)]
    pub fn open_analyze(
        &mut self,
        provider: Option<(AgentKind, PathBuf)>,
        session: SessionId,
        block: BlockId,
        command: &str,
        output: &str,
        exit_code: Option<i32>,
        cwd: Option<String>,
    ) -> Task<Msg> {
        self.reset(provider);
        self.cwd = cwd.as_deref().map(PathBuf::from);
        self.mode = Some(Mode::Analyze {
            session,
            block,
            command: clean_text(command.trim()),
        });
        let prompt = analyze_output_prompt(
            command,
            output,
            exit_code,
            cwd.as_deref(),
            self.vault_context.as_deref(),
        );
        self.ask(prompt)
    }

    /// Opens a command explanation (queries right away when `initial_command` is given).
    pub fn open_explain_command(
        &mut self,
        provider: Option<(AgentKind, PathBuf)>,
        session: SessionId,
        cwd: Option<PathBuf>,
        shell: String,
        initial_command: Option<String>,
    ) -> Task<Msg> {
        self.reset(provider);
        self.cwd = cwd;
        self.shell = shell;
        self.mode = Some(Mode::ExplainCommand { session });
        if let Some(cmd) = initial_command
            .map(|c| clean_text(c.trim()))
            .filter(|c| !c.is_empty())
        {
            self.input = cmd.clone();
            self.asked = cmd.clone();
            let cwd_str = self.cwd.as_ref().map(|p| p.display().to_string());
            let prompt = explain_command_prompt(
                &cmd,
                &self.shell,
                cwd_str.as_deref(),
                self.vault_context.as_deref(),
            );
            return self.ask(prompt);
        }
        self.phase = Some(Phase::Idle);
        text_input::focus(text_input::Id::new(INPUT_ID))
    }

    /// Opens the command request for terminal `session`.
    pub fn open_generate(
        &mut self,
        provider: Option<(AgentKind, PathBuf)>,
        session: SessionId,
        cwd: Option<PathBuf>,
        shell: String,
    ) -> Task<Msg> {
        self.reset(provider);
        self.cwd = cwd;
        self.shell = shell;
        self.mode = Some(Mode::Generate { session });
        self.phase = Some(Phase::Idle);
        text_input::focus(text_input::Id::new(INPUT_ID))
    }

    pub fn close(&mut self) {
        self.open = false;
        self.mode = None;
        self.phase = None;
        self.generation += 1;
        self.current.store(self.generation, Ordering::Relaxed);
    }

    fn reset(&mut self, provider: Option<(AgentKind, PathBuf)>) {
        self.close();
        self.open = true;
        self.provider = provider;
        self.input.clear();
        self.asked.clear();
    }

    fn ask(&mut self, prompt: String) -> Task<Msg> {
        let Some((kind, program)) = self.provider.clone() else {
            self.phase = Some(Phase::Failed(String::new()));
            return Task::none();
        };
        self.generation += 1;
        let gen = self.generation;
        self.current.store(gen, Ordering::Relaxed);
        self.phase = Some(Phase::Running);
        let (args, stdin_bytes) = headless_invocation(kind, &prompt);
        let cwd = self.cwd.clone();
        let env = self.session_env.clone();
        let current = self.current.clone();
        Task::perform(
            run_blocking(move || {
                run_cli(
                    &program,
                    &args,
                    &env,
                    stdin_bytes.as_deref(),
                    cwd.as_deref(),
                    &|| current.load(Ordering::Relaxed) == gen,
                )
            }),
            move |res| {
                Msg::Finished(
                    gen,
                    res.unwrap_or_else(|| Err(tr("A consulta foi interrompida.").into())),
                )
            },
        )
    }

    fn is_generate(&self) -> bool {
        matches!(self.mode, Some(Mode::Generate { .. }))
    }

    fn is_explain_command(&self) -> bool {
        matches!(self.mode, Some(Mode::ExplainCommand { .. }))
    }

    fn has_input(&self) -> bool {
        self.is_generate() || self.is_explain_command()
    }

    pub fn update(&mut self, msg: Msg) -> (Outcome, Task<Msg>) {
        match msg {
            Msg::Input(text) => self.input = text,
            Msg::Submit => {
                if !self.has_input() {
                    return (Outcome::None, Task::none());
                }
                let text_in = self.input.trim().to_string();
                let same_running =
                    text_in == self.asked && matches!(self.phase, Some(Phase::Running));
                if text_in.is_empty() || same_running {
                    return (Outcome::None, Task::none());
                }
                if self.is_generate() && text_in == self.asked {
                    if let Some(Phase::Done(_)) = self.phase {
                        return self.update(Msg::Insert);
                    }
                }
                self.asked = text_in.clone();
                let cwd = self.cwd.as_ref().map(|p| p.display().to_string());
                let prompt = if self.is_explain_command() {
                    explain_command_prompt(
                        &text_in,
                        &self.shell,
                        cwd.as_deref(),
                        self.vault_context.as_deref(),
                    )
                } else {
                    generate_prompt(
                        &text_in,
                        &self.shell,
                        cwd.as_deref(),
                        self.vault_context.as_deref(),
                    )
                };
                return (Outcome::None, self.ask(prompt));
            }
            Msg::Finished(gen, res) => {
                if gen != self.generation || !self.open {
                    return (Outcome::None, Task::none());
                }
                self.phase = Some(match res {
                    Ok(reply) if self.is_generate() => match parse_command(&reply) {
                        Some(cmd) => Phase::Done(cmd),
                        None => Phase::Failed(tr("A resposta não trouxe um comando.").into()),
                    },
                    Ok(reply) => Phase::Done(reply),
                    Err(err) => Phase::Failed(err),
                });
            }
            Msg::Copy => {
                if let Some(Phase::Done(text)) = &self.phase {
                    return (Outcome::Copy(text.clone()), Task::none());
                }
            }
            Msg::Insert => match (&self.mode, &self.phase) {
                (Some(Mode::Generate { session }), Some(Phase::Done(cmd))) => {
                    if cmd.contains(['\n', '\r']) {
                        return (Outcome::None, Task::none());
                    }
                    let out = Outcome::Insert(*session, cmd.clone());
                    self.close();
                    return (out, Task::none());
                }
                (Some(Mode::ExplainCommand { session }), _) => {
                    let cmd = self.input.trim().to_string();
                    if !cmd.is_empty() && !cmd.contains(['\n', '\r']) {
                        let out = Outcome::Insert(*session, cmd);
                        self.close();
                        return (out, Task::none());
                    }
                }
                _ => {}
            },
            Msg::FixWithAgent => match self.mode {
                Some(Mode::Explain { session, block, .. }) => {
                    self.close();
                    return (Outcome::FixWithAgent(session, block), Task::none());
                }
                Some(Mode::Analyze { session, block, .. }) => {
                    self.close();
                    return (Outcome::ContinueWithAgent(session, block), Task::none());
                }
                _ => {}
            },
            Msg::Close => {
                self.close();
                return (Outcome::Closed, Task::none());
            }
            Msg::Noop => {}
        }
        (Outcome::None, Task::none())
    }

    pub fn view(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let small = |s: String| {
            text(s)
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted)
        };
        let provider_name = self
            .provider
            .as_ref()
            .map(|(k, _)| k.binary().to_string())
            .unwrap_or_default();
        let title = match &self.mode {
            Some(Mode::Generate { .. }) => tr("Gerar comando com IA"),
            Some(Mode::ExplainCommand { .. }) => tr("Explicar comando com IA"),
            Some(Mode::Analyze { .. }) => tr("Analisar saída com IA"),
            Some(Mode::Explain { .. }) | None => tr("Explicar erro com IA"),
        };
        let mut header = row![
            icons::icon(Icon::Zap, 15.0, tokens.accent),
            text(title)
                .size(15)
                .font(tokens.font_medium())
                .color(tokens.text_primary),
            horizontal_space(),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if !provider_name.is_empty() {
            header = header.push(small(trf("CLI local: {name}", &[("name", &provider_name)])));
        }

        let mut body = column![].spacing(10);
        match &self.mode {
            Some(Mode::Explain { command, .. } | Mode::Analyze { command, .. }) => {
                body = body.push(
                    text(command.clone())
                        .size(13)
                        .font(mono)
                        .color(tokens.text_secondary)
                        .wrapping(text::Wrapping::None),
                );
            }
            Some(Mode::ExplainCommand { .. }) => {
                body = body.push(
                    text_input(tr("Cole ou digite o comando para explicar..."), &self.input)
                        .id(text_input::Id::new(INPUT_ID))
                        .on_input(Msg::Input)
                        .on_submit(Msg::Submit)
                        .font(mono)
                        .padding([9, 12])
                        .size(13)
                        .style(theme::command_input_style),
                );
            }
            Some(Mode::Generate { .. }) => {
                body = body.push(
                    text_input(tr("Descreva o que você quer fazer..."), &self.input)
                        .id(text_input::Id::new(INPUT_ID))
                        .on_input(Msg::Input)
                        .on_submit(Msg::Submit)
                        .font(tokens.font_regular())
                        .padding([9, 12])
                        .size(14)
                        .style(theme::command_input_style),
                );
            }
            None => {}
        }

        let status: Element<'_, Msg> = if self.provider.is_none() {
            column![
                text(tr("Nenhuma CLI de IA encontrada"))
                    .size(13)
                    .font(tokens.font_medium())
                    .color(tokens.text_secondary),
                small(
                    tr("Instale claude ou codex no PATH. O Orbit usa o login da CLI e não guarda chaves.")
                        .into()
                ),
            ]
            .spacing(5)
            .into()
        } else {
            match &self.phase {
                Some(Phase::Running) => {
                    small(trf("Perguntando ao {name}...", &[("name", &provider_name)])).into()
                }
                Some(Phase::Done(reply)) if self.is_generate() => container(
                    text(reply.clone())
                        .size(13)
                        .font(mono)
                        .color(tokens.text_primary),
                )
                .padding([8, 10])
                .width(Length::Fill)
                .style(theme::settings_preview_box)
                .into(),
                Some(Phase::Done(reply)) => scrollable(
                    text(reply.clone())
                        .size(13)
                        .font(tokens.font_regular())
                        .color(tokens.text_primary),
                )
                .height(Length::Shrink)
                .width(Length::Fill)
                .style(theme::subtle_scrollbar)
                .into(),
                Some(Phase::Failed(err)) => text(if err.is_empty() {
                    tr("Não foi possível consultar a CLI.").to_string()
                } else {
                    err.clone()
                })
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.danger)
                .into(),
                Some(Phase::Idle) | None => {
                    let hint = if self.is_explain_command() {
                        tr("Enter explica o comando sem executá-lo.")
                    } else {
                        tr("Enter gera o comando. Ele entra no prompt sem ser executado.")
                    };
                    small(hint.into()).into()
                }
            }
        };
        body = body.push(status);

        let done = matches!(self.phase, Some(Phase::Done(_)));
        let mut footer = row![].spacing(12).align_y(Alignment::Center);
        if self.is_generate() {
            footer = footer.push(small(if done {
                tr("Enter: Inserir no prompt").into()
            } else {
                tr("Enter: Gerar").into()
            }));
        } else if self.is_explain_command() {
            footer = footer.push(small(tr("Enter: Explicar").into()));
        }
        footer = footer
            .push(small(tr("Esc: Fechar").into()))
            .push(horizontal_space());
        if done {
            footer = footer.push(
                button(text(tr("Copiar")).size(12).font(tokens.font_medium()))
                    .padding([5, 12])
                    .style(theme::secondary_button)
                    .on_press(Msg::Copy),
            );
            if self.is_generate()
                || (self.is_explain_command()
                    && !self.input.trim().is_empty()
                    && !self.input.contains(['\n', '\r']))
            {
                footer = footer.push(
                    button(
                        text(tr("Inserir no prompt"))
                            .size(12)
                            .font(tokens.font_medium()),
                    )
                    .padding([5, 12])
                    .style(if self.is_generate() {
                        theme::primary_button
                    } else {
                        theme::secondary_button
                    })
                    .on_press(Msg::Insert),
                );
            }
        }
        if matches!(self.mode, Some(Mode::Explain { .. })) {
            footer = footer.push(
                button(
                    text(tr("Corrigir com agente"))
                        .size(12)
                        .font(tokens.font_medium()),
                )
                .padding([5, 12])
                .style(theme::secondary_button)
                .on_press(Msg::FixWithAgent),
            );
        } else if matches!(self.mode, Some(Mode::Analyze { .. })) {
            footer = footer.push(
                button(
                    text(tr("Continuar com agente"))
                        .size(12)
                        .font(tokens.font_medium()),
                )
                .padding([5, 12])
                .style(theme::secondary_button)
                .on_press(Msg::FixWithAgent),
            );
        }

        container(
            column![
                header,
                horizontal_rule(1).style(theme::subtle_rule),
                body,
                horizontal_rule(1).style(theme::subtle_rule),
                footer,
            ]
            .spacing(10),
        )
        .padding(14)
        .width(Length::Fixed(640.0))
        .max_height(460.0)
        .style(theme::palette_card)
        .into()
    }
}

/// Keys of the open panel.
pub fn key_msg(event: &Event, _status: event::Status) -> Option<Msg> {
    let Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event else {
        return None;
    };
    match key {
        Key::Named(Named::Escape) => Some(Msg::Close),
        _ => None,
    }
}

/// Runs `f` on a dedicated thread and returns the result without blocking the UI.
async fn run_blocking<T, F>(f: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::Builder::new()
        .name("orbit-block-ai".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .ok()?;
    rx.await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_claude_then_codex() {
        let claude = PathBuf::from("/usr/bin/claude");
        let codex = PathBuf::from("/usr/bin/codex");
        assert_eq!(
            pick_provider([
                (AgentKind::Codex, codex.as_path()),
                (AgentKind::Claude, claude.as_path()),
            ]),
            Some((AgentKind::Claude, claude))
        );
        assert_eq!(
            pick_provider([(AgentKind::Codex, codex.as_path())]),
            Some((AgentKind::Codex, codex))
        );
        assert_eq!(
            pick_provider([(AgentKind::Agy, Path::new("/usr/bin/agy"))]),
            None
        );
    }

    #[test]
    fn headless_args_ask_once() {
        let (claude_args, claude_stdin) = headless_invocation(AgentKind::Claude, "hi");
        assert_eq!(
            claude_args,
            ["-p", "--tools", "", "--output-format", "text"]
        );
        assert_eq!(claude_stdin.as_deref(), Some(b"hi".as_slice()));
        assert_eq!(headless_args(AgentKind::Agy, "hi"), ["-p", "hi"]);
        let (codex_args, codex_stdin) = headless_invocation(AgentKind::Codex, "hi");
        assert_eq!(
            codex_args,
            [
                "exec",
                "--sandbox",
                "read-only",
                "--skip-git-repo-check",
                "-"
            ]
        );
        assert_eq!(codex_stdin.as_deref(), Some(b"hi".as_slice()));
    }

    #[test]
    fn explain_command_insert_blocks_multiline_and_analyze_uses_continue_outcome() {
        let session = SessionId::new_v4();
        let block = BlockId::new_v4();
        let mut ai = BlockAi::default();
        let _ = ai.open_explain_command(None, session, None, "bash".into(), None);
        let _ = ai.update(Msg::Input("echo a\nrm -rf /tmp/x".into()));
        assert_eq!(ai.update(Msg::Insert).0, Outcome::None);
        assert!(ai.is_open());

        let _ = ai.update(Msg::Input("git status".into()));
        assert_eq!(
            ai.update(Msg::Insert).0,
            Outcome::Insert(session, "git status".into())
        );
        assert!(!ai.is_open());

        let _ = ai.open_analyze(None, session, block, "cargo test", "ok", Some(0), None);
        assert_eq!(
            ai.update(Msg::FixWithAgent).0,
            Outcome::ContinueWithAgent(session, block)
        );
    }

    #[test]
    fn prompt_explain_request_requires_hash_question_space() {
        assert_eq!(
            prompt_explain_request("#? git rebase -i HEAD~3").as_deref(),
            Some("git rebase -i HEAD~3")
        );
        assert_eq!(prompt_explain_request("#?"), None);
        assert_eq!(prompt_explain_request("#?   "), None);
        assert_eq!(prompt_explain_request("#?foo"), None);
        assert_eq!(prompt_request("#? git status"), None);
    }

    #[test]
    fn explain_command_and_analyze_prompts_mask_secrets() {
        let token = format!("ghp_{}", "y".repeat(36));
        let exp = explain_command_prompt(
            &format!("curl -H 'Authorization: Bearer {token}' https://api.example.com"),
            "bash",
            Some("/tmp"),
            None,
        );
        assert!(!exp.contains(&token));
        assert!(exp.contains("bash"));
        let ana = analyze_output_prompt("ls", &format!("ok {token}"), Some(0), None, None);
        assert!(!ana.contains(&token));
        assert!(ana.contains("Exit code: 0"));
        // Tests run with the interface in Portuguese.
        assert!(ana.contains("Reply in Brazilian Portuguese."));
        assert!(exp.contains("Reply in Brazilian Portuguese."));
    }

    #[test]
    fn explain_prompt_masks_secrets_and_keeps_the_tail() {
        let mut output = String::new();
        for i in 0..100 {
            output.push_str(&format!("line {i}\n"));
        }
        // Fake token built at run time so it does not look like a secret in the source.
        let token = format!("ghp_{}", "x".repeat(36));
        output.push_str(&format!("error: token {token} rejected\n"));
        let prompt = explain_prompt("git push", &output, Some(1), Some("/tmp/repo"), None);
        assert!(prompt.contains("Exit code: 1"));
        assert!(prompt.contains("Folder: /tmp/repo"));
        assert!(prompt.contains("git push"));
        assert!(!prompt.contains(&token));
        assert!(prompt.contains("rejected"));
        assert!(!prompt.contains("line 0\n"));
        assert!(prompt.contains("earlier lines omitted"));
    }

    #[test]
    fn parse_command_strips_fences_and_prompts() {
        assert_eq!(
            parse_command("```bash\nls -la\n```").as_deref(),
            Some("ls -la")
        );
        assert_eq!(parse_command("`du -sh *`").as_deref(), Some("du -sh *"));
        assert_eq!(
            parse_command("\n$ find . -name '*.rs'\n").as_deref(),
            Some("find . -name '*.rs'")
        );
        assert_eq!(
            parse_command("\x1b[32mgit status\x1b[0m").as_deref(),
            Some("git status")
        );
        assert_eq!(parse_command("```\n```"), None);
        assert_eq!(parse_command("   "), None);
    }

    #[test]
    fn clean_text_drops_escapes_and_controls() {
        assert_eq!(
            clean_text("a\x1b[1;31mb\x1b]0;title\x07c\x08d\r\ne\tf"),
            "abcd\ne\tf"
        );
    }

    #[test]
    fn prompt_request_needs_a_hash_and_a_space() {
        assert_eq!(
            prompt_request("# list large files").as_deref(),
            Some("list large files")
        );
        assert_eq!(
            prompt_request("  #   find ports  ").as_deref(),
            Some("find ports")
        );
        assert_eq!(prompt_request("#!/bin/bash"), None);
        assert_eq!(prompt_request("#"), None);
        assert_eq!(prompt_request("# "), None);
        assert_eq!(prompt_request("ls # comment"), None);
        assert_eq!(prompt_request("#tag"), None);
    }

    #[test]
    fn shell_label_uses_the_configured_shell() {
        assert_eq!(shell_label(Some("/bin/zsh")), "zsh");
        assert_eq!(shell_label(Some("/usr/bin/fish")), "fish");
    }

    #[test]
    fn generate_flow_inserts_without_running() {
        let session = SessionId::new_v4();
        let mut ai = BlockAi::default();
        let _ = ai.open_generate(None, session, None, "bash".into());
        ai.provider = Some((AgentKind::Claude, PathBuf::from("claude")));
        let _ = ai.update(Msg::Input("list files".into()));
        let _ = ai.update(Msg::Submit);
        assert_eq!(ai.phase, Some(Phase::Running));
        let gen = ai.generation;
        let _ = ai.update(Msg::Finished(gen, Ok("```\nls -la\n```".into())));
        assert_eq!(ai.phase, Some(Phase::Done("ls -la".into())));
        // Enter with the same text inserts the command.
        let (out, _) = ai.update(Msg::Submit);
        assert_eq!(out, Outcome::Insert(session, "ls -la".into()));
        assert!(!ai.is_open());
    }

    #[test]
    fn prompts_carry_vault_context_only_when_given() {
        let ctx = "## Reference notes (Obsidian)\n- /vault";
        let with = explain_prompt("ls", "error", Some(2), None, Some(ctx));
        assert!(with.ends_with(ctx));
        assert_eq!(
            explain_prompt("ls", "error", Some(2), None, None),
            explain_prompt("ls", "error", Some(2), None, Some("   "))
        );
        let gen = generate_prompt("list", "bash", None, Some(ctx));
        assert!(gen.contains("Request: list"));
        assert!(gen.ends_with(ctx));
        assert!(!generate_prompt("list", "bash", None, None).contains("Obsidian"));
    }

    #[test]
    fn stale_answers_are_ignored() {
        let session = SessionId::new_v4();
        let mut ai = BlockAi::default();
        let _ = ai.open_generate(
            Some((AgentKind::Claude, PathBuf::from("claude"))),
            session,
            None,
            "bash".into(),
        );
        let _ = ai.update(Msg::Input("a".into()));
        let _ = ai.update(Msg::Submit);
        let old = ai.generation;
        let _ = ai.update(Msg::Input("b".into()));
        let _ = ai.update(Msg::Submit);
        let _ = ai.update(Msg::Finished(old, Ok("echo a".into())));
        assert_eq!(ai.phase, Some(Phase::Running));
    }

    #[test]
    fn run_cli_reports_failures_from_stderr() {
        if cfg!(windows) {
            return;
        }
        let sh = PathBuf::from("/bin/sh");
        let ok = run_cli(
            &sh,
            &["-c".into(), "echo ok".into()],
            &[],
            None,
            None,
            &|| true,
        );
        assert_eq!(ok, Ok("ok".into()));
        let echoed = run_cli(
            &sh,
            &["-c".into(), "cat".into()],
            &[],
            Some(b"via-stdin"),
            None,
            &|| true,
        );
        assert_eq!(echoed, Ok("via-stdin".into()));
        let err = run_cli(
            &sh,
            &["-c".into(), "echo not logged in >&2; exit 3".into()],
            &[],
            None,
            None,
            &|| true,
        );
        assert_eq!(err, Err("not logged in".into()));
        let cancelled = run_cli(
            &sh,
            &["-c".into(), "sleep 5".into()],
            &[],
            None,
            None,
            &|| false,
        );
        assert_eq!(cancelled, Err("Cancelled".into()));
    }
}
