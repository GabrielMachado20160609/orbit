//! Ciclo de vida dos terminais e agentes do Orbit, sem interface.
//!
//! [`SessionHost`] e dono dos PTYs: abre shells e agentes a partir de um [`ShellSpec`] ou
//! [`AgentSpec`], escreve, redimensiona, fecha e recolhe os eventos de saida. O emulador de
//! terminal e o tratamento de cada [`PtyEvent`] continuam com quem usa o host (o app desktop
//! hoje, o `orbit-server` depois). Este crate nao depende de Iced nem de tokio.

pub mod activity;
pub mod approvals;
pub mod flow_node;
pub mod flow_process;
pub mod flow_runner;
pub mod flow_text;
pub mod flow_view;
pub mod flow_worktree;
pub mod notices;
pub mod queue;
pub mod remote;
pub mod remote_input;
pub mod sizes;
pub mod spec;
pub mod uploads;

use std::collections::HashMap;

use orbit_core::{AgentKind, SessionId};
use orbit_pty::{LocalPtySession, PtyError, PtyEvent};

pub use spec::{
    builtin_agent_spec, custom_agent_spec, shell_spec, AgentSpec, BuiltinAgentLaunch, ShellSpec,
};

/// O que roda em uma sessao do host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostedKind {
    /// Shell do usuario (com integracao de blocos quando suportada).
    Shell,
    /// Agente embutido (Claude Code, Codex, Antigravity, GitHub Copilot, OpenCode, Qwen Code).
    Agent(AgentKind),
    /// Agente personalizado cadastrado em Configuracoes > Agentes.
    CustomAgent { id: String },
}

struct HostedSession {
    pty: LocalPtySession,
    kind: HostedKind,
}

/// Dono dos PTYs vivos, indexados pela sessao.
#[derive(Default)]
pub struct SessionHost {
    sessions: HashMap<SessionId, HostedSession>,
}

