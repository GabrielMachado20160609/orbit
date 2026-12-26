//! Montagem (pura) do que cada sessao precisa para abrir: pasta, programa, argumentos,
//! variaveis de ambiente e tamanho inicial. O app desktop e o `orbit-server` montam igual.

use std::path::{Path, PathBuf};

use orbit_core::agent_options::{self, AgentRunOptions, ClaudeDefaults};
use orbit_core::agent_resume::{self, LaunchMode};
use orbit_core::{AgentKind, SessionId};
use orbit_pty::{PtyWaker, ShellConfig};

use crate::HostedKind;

/// Como abrir um shell.
#[derive(Clone)]
pub struct ShellSpec {
    pub cwd: PathBuf,
    /// Shell escolhido nas Configuracoes; `None` (ou vazio) usa o padrao do sistema.
    pub shell: Option<String>,
    /// Injeta a integracao de blocos (OSC 133) quando o shell suporta.
    pub shell_integration: bool,
    pub env: Vec<(String, String)>,
    /// `(colunas, linhas)` iniciais.
    pub size: (u16, u16),
    pub waker: Option<PtyWaker>,
}

impl ShellSpec {
    pub fn with_waker(mut self, waker: PtyWaker) -> Self {
        self.waker = Some(waker);
        self
    }

    pub fn with_shell_integration(mut self, enabled: bool) -> Self {
        self.shell_integration = enabled;
        self
    }

    /// Configuracao do PTY e waker, na mesma ordem que o app usava antes do `orbit-host`.
    pub fn into_parts(self) -> (ShellConfig, Option<PtyWaker>) {
        let config = ShellConfig::for_cwd_with_shell(self.cwd, self.shell.as_deref())
            .with_size(self.size.0, self.size.1)
            .with_shell_integration(self.shell_integration)
            .with_extra_env(self.env);
        (config, self.waker)
    }
}

/// Como abrir um agente (embutido ou personalizado). Nunca recebe integracao de shell.
#[derive(Clone)]
pub struct AgentSpec {
    pub kind: HostedKind,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub size: (u16, u16),
    pub waker: Option<PtyWaker>,
}

impl AgentSpec {
    pub fn with_waker(mut self, waker: PtyWaker) -> Self {
        self.waker = Some(waker);
        self
    }

    pub fn into_parts(self) -> (ShellConfig, Option<PtyWaker>) {
        let config = ShellConfig::for_agent_with_args(self.program, self.args, self.cwd)
            .with_size(self.size.0, self.size.1)
            .with_extra_env(self.env);
        (config, self.waker)
    }
}

/// Shell na pasta `cwd`. `env` sao as variaveis da sessao (perfis de ambiente).
pub fn shell_spec(
    cwd: PathBuf,
    shell: Option<&str>,
    env: Vec<(String, String)>,
    size: (u16, u16),
) -> ShellSpec {
    ShellSpec {
        cwd,
        shell: shell.map(str::to_string),
        shell_integration: true,
        env,
        size,
        waker: None,
    }
}

/// Tudo o que entra na linha de comando de um agente embutido.
pub struct BuiltinAgentLaunch<'a> {
    pub session_id: SessionId,
    pub kind: AgentKind,
    pub mode: LaunchMode,
    /// Conversa da CLI a retomar, quando não é o próprio id da aba.
    pub conversation: Option<&'a str>,
    pub binary_path: PathBuf,
    pub cwd: PathBuf,
    /// Modelo e esforco escolhidos para a aba (`None` quando a sessao nao existe mais).
    pub options: Option<&'a AgentRunOptions>,
    pub claude_defaults: &'a ClaudeDefaults,
    /// Argumentos da linha de status (Claude Code e Antigravity) e dos hooks (Claude Code e
    /// GitHub Copilot), montados pelo app.
    pub status_line_args: Vec<String>,
    /// Cofres de notas ligados ao projeto e o resumo deles para conversa nova.
    pub vaults: &'a [PathBuf],
    pub vault_context: Option<&'a str>,
    /// Variaveis da sessao (perfis de ambiente).
    pub session_env: Vec<(String, String)>,
    /// `PATH` atual do processo, para incluir a pasta do agente achado fora dele.
    pub current_path: Option<&'a str>,
    pub size: (u16, u16),
}

