//! Voz nas abas de agente.
//!
//! O Orbit não grava nem transcreve áudio: ele aciona o recurso de voz que a própria CLI oferece,
//! digitando o comando ou a tecla que ela espera. O microfone e a transcrição ficam com o agente.
//!
//! - Claude Code: `/voice` liga o ditado (a fala vira texto no prompt; a resposta é em texto).
//!   No modo `hold`, segurar Espaço grava; no modo `tap`, um toque começa e outro envia.
//! - Codex CLI: `/voice` liga e desliga a conversa de voz (ele responde falando).
//! - Antigravity (`agy`): F6 liga e desliga o modo de voz (conversa); F5 é o ditado.
//! - Gemini CLI: sem voz embutida.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use orbit_core::AgentKind;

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
        AgentKind::Gemini => None,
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
        AgentKind::Gemini => None,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_agents_with_voice_get_a_kind() {
        assert_eq!(voice_kind(AgentKind::Claude), Some(VoiceKind::Dictation));
        assert_eq!(voice_kind(AgentKind::Codex), Some(VoiceKind::Conversation));
        assert_eq!(voice_kind(AgentKind::Agy), Some(VoiceKind::Conversation));
        assert_eq!(voice_kind(AgentKind::Gemini), None);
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
        assert_eq!(action(AgentKind::Gemini, ClaudeVoiceMode::Hold), None);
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
}
