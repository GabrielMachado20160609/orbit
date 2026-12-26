//! Voz nas abas de agente, no terminal e no compositor.
//!
//! Nas CLIs com recurso de voz nativo, o Orbit aciona a própria CLI digitando o comando ou a
//! tecla esperada:
//! - Claude Code: `/voice` liga o ditado (a fala vira texto no prompt; a resposta é em texto).
//!   No modo `hold`, segurar Espaço grava; no modo `tap`, um toque começa e outro envia.
//! - Codex CLI: `/voice` liga e desliga a conversa de voz (ele responde falando).
//! - Antigravity (`agy`): F6 liga e desliga o modo de voz (conversa); F5 é o ditado.
//!
//! Para qualquer outra aba (terminal puro, Copilot, OpenCode, Qwen) e para o compositor
//! (`Ctrl+Shift+I`), o Orbit aceita um comando externo configurado pelo usuário em `config.toml`
//! (`voice_dictation_command`) que grava e imprime a transcrição no `stdout` — colada de forma
//! segura (bracketed paste, sem Enter automático). No Windows, sem comando configurado, oferece
//! fallback para o Voice Typing nativo (`Win+H`).

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use orbit_core::{AgentKind, SessionId};

use crate::i18n::{tr, trf};

/// Tempo máximo de uma captura de ditado externo antes de encerrar a árvore de processos.
pub const DICTATION_TIMEOUT: Duration = Duration::from_secs(60);
/// Limite de bytes lidos da saída do comando de ditado (evita consumo excessivo de memória).
pub const MAX_DICTATION_BYTES: usize = 16 * 1024;
const MAX_STDERR_BYTES: usize = 2 * 1024;
/// Tempo máximo aguardando EOF dos leitores de stdout/stderr depois que o processo encerra.
const PIPE_DRAIN_GRACE: Duration = Duration::from_millis(200);
/// Janela de supressão para auto-repeat ao segurar o atalho `Ctrl+Shift+M` no ditado unificado.
pub const SHORTCUT_REPEAT_WINDOW: Duration = Duration::from_millis(650);

/// Evita que segurar `Ctrl+Shift+M` (auto-repeat do teclado) alterne iniciar/cancelar em rajada
/// no ditado unificado. Enquanto repetições chegam dentro de [`SHORTCUT_REPEAT_WINDOW`], o carimbo
/// é renovado e o evento é ignorado; soltar os modificadores chama [`Self::reset`].
#[derive(Debug, Default)]
pub struct ShortcutRepeatGate {
    last_event: Option<Instant>,
}

impl ShortcutRepeatGate {
    pub fn allow(&mut self, now: Instant) -> bool {
        let suppressed = self
            .last_event
            .is_some_and(|prev| now.saturating_duration_since(prev) < SHORTCUT_REPEAT_WINDOW);
        self.last_event = Some(now);
        !suppressed
    }

    pub fn reset(&mut self) {
        self.last_event = None;
    }
}

/// Controle compartilhado de cancelamento e encerramento imediato da árvore de processos do ditado.
#[derive(Debug, Default)]
pub struct DictationControl {
    cancel: AtomicBool,
    pid: AtomicU32,
}

impl DictationControl {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    fn set_pid(&self, pid: u32) {
        self.pid.store(pid, Ordering::SeqCst);
    }

    fn take_pid(&self) -> u32 {
        self.pid.swap(0, Ordering::SeqCst)
    }

    /// Marca como cancelado e encerra imediatamente (de forma síncrona) toda a árvore de
    /// processos associada ao comando de ditado. Seguro para chamar tanto no clique de cancelar
    /// quanto no `Drop` do aplicativo.
    pub fn cancel_and_kill(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        let pid = self.take_pid();
        if pid != 0 {
            kill_process_tree(pid);
        }
    }
}

/// Encerra um processo e toda a sua árvore (grupo de processo no Unix; `/T /F` no Windows).
fn kill_process_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{pid}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Onde inserir o texto transcrito pelo ditado unificado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictationTarget {
    /// Compositor (`Ctrl+Shift+I`) aberto para uma sessão (preserva quebras de linha).
    Composer(SessionId),
    /// Prompt da aba de terminal/agente (linha única, colada sem Enter automático).
    Terminal(SessionId),
}