/// Argumentos e ambiente de um agente embutido: resume, modelo/esforco, padroes do Claude,
/// linha de status, cofres e a pasta do binario no `PATH` (fora do Windows).
pub fn builtin_agent_spec(launch: BuiltinAgentLaunch<'_>) -> AgentSpec {
    let kind = launch.kind;
    let mut args = agent_resume::launch_args(
        kind,
        launch.session_id,
        launch.mode,
        launch.conversation,
        &launch.session_env,
    );
    if let Some(options) = launch.options {
        args.extend(agent_options::option_args(kind, options));
        if kind == AgentKind::Claude {
            args.extend(agent_options::claude_default_args(
                launch.claude_defaults,
                options,
            ));
        }
    }
    args.extend(launch.status_line_args);
    if !launch.vaults.is_empty() {
        args.extend(agent_resume::vault_launch_args(
            kind,
            launch.vaults,
            launch.vault_context,
            launch.mode,
        ));
    }

    let mut env = launch.session_env;
    env.extend(agent_resume::vault_env(launch.vaults));
    // Agente achado fora do PATH (app aberto pelo menu do sistema no Linux): a pasta dele
    // entra no PATH da sessao, para o CLI achar o `node` instalado junto (npm, nvm).
    if let Some(path) = agent_dir_path(&launch.binary_path, launch.current_path, cfg!(windows)) {
        env.push(("PATH".to_string(), path));
    }

    AgentSpec {
        kind: HostedKind::Agent(kind),
        program: launch.binary_path.to_string_lossy().into_owned(),
        args,
        cwd: launch.cwd,
        env,
        size: launch.size,
        waker: None,
    }
}

fn agent_dir_path(binary: &Path, current_path: Option<&str>, windows: bool) -> Option<String> {
    if windows {
        return None;
    }
    let dir = binary.parent()?;
    orbit_core::path_with_agent_dir(current_path, dir, false)
}

