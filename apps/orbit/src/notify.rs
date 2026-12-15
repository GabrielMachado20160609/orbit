//! Notificacoes nativas do SO: comando longo terminou / agente mudou de estado.
//!
//! A decisao (limiar, config, cooldown) e o texto sao funcoes puras e testaveis; a entrega
//! roda numa thread propria e nunca bloqueia o event loop.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use orbit_core::{AgentStatus, SessionId};

use crate::i18n::{tr, trf};

/// Duracao minima (inclusive) para notificar o fim de um comando.
pub const LONG_COMMAND_THRESHOLD: Duration = Duration::from_secs(10);
/// Intervalo minimo entre notificacoes da mesma sessao.
pub const COOLDOWN: Duration = Duration::from_secs(3);
const COMMAND_MAX_CHARS: usize = 60;
/// Mesmo texto de `OSC 9`/`OSC 777` dentro desta janela e descartado.
pub const TERMINAL_DEDUP_WINDOW: Duration = Duration::from_secs(5);
/// Intervalo minimo entre avisos de `OSC 9`/`OSC 777` com textos diferentes na mesma sessao.
pub const TERMINAL_MIN_INTERVAL: Duration = Duration::from_secs(1);

/// Conteudo pronto para entrega.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub body: String,
}

/// Decide e deduplica notificacoes; guarda o ultimo estado de agente e o cooldown por sessao.
#[derive(Debug, Default)]
pub struct Notifier {
    last_sent: HashMap<SessionId, Instant>,
    agent_prev: HashMap<SessionId, AgentStatus>,
    /// Ultimo aviso pedido pelo programa (`OSC 9`/`OSC 777`): texto e quando saiu.
    terminal_last: HashMap<SessionId, (String, Instant)>,
}

impl Notifier {
    fn cooldown_ok(&mut self, sid: SessionId, now: Instant) -> bool {
        if let Some(prev) = self.last_sent.get(&sid) {
            if now.saturating_duration_since(*prev) < COOLDOWN {
                return false;
            }
        }
        self.last_sent.insert(sid, now);
        true
    }

    /// Comando em bloco terminou. `None` quando nao deve notificar.
    pub fn command_finished(
        &mut self,
        enabled: bool,
        sid: SessionId,
        command: &str,
        duration: Duration,
        exit_code: Option<i32>,
        now: Instant,
    ) -> Option<Notification> {
        if !enabled || duration < LONG_COMMAND_THRESHOLD {
            return None;
        }
        if !self.cooldown_ok(sid, now) {
            return None;
        }
        Some(command_notification(command, duration, exit_code))
    }

    /// Observa o status atual de um agente. Notifica so nas transicoes para
    /// WaitingInput e Exited; a primeira observacao apenas registra o estado.
    /// `new_wait` e falso quando a espera so voltou por redesenho da tela, sem nada pedido
    /// desde o ultimo aviso; nesse caso nao ha aviso.
    pub fn agent_status(
        &mut self,
        enabled: bool,
        sid: SessionId,
        status: AgentStatus,
        new_wait: bool,
        tab_title: &str,
        now: Instant,
    ) -> Option<Notification> {
        let prev = self.agent_prev.insert(sid, status)?;
        if !enabled || prev == status {
            return None;
        }
        let title = match (prev, status) {
            (AgentStatus::Running | AgentStatus::Idle, AgentStatus::WaitingInput) if new_wait => {
                tr("Agente aguarda você")
            }
            (AgentStatus::Running | AgentStatus::WaitingInput, AgentStatus::Exited) => {
                tr("Agente encerrado")
            }
            _ => return None,
        };
        if !self.cooldown_ok(sid, now) {
            return None;
        }
        Some(Notification {
            title: title.to_string(),
            body: tab_title.to_string(),
        })
    }