impl DictationTarget {
    pub fn session_id(self) -> SessionId {
        match self {
            Self::Composer(sid) | Self::Terminal(sid) => sid,
        }
    }

    pub fn single_line(self) -> bool {
        matches!(self, Self::Terminal(_))
    }

    pub fn is_composer(self) -> bool {
        matches!(self, Self::Composer(_))
    }
}

/// O que a voz do agente faz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceKind {
    /// A fala vira texto no prompt; o agente responde em texto.
    Dictation,
    /// Conversa falada: o agente responde em voz.
    Conversation,
}

/// Recurso de voz da CLI, ou `None` quando ela não tem.
pub fn voice_kind(agent: AgentKind) -> Option<VoiceKind> {
    match agent {
        AgentKind::Claude => Some(VoiceKind::Dictation),
        AgentKind::Codex | AgentKind::Agy => Some(VoiceKind::Conversation),
        AgentKind::Copilot | AgentKind::OpenCode | AgentKind::Qwen => None,
    }
}

/// Estado do ditado do Claude Code em `settings.json` (`"voice": {"enabled", "mode"}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeVoiceMode {
    /// Desligado ou nunca configurado.
    Off,
    /// Segurar a tecla grava (padrão do Claude Code).
    Hold,
    /// Um toque começa, outro envia.
    Tap,
}

/// Lê o modo do ditado no texto de `settings.json`. Arquivo inválido conta como desligado.
pub fn claude_mode_from_settings(json: &str) -> ClaudeVoiceMode {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return ClaudeVoiceMode::Off;
    };
    let Some(voice) = value.get("voice") else {
        return ClaudeVoiceMode::Off;
    };
    if voice.get("enabled").and_then(|v| v.as_bool()) != Some(true) {
        return ClaudeVoiceMode::Off;
    }
    match voice.get("mode").and_then(|v| v.as_str()) {
        Some("tap") => ClaudeVoiceMode::Tap,
        _ => ClaudeVoiceMode::Hold,
    }
}

/// Modo do ditado do Claude Code lido da pasta de configuração dele (`~/.claude`).
pub fn claude_mode(config_dir: &Path) -> ClaudeVoiceMode {
    std::fs::read_to_string(config_dir.join("settings.json"))
        .map(|json| claude_mode_from_settings(&json))
        .unwrap_or(ClaudeVoiceMode::Off)
}

/// O que o Orbit faz quando a voz é acionada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceAction {
    /// Escreve estes bytes no terminal do agente.
    Send(Vec<u8>),
    /// Repete Espaço enquanto o botão estiver pressionado (modo `hold` do Claude Code, que
    /// reconhece a tecla segurada pela repetição).
    HoldSpace,
}

/// Comando que liga o ditado do Claude Code no modo de segurar.
pub const CLAUDE_ENABLE: &[u8] = b"/voice hold\r";
/// F6 no Antigravity: modo de voz (conversa).
pub const AGY_VOICE_KEY: &[u8] = b"\x1b[17~";
/// F5 no Antigravity: ditado.
pub const AGY_DICTATE_KEY: &[u8] = b"\x1b[15~";
/// Intervalo entre os Espaços repetidos ao segurar o botão (parecido com a repetição do teclado).
pub const HOLD_REPEAT_MS: u64 = 35;
/// O Claude Code encerra o ditado em 10 minutos; a repetição para junto.
const HOLD_MAX: Duration = Duration::from_secs(600);

/// Repete o Espaço no PTY enquanto o botão estiver pressionado, numa thread própria para o ritmo
/// não depender de quanto a tela leva para redesenhar. Para quando `stop` liga, quando a aba
/// fecha (a escrita falha) ou depois de 10 minutos.
pub fn spawn_hold_repeat(writer: orbit_pty::PtyWriter, stop: Arc<AtomicBool>) {
    let started = Instant::now();
    let spawned = std::thread::Builder::new()
        .name("orbit-voice-hold".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(HOLD_REPEAT_MS));
            if stop.load(Ordering::Relaxed) || started.elapsed() > HOLD_MAX {
                break;
            }
            if writer.write_bytes(b" ").is_err() {
                break;
            }
        });
    if let Err(err) = spawned {
        eprintln!("orbit: não deu para repetir o Espaço da voz: {err}");
    }
}