/// Agente personalizado `id` (comando cadastrado pelo usuario). A conversa sempre comeca do
/// zero: o Orbit nao conhece a CLI.
pub fn custom_agent_spec(
    id: &str,
    program: PathBuf,
    args: Vec<String>,
    cwd: PathBuf,
    env: Vec<(String, String)>,
    size: (u16, u16),
) -> AgentSpec {
    AgentSpec {
        kind: HostedKind::CustomAgent { id: id.to_string() },
        program: program.to_string_lossy().into_owned(),
        args,
        cwd,
        env,
        size,
        waker: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Vec<(String, String)> {
        vec![("ORBIT_TEST".to_string(), "1".to_string())]
    }

    fn launch<'a>(
        kind: AgentKind,
        options: Option<&'a AgentRunOptions>,
        defaults: &'a ClaudeDefaults,
        vaults: &'a [PathBuf],
    ) -> BuiltinAgentLaunch<'a> {
        BuiltinAgentLaunch {
            session_id: SessionId::nil(),
            kind,
            mode: LaunchMode::New,
            conversation: None,
            binary_path: PathBuf::from("/opt/agents/bin/agent"),
            cwd: PathBuf::from("/work"),
            options,
            claude_defaults: defaults,
            status_line_args: Vec::new(),
            vaults,
            vault_context: Some("notas"),
            session_env: env(),
            current_path: Some("/usr/bin"),
            size: (100, 40),
        }
    }

    #[test]
    fn shell_spec_keeps_folder_shell_env_and_size() {
        let spec = shell_spec(PathBuf::from("/work"), Some("/bin/zsh"), env(), (90, 30));
        assert_eq!(spec.cwd, PathBuf::from("/work"));
        assert_eq!(spec.shell.as_deref(), Some("/bin/zsh"));
        assert!(spec.shell_integration);
        assert!(spec.waker.is_none());
        let (config, waker) = spec.into_parts();
        assert!(waker.is_none());
        assert_eq!(config.program, "/bin/zsh");
        assert_eq!(config.cwd, PathBuf::from("/work"));
        assert_eq!((config.cols, config.rows), (90, 30));
        assert!(config.shell_integration);
        assert_eq!(config.extra_env, env());
    }

    #[test]
    fn shell_spec_clamps_tiny_size_like_shell_config() {
        let (config, _) = shell_spec(PathBuf::from("/"), None, Vec::new(), (0, 0)).into_parts();
        assert_eq!((config.cols, config.rows), (2, 1));
    }

    #[test]
    fn waker_travels_with_the_spec() {
        let waker: PtyWaker = std::sync::Arc::new(|| {});
        let (_, w) = shell_spec(PathBuf::from("/"), None, Vec::new(), (80, 24))
            .with_waker(waker)
            .into_parts();
        assert!(w.is_some());
    }

    #[test]
    fn builtin_agent_codex_gets_env_and_agent_dir_in_path() {
        let defaults = ClaudeDefaults::default();
        let spec = builtin_agent_spec(launch(AgentKind::Codex, None, &defaults, &[]));
        assert_eq!(spec.kind, HostedKind::Agent(AgentKind::Codex));
        assert_eq!(spec.program, "/opt/agents/bin/agent");
        assert!(spec.args.is_empty());
        assert_eq!(spec.cwd, PathBuf::from("/work"));
        assert_eq!(spec.size, (100, 40));
        assert_eq!(spec.env[0], env()[0]);
        if cfg!(windows) {
            assert_eq!(spec.env.len(), 1);
        } else {
            let path = spec.env.iter().find(|(k, _)| k == "PATH").map(|(_, v)| v);
            let expected = orbit_core::path_with_agent_dir(
                Some("/usr/bin"),
                Path::new("/opt/agents/bin"),
                false,
            );
            assert_eq!(path.cloned(), expected);
        }
        let (config, _) = spec.into_parts();
        assert!(!config.shell_integration);
    }

    #[test]
    fn builtin_agent_claude_args_follow_app_order() {
        let defaults = ClaudeDefaults::default();
        let options = AgentRunOptions::default();
        let vaults = vec![PathBuf::from("/vault")];
        let mut l = launch(AgentKind::Claude, Some(&options), &defaults, &vaults);
        l.status_line_args = vec!["--status".to_string()];
        let spec = builtin_agent_spec(l);

        let mut expected = agent_resume::launch_args(
            AgentKind::Claude,
            SessionId::nil(),
            LaunchMode::New,
            None,
            &[],
        );
        expected.extend(agent_options::option_args(AgentKind::Claude, &options));
        expected.extend(agent_options::claude_default_args(&defaults, &options));
        expected.push("--status".to_string());
        expected.extend(agent_resume::vault_launch_args(
            AgentKind::Claude,
            &vaults,
            Some("notas"),
            LaunchMode::New,
        ));
        assert_eq!(spec.args, expected);
        assert!(spec.args.iter().any(|a| a == "--add-dir"));
        assert!(spec
            .env
            .iter()
            .any(|(k, v)| k == "ORBIT_PROJECT_VAULTS" && v.contains("vault")));
    }

    #[test]
    fn builtin_agent_without_session_skips_option_args() {
        let defaults = ClaudeDefaults {
            skip_permissions: true,
            ..ClaudeDefaults::default()
        };
        let spec = builtin_agent_spec(launch(AgentKind::Claude, None, &defaults, &[]));
        assert!(!spec
            .args
            .iter()
            .any(|a| a == "--dangerously-skip-permissions"));
    }

    #[test]
    fn custom_agent_spec_keeps_command() {
        let spec = custom_agent_spec(
            "meu",
            PathBuf::from("/usr/local/bin/aider"),
            vec!["--yes".to_string()],
            PathBuf::from("/work"),
            env(),
            (80, 24),
        );
        assert_eq!(
            spec.kind,
            HostedKind::CustomAgent {
                id: "meu".to_string()
            }
        );
        assert_eq!(spec.program, "/usr/local/bin/aider");
        assert_eq!(spec.args, vec!["--yes".to_string()]);
        assert_eq!(spec.env, env());
    }
}