    /// Aviso pedido pelo programa via `OSC 9` ou `OSC 777;notify`. So sai quando a aba nao esta
    /// em vista (`in_view` falso); o mesmo texto em menos de 5 s e textos diferentes em menos
    /// de 1 s sao descartados.
    pub fn terminal_message(
        &mut self,
        sid: SessionId,
        title: Option<&str>,
        body: &str,
        tab_title: &str,
        in_view: bool,
        now: Instant,
    ) -> Option<Notification> {
        if in_view {
            return None;
        }
        let key = format!("{}\u{1f}{body}", title.unwrap_or_default());
        if let Some((last, at)) = self.terminal_last.get(&sid) {
            let elapsed = now.saturating_duration_since(*at);
            if elapsed < TERMINAL_MIN_INTERVAL || (*last == key && elapsed < TERMINAL_DEDUP_WINDOW)
            {
                return None;
            }
        }
        self.terminal_last.insert(sid, (key, now));
        Some(terminal_notification(title, body, tab_title))
    }

    /// Esquece uma sessao fechada.
    pub fn forget(&mut self, sid: SessionId) {
        self.last_sent.remove(&sid);
        self.agent_prev.remove(&sid);
        self.terminal_last.remove(&sid);
    }
}

/// Texto da notificacao de comando longo (primeira linha, truncada).
pub fn command_notification(
    command: &str,
    duration: Duration,
    exit_code: Option<i32>,
) -> Notification {
    let first = command.lines().next().unwrap_or("").trim();
    let mut shown: String = first.chars().take(COMMAND_MAX_CHARS).collect();
    if first.chars().count() > COMMAND_MAX_CHARS {
        shown.push('…');
    }
    let title = match exit_code {
        Some(code) if code != 0 => trf("Comando falhou (código {code})", &[("code", &code)]),
        _ => tr("Comando concluído").to_string(),
    };
    Notification {
        title,
        body: format!("{shown} · {}", format_duration(duration)),
    }
}

/// Texto do aviso de `OSC 9`/`OSC 777`: o titulo do programa (ou o nome da aba) e o corpo,
/// sempre com o nome da aba para saber de onde veio.
pub fn terminal_notification(title: Option<&str>, body: &str, tab_title: &str) -> Notification {
    match title {
        Some(title) => Notification {
            title: title.to_string(),
            body: if body.is_empty() {
                tab_title.to_string()
            } else {
                format!("{body} · {tab_title}")
            },
        },
        None => Notification {
            title: tab_title.to_string(),
            body: body.to_string(),
        },
    }
}

fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    if secs >= 3600 {
        format!("{} h {} min", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{} min {} s", secs / 60, secs % 60)
    } else {
        format!("{secs} s")
    }
}

/// Notificacao de exemplo do botao "Testar notificacao".
pub fn sample() -> Notification {
    Notification {
        title: "Orbit".to_string(),
        body: tr("Notificações funcionando.").to_string(),
    }
}

/// Entrega fora da UI. Falhas sao silenciosas; nada de rede. No-op em testes.
pub fn deliver(n: Notification) {
    #[cfg(not(test))]
    {
        let _ = std::thread::Builder::new()
            .name("orbit-notify".into())
            .spawn(move || deliver_blocking(&n));
    }
    #[cfg(test)]
    drop(n);
}

#[cfg(all(unix, not(test)))]
fn deliver_blocking(n: &Notification) {
    // Sem notify-send no PATH o spawn falha e nada acontece.
    let _ = std::process::Command::new("notify-send")
        .args(["-a", "Orbit", "--", &n.title, &n.body])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(all(windows, not(test)))]
fn deliver_blocking(n: &Notification) {
    use std::os::windows::process::CommandExt;
    // Texto vai por variavel de ambiente: nada e interpolado no script.
    const SCRIPT: &str = r#"[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
$t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02)
$x = $t.GetElementsByTagName('text')
$x.Item(0).AppendChild($t.CreateTextNode($env:ORBIT_NOTIFY_TITLE)) | Out-Null
$x.Item(1).AppendChild($t.CreateTextNode($env:ORBIT_NOTIFY_BODY)) | Out-Null
$toast = [Windows.UI.Notifications.ToastNotification]::new($t)
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe').Show($toast)"#;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            SCRIPT,
        ])
        .env("ORBIT_NOTIFY_TITLE", &n.title)
        .env("ORBIT_NOTIFY_BODY", &n.body)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(all(not(unix), not(windows), not(test)))]