/// Ação de voz para um clique ou pressão no botão do microfone.
pub fn action(agent: AgentKind, claude: ClaudeVoiceMode) -> Option<VoiceAction> {
    match agent {
        AgentKind::Claude => Some(match claude {
            ClaudeVoiceMode::Off => VoiceAction::Send(CLAUDE_ENABLE.to_vec()),
            ClaudeVoiceMode::Hold => VoiceAction::HoldSpace,
            ClaudeVoiceMode::Tap => VoiceAction::Send(b" ".to_vec()),
        }),
        AgentKind::Codex => Some(VoiceAction::Send(b"/voice\r".to_vec())),
        AgentKind::Agy => Some(VoiceAction::Send(AGY_VOICE_KEY.to_vec())),
        AgentKind::Copilot | AgentKind::OpenCode | AgentKind::Qwen => None,
    }
}

/// Ação do atalho de teclado. No modo `hold` do Claude, cada repetição da tecla vira um Espaço,
/// então segurar o atalho funciona como segurar Espaço.
pub fn shortcut_action(agent: AgentKind, claude: ClaudeVoiceMode) -> Option<Vec<u8>> {
    match action(agent, claude)? {
        VoiceAction::Send(bytes) => Some(bytes),
        VoiceAction::HoldSpace => Some(b" ".to_vec()),
    }
}

/// O rodapé do Claude Code mostra que o ditado está gravando (`keep holding…`, `listening…`,
/// `● REC · tap to send`). `lines` são as últimas linhas visíveis da aba.
pub fn claude_is_recording<S: AsRef<str>>(lines: &[S]) -> bool {
    lines.iter().any(|line| {
        let line = line.as_ref();
        line.contains("listening…")
            || line.contains("keep holding…")
            || line.contains("REC · tap to send")
    })
}

/// Remove sequências de escape ANSI (CSI/OSC) e caracteres de controle perigosos da saída do
/// comando de ditado.
///
/// Quando `single_line` é `true` (cola direta no terminal), todas as quebras de linha e
/// espaçamentos consecutivos viram espaço único para nunca disparar Enter no shell por engano.
/// Quando `single_line` é `false` (compositor), preserva `\n` entre linhas.
pub fn sanitize_dictation_output(raw: &str, single_line: bool) -> String {
    let stripped = strip_ansi_sequences(raw);
    if single_line {
        let mut out = String::with_capacity(stripped.len());
        let mut pending_space = false;
        for ch in stripped.chars() {
            if ch == '\n' || ch == '\r' || ch == '\t' || ch.is_whitespace() {
                if !out.is_empty() {
                    pending_space = true;
                }
                continue;
            }
            if ch.is_control() {
                continue;
            }
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
        out
    } else {
        let normalized = stripped.replace("\r\n", "\n").replace('\r', "\n");
        let cleaned: String = normalized
            .chars()
            .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
            .collect();
        cleaned.trim().to_string()
    }
}

/// Remove sequências ANSI CSI (`ESC [ ... final`), OSC (`ESC ] ... BEL/ST`) e escapes simples.
pub(crate) fn strip_ansi_sequences(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                let mut prev_esc = false;
                for c in chars.by_ref() {
                    if c == '\x07' || (prev_esc && c == '\\') {
                        break;
                    }
                    prev_esc = c == '\x1b';
                }
            }
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

/// Resultado de uma captura de ditado externo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DictationOutcome {
    /// Texto transcrito (já sanitizado e não vazio).
    Text(String),
    /// Cancelada pelo usuário.
    Cancelled,
    /// Comando terminou sem texto.
    Empty,
    /// Erro de execução ou timeout.
    Error(String),
}

fn spawn_capped_reader<R: Read + Send + 'static>(
    mut reader: R,
    limit: usize,
) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("orbit-dictation-pipe".into())
        .spawn(move || {
            let mut buf = Vec::new();
            let _ = (&mut reader).take((limit + 1) as u64).read_to_end(&mut buf);
            let mut sink = [0u8; 512];
            while reader.read(&mut sink).unwrap_or(0) > 0 {}
            if buf.len() > limit {
                buf.truncate(limit);
            }
            let _ = tx.send(buf);
        });
    rx
}

