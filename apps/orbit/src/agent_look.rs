//! Estado de um agente como as telas mostram.
//!
//! `AgentStatus::WaitingInput` junta duas coisas bem diferentes para quem acompanha vários
//! agentes: o que só anda com uma resposta sua e o que terminou e está livre. Aqui elas se
//! separam: o primeiro chama atenção (amarelo, pulsando), o segundo só avisa (verde, parado) até
//! a aba ser vista.

use iced::Color;
use orbit_core::{AgentStateMachine, AgentStatus, WaitReason};

use crate::i18n::tr;
use crate::theme::ThemeTokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentLook {
    /// Só anda com você: pediu permissão, perguntou, ou parou sem dizer por quê.
    NeedsYou,
    /// Terminou o pedido. `seen`: o aviso já foi dispensado.
    Finished {
        seen: bool,
    },
    Running,
    Idle,
    Exited,
}

impl From<&AgentStateMachine> for AgentLook {
    fn from(agent: &AgentStateMachine) -> Self {
        match agent.status() {
            AgentStatus::WaitingInput if agent.wait_reason() == WaitReason::Finished => {
                Self::Finished {
                    seen: !agent.has_pending_notification(),
                }
            }
            AgentStatus::WaitingInput => Self::NeedsYou,
            AgentStatus::Running => Self::Running,
            AgentStatus::Idle => Self::Idle,
            AgentStatus::Exited => Self::Exited,
        }
    }
}

impl AgentLook {
    pub fn needs_you(self) -> bool {
        self == Self::NeedsYou
    }

    /// Nothing going on and nothing new to see.
    pub fn is_quiet(self) -> bool {
        matches!(
            self,
            Self::Finished { seen: true } | Self::Idle | Self::Exited
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => tr("Aguardando você"),
            Self::Finished { .. } => tr("Terminou"),
            Self::Running => tr("Rodando"),
            Self::Idle => tr("Ocioso"),
            Self::Exited => tr("Encerrado"),
        }
    }

    pub fn color(self, tokens: &ThemeTokens) -> Color {
        match self {
            Self::NeedsYou => tokens.warning,
            Self::Finished { seen: false } => tokens.success,
            Self::Running => tokens.accent,
            Self::Finished { seen: true } | Self::Idle | Self::Exited => tokens.text_muted,
        }
    }

    /// Ordem nas listas e entre os painéis de uma aba dividida: quem precisa de você primeiro.
    pub fn rank(self) -> u8 {
        match self {
            Self::NeedsYou => 0,
            Self::Finished { seen: false } => 1,
            Self::Running => 2,
            Self::Finished { seen: true } => 3,
            Self::Idle => 4,
            Self::Exited => 5,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};
    use orbit_core::AgentKind;

    #[test]
    fn finished_is_told_apart_from_needing_you() {
        let now = Utc::now();
        let mut agent = AgentStateMachine::new(AgentKind::Claude, now);
        agent.on_prompt(now);
        assert_eq!(AgentLook::from(&agent), AgentLook::Running);
        agent.on_ask(WaitReason::Permission, now);
        assert!(AgentLook::from(&agent).needs_you());

        agent.on_prompt(now + Duration::seconds(1));
        agent.on_finished(now + Duration::seconds(2));
        assert_eq!(AgentLook::from(&agent), AgentLook::Finished { seen: false });
        // Dispensar o cartão já conta como visto; abrir a aba deixa o agente ocioso.
        agent.dismiss_notification();
        let seen = AgentLook::from(&agent);
        assert_eq!(seen, AgentLook::Finished { seen: true });
        assert!(!seen.needs_you());
        agent.on_focus();
        assert_eq!(AgentLook::from(&agent), AgentLook::Idle);
        assert!(AgentLook::NeedsYou.rank() < AgentLook::Finished { seen: false }.rank());
        assert!(AgentLook::Running.rank() < seen.rank());
    }
}
