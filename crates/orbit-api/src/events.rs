//! Avisos do app para quem espera algo num terminal (`wait_for`, `run_command`) e para o
//! canal `GET /v1/events`. Publicar sem ninguém ouvindo não custa nada.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock, PoisonError};

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// Saiu texto novo no terminal (sem o texto: leia com `read_terminal`).
    Output {
        terminal: String,
    },
    /// O shell mostrou o prompt e aceita um comando.
    PromptReady {
        terminal: String,
    },
    CommandFinished {
        terminal: String,
        command_id: String,
        command: String,
        exit_code: Option<i32>,
        duration_ms: i64,
    },
    /// O terminal pede senha, login ou confirmação.
    InputRequested {
        terminal: String,
        kind: String,
    },
    AgentStatus {
        terminal: String,
        status: String,
    },
    TerminalClosed {
        terminal: String,
    },
}

impl Event {
    pub fn terminal(&self) -> &str {
        match self {
            Self::Output { terminal }
            | Self::PromptReady { terminal }
            | Self::CommandFinished { terminal, .. }
            | Self::InputRequested { terminal, .. }
            | Self::AgentStatus { terminal, .. }
            | Self::TerminalClosed { terminal } => terminal,
        }
    }
}

struct Subscriber {
    /// `None` ouve todos os terminais.
    terminal: Option<String>,
    tx: Sender<Event>,
}

#[derive(Default)]
pub struct EventBus {
    subscribers: Mutex<Vec<Subscriber>>,
}

impl EventBus {
    pub fn subscribe(&self, terminal: Option<&str>) -> Receiver<Event> {
        let (tx, rx) = channel();
        self.lock().push(Subscriber {
            terminal: terminal.map(str::to_string),
            tx,
        });
        rx
    }

    pub fn has_subscribers(&self) -> bool {
        !self.lock().is_empty()
    }

    pub fn publish(&self, event: Event) {
        self.lock().retain(|sub| {
            if sub
                .terminal
                .as_deref()
                .is_some_and(|t| t != event.terminal())
            {
                return true;
            }
            sub.tx.send(event.clone()).is_ok()
        });
    }

    /// Solta quem ouvia (a API foi desligada).
    pub fn clear(&self) {
        self.lock().clear();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Subscriber>> {
        self.subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Barramento único do processo: a interface publica, o servidor assina.
pub fn bus() -> &'static EventBus {
    static BUS: OnceLock<EventBus> = OnceLock::new();
    BUS.get_or_init(EventBus::default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscribers_get_only_their_terminal_and_leave_when_dropped() {
        let bus = EventBus::default();
        assert!(!bus.has_subscribers());
        let one = bus.subscribe(Some("a"));
        let all = bus.subscribe(None);
        let out = |t: &str| Event::Output {
            terminal: t.to_string(),
        };
        bus.publish(out("b"));
        bus.publish(out("a"));
        assert_eq!(one.try_iter().collect::<Vec<_>>(), [out("a")]);
        assert_eq!(all.try_iter().count(), 2);
        drop(all);
        bus.publish(out("a"));
        drop(one);
        bus.publish(out("a"));
        assert!(!bus.has_subscribers());
    }
}