impl SessionHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// Abre um shell para `id`. Se ja havia um PTY nessa sessao, ele e fechado antes.
    pub fn spawn_shell(
        &mut self,
        id: SessionId,
        spec: ShellSpec,
    ) -> Result<&LocalPtySession, PtyError> {
        let (config, waker) = spec.into_parts();
        let pty = LocalPtySession::spawn_with_waker(config, waker)?;
        Ok(self.insert(id, pty, HostedKind::Shell))
    }

    /// Abre um agente (embutido ou personalizado) para `id`.
    pub fn spawn_agent(
        &mut self,
        id: SessionId,
        spec: AgentSpec,
    ) -> Result<&LocalPtySession, PtyError> {
        let kind = spec.kind.clone();
        let (config, waker) = spec.into_parts();
        let pty = LocalPtySession::spawn_with_waker(config, waker)?;
        Ok(self.insert(id, pty, kind))
    }

    fn insert(
        &mut self,
        id: SessionId,
        pty: LocalPtySession,
        kind: HostedKind,
    ) -> &LocalPtySession {
        if let Some(old) = self.sessions.remove(&id) {
            old.pty.close();
        }
        &self
            .sessions
            .entry(id)
            .or_insert(HostedSession { pty, kind })
            .pty
    }

    /// Escreve no PTY de `id`. `None` quando a sessao nao tem PTY vivo.
    pub fn write(&self, id: SessionId, bytes: &[u8]) -> Option<Result<(), PtyError>> {
        self.get(id).map(|pty| pty.write_bytes(bytes))
    }

    /// Redimensiona o PTY de `id`. `None` quando a sessao nao tem PTY vivo.
    pub fn resize(&self, id: SessionId, cols: u16, rows: u16) -> Option<Result<(), PtyError>> {
        self.get(id).map(|pty| pty.resize(cols, rows))
    }

    /// Encerra o processo de `id` e esquece a sessao. Devolve se havia PTY.
    pub fn close(&mut self, id: SessionId) -> bool {
        match self.sessions.remove(&id) {
            Some(session) => {
                session.pty.close();
                true
            }
            None => false,
        }
    }

    /// Encerra todos os processos (saida do app) sem esquecer as sessoes.
    pub fn close_all(&self) {
        for session in self.sessions.values() {
            session.pty.close();
        }
    }

    pub fn contains(&self, id: SessionId) -> bool {
        self.sessions.contains_key(&id)
    }

    pub fn ids(&self) -> Vec<SessionId> {
        self.sessions.keys().copied().collect()
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// PTY vivo de `id`, para operacoes pontuais (interromper, pasta atual, pid).
    pub fn get(&self, id: SessionId) -> Option<&LocalPtySession> {
        self.sessions.get(&id).map(|s| &s.pty)
    }

    /// Tipo da sessao `id`.
    pub fn kind(&self, id: SessionId) -> Option<&HostedKind> {
        self.sessions.get(&id).map(|s| &s.kind)
    }

    /// Todas as sessoes vivas com o PTY.
    pub fn iter(&self) -> impl Iterator<Item = (SessionId, &LocalPtySession)> {
        self.sessions.iter().map(|(id, s)| (*id, &s.pty))
    }

    /// Recolhe os eventos pendentes de todas as sessoes; so devolve as que tinham algum.
    pub fn drain(&self) -> Vec<(SessionId, Vec<PtyEvent>)> {
        self.sessions
            .iter()
            .filter_map(|(id, s)| {
                let events = s.pty.drain_events();
                (!events.is_empty()).then_some((*id, events))
            })
            .collect()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    fn sh_spec() -> ShellSpec {
        shell_spec(PathBuf::from("/tmp"), Some("/bin/sh"), Vec::new(), (80, 24))
            .with_shell_integration(false)
    }

    fn wait_for_output(host: &SessionHost, id: SessionId, needle: &str) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            for (sid, events) in host.drain() {
                assert_eq!(sid, id);
                for ev in events {
                    if let PtyEvent::Output(chunk, _) = ev {
                        seen.extend_from_slice(&chunk);
                    }
                }
            }
            // Uma linha que termina em `ok` fora o eco do comando (`echo ok`); o `sh` pode
            // imprimir o prompt (`$ `) antes da resposta na mesma linha.
            let text = String::from_utf8_lossy(&seen);
            if text
                .lines()
                .map(|l| l.trim_end_matches('\r'))
                .any(|l| l.ends_with(needle) && !l.contains("echo"))
            {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn shell_echo_resize_close() {
        let mut host = SessionHost::new();
        let id = SessionId::new_v4();
        host.spawn_shell(id, sh_spec()).expect("abre /bin/sh");
        assert!(host.contains(id));
        assert_eq!(host.ids(), vec![id]);
        assert_eq!(host.kind(id), Some(&HostedKind::Shell));

        assert!(host.write(id, b"echo ok\n").expect("sessao viva").is_ok());
        assert!(wait_for_output(&host, id, "ok"), "esperava `ok` no drain()");

        assert!(host.resize(id, 100, 30).expect("sessao viva").is_ok());

        assert!(host.close(id));
        assert!(!host.contains(id));
        assert!(host.is_empty());
        assert!(!host.close(id));
        assert!(host.write(id, b"x").is_none());
        assert!(host.resize(id, 10, 10).is_none());
        assert!(host.drain().is_empty());
    }

    #[test]
    fn respawn_replaces_previous_pty() {
        let mut host = SessionHost::new();
        let id = SessionId::new_v4();
        host.spawn_shell(id, sh_spec()).expect("abre /bin/sh");
        let spec = custom_agent_spec(
            "custom-1",
            PathBuf::from("/bin/sh"),
            Vec::new(),
            PathBuf::from("/tmp"),
            Vec::new(),
            (80, 24),
        );
        host.spawn_agent(id, spec).expect("abre agente");
        assert_eq!(host.len(), 1);
        assert_eq!(
            host.kind(id),
            Some(&HostedKind::CustomAgent {
                id: "custom-1".to_string()
            })
        );
        host.close_all();
        assert!(host.close(id));
    }
}