fn deliver_blocking(_n: &Notification) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn sid() -> SessionId {
        SessionId::new_v4()
    }

    #[test]
    fn terminal_message_only_when_tab_is_not_in_view() {
        let mut n = Notifier::default();
        let s = sid();
        let t = Instant::now();
        assert!(n
            .terminal_message(s, Some("Teste"), "ok", "bash", true, t)
            .is_none());
        let got = n
            .terminal_message(s, Some("Teste"), "ok", "bash", false, t)
            .expect("aba em segundo plano notifica");
        assert_eq!(got.title, "Teste");
        assert_eq!(got.body, "ok · bash");
    }

    #[test]
    fn terminal_message_dedups_same_text_for_five_seconds() {
        let mut n = Notifier::default();
        let s = sid();
        let t = Instant::now();
        assert!(n
            .terminal_message(s, None, "pronto", "build", false, t)
            .is_some());
        assert!(n
            .terminal_message(
                s,
                None,
                "pronto",
                "build",
                false,
                t + Duration::from_secs(3)
            )
            .is_none());
        assert!(n
            .terminal_message(
                s,
                None,
                "pronto",
                "build",
                false,
                t + Duration::from_millis(4_999)
            )
            .is_none());
        assert!(n
            .terminal_message(
                s,
                None,
                "pronto",
                "build",
                false,
                t + Duration::from_secs(5)
            )
            .is_some());
        // Other sessions keep their own window.
        assert!(n
            .terminal_message(sid(), None, "pronto", "build", false, t)
            .is_some());
    }

    #[test]
    fn terminal_message_rate_limits_different_texts() {
        let mut n = Notifier::default();
        let s = sid();
        let t = Instant::now();
        assert!(n.terminal_message(s, None, "um", "x", false, t).is_some());
        assert!(n
            .terminal_message(s, None, "dois", "x", false, t + Duration::from_millis(500))
            .is_none());
        assert!(n
            .terminal_message(s, None, "tres", "x", false, t + Duration::from_secs(1))
            .is_some());
        // A shared title does not make different bodies equal.
        assert!(n
            .terminal_message(
                s,
                Some("CI"),
                "tres",
                "x",
                false,
                t + Duration::from_secs(2)
            )
            .is_some());
    }

    #[test]
    fn terminal_notification_names_the_tab() {
        let plain = terminal_notification(None, "build finished", "cargo: orbit");
        assert_eq!(plain.title, "cargo: orbit");
        assert_eq!(plain.body, "build finished");
        let titled = terminal_notification(Some("Deploy"), "", "ssh: prod");
        assert_eq!(titled.title, "Deploy");
        assert_eq!(titled.body, "ssh: prod");
    }

    #[test]
    fn threshold_is_inclusive_at_ten_seconds() {
        let mut n = Notifier::default();
        let s = sid();
        let t = Instant::now();
        assert!(n
            .command_finished(true, s, "make", Duration::from_millis(9_900), Some(0), t)
            .is_none());
        assert!(n
            .command_finished(true, s, "make", Duration::from_secs(10), Some(0), t)
            .is_some());
    }

    #[test]
    fn failure_changes_text() {
        let ok = command_notification("make", Duration::from_secs(12), Some(0));
        let bad = command_notification("make", Duration::from_secs(12), Some(2));
        assert_eq!(ok.title, "Comando concluído");
        assert_eq!(bad.title, "Comando falhou (código 2)");
        assert!(bad.body.contains("12 s"));
    }

    #[test]
    fn command_is_first_line_and_truncated() {
        let long = format!("{}\nsegunda", "a".repeat(80));
        let n = command_notification(&long, Duration::from_secs(75), None);
        assert!(!n.body.contains("segunda"));
        assert!(n.body.starts_with(&"a".repeat(60)));
        assert!(n.body.contains('…'));
        assert!(n.body.contains("1 min 15 s"));
    }

    #[test]
    fn disabled_config_never_notifies() {
        let mut n = Notifier::default();
        let s = sid();
        let t = Instant::now();
        assert!(n
            .command_finished(false, s, "x", Duration::from_secs(60), Some(0), t)
            .is_none());
        n.agent_status(false, s, AgentStatus::Running, true, "Claude", t);
        assert!(n
            .agent_status(false, s, AgentStatus::WaitingInput, true, "Claude", t)
            .is_none());
    }

    #[test]
    fn cooldown_blocks_repeats_per_session() {
        let mut n = Notifier::default();
        let s = sid();
        let t = Instant::now();
        let d = Duration::from_secs(20);
        assert!(n.command_finished(true, s, "a", d, Some(0), t).is_some());
        assert!(n
            .command_finished(true, s, "b", d, Some(0), t + Duration::from_secs(1))
            .is_none());
        assert!(n
            .command_finished(true, s, "c", d, Some(0), t + Duration::from_secs(4))
            .is_some());
        assert!(n
            .command_finished(true, sid(), "d", d, Some(0), t)
            .is_some());
    }

    #[test]
    fn running_to_waiting_notifies_once() {
        let mut n = Notifier::default();
        let s = sid();
        let t = Instant::now();
        assert!(n
            .agent_status(true, s, AgentStatus::Running, true, "Claude", t)
            .is_none());
        let got = n
            .agent_status(true, s, AgentStatus::WaitingInput, true, "Claude", t)
            .expect("transicao notifica");
        assert_eq!(got.title, "Agente aguarda você");
        assert_eq!(got.body, "Claude");
        assert!(n
            .agent_status(
                true,
                s,
                AgentStatus::WaitingInput,
                true,
                "Claude",
                t + Duration::from_secs(1)
            )
            .is_none());
    }

    #[test]
    fn waiting_to_exited_notifies_and_boot_does_not() {
        let mut n = Notifier::default();
        let s = sid();
        let t = Instant::now();
        assert!(n
            .agent_status(true, s, AgentStatus::WaitingInput, true, "Codex", t)
            .is_none());
        let got = n
            .agent_status(
                true,
                s,
                AgentStatus::Exited,
                true,
                "Codex",
                t + Duration::from_secs(5),
            )
            .expect("encerrou");
        assert_eq!(got.title, "Agente encerrado");
        assert!(n
            .agent_status(
                true,
                s,
                AgentStatus::Exited,
                true,
                "Codex",
                t + Duration::from_secs(9)
            )
            .is_none());
    }

    #[test]
    fn wait_back_from_a_redraw_does_not_notify() {
        let mut n = Notifier::default();
        let s = sid();
        let t = Instant::now();
        n.agent_status(true, s, AgentStatus::Running, true, "Claude", t);
        assert!(n
            .agent_status(true, s, AgentStatus::WaitingInput, true, "Claude", t)
            .is_some());
        // Redesenhos sem nada pedido: Idle/Running -> WaitingInput repetido, bem depois do cooldown.
        for i in 1..6u64 {
            let later = t + Duration::from_secs(i * 10);
            n.agent_status(true, s, AgentStatus::Running, false, "Claude", later);
            assert!(n
                .agent_status(true, s, AgentStatus::WaitingInput, false, "Claude", later)
                .is_none());
        }
    }

    #[test]
    fn idle_to_exited_does_not_notify() {
        let mut n = Notifier::default();
        let s = sid();
        let t = Instant::now();
        n.agent_status(true, s, AgentStatus::Idle, true, "x", t);
        assert!(n
            .agent_status(true, s, AgentStatus::Exited, true, "x", t)
            .is_none());
    }
}