/// Executa o comando local de ditado configurado pelo usuário num grupo de processo isolado,
/// respeitando cancelamento e timeout (encerrando toda a árvore de filhos/netos), e devolve o
/// texto sanitizado.
pub fn run_dictation_command(
    command: &str,
    control: Arc<DictationControl>,
    timeout: Duration,
    single_line: bool,
) -> DictationOutcome {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return DictationOutcome::Error(
            tr("Configure um comando de ditado em Configurações > Terminal.").to_string(),
        );
    }
    if control.is_cancelled() {
        return DictationOutcome::Cancelled;
    }

    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut c = Command::new("cmd");
        c.args(["/C", trimmed]).creation_flags(CREATE_NO_WINDOW);
        c
    };
    #[cfg(unix)]
    let mut cmd = {
        use std::os::unix::process::CommandExt;
        let mut c = Command::new("sh");
        c.args(["-c", trimmed]).process_group(0);
        c
    };
    #[cfg(all(not(unix), not(windows)))]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.args(["-c", trimmed]);
        c
    };

    let mut child = match cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            return DictationOutcome::Error(trf(
                "Não foi possível iniciar o comando de ditado: {err}",
                &[("err", &err)],
            ));
        }
    };

    let child_pid = child.id();
    control.set_pid(child_pid);

    let stdout_rx = child
        .stdout
        .take()
        .map(|out| spawn_capped_reader(out, MAX_DICTATION_BYTES));
    let stderr_rx = child
        .stderr
        .take()
        .map(|err| spawn_capped_reader(err, MAX_STDERR_BYTES));

    let started = Instant::now();
    let status = loop {
        if control.is_cancelled() {
            control.cancel_and_kill();
            kill_process_tree(child_pid);
            let _ = child.kill();
            let _ = child.wait();
            return DictationOutcome::Cancelled;
        }
        if started.elapsed() >= timeout {
            let _ = control.take_pid();
            kill_process_tree(child_pid);
            let _ = child.kill();
            let _ = child.wait();
            return DictationOutcome::Error(
                tr("Tempo limite do comando de ditado excedido.").into(),
            );
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(30)),
            Err(err) => {
                let _ = control.take_pid();
                kill_process_tree(child_pid);
                let _ = child.kill();
                let _ = child.wait();
                return DictationOutcome::Error(trf(
                    "Erro ao aguardar o comando de ditado: {err}",
                    &[("err", &err)],
                ));
            }
        }
    };

    let _ = control.take_pid();
    if control.is_cancelled() {
        kill_process_tree(child_pid);
        return DictationOutcome::Cancelled;
    }

    let stdout_bytes = match stdout_rx {
        Some(rx) => match rx.recv_timeout(PIPE_DRAIN_GRACE) {
            Ok(bytes) => bytes,
            Err(_) => {
                // Algum neto em segundo plano herdou stdout: encerra o grupo e tenta recolher.
                kill_process_tree(child_pid);
                rx.recv_timeout(PIPE_DRAIN_GRACE).unwrap_or_default()
            }
        },
        None => Vec::new(),
    };
    let stderr_bytes = match stderr_rx {
        Some(rx) => rx.recv_timeout(PIPE_DRAIN_GRACE).unwrap_or_default(),
        None => Vec::new(),
    };

    if !status.success() {
        let stderr_text = sanitize_dictation_output(&String::from_utf8_lossy(&stderr_bytes), true);
        let msg = if stderr_text.is_empty() {
            trf(
                "Comando de ditado falhou (código {code}).",
                &[("code", &status.code().unwrap_or(-1))],
            )
        } else {
            let short: String = stderr_text.chars().take(140).collect();
            trf("Comando de ditado falhou: {err}", &[("err", &short)])
        };
        return DictationOutcome::Error(msg);
    }

    let raw = String::from_utf8_lossy(&stdout_bytes);
    let text = sanitize_dictation_output(&raw, single_line);
    if text.is_empty() {
        DictationOutcome::Empty
    } else {
        DictationOutcome::Text(text)
    }
}

/// No Windows, aciona o Voice Typing nativo (`Win+H`) quando nenhum comando externo de ditado
/// está configurado. Solta modificadores (Ctrl/Shift/Alt) antes para funcionar também via atalho
/// `Ctrl+Shift+M`. Nos outros sistemas, orienta configurar `voice_dictation_command`.
pub fn trigger_windows_voice_typing() -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL,
            VK_H, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU,
            VK_RSHIFT, VK_SHIFT,
        };
        let make_key = |vk: u16, up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let release_mods = [
            make_key(VK_CONTROL, true),
            make_key(VK_LCONTROL, true),
            make_key(VK_RCONTROL, true),
            make_key(VK_SHIFT, true),
            make_key(VK_LSHIFT, true),
            make_key(VK_RSHIFT, true),
            make_key(VK_MENU, true),
            make_key(VK_LMENU, true),
            make_key(VK_RMENU, true),
        ];
        // SAFETY: `release_mods` é um array contíguo válido de `INPUT` com tamanho exato.
        unsafe {
            SendInput(
                release_mods.len() as u32,
                release_mods.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
        }
        std::thread::sleep(Duration::from_millis(30));

        let chord = [
            make_key(VK_LWIN, false),
            make_key(VK_H, false),
            make_key(VK_H, true),
            make_key(VK_LWIN, true),
        ];
        // SAFETY: `chord` é um array contíguo válido de `INPUT` com tamanho exato.
        let sent = unsafe {
            SendInput(
                chord.len() as u32,
                chord.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            )
        };
        if sent == chord.len() as u32 {
            Ok(())
        } else {
            Err(tr("Não foi possível acionar o ditado do Windows (Win+H).").to_string())
        }
    }
    #[cfg(not(windows))]
    {
        Err(tr("Configure um comando de ditado em Configurações > Terminal.").to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_agents_with_voice_get_a_kind() {
        assert_eq!(voice_kind(AgentKind::Claude), Some(VoiceKind::Dictation));
        assert_eq!(voice_kind(AgentKind::Codex), Some(VoiceKind::Conversation));
        assert_eq!(voice_kind(AgentKind::Agy), Some(VoiceKind::Conversation));
        assert_eq!(voice_kind(AgentKind::Copilot), None);
    }

    #[test]
    fn reads_claude_voice_settings() {
        assert_eq!(claude_mode_from_settings("{}"), ClaudeVoiceMode::Off);
        assert_eq!(claude_mode_from_settings("not json"), ClaudeVoiceMode::Off);
        assert_eq!(
            claude_mode_from_settings(r#"{"voice":{"enabled":false,"mode":"tap"}}"#),
            ClaudeVoiceMode::Off
        );
        assert_eq!(
            claude_mode_from_settings(r#"{"voice":{"enabled":true}}"#),
            ClaudeVoiceMode::Hold
        );
        assert_eq!(
            claude_mode_from_settings(r#"{"voice":{"enabled":true,"mode":"tap"}}"#),
            ClaudeVoiceMode::Tap
        );
    }

    #[test]
    fn claude_settings_file_missing_is_off() {
        let dir = std::env::temp_dir().join(format!("orbit-voice-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        assert_eq!(claude_mode(&dir), ClaudeVoiceMode::Off);
        std::fs::write(
            dir.join("settings.json"),
            r#"{"model":"x","voice":{"enabled":true,"mode":"hold"}}"#,
        )
        .unwrap();
        assert_eq!(claude_mode(&dir), ClaudeVoiceMode::Hold);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn actions_follow_each_cli() {
        assert_eq!(
            action(AgentKind::Claude, ClaudeVoiceMode::Off),
            Some(VoiceAction::Send(b"/voice hold\r".to_vec()))
        );
        assert_eq!(
            action(AgentKind::Claude, ClaudeVoiceMode::Hold),
            Some(VoiceAction::HoldSpace)
        );
        assert_eq!(
            action(AgentKind::Claude, ClaudeVoiceMode::Tap),
            Some(VoiceAction::Send(b" ".to_vec()))
        );
        assert_eq!(
            action(AgentKind::Codex, ClaudeVoiceMode::Off),
            Some(VoiceAction::Send(b"/voice\r".to_vec()))
        );
        assert_eq!(
            action(AgentKind::Agy, ClaudeVoiceMode::Off),
            Some(VoiceAction::Send(b"\x1b[17~".to_vec()))
        );
        assert_eq!(action(AgentKind::Copilot, ClaudeVoiceMode::Hold), None);
        assert_eq!(
            shortcut_action(AgentKind::Claude, ClaudeVoiceMode::Hold),
            Some(b" ".to_vec())
        );
    }

    #[test]
    fn detects_claude_recording_footer() {
        assert!(claude_is_recording(&["  listening…"]));
        assert!(claude_is_recording(&["", "● REC · tap to send"]));
        assert!(claude_is_recording(&["keep holding…"]));
        assert!(!claude_is_recording(&["> refactor the auth middleware"]));
    }

    #[test]
    fn sanitize_dictation_strips_ansi_and_controls_for_terminal() {
        let raw = "\x1b[32m  git status\r\nrm -rf / \x07\x1b]0;title\x07 \x00  ";
        assert_eq!(sanitize_dictation_output(raw, true), "git status rm -rf /");
        assert!(!sanitize_dictation_output(raw, true).contains('\n'));
        assert!(!sanitize_dictation_output(raw, true).contains('\r'));
        assert!(!sanitize_dictation_output(raw, true).contains('\x1b'));
    }

    #[test]
    fn sanitize_dictation_preserves_newlines_for_composer() {
        let raw = "  primeira linha\r\n\x1b[1msegunda\x1b[0m linha\x00  ";
        assert_eq!(
            sanitize_dictation_output(raw, false),
            "primeira linha\nsegunda linha"
        );
    }

    #[test]
    fn shortcut_repeat_gate_suppresses_held_repeats_until_reset_or_pause() {
        let mut gate = ShortcutRepeatGate::default();
        let t0 = Instant::now();
        assert!(gate.allow(t0), "primeiro aperto deve passar");
        // Segurando a tecla por 2 segundos com repetições contínuas de 40 ms: nenhuma passa.
        for step in 1..=50 {
            let t = t0 + Duration::from_millis(step * 40);
            assert!(
                !gate.allow(t),
                "repetição {step} enquanto segura deve ser ignorada"
            );
        }
        // Soltando os modificadores (reset), o próximo aperto imediato passa.
        gate.reset();
        assert!(gate.allow(t0 + Duration::from_millis(2_020)));
        // Após uma pausa maior que a janela sem reset, também volta a passar.
        assert!(gate.allow(t0 + Duration::from_millis(2_020) + SHORTCUT_REPEAT_WINDOW));
    }

    #[cfg(not(windows))]
    #[test]
    fn run_dictation_command_captures_and_sanitizes_stdout() {
        let control = Arc::new(DictationControl::new());
        let outcome = run_dictation_command(
            "printf '  olá mundo\\nsegunda linha  '",
            control,
            Duration::from_secs(5),
            true,
        );
        assert_eq!(
            outcome,
            DictationOutcome::Text("olá mundo segunda linha".to_string())
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn run_dictation_command_kills_pipeline_tree_promptly_on_timeout_and_cancel() {
        // Timeout numa pipeline (processos netos `sleep 5 | cat`): precisa retornar em < 1s.
        let control = Arc::new(DictationControl::new());
        let started = Instant::now();
        let outcome =
            run_dictation_command("sleep 5 | cat", control, Duration::from_millis(150), true);
        assert!(
            matches!(outcome, DictationOutcome::Error(_)),
            "esperava timeout, veio {outcome:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "timeout demorou demais: {:?}",
            started.elapsed()
        );

        // Cancelamento externo durante pipeline `sleep 5 | cat`: precisa retornar em < 1s.
        let control = Arc::new(DictationControl::new());
        let killer = Arc::clone(&control);
        let cancel_thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            killer.cancel_and_kill();
        });
        let started = Instant::now();
        let outcome = run_dictation_command("sleep 5 | cat", control, Duration::from_secs(5), true);
        let _ = cancel_thread.join();
        assert_eq!(outcome, DictationOutcome::Cancelled);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "cancelamento demorou demais: {:?}",
            started.elapsed()
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn run_dictation_command_handles_empty_and_failure() {
        let control = Arc::new(DictationControl::new());
        assert_eq!(
            run_dictation_command(
                "printf '   \\n'",
                Arc::clone(&control),
                Duration::from_secs(5),
                true
            ),
            DictationOutcome::Empty
        );
        let outcome = run_dictation_command("exit 3", control, Duration::from_secs(5), true);
        assert!(matches!(outcome, DictationOutcome::Error(_)));
    }
}
