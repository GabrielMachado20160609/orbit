//! API local e MCP: o que cada ferramenta de [`orbit_api::catalog`] faz no app.
//!
//! O servidor ([`orbit_api::server`]) roda em threads próprias e entrega um [`Call`] por vez à
//! interface; aqui ele vira as mesmas ações dos botões. Git, arquivos, notas e busca voltam
//! como trabalho para a thread do pedido, para a janela não parar.
//!
//! Regras que valem para tudo: só escreve com "Controle total"; não tira a tela da pessoa do
//! lugar sem `focus`; não digita num pedido de senha; não encerra o que está rodando sem
//! `force`; não expõe valores do cofre.

use std::collections::VecDeque;

use orbit_api::events::{bus, Event as ApiEvent};
use orbit_api::server::{Call, ReplyBody, Server};
use orbit_api::{catalog, discovery, keys, Access, ApiError, ApiResult};
use orbit_core::BlockStatus;
use serde_json::{json, Value};

use iced::widget::column;

use super::*;

mod work;

/// Últimas ações guardadas para mostrar nas Configurações.
const MAX_ACTIVITY: usize = 30;
const SHOWN_ACTIVITY: usize = 8;
/// Tempo para um shell novo mostrar que tem integração (OSC 133).
const PROMPT_GRACE: StdDuration = StdDuration::from_secs(12);
const MAX_COMMAND_BYTES: usize = 4000;
const MAX_INPUT_BYTES: usize = 64 * 1024;
const DEFAULT_OUTPUT_CHARS: usize = 20_000;
const MAX_OUTPUT_CHARS: usize = 400_000;

#[derive(Debug, Clone)]
pub enum ApiMsg {
    /// O servidor subiu nesta porta, ou não conseguiu.
    Started(Result<u16, String>),
    Call(Call),
    SetAccess(Access),
    CopyClaudeCode,
    CopyClaudeDesktop,
    OpenSettings,
}

/// Uma linha de "Atividade recente".
struct Activity {
    at: DateTime<chrono::Local>,
    client: String,
    tool: String,
    target: String,
    ok: bool,
    times: usize,
}

#[derive(Default)]
pub(super) struct ApiState {
    /// Valores do cofre postos em terminais desde que o app abriu (nunca saem pela API).
    secrets: Vec<String>,
    /// Quando cada terminal abriu nesta execução.
    opened: HashMap<SessionId, Instant>,
    /// Shells que já mostraram um prompt com integração.
    integrated: HashSet<SessionId>,
    /// Última entrada enviada pela API a cada terminal.
    last_input: HashMap<SessionId, Instant>,
    agent_seen: HashMap<SessionId, AgentStatus>,
    activity: VecDeque<Activity>,
    port: Option<u16>,
    error: Option<String>,
}

impl ApiState {
    pub(super) fn opened(&mut self, sid: SessionId) {
        self.opened.insert(sid, Instant::now());
        self.integrated.remove(&sid);
    }

    pub(super) fn prompt_seen(&mut self, sid: SessionId) {
        self.integrated.insert(sid);
    }

    pub(super) fn input_sent(&mut self, sid: SessionId) {
        self.last_input.insert(sid, Instant::now());
    }

    pub(super) fn forget(&mut self, sid: SessionId) {
        self.opened.remove(&sid);
        self.integrated.remove(&sid);
        self.last_input.remove(&sid);
        self.agent_seen.remove(&sid);
    }

    fn record(&mut self, client: &str, tool: &str, target: String, ok: bool) {
        if let Some(last) = self.activity.front_mut() {
            if last.client == client && last.tool == tool && last.target == target && last.ok == ok
            {
                last.at = chrono::Local::now();
                last.times += 1;
                return;
            }
        }
        self.activity.push_front(Activity {
            at: chrono::Local::now(),
            client: client.to_string(),
            tool: tool.to_string(),
            target,
            ok,
            times: 1,
        });
        self.activity.truncate(MAX_ACTIVITY);
    }
}

/// Liga o servidor enquanto a assinatura existir; desligar a opção fecha a porta na hora.
pub(super) fn subscription(config_dir: PathBuf) -> Subscription<ApiMsg> {
    Subscription::run_with_id(
        "orbit-api",
        iced::stream::channel(64, move |mut output| async move {
            let (tx, mut rx) = mpsc::unbounded::<Call>();
            let dispatch = Arc::new(move |call: Call| tx.unbounded_send(call).is_ok());
            let version = env!("CARGO_PKG_VERSION");
            // Vive até o fim desta tarefa: soltar `server` desliga.
            let server = match Server::start(&config_dir, version, dispatch) {
                Ok(server) => server,
                Err(err) => {
                    let _ = output.send(ApiMsg::Started(Err(err.to_string()))).await;
                    return;
                }
            };
            let _ = output.send(ApiMsg::Started(Ok(server.port()))).await;
            while let Some(call) = rx.next().await {
                let _ = output.send(ApiMsg::Call(call)).await;
            }
        }),
    )
}

/// `orbit mcp [--read-only]`: servidor MCP por stdin/stdout, sem abrir janela.
/// `None` quando a linha de comando não pede isso.
pub fn run_mcp_from_args(args: &[String]) -> Option<std::io::Result<()>> {
    if args.get(1).map(String::as_str) != Some("mcp") {
        return None;
    }
    let client = orbit_api::client::Client {
        config_dir: orbit_core::resolve_config_dir(),
        read_only: args.iter().any(|a| a == "--read-only"),
    };
    let server = orbit_api::mcp::McpServer::new(client, env!("CARGO_PKG_VERSION"));
    Some(orbit_api::mcp::serve(
        server,
        std::io::stdin().lock(),
        std::io::stdout(),
    ))
}

/// Resposta de uma ferramenta e o que a interface ainda tem de fazer.
type Outcome = Result<(ReplyBody, Task<Message>), ApiError>;

fn done(value: Value) -> Outcome {
    Ok((ReplyBody::Done(Ok(value)), Task::none()))
}

fn done_with(value: Value, task: Task<Message>) -> Outcome {
    Ok((ReplyBody::Done(Ok(value)), task))
}

fn work(job: impl FnOnce() -> ApiResult + Send + 'static) -> Outcome {
    Ok((ReplyBody::Work(Box::new(job)), Task::none()))
}

/// Argumentos de uma chamada, com erros que o modelo entende.
#[derive(Clone, Copy)]
struct Args<'a>(&'a Value);

impl<'a> Args<'a> {
    fn text(self, name: &str) -> Option<&'a str> {
        self.0
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn need(self, name: &str) -> Result<&'a str, ApiError> {
        self.text(name)
            .ok_or_else(|| ApiError::invalid(format!("Missing '{name}'.")))
    }

    fn flag(self, name: &str) -> bool {
        self.0.get(name).and_then(Value::as_bool).unwrap_or(false)
    }

    fn number(self, name: &str, default: usize, min: usize, max: usize) -> usize {
        self.0
            .get(name)
            .and_then(Value::as_f64)
            .map_or(default, |n| n.max(0.0) as usize)
            .clamp(min, max)
    }

    /// Número inteiro, sem arredondar o que não for.
    fn whole(self, name: &str) -> Option<u64> {
        self.0.get(name).and_then(Value::as_u64)
    }

    fn list(self, name: &str) -> Result<Vec<&'a str>, ApiError> {
        match self.0.get(name) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(items)) => items
                .iter()
                .map(|v| {
                    v.as_str()
                        .ok_or_else(|| ApiError::invalid(format!("'{name}' takes only texts.")))
                })
                .collect(),
            Some(_) => Err(ApiError::invalid(format!("'{name}' must be a list."))),
        }
    }

    /// Lado de uma divisão: à direita (padrão) ou embaixo.
    fn axis(self) -> pane_grid::Axis {
        match self.text("direction") {
            Some("down") => pane_grid::Axis::Horizontal,
            _ => pane_grid::Axis::Vertical,
        }
    }
}

/// Id curto mostrado para fora; aceito de volta por prefixo.
pub(super) fn short_id(id: uuid::Uuid) -> String {
    id.simple().to_string()[..8].to_string()
}

/// Acha `raw` (id inteiro ou começo dele, com 4 caracteres ou mais) entre `ids`.
fn match_id(ids: impl Iterator<Item = uuid::Uuid>, raw: &str) -> Result<uuid::Uuid, bool> {
    let wanted = raw.trim().replace('-', "").to_ascii_lowercase();
    if wanted.len() < 4 {
        return Err(false);
    }
    let mut found = ids.filter(|id| id.simple().to_string().starts_with(&wanted));
    match (found.next(), found.next()) {
        (Some(id), None) => Ok(id),
        (None, _) => Err(false),
        // Mais de um: ambíguo.
        (Some(_), Some(_)) => Err(true),
    }
}

/// As últimas `max` letras de `text`, a partir de um começo de linha quando der.
fn tail(text: &str, max: usize) -> (String, bool) {
    let count = text.chars().count();
    if count <= max {
        return (text.to_string(), false);
    }
    let start = text
        .char_indices()
        .nth(count - max)
        .map_or(0, |(idx, _)| idx);
    let cut = &text[start..];
    let cut = match cut.find('\n') {
        Some(nl) if nl + 1 < cut.len() => &cut[nl + 1..],
        _ => cut,
    };
    (cut.to_string(), true)
}

fn last_lines(text: &str, lines: usize) -> String {
    let text = text.trim_end();
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// Pedido a um agente, sem caracteres que apertariam tecla por conta própria.
fn clean_prompt(text: &str) -> Result<String, ApiError> {
    if text.len() > MAX_INPUT_BYTES {
        return Err(ApiError::invalid("The prompt is larger than 64 KB."));
    }
    Ok(text
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect())
}

/// Um comando de uma linha, sem nada que aperte tecla por conta própria.
fn check_command(command: &str) -> Result<(), ApiError> {
    if command.chars().any(char::is_control) {
        return Err(ApiError::invalid(
            "The command must be one line without control characters. Join steps with && or ;, or write a script file.",
        ));
    }
    if command.len() > MAX_COMMAND_BYTES {
        return Err(ApiError::invalid(
            "The command is too long. Put it in a script file.",
        ));
    }
    Ok(())
}

/// Por que o agente espera, quando ele mesmo contou.
fn wait_reason_id(reason: orbit_core::WaitReason) -> Option<&'static str> {
    use orbit_core::WaitReason;
    match reason {
        WaitReason::Quiet => None,
        WaitReason::Permission => Some("permission"),
        WaitReason::Question => Some("answer"),
        WaitReason::Plan => Some("plan_approval"),
        WaitReason::Finished => Some("next_task"),
    }
}

fn agent_status_id(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Running => "working",
        AgentStatus::WaitingInput => "waiting",
        AgentStatus::Idle => "idle",
        AgentStatus::Exited => "exited",
    }
}

fn credential_id(kind: orbit_core::credential_prompt::CredentialPromptKind) -> &'static str {
    use orbit_core::credential_prompt::CredentialPromptKind as K;
    match kind {
        K::Password => "password",
        K::Passphrase => "passphrase",
        K::Login => "login",
        K::Confirmation => "confirmation",
    }
}

fn block_json(block: &CommandBlock) -> Value {
    let status = match block.status {
        BlockStatus::Pending | BlockStatus::Running => "running",
        BlockStatus::Succeeded => "succeeded",
        BlockStatus::Failed(_) => "failed",
    };
    json!({
        "command_id": short_id(block.id),
        "command": block.command,
        "status": status,
        "exit_code": block.exit_code,
        "duration_ms": block.duration_at(Utc::now()).num_milliseconds(),
        "folder": block.cwd,
        "started_at": block.started_at.to_rfc3339(),
    })
}

/// Mensagem do protocolo remoto como resultado de ferramenta: os mesmos dados que o celular
/// recebe, sem o que só serve para desenhar.
fn remote_value(message: RemoteMessage) -> ApiResult {
    match message {
        RemoteMessage::Error { message, .. } => return Err(ApiError::failed(message)),
        RemoteMessage::GitOpResult {
            ok: false,
            message,
            secret_warning,
            ..
        } => {
            return Err(if secret_warning {
                ApiError::new(
                    "possible_secret",
                    format!("{message}. Not committed: the person has to review it in Orbit's Git area."),
                )
            } else {
                ApiError::failed(message)
            });
        }
        _ => {}
    }
    if let RemoteMessage::GitDiffResult {
        path,
        lines,
        additions,
        deletions,
        truncated,
        binary,
        ..
    } = message
    {
        let mut diff = String::new();
        for line in lines {
            diff.push_str(match line.kind.as_str() {
                "added" => "+",
                "removed" => "-",
                "context" => " ",
                _ => "",
            });
            diff.push_str(&line.text);
            diff.push('\n');
        }
        return Ok(json!({
            "path": path, "additions": additions, "deletions": deletions,
            "truncated": truncated, "binary": binary, "diff": diff,
        }));
    }
    let mut value =
        serde_json::to_value(message).map_err(|err| ApiError::failed(err.to_string()))?;
    if let Some(map) = value.as_object_mut() {
        map.remove("type");
        map.remove("workspace_id");
        map.remove("max_lanes");
        if let Some(commits) = map.get_mut("commits").and_then(Value::as_array_mut) {
            for commit in commits.iter_mut().filter_map(Value::as_object_mut) {
                for drawing in ["lane", "color", "width", "edges"] {
                    commit.remove(drawing);
                }
            }
        }
    }
    Ok(value)
}

/// Junta as respostas de uma operação: a primeira falha vence; o resto vira um objeto só.
fn remote_values(messages: Vec<RemoteMessage>) -> ApiResult {
    let mut out = serde_json::Map::new();
    for message in messages {
        let key = match &message {
            RemoteMessage::GitStatusResult { .. } => Some("status"),
            RemoteMessage::GitLogResult { .. }
            | RemoteMessage::GitRefsResult { .. }
            | RemoteMessage::NotesList { .. } => continue,
            _ => None,
        };
        let value = remote_value(message)?;
        match (key, value) {
            (Some(key), value) => {
                out.insert(key.to_string(), value);
            }
            (None, Value::Object(map)) => out.extend(map),
            (None, _) => {}
        }
    }
    Ok(Value::Object(out))
}

/// Comandos da paleta que ficam só com a pessoa: compartilham a tela, mudam segredos, ligam o
/// microfone ou abrem uma janela do sistema que ninguém está olhando.
fn command_is_personal(command: &Command) -> bool {
    matches!(
        command,
        Command::ShareTabByLink
            | Command::ToggleHideSecrets
            | Command::ActivateEnvProfile { .. }
            | Command::AgentVoice
            | Command::AgentDictateAgy
            | Command::MicrophoneSettings
            | Command::OpenFileDialog
            | Command::ThemeFromImage
            | Command::SaveScrollback
            | Command::FileAction(_)
    )
}

/// Id estável de um comando da paleta: o nome interno, com os parâmetros.
fn command_id(command: &Command) -> String {
    format!("{command:?}")
}

/// Aspas para colar o caminho num shell do sistema.
fn quote_path(path: &str) -> String {
    if cfg!(windows) {
        format!("\"{path}\"")
    } else if path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c))
    {
        path.to_string()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// Comando que liga o Claude Code a este Orbit.
fn claude_code_command(exe: &str) -> String {
    format!("claude mcp add --scope user orbit {} mcp", quote_path(exe))
}

/// Trecho do `claude_desktop_config.json`.
fn claude_desktop_config(exe: &str) -> String {
    let config = json!({ "mcpServers": { "orbit": { "command": exe, "args": ["mcp"] } } });
    serde_json::to_string_pretty(&config).unwrap_or_default()
}

impl OrbitApp {
    /// A API pode ligar: pedida nas Configurações e sem privilégio de administrador.
    pub(super) fn api_enabled(&self) -> bool {
        self.config.api_access != Access::Off && !crate::elevation::elevated()
    }

    /// Guarda os segredos dos perfis em uso para nunca saírem numa leitura de terminal.
    pub(super) fn api_remember_secrets(&mut self) {
        for profile in &self.config.environment.profiles {
            let Some(env) = self.resolved_env.get(&profile.name) else {
                continue;
            };
            for var in profile.vars.iter().filter(|v| v.secret) {
                if let Some((_, value)) = env.iter().find(|(key, _)| *key == var.key) {
                    if !self.api.secrets.contains(value) {
                        self.api.secrets.push(value.clone());
                    }
                }
            }
        }
    }

    pub(super) fn handle_api(&mut self, msg: ApiMsg) -> Task<Message> {
        match msg {
            ApiMsg::Started(Ok(port)) => {
                self.api.port = Some(port);
                self.api.error = None;
            }
            ApiMsg::Started(Err(err)) => {
                self.api.port = None;
                self.api.error = Some(err);
            }
            ApiMsg::SetAccess(access) => {
                if self.config.api_access != access {
                    self.config.api_access = access;
                    if access == Access::Off {
                        self.api.port = None;
                        self.api.error = None;
                    }
                    self.persist_config();
                }
            }
            ApiMsg::CopyClaudeCode => return self.api_copy(claude_code_command),
            ApiMsg::CopyClaudeDesktop => return self.api_copy(claude_desktop_config),
            ApiMsg::OpenSettings => {
                let task = self.open_settings();
                self.settings_section = SettingsSection::Remote;
                return task;
            }
            ApiMsg::Call(call) => return self.handle_api_call(&call),
        }
        Task::none()
    }

    fn api_copy(&mut self, text: fn(&str) -> String) -> Task<Message> {
        match crate::deep_link::current_launcher() {
            Ok(exe) => {
                self.block_notice = Some(tr("Copiado").to_string());
                iced::clipboard::write(text(&exe.display().to_string()))
            }
            Err(err) => {
                self.block_notice = Some(err);
                Task::none()
            }
        }
    }

    fn handle_api_call(&mut self, call: &Call) -> Task<Message> {
        let limit = if call.read_only {
            Access::Read
        } else {
            Access::Full
        };
        let access = if self.api_enabled() {
            self.config.api_access.min(limit)
        } else {
            Access::Off
        };
        let outcome = if access < catalog::access_needed(&call.tool) {
            Err(if access == Access::Off {
                ApiError::new("unavailable", "Orbit's API is off.")
            } else {
                ApiError::new(
                    "read_only",
                    "This connection can only read. The person can allow more in Orbit: Settings > Remote > Local API and MCP.",
                )
            })
        } else {
            self.api_dispatch(&call.tool, Args(&call.arguments))
        };
        // `terminal_state` é passo interno das esperas, não ação de ninguém.
        if call.tool != "terminal_state" {
            let target = self.api_target(Args(&call.arguments));
            let tool = if call.tool == "send_command" {
                "run_command"
            } else {
                &call.tool
            };
            self.api.record(&call.client, tool, target, outcome.is_ok());
        }
        self.api_remember_secrets();
        let secrets = self.api.secrets.clone();
        match outcome {
            Ok((body, task)) => {
                call.respond(body, secrets);
                task
            }
            Err(err) => {
                call.respond(ReplyBody::Done(Err(err)), secrets);
                Task::none()
            }
        }
    }

    /// Nome do terminal ou grupo tocado, para "Atividade recente".
    fn api_target(&self, args: Args<'_>) -> String {
        if let Some(sid) = args
            .text("terminal")
            .and_then(|raw| self.api_terminal(raw).ok())
        {
            return self.session_tab_title(sid);
        }
        args.text("group")
            .and_then(|raw| self.api_group(Some(raw)).ok())
            .and_then(|id| self.workspaces.iter().find(|w| w.id == id))
            .map(|w| w.name.clone())
            .unwrap_or_default()
    }

    fn api_dispatch(&mut self, tool: &str, args: Args<'_>) -> Outcome {
        match tool {
            "app_status" => done(self.api_status()),
            "list_groups" => self.api_list_groups(args),
            "create_group" => self.api_create_group(args),
            "rename_group" => self.api_rename_group(args),
            "move_group" => self.api_move_group(args),
            "close_group" => self.api_close_group(args),
            "create_terminal" => self.api_create_terminal(args),
            "rename_terminal" => self.api_rename_terminal(args),
            "move_terminal" => self.api_move_terminal(args),
            "arrange_terminals" => self.api_arrange(args),
            "focus" => self.api_focus(args),
            "close_terminal" => self.api_close_terminal(args),
            "terminal_state" => {
                let sid = self.api_terminal(args.need("terminal")?)?;
                done(self.api_terminal_json(sid, "terminal"))
            }
            "send_command" => self.api_send_command(args),
            "send_input" => self.api_send_input(args),
            "read_terminal" => self.api_read_terminal(args),
            "list_commands" => self.api_list_commands(args),
            "read_command" => self.api_read_command(args),
            "list_agents" => done(self.api_list_agents()),
            "start_agent" => self.api_start_agent(args),
            "list_requests" => self.api_list_requests(args),
            "queue_request" => self.api_queue_request(args),
            "remove_request" => self.api_remove_request(args),
            "pause_requests" => self.api_pause_requests(args),
            "list_worktrees" => self.api_list_worktrees(args),
            "create_worktree" => self.api_create_worktree(args),
            "open_pull_request" => self.api_open_pull_request(args),
            "finish_worktree" => self.api_finish_worktree(args),
            "open_file" => self.api_open_file(args),
            "search" => self.api_search(args),
            "orchestrator_status" => self.api_orchestrator_status(args),
            "orchestrator_start" => self.api_orchestrator_start(args),
            "orchestrator_stop" => {
                let active = self.stop_orchestrator();
                done(json!({ "stopped": active }))
            }
            "agent_usage" => {
                let usage = &self.usage_history;
                done(remote_value(orbit_core::remote::agent_usage_message(
                    usage,
                    Utc::now(),
                ))?)
            }
            "list_app_commands" => done(self.api_list_app_commands(args)),
            "run_app_command" => self.api_run_app_command(args),
            "open_url" => self.api_open_url(args),
            "notify" => self.api_notify(args),
            _ => self.api_group_work(tool, args),
        }
    }

    // --- Quem é quem -------------------------------------------------------------------

    fn api_terminal(&self, raw: &str) -> Result<SessionId, ApiError> {
        let ids = self
            .workspaces
            .iter()
            .flat_map(|w| w.sessions.iter().map(|s| s.id));
        match_id(ids, raw).map_err(|ambiguous| {
            ApiError::not_found(if ambiguous {
                format!("More than one terminal id starts with '{raw}'. Use the full id from list_groups.")
            } else {
                format!("No open terminal '{raw}'. Call list_groups for the current ids.")
            })
        })
    }

    /// Grupo por nome ou id; sem nada, o que está na tela.
    fn api_group(&self, raw: Option<&str>) -> Result<WorkspaceId, ApiError> {
        let Some(raw) = raw else {
            return Ok(self.active_workspace);
        };
        let named: Vec<WorkspaceId> = self
            .workspaces
            .iter()
            .filter(|w| w.name.trim().to_lowercase() == raw.trim().to_lowercase())
            .map(|w| w.id)
            .collect();
        if let [id] = named[..] {
            return Ok(id);
        }
        match_id(self.workspaces.iter().map(|w| w.id), raw).map_err(|ambiguous| {
            ApiError::not_found(if ambiguous || named.len() > 1 {
                format!("More than one group matches '{raw}'. Use the id from list_groups.")
            } else {
                format!("No group '{raw}'. Call list_groups for the current ones.")
            })
        })
    }

    fn api_workspace(&self, id: WorkspaceId) -> Result<&Workspace, ApiError> {
        self.workspaces
            .iter()
            .find(|w| w.id == id)
            .ok_or_else(|| ApiError::not_found("The group is gone."))
    }

    fn api_group_of(&self, sid: SessionId) -> Result<WorkspaceId, ApiError> {
        self.workspaces
            .iter()
            .find(|w| w.session(sid).is_some())
            .map(|w| w.id)
            .ok_or_else(|| ApiError::not_found("The terminal is gone."))
    }

    fn api_tab_of(&self, sid: SessionId) -> Option<(WorkspaceId, TabId)> {
        self.workspace_tabs.iter().find_map(|(ws, tabs)| {
            tabs.tabs()
                .iter()
                .find(|t| t.contains_session(sid).is_some())
                .map(|t| (*ws, t.id))
        })
    }

    // --- Retratos ----------------------------------------------------------------------

    fn api_status(&self) -> Value {
        let access = match self.config.api_access {
            Access::Off => "off",
            Access::Read => "read_only",
            Access::Full => "full",
        };
        json!({
            "app": "Orbit",
            "version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "access": access,
            "group": self.active_workspace().map(|w| json!({
                "id": short_id(w.id), "name": w.name, "folder": w.cwd,
            })),
            "terminal": self.active_session_id()
                .filter(|sid| self.session_ref(*sid).is_some())
                .map(short_id),
            "window_focused": self.window_focused && !self.window_hidden,
        })
    }

    /// `ready`: aceita comando. `busy`: rodando um. `starting`: o prompt ainda não veio.
    /// `no_integration`: shell que não avisa o começo e o fim dos comandos.
    fn api_phase(&self, sid: SessionId) -> &'static str {
        let Some(term) = self.terminals.get(&sid).filter(|_| self.host.contains(sid)) else {
            return "ended";
        };
        if self.is_agent_session(sid) {
            "agent"
        } else if term.has_running_block() || term.is_alt_screen() {
            "busy"
        } else if self.api.integrated.contains(&sid) {
            "ready"
        } else if self.api_opening(sid) {
            "starting"
        } else {
            "no_integration"
        }
    }

    fn api_opening(&self, sid: SessionId) -> bool {
        self.api
            .opened
            .get(&sid)
            .is_some_and(|at| at.elapsed() < PROMPT_GRACE)
    }

    /// `id_key` é "id" nas listas e "terminal" nas respostas sobre um terminal.
    fn api_terminal_json(&self, sid: SessionId, id_key: &str) -> Value {
        let phase = self.api_phase(sid);
        let mut out = json!({
            id_key: short_id(sid),
            "title": self.session_display_title(sid, ""),
            "phase": phase,
        });
        if let Some(session) = self.session_ref(sid) {
            out["folder"] = json!(session.cwd);
        }
        if let Some(shell) = self.session_shells.get(&sid) {
            out["shell"] = json!(shell);
        }
        if phase == "busy" {
            let running = self
                .terminals
                .get(&sid)
                .and_then(|t| t.blocks().blocks().last())
                .filter(|b| b.status == BlockStatus::Running);
            out["running"] = json!(running.map(|b| b.command.clone()));
        }
        if phase == "starting" || phase == "no_integration" {
            out["prompt_expected"] = json!(phase == "starting");
        }
        if let Some(tracker) = self.agent_trackers.get(&sid) {
            let session = self.session_ref(sid);
            let name = session
                .and_then(|s| s.agent_kind.map(|k| k.id().to_string()))
                .or_else(|| session.and_then(|s| s.custom_agent.clone()))
                .unwrap_or_else(|| "agent".to_string());
            out["agent"] = json!(name);
            out["agent_status"] = json!(agent_status_id(tracker.status()));
            if let Some(reason) = wait_reason_id(tracker.wait_reason()) {
                out["agent_waits_for"] = json!(reason);
            }
        }
        if let Some(prompt) = self.session_credential_prompt(sid) {
            out["asks_for"] = json!(credential_id(prompt.kind));
        }
        if self.pending_agent_input.contains_key(&sid) {
            // A primeira tarefa ainda espera o agente abrir.
            out["ms_since_api_input"] = json!(0);
        } else if let Some(at) = self.api.last_input.get(&sid) {
            out["ms_since_api_input"] = json!(at.elapsed().as_millis() as u64);
        }
        out
    }

    fn api_list_groups(&self, args: Args<'_>) -> Outcome {
        let only = match args.text("group") {
            Some(raw) => Some(self.api_group(Some(raw))?),
            None => None,
        };
        let groups: Vec<Value> = self
            .workspaces
            .iter()
            .filter(|w| only.is_none_or(|id| id == w.id))
            .map(|w| self.api_group_json(w))
            .collect();
        done(json!({ "groups": groups }))
    }

    fn api_group_json(&self, ws: &Workspace) -> Value {
        let on_screen = ws.id == self.active_workspace;
        let tabs = self.workspace_tabs.get(&ws.id);
        let active = tabs.and_then(TabManager::active_tab).map(|t| t.id);
        let tabs: Vec<Value> = tabs
            .map(TabManager::tabs)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(idx, tab)| {
                let mut out = json!({
                    "position": idx + 1,
                    "title": self.tab_display_title(tab),
                });
                if active == Some(tab.id) {
                    out["selected"] = json!(true);
                }
                if let Some(file) = tab.file_id() {
                    out["file"] = json!(self.file_tab_path(file));
                } else if let Some(kind) = tab.tool_kind() {
                    out["panel"] = json!(format!("{kind:?}").to_lowercase());
                } else {
                    let ids = tab
                        .export_layout()
                        .map(|(ids, _, _)| ids)
                        .unwrap_or_default();
                    out["terminals"] = ids
                        .into_iter()
                        .map(|sid| self.api_terminal_json(sid, "id"))
                        .collect();
                }
                out
            })
            .collect();
        let mut out = json!({
            "id": short_id(ws.id),
            "name": ws.name,
            "folder": ws.cwd,
            "on_screen": on_screen,
            "tabs": tabs,
        });
        if ws.hidden {
            out["hidden"] = json!(true);
        }
        out
    }

    // --- Grupos ------------------------------------------------------------------------

    fn api_folder(raw: &str) -> Result<PathBuf, ApiError> {
        let path = expand_tilde_path(raw);
        if !path.is_absolute() {
            return Err(ApiError::invalid(format!(
                "'{raw}' is not an absolute folder path."
            )));
        }
        if !path.is_dir() {
            return Err(ApiError::not_found(format!("Folder not found: {raw}")));
        }
        Ok(dunce::canonicalize(&path).unwrap_or(path))
    }

    fn api_create_group(&mut self, args: Args<'_>) -> Outcome {
        let path = Self::api_folder(args.need("path")?)?;
        let name = args.text("name").map(str::to_string).unwrap_or_else(|| {
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string())
        });
        let shown = self.active_workspace;
        self.add_workspace_with(name, path);
        let id = self.active_workspace;
        let task = if args.flag("focus") {
            self.update(Message::SelectWorkspace(id))
        } else {
            self.update(Message::SelectWorkspace(shown))
        };
        let group = self.api_group_json(self.api_workspace(id)?);
        done_with(json!({ "group": group }), task)
    }

    fn api_rename_group(&mut self, args: Args<'_>) -> Outcome {
        let id = self.api_group(Some(args.need("group")?))?;
        let name: String = args
            .need("name")?
            .chars()
            .filter(|c| !c.is_control())
            .take(80)
            .collect();
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == id) {
            ws.name.clone_from(&name);
        }
        self.sync_hidden_in_palette();
        self.persist_state();
        done(json!({ "id": short_id(id), "name": name }))
    }

    fn api_move_group(&mut self, args: Args<'_>) -> Outcome {
        let id = self.api_group(Some(args.need("group")?))?;
        let position = args.number("position", 0, 0, self.workspaces.len());
        if position == 0 {
            return Err(ApiError::invalid("'position' starts at 1."));
        }
        if let Some(from) = self.workspaces.iter().position(|w| w.id == id) {
            let ws = self.workspaces.remove(from);
            self.workspaces.insert(position - 1, ws);
        }
        self.persist_state();
        let order: Vec<&str> = self.workspaces.iter().map(|w| w.name.as_str()).collect();
        done(json!({ "order": order }))
    }

    fn api_close_group(&mut self, args: Args<'_>) -> Outcome {
        let id = self.api_group(Some(args.need("group")?))?;
        if self.workspaces.len() <= 1 {
            return Err(ApiError::new(
                "last_group",
                "Orbit keeps at least one group. Create another one first.",
            ));
        }
        let ws = self.api_workspace(id)?;
        let name = ws.name.clone();
        let busy: Vec<String> = ws
            .sessions
            .iter()
            .filter(|s| self.session_activity(s.id).is_some())
            .map(|s| short_id(s.id))
            .collect();
        if !busy.is_empty() && !args.flag("force") {
            return Err(ApiError::new(
                "busy",
                format!(
                    "Something is still running in: {}. Use force only if the person agrees to end it.",
                    busy.join(", ")
                ),
            ));
        }
        let unsaved = self
            .workspace_tabs
            .get(&id)
            .map(TabManager::file_ids)
            .unwrap_or_default()
            .iter()
            .any(|f| self.editors.get(f).is_some_and(EditorDocument::is_dirty));
        if unsaved {
            return Err(ApiError::new(
                "unsaved_file",
                "A file in this group has unsaved changes. The person has to save or close it in Orbit.",
            ));
        }
        self.remove_workspace(id);
        done(json!({ "closed": name }))
    }

    // --- Terminais ---------------------------------------------------------------------

    /// Mostra o terminal na tela, em qualquer grupo.
    fn api_show(&mut self, sid: SessionId) -> Task<Message> {
        let Ok(ws) = self.api_group_of(sid) else {
            return Task::none();
        };
        let group = if ws == self.active_workspace {
            Task::none()
        } else {
            self.update(Message::SelectWorkspace(ws))
        };
        Task::batch([group, self.update(Message::SelectSession(sid))])
    }

    /// Termina de pôr `sid` no lugar: mostra se pediram, ou devolve a aba que estava à vista.
    fn api_settle(
        &mut self,
        sid: SessionId,
        ws: WorkspaceId,
        shown: Option<TabId>,
        focus: bool,
    ) -> Task<Message> {
        let task = if focus {
            self.api_show(sid)
        } else {
            if let (Some(tab), Some(tabs)) = (shown, self.workspace_tabs.get_mut(&ws)) {
                tabs.select_tab(tab);
            }
            Task::none()
        };
        self.sync_terminal_focus();
        self.persist_state();
        task
    }

    fn api_shown_tab(&self, ws: WorkspaceId) -> Option<TabId> {
        self.workspace_tabs
            .get(&ws)
            .and_then(TabManager::active_tab)
            .map(|t| t.id)
    }

    fn api_create_terminal(&mut self, args: Args<'_>) -> Outcome {
        let beside = args
            .text("beside")
            .map(|raw| self.api_terminal(raw))
            .transpose()?;
        let ws = match beside {
            Some(other) => self.api_group_of(other)?,
            None => self.api_group(args.text("group"))?,
        };
        let cwd = match args.text("cwd") {
            Some(raw) => Self::api_folder(raw)?,
            None => self.api_workspace(ws)?.cwd.clone(),
        };
        let shown = self.api_shown_tab(ws);

        self.session_counter += 1;
        let title = format!("Shell {}", self.session_counter);
        let Some(workspace) = self.workspaces.iter_mut().find(|w| w.id == ws) else {
            return Err(ApiError::not_found("The group is gone."));
        };
        let sid = workspace.add_session(title.clone(), SessionKind::Shell);
        if let Some(session) = workspace.session_mut(sid) {
            session.cwd.clone_from(&cwd);
        }
        self.session_display_modes
            .insert(sid, self.default_display_mode);
        self.init_session_runtime(sid, cwd);
        if !self.host.contains(sid) {
            self.cleanup_sessions(&[sid]);
            return Err(ApiError::failed("Could not start a shell in this folder."));
        }
        let tabs = self.workspace_tabs.entry(ws).or_default();
        let split = beside.is_some_and(|other| tabs.split_session(other, args.axis(), sid));
        if !split {
            tabs.open_tab(sid, title);
        }
        if let Some(title) = args.text("title").filter(|_| !split) {
            if let Some(tab) = tabs.active_tab_mut() {
                tab.set_custom_title(title);
            }
        }
        // A hidden project with a new terminal is in use again.
        self.unhide_project(ws);
        let task = self.api_settle(sid, ws, shown, args.flag("focus"));
        let mut out = self.api_terminal_json(sid, "terminal");
        out["group"] = json!(short_id(ws));
        done_with(out, task)
    }

    fn api_rename_terminal(&mut self, args: Args<'_>) -> Outcome {
        let sid = self.api_terminal(args.need("terminal")?)?;
        let title = args.text("title").unwrap_or_default();
        let (ws, tab) = self
            .api_tab_of(sid)
            .ok_or_else(|| ApiError::not_found("The terminal is gone."))?;
        if let Some(tab) = self
            .workspace_tabs
            .get_mut(&ws)
            .and_then(|tabs| tabs.tab_mut_by_id(tab))
        {
            tab.set_custom_title(title);
        }
        self.persist_state();
        done(json!({ "terminal": short_id(sid), "title": self.session_tab_title(sid) }))
    }

    fn api_move_terminal(&mut self, args: Args<'_>) -> Outcome {
        let sid = self.api_terminal(args.need("terminal")?)?;
        let from = self.api_group_of(sid)?;
        let beside = args
            .text("beside")
            .map(|raw| self.api_terminal(raw))
            .transpose()?;
        if beside == Some(sid) {
            return Err(ApiError::invalid("A terminal cannot go beside itself."));
        }
        let to = match (beside, args.text("group")) {
            (Some(other), _) => self.api_group_of(other)?,
            (None, Some(raw)) => self.api_group(Some(raw))?,
            (None, None) => from,
        };
        let position = args.number("position", 0, 0, usize::MAX);
        if beside.is_none() && to == from && position == 0 {
            return Err(ApiError::invalid(
                "Say where to: 'group', 'beside' or 'position'.",
            ));
        }

        let shown = self.api_shown_tab(to);
        if beside.is_some() || to != from {
            let (title, custom) = self
                .workspace_tabs
                .get(&from)
                .and_then(|tabs| {
                    tabs.tabs()
                        .iter()
                        .find(|t| t.contains_session(sid).is_some())
                })
                .map(|t| {
                    // O nome dado à aba só acompanha quem estava sozinho nela.
                    let custom = t.custom_title.clone().filter(|_| t.pane_count() == 1);
                    (t.fallback_title().to_string(), custom)
                })
                .unwrap_or_default();
            // Só desencaixa o painel; o processo continua.
            if let Some(tabs) = self.workspace_tabs.get_mut(&from) {
                let _ = tabs.close_session(sid);
            }
            if to != from {
                let session = self
                    .workspaces
                    .iter_mut()
                    .find(|w| w.id == from)
                    .and_then(|w| w.remove_session(sid));
                let target = self.workspaces.iter_mut().find(|w| w.id == to);
                if let (Some(mut session), Some(target)) = (session, target) {
                    session.workspace_id = to;
                    target.sessions.push(session);
                }
            }
            let tabs = self.workspace_tabs.entry(to).or_default();
            let split = beside.is_some_and(|other| tabs.split_session(other, args.axis(), sid));
            if !split {
                tabs.open_tab(sid, title);
                if let (Some(custom), Some(tab)) = (custom, tabs.active_tab_mut()) {
                    tab.set_custom_title(&custom);
                }
            }
        }
        if position > 0 {
            if let Some((ws, tab)) = self.api_tab_of(sid) {
                if let Some(tabs) = self.workspace_tabs.get_mut(&ws) {
                    tabs.move_tab(tab, position - 1);
                }
            }
        }
        let task = self.api_settle(sid, to, shown, false);
        let group = self.api_group_json(self.api_workspace(to)?);
        done_with(json!({ "terminal": short_id(sid), "group": group }), task)
    }

    fn api_arrange(&mut self, args: Args<'_>) -> Outcome {
        let mut ids = Vec::new();
        for raw in args.list("terminals")? {
            let sid = self.api_terminal(raw)?;
            if !ids.contains(&sid) {
                ids.push(sid);
            }
        }
        let Some(&first) = ids.first() else {
            return Err(ApiError::invalid("'terminals' is empty."));
        };
        let ws = self.api_group_of(first)?;
        for &sid in &ids {
            if self.api_group_of(sid)? != ws {
                return Err(ApiError::invalid(
                    "The terminals are in different groups. Use move_terminal first.",
                ));
            }
        }
        match args.need("layout")? {
            "grid" => {
                if ids.len() < 2 {
                    return Err(ApiError::invalid("A grid needs at least two terminals."));
                }
                let title = args.text("title").unwrap_or("Terminais").to_string();
                let tabs = self.workspace_tabs.entry(ws).or_default();
                let shown = tabs.active_tab().map(|t| t.id);
                let grid = tabs
                    .gather_into_grid(&ids, title.clone())
                    .ok_or_else(|| ApiError::failed("Could not build the grid."))?;
                if let Some(tab) = tabs.tab_mut_by_id(grid) {
                    tab.set_custom_title(&title);
                }
                // A aba à vista pode ter sido desfeita: aí a grade fica no lugar dela.
                if let Some(shown) = shown {
                    tabs.select_tab(shown);
                }
            }
            "tabs" => {
                let title = |sid: SessionId| self.session_ref(sid).map(|s| s.title.clone());
                let titles: HashMap<SessionId, String> = self
                    .workspaces
                    .iter()
                    .flat_map(|w| w.sessions.iter())
                    .filter_map(|s| Some((s.id, title(s.id)?)))
                    .collect();
                let tabs = self.workspace_tabs.entry(ws).or_default();
                let shown = tabs.active_tab().map(|t| t.id);
                for sid in ids {
                    // A cada volta a aba de `sid` pode já ter um painel só.
                    if tabs.focus_session(sid) {
                        tabs.split_active_into_tabs(|s| {
                            titles.get(&s).cloned().unwrap_or_default()
                        });
                    }
                }
                if let Some(shown) = shown {
                    tabs.select_tab(shown);
                }
            }
            other => {
                return Err(ApiError::invalid(format!(
                    "Unknown layout '{other}'. Use grid or tabs."
                )));
            }
        }
        self.sync_terminal_focus();
        self.persist_state();
        let group = self.api_group_json(self.api_workspace(ws)?);
        done(json!({ "group": group }))
    }

    fn api_focus(&mut self, args: Args<'_>) -> Outcome {
        let show = if let Some(raw) = args.text("terminal") {
            let sid = self.api_terminal(raw)?;
            self.api_show(sid)
        } else if let Some(raw) = args.text("group") {
            let id = self.api_group(Some(raw))?;
            self.update(Message::SelectWorkspace(id))
        } else if args.flag("raise") {
            Task::none()
        } else {
            return Err(ApiError::invalid("Say which 'terminal' or 'group'."));
        };
        let raise = if args.flag("raise") {
            self.bring_main_window_to_front()
        } else {
            Task::none()
        };
        done_with(self.api_status(), Task::batch([show, raise]))
    }

    fn api_close_terminal(&mut self, args: Args<'_>) -> Outcome {
        let sid = self.api_terminal(args.need("terminal")?)?;
        if self.session_activity(sid).is_some() && !args.flag("force") {
            return Err(ApiError::new(
                "busy",
                "A command or agent is still running there. Stop it first, or use force if it can be ended.",
            ));
        }
        self.remember_closed_session(sid);
        self.close_exited_session(sid);
        done(json!({ "closed": short_id(sid) }))
    }

    // --- Comandos e entrada ------------------------------------------------------------

    fn api_refuse_password(&self, sid: SessionId) -> Result<(), ApiError> {
        let asking = self
            .terminals
            .get(&sid)
            .is_some_and(TerminalSession::at_password_prompt);
        if asking {
            return Err(ApiError::new(
                "password_prompt",
                "The terminal is asking for a password. Only the person can type it, in Orbit's window. Ask them to, or cancel with keys: [\"ctrl+c\"].",
            ));
        }
        Ok(())
    }

    fn api_send_command(&mut self, args: Args<'_>) -> Outcome {
        let sid = self.api_terminal(args.need("terminal")?)?;
        let command = args.need("command")?;
        check_command(command)?;
        let phase = self.api_phase(sid);
        match phase {
            "ended" => {
                return Err(ApiError::new("ended", "This terminal's process has ended."));
            }
            "agent" => {
                return Err(ApiError::invalid(
                    "An agent runs in this terminal. Write to it with send_input, or run the command in another terminal.",
                ));
            }
            "starting" if !args.flag("without_prompt") => {
                return Err(ApiError::new("no_prompt", "The shell is still starting."));
            }
            "no_integration" if !args.flag("without_prompt") => {
                return Err(ApiError::new(
                    "no_prompt",
                    "This shell does not report its prompt.",
                ));
            }
            _ => {}
        }
        self.api_refuse_password(sid)?;
        if phase == "busy" {
            let running = self.api_terminal_json(sid, "terminal")["running"]
                .as_str()
                .unwrap_or("a full-screen program")
                .to_string();
            return Err(ApiError::new(
                "busy",
                format!("The terminal is running: {running}. Wait with wait_for, or use another terminal."),
            ));
        }
        let term = self
            .terminals
            .get(&sid)
            .ok_or_else(|| ApiError::not_found("The terminal is gone."))?;
        if term
            .typed_before_cursor()
            .is_some_and(|t| !t.trim().is_empty())
        {
            return Err(ApiError::new(
                "prompt_in_use",
                "There is text already typed at this prompt, probably by the person. Use another terminal.",
            ));
        }
        let last = term.blocks().blocks().last().map(|b| short_id(b.id));
        let sent = self
            .host
            .get(sid)
            .ok_or_else(|| ApiError::new("ended", "This terminal's process has ended."))?
            .send_command(command);
        sent.map_err(|err| ApiError::failed(err.to_string()))?;
        self.api.input_sent(sid);
        done(json!({
            "terminal": short_id(sid),
            "shell_integration": self.api.integrated.contains(&sid),
            "last_command_id": last,
        }))
    }

    fn api_send_input(&mut self, args: Args<'_>) -> Outcome {
        let sid = self.api_terminal(args.need("terminal")?)?;
        if !self.host.contains(sid) {
            return Err(ApiError::new("ended", "This terminal's process has ended."));
        }
        // Sem `trim`: espaços podem importar no que se digita.
        let text = args
            .0
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let names = args.list("keys")?;
        // Num pedido de senha só dá para desistir dele.
        let only_cancels = text.is_empty()
            && !args.flag("enter")
            && !names.is_empty()
            && names.iter().all(|k| k.eq_ignore_ascii_case("ctrl+c"));
        if !only_cancels {
            self.api_refuse_password(sid)?;
        }
        if text.len() > MAX_INPUT_BYTES {
            return Err(ApiError::invalid("The text is larger than 64 KB."));
        }
        let mut pressed = Vec::new();
        if args.flag("enter") {
            pressed.push(b"\r".to_vec());
        }
        for name in names {
            pressed.push(keys::key_bytes(name).ok_or_else(|| {
                ApiError::invalid(format!(
                    "Unknown key '{name}'. Examples: enter, esc, tab, up, ctrl+c, alt+b, f5."
                ))
            })?);
        }
        if text.is_empty() && pressed.is_empty() {
            return Err(ApiError::invalid(
                "Nothing to send: use text, enter or keys.",
            ));
        }
        let mode = self
            .terminals
            .get(&sid)
            .map(|t| t.emulator().mode())
            .unwrap_or_default();
        let typed = if text.trim_end_matches(['\r', '\n']).contains(['\r', '\n']) {
            encode_paste(text.trim_end_matches(['\r', '\n']), mode)
        } else {
            // Uma linha só: como digitada, sem teclas de controle escondidas.
            text.chars()
                .filter(|c| !c.is_control())
                .collect::<String>()
                .into_bytes()
        };
        if !typed.is_empty() {
            self.note_user_input_for_ssh_blocks(sid, &typed);
        } else if let Some(first) = pressed.first() {
            self.note_user_input_for_ssh_blocks(sid, first);
        }
        if let Some(term) = self.terminals.get_mut(&sid) {
            term.acknowledge_credential_prompt();
        }
        if let Some(tracker) = self.agent_trackers.get_mut(&sid) {
            tracker.on_user_input();
        }
        // O mesmo compasso do celular: um agente que recebe texto e Enter juntos trata o Enter
        // como quebra de linha colada.
        let mut tasks = Vec::new();
        for bytes in std::iter::once(typed).chain(pressed) {
            if bytes.is_empty() {
                continue;
            }
            let data = String::from_utf8_lossy(&bytes);
            let plan = self.remote_input.input(sid, &data, Instant::now());
            tasks.push(self.run_remote_input_plan(sid, plan));
        }
        self.api.input_sent(sid);
        let mut out = self.api_terminal_json(sid, "terminal");
        out["sent"] = json!(true);
        done_with(out, Task::batch(tasks))
    }

    fn api_read_terminal(&self, args: Args<'_>) -> Outcome {
        let sid = self.api_terminal(args.need("terminal")?)?;
        let lines = args.number("lines", 100, 1, 5000);
        let term = self
            .terminals
            .get(&sid)
            .ok_or_else(|| ApiError::not_found("The terminal is gone."))?;
        let full_screen = term.is_alt_screen();
        let size = term.size();
        let text = if full_screen {
            (0..usize::from(size.rows))
                .map(|row| term.emulator().visible_line_text(row))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            term.emulator().scrollback_text()
        };
        let (output, truncated) = tail(&last_lines(&text, lines), MAX_OUTPUT_CHARS);
        let mut out = self.api_terminal_json(sid, "terminal");
        out["columns"] = json!(size.cols);
        out["rows"] = json!(size.rows);
        if full_screen {
            out["full_screen_program"] = json!(true);
        }
        if truncated {
            out["truncated"] = json!(true);
        }
        out["output"] = json!(output);
        done(out)
    }

    fn api_list_commands(&self, args: Args<'_>) -> Outcome {
        let sid = self.api_terminal(args.need("terminal")?)?;
        let limit = args.number("limit", 20, 1, 200);
        let commands: Vec<Value> = self
            .terminals
            .get(&sid)
            .map(|t| t.blocks().blocks())
            .unwrap_or_default()
            .iter()
            .rev()
            .filter(|b| !b.command.trim().is_empty())
            .take(limit)
            .map(block_json)
            .collect();
        done(json!({ "terminal": short_id(sid), "commands": commands }))
    }

    /// Um comando pelo id, o último, ou (para `run_command`) o primeiro depois de `after`.
    fn api_read_command(&self, args: Args<'_>) -> Outcome {
        let sid = self.api_terminal(args.need("terminal")?)?;
        let term = self
            .terminals
            .get(&sid)
            .ok_or_else(|| ApiError::not_found("The terminal is gone."))?;
        let blocks = term.blocks().blocks();
        let find = |raw: &str| {
            let raw = raw.trim().replace('-', "").to_ascii_lowercase();
            blocks
                .iter()
                .position(|b| raw.len() >= 4 && b.id.simple().to_string().starts_with(&raw))
        };
        let block = if let Some(after) = args.0.get("after") {
            match after.as_str().map(find) {
                // Não havia comando antes: o primeiro é o nosso.
                None => blocks.first(),
                Some(Some(idx)) => blocks.get(idx + 1),
                // O anterior saiu da lista (limite de blocos): o nosso é o último.
                Some(None) => blocks.last(),
            }
        } else if let Some(raw) = args.text("command_id") {
            find(raw).and_then(|idx| blocks.get(idx))
        } else {
            blocks.last()
        };
        let block = block.ok_or_else(|| {
            ApiError::not_found("No such command in this terminal. See list_commands.")
        })?;
        let max = args.number("max_chars", DEFAULT_OUTPUT_CHARS, 100, MAX_OUTPUT_CHARS);
        let full = term.extract_block_output(block.id).unwrap_or_default();
        let (output, truncated) = tail(full.trim_end(), max);
        let mut out = block_json(block);
        out["terminal"] = json!(short_id(sid));
        if truncated {
            out["truncated"] = json!(true);
        }
        out["output"] = json!(output);
        done(out)
    }

    // --- Agentes -----------------------------------------------------------------------

    fn api_list_agents(&self) -> Value {
        let installed: Vec<Value> = self
            .detected_agents
            .iter()
            .filter(|a| a.is_available())
            .map(|a| json!({ "id": a.kind.id(), "name": a.kind.display_name() }))
            .collect();
        let open: Vec<Value> = self
            .workspaces
            .iter()
            .flat_map(|w| w.sessions.iter().map(move |s| (w, s)))
            .filter(|(_, s)| self.agent_trackers.contains_key(&s.id))
            .map(|(w, s)| {
                let mut out = self.api_terminal_json(s.id, "terminal");
                out["group"] = json!(w.name);
                out
            })
            .collect();
        json!({ "installed": installed, "open": open })
    }

    fn api_start_agent(&mut self, args: Args<'_>) -> Outcome {
        let ws = self.api_group(args.text("group"))?;
        let prompt = clean_prompt(args.text("prompt").unwrap_or_default())?;
        let cwd = args.text("cwd").map(Self::api_folder).transpose()?;
        if !self.detected_agents.iter().any(DetectedAgent::is_available) {
            self.rescan_agents();
        }
        let available: Vec<AgentKind> = self
            .detected_agents
            .iter()
            .filter(|a| a.is_available())
            .map(|a| a.kind)
            .collect();
        let kind = orbit_host::remote::resolve_agent_kind(&available, args.text("agent"))
            .map_err(|(_, message)| ApiError::not_found(message))?;
        let shown = self.api_shown_tab(ws);
        let sid = self
            .start_agent_tab(ws, kind, cwd, None)
            .map_err(ApiError::failed)?;
        if !prompt.is_empty() {
            // Vai quando o agente já desenhou a tela (ver `flush_pending_agent_input`).
            self.pending_agent_input
                .insert(sid, (bracketed_paste_submit(&prompt), Instant::now()));
        }
        self.api.input_sent(sid);
        let task = self.api_settle(sid, ws, shown, args.flag("focus"));
        let mut out = self.api_terminal_json(sid, "terminal");
        out["group"] = json!(short_id(ws));
        done_with(out, task)
    }

    // --- Arquivos, Git e notas ---------------------------------------------------------

    /// Ferramentas que só precisam da pasta (ou dos vaults) de um grupo.
    fn api_group_work(&self, tool: &str, args: Args<'_>) -> Outcome {
        use orbit_core::remote as r;
        let id = self.api_group(args.text("group"))?;
        let cwd = self.api_workspace(id)?.cwd.clone();
        let ws = id.to_string();
        let text = |name: &str| args.text(name).map(str::to_string);
        let private = private_folder(self.storage.config_dir());
        match tool {
            "list_files" => {
                let path = text("path").unwrap_or_default();
                work(move || {
                    let (path, entries, truncated) =
                        r::list_workspace_dir(&cwd, &path).map_err(ApiError::failed)?;
                    Ok(json!({ "path": path, "entries": entries, "truncated": truncated }))
                })
            }
            "read_file" => {
                let path = args.need("path")?.to_string();
                work(move || {
                    refuse_private(&cwd, &path, &private)?;
                    let (path, content, size, truncated, binary) =
                        r::read_workspace_file(&cwd, &path).map_err(ApiError::failed)?;
                    if binary {
                        return Err(ApiError::failed(format!("{path} is not a text file.")));
                    }
                    Ok(json!({
                        "path": path, "size": size, "truncated": truncated, "content": content,
                    }))
                })
            }
            "git_status" => work(move || remote_value(r::git_workspace_status(&cwd, ws))),
            "git_diff" => {
                let path = args.need("path")?.to_string();
                let commit = text("commit");
                let staged = args.flag("staged");
                work(move || {
                    refuse_private(&cwd, &path, &private)?;
                    let side = if staged {
                        "staged"
                    } else if commit.is_none() && is_untracked(&cwd, &path) {
                        "untracked"
                    } else {
                        "unstaged"
                    };
                    remote_value(r::git_workspace_diff(
                        &cwd,
                        ws,
                        &path,
                        side,
                        None,
                        commit.as_deref(),
                    ))
                })
            }
            "git_log" => {
                let limit = args.number("limit", 30, 1, 100) as u32;
                work(move || remote_value(r::git_workspace_log(&cwd, ws, Some(limit))))
            }
            "git_show" => {
                let commit = args.need("commit")?.to_string();
                work(move || remote_value(r::git_workspace_commit_files(&cwd, ws, &commit)))
            }
            "git_branches" => work(move || remote_value(r::git_workspace_refs(&cwd, ws))),
            "git_stage" => {
                let path = text("path");
                let stage = !args.flag("unstage");
                work(move || {
                    remote_values(r::git_workspace_stage(&cwd, ws, path.as_deref(), stage))
                })
            }
            "git_commit" => {
                let message = args.need("message")?.to_string();
                // Nunca passa por cima do aviso de segredo: essa decisão é da pessoa.
                let activity = self.activity.handle();
                work(move || {
                    let (replies, commit) =
                        r::git_workspace_commit_with_oid(&cwd, ws, &message, false);
                    activity.record_commit(commit);
                    remote_values(replies)
                })
            }
            "git_sync" => {
                let op = args.need("operation")?.to_string();
                if !matches!(op.as_str(), "fetch" | "pull" | "push") {
                    return Err(ApiError::invalid("'operation' is fetch, pull or push."));
                }
                work(move || remote_values(r::git_workspace_sync(&cwd, ws, &op)))
            }
            "git_checkout" => {
                let branch = args.need("branch")?.to_string();
                let remote = args.flag("remote");
                work(move || remote_values(r::git_workspace_checkout(&cwd, ws, &branch, remote)))
            }
            "list_notes" | "read_note" | "save_note" => self.api_notes(tool, args, ws),
            _ => Err(ApiError::not_found(format!("Unknown tool '{tool}'."))),
        }
    }

    fn api_notes(&self, tool: &str, args: Args<'_>, ws: String) -> Outcome {
        use orbit_core::remote as r;
        let no_vault = || {
            ApiError::not_found(
                "No notes vault is set up. The person can add one in Settings > Notes.",
            )
        };
        let snapshot = self.remote_workspace_vaults(&ws).ok_or_else(no_vault)?;
        let scope = move || {
            let scope = snapshot.note_scope();
            if scope.roots.is_empty() {
                Err(no_vault())
            } else {
                Ok(scope)
            }
        };
        if tool == "list_notes" {
            return work(move || remote_value(r::list_vault_notes(&scope()?, ws)));
        }
        let path = args.need("path")?.to_string();
        let vault = args.number("vault_index", 0, 0, 1000);
        if tool == "read_note" {
            return work(move || remote_value(r::read_vault_note(&scope()?, ws, vault, &path)));
        }
        let content = args
            .0
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| ApiError::invalid("Missing 'content'."))?
            .to_string();
        if content.contains(orbit_core::secrets::MASK) {
            return Err(ApiError::invalid(
                "The content has masked secrets (••••). Saving it would erase the real values, so the person has to edit this note in Orbit.",
            ));
        }
        let create = args.flag("create");
        work(move || {
            remote_values(r::save_vault_note(
                &scope()?,
                ws,
                vault,
                &path,
                &content,
                create,
                None,
            ))
        })
    }

    fn api_open_file(&mut self, args: Args<'_>) -> Outcome {
        let id = self.api_group(args.text("group"))?;
        let root = self.api_workspace(id)?.cwd.clone();
        let (path, full) = orbit_core::remote::resolve_workspace_path(&root, args.need("path")?)
            .map_err(ApiError::not_found)?;
        if !full.is_file() {
            return Err(ApiError::not_found(format!("File not found: {path}")));
        }
        let line = args.number("line", 0, 0, usize::MAX);
        let group = if id == self.active_workspace {
            Task::none()
        } else {
            self.update(Message::SelectWorkspace(id))
        };
        let open = self.open_file_in_active_workspace(full, (line > 0).then_some(line), None);
        done_with(json!({ "opened": path }), Task::batch([group, open]))
    }

    fn api_search(&self, args: Args<'_>) -> Outcome {
        let ws = self.api_workspace(self.api_group(args.text("group"))?)?;
        let query = args.need("query")?.to_string();
        let limit = args.number("limit", 40, 1, 200);
        let root = ws.cwd.clone();
        let private = private_folder(self.storage.config_dir());
        let blocks: Vec<global_search::BlockDoc> = ws
            .sessions
            .iter()
            .filter_map(|s| Some((s, self.terminals.get(&s.id)?)))
            .flat_map(|(s, term)| {
                let tab = self.session_display_title(s.id, &s.title);
                term.blocks()
                    .blocks()
                    .iter()
                    .filter(|b| !b.command.trim().is_empty())
                    .map(|b| global_search::BlockDoc::from_block(s.id, &tab, b))
                    .collect::<Vec<_>>()
            })
            .collect();
        work(move || {
            let found = global_search::search_files(&root, &query, &|| true).unwrap_or_default();
            let files: Vec<Value> = found
                .hits
                .iter()
                .filter(|h| !is_private(&h.path, &private))
                .take(limit)
                .map(|h| json!({ "path": h.rel, "line": h.line, "text": h.snippet }))
                .collect();
            let commands: Vec<Value> = global_search::search_blocks(&blocks, &query)
                .iter()
                .take(limit)
                .map(|h| {
                    json!({
                        "terminal": short_id(h.session), "command_id": short_id(h.block),
                        "command": h.command, "text": h.snippet,
                    })
                })
                .collect();
            Ok(json!({
                "files": files,
                "commands": commands,
                "truncated": found.truncated || found.hits.len() > limit,
            }))
        })
    }

    // --- Orquestrador ------------------------------------------------------------------

    fn api_orchestrator_status(&self, args: Args<'_>) -> Outcome {
        let state = remote_value(self.remote_orchestrator_state_message())?;
        let limit = args.number("limit", 5, 0, 50);
        work(move || {
            let mut out = state;
            let runs = remote_value(orbit_host::remote::orchestrator_runs_message(
                &orbit_core::orchestrator_history::load_runs(),
                limit,
            ))?;
            out["runs"] = runs["runs"].clone();
            Ok(out)
        })
    }

    fn api_orchestrator_start(&mut self, args: Args<'_>) -> Outcome {
        let ws = self.api_group(args.text("group"))?;
        let task = args.need("task")?;
        self.queue_orchestrator_task(&ws.to_string(), task)
            .map_err(|err| ApiError::failed(err.message))?;
        if !self.orchestrator.is_active() && self.vault_jobs.flow_task().is_none() {
            return Err(ApiError::failed(
                "The Orchestrator did not start. It needs an installed agent: see list_agents.",
            ));
        }
        done(remote_value(self.remote_orchestrator_state_message())?)
    }

    // --- Aplicativo --------------------------------------------------------------------

    fn api_list_app_commands(&self, args: Args<'_>) -> Value {
        let words: Vec<String> = settings_ui::fold(args.text("query").unwrap_or_default())
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let commands: Vec<Value> = self
            .palette
            .commands()
            .iter()
            .filter(|d| !command_is_personal(&d.command))
            .filter(|d| {
                let all = settings_ui::fold(&format!("{} {} {}", d.title, d.category, d.keywords));
                words.iter().all(|w| all.contains(w))
            })
            .map(|d| {
                json!({ "id": command_id(&d.command), "title": d.title, "category": d.category })
            })
            .collect();
        json!({ "commands": commands })
    }

    fn api_run_app_command(&mut self, args: Args<'_>) -> Outcome {
        let id = args.need("id")?;
        let found = self
            .palette
            .commands()
            .iter()
            .find(|d| command_id(&d.command) == id)
            .map(|d| (d.command.clone(), d.title.to_string()));
        let Some((command, title)) = found else {
            return Err(ApiError::not_found(format!(
                "No app command '{id}'. Call list_app_commands; the list changes with the group on screen."
            )));
        };
        if command_is_personal(&command) {
            return Err(ApiError::new(
                "only_the_person",
                format!("'{title}' can only be used by the person, in Orbit."),
            ));
        }
        self.block_notice = None;
        let task = self.execute_command(command);
        done_with(json!({ "ran": title, "notice": self.block_notice }), task)
    }

    fn api_open_url(&mut self, args: Args<'_>) -> Outcome {
        let url = args.need("url")?;
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("https://") || lower.starts_with("http://")) {
            return Err(ApiError::invalid("Only http and https addresses."));
        }
        self.open_web_url(url, false);
        done(json!({
            "opened": self.pending_link_open.is_none(),
            "waiting_for_person": self.pending_link_open.is_some(),
        }))
    }

    fn api_notify(&mut self, args: Args<'_>) -> Outcome {
        let clean = |text: &str, max: usize| -> String {
            text.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .take(max)
                .collect()
        };
        crate::notify::deliver(crate::notify::Notification {
            title: clean(args.text("title").unwrap_or("Orbit"), 80),
            body: clean(args.need("message")?, 300),
        });
        done(json!({ "notified": true }))
    }

    // --- Avisos para quem espera -------------------------------------------------------

    /// Avisa cada comando que terminou nesta leva de saída. `before` é o último bloco de antes
    /// e se ele já tinha acabado.
    pub(super) fn api_publish_finished(&self, sid: SessionId, before: Option<(BlockId, bool)>) {
        if !bus().has_subscribers() {
            return;
        }
        let Some(term) = self.terminals.get(&sid) else {
            return;
        };
        let blocks = term.blocks().blocks();
        let start = match before {
            Some((id, ended)) => blocks
                .iter()
                .rposition(|b| b.id == id)
                .map_or(0, |idx| idx + usize::from(ended)),
            None => 0,
        };
        for block in blocks.iter().skip(start).filter(|b| b.status.is_terminal()) {
            bus().publish(ApiEvent::CommandFinished {
                terminal: short_id(sid),
                command_id: short_id(block.id),
                command: block.command.clone(),
                exit_code: block.exit_code,
                duration_ms: block.duration_at(Utc::now()).num_milliseconds(),
            });
        }
    }

    pub(super) fn api_publish_output(&self, sid: SessionId) {
        if bus().has_subscribers() {
            bus().publish(ApiEvent::Output {
                terminal: short_id(sid),
            });
        }
    }

    pub(super) fn api_publish_prompt(&mut self, sid: SessionId) {
        self.api.prompt_seen(sid);
        if bus().has_subscribers() {
            bus().publish(ApiEvent::PromptReady {
                terminal: short_id(sid),
            });
        }
    }

    pub(super) fn api_publish_closed(&mut self, sid: SessionId) {
        self.api.forget(sid);
        if bus().has_subscribers() {
            bus().publish(ApiEvent::TerminalClosed {
                terminal: short_id(sid),
            });
        }
    }

    pub(super) fn api_publish_question(&self, sid: SessionId) {
        if let Some(prompt) = self.session_credential_prompt(sid) {
            bus().publish(ApiEvent::InputRequested {
                terminal: short_id(sid),
                kind: credential_id(prompt.kind).to_string(),
            });
        }
    }

    /// Avisa só quando o estado do agente mudou desde a última vez.
    pub(super) fn api_publish_agent(&mut self, sid: SessionId) {
        let status = self.agent_status(sid);
        if self.api.agent_seen.insert(sid, status) == Some(status) {
            return;
        }
        if bus().has_subscribers() {
            bus().publish(ApiEvent::AgentStatus {
                terminal: short_id(sid),
                status: agent_status_id(status).to_string(),
            });
        }
    }

    // --- Tela --------------------------------------------------------------------------

    /// Whether the local API failed to start or stopped with an error.
    pub(super) fn api_failed(&self) -> bool {
        self.api.error.is_some()
    }

    /// Item da barra de status enquanto a API está ligada.
    pub(super) fn view_api_status_item(&self, size: f32) -> Option<Element<'_, Message>> {
        if !self.api_enabled() {
            return None;
        }
        let tokens = self.active_tokens;
        let color = if self.api.error.is_some() {
            tokens.warning
        } else if self
            .api
            .activity
            .front()
            .is_some_and(|a| (chrono::Local::now() - a.at).num_seconds() < 10)
        {
            tokens.accent
        } else {
            tokens.text_muted
        };
        Some(
            button(
                row![
                    status_dot(color, 6.0),
                    text("API")
                        .size(size)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([2, 4])
            .style(theme::status_bar_button)
            .on_press(Message::Api(ApiMsg::OpenSettings))
            .into(),
        )
    }

    pub(super) fn view_api_settings(
        &self,
        narrow: bool,
        density: DensityMetrics,
    ) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let blocked = crate::elevation::elevated();
        let segment = |label: &'static str, value: Access| {
            button(text(label).size(12).font(tokens.font_medium()))
                .padding([5, 12])
                .style(theme::settings_segment_button(
                    self.config.api_access == value,
                ))
                .on_press_maybe((!blocked).then_some(Message::Api(ApiMsg::SetAccess(value))))
        };
        let access = container(
            row![
                segment(tr("Desligada"), Access::Off),
                segment(tr("Só leitura"), Access::Read),
                segment(tr("Controle total"), Access::Full),
            ]
            .spacing(2),
        )
        .padding(2)
        .style(theme::settings_segment_track);

        let hint = match self.config.api_access {
            _ if blocked => tr("O Orbit está aberto como administrador, então a API fica desligada: ela daria esse poder a qualquer programa seu. Abra o Orbit sem ser administrador para usar."),
            Access::Off => tr("Nenhum programa de fora fala com o Orbit."),
            Access::Read => tr("Programas deste computador podem ver grupos, terminais, arquivos, Git e notas, sem mudar nada."),
            Access::Full => tr("Programas deste computador podem abrir terminais e rodar comandos com as suas permissões. Páginas da web e outros usuários não têm acesso, e senhas continuam só com você."),
        };
        let mut rows = vec![settings_ui::settings_row(
            tr("Acesso de outros programas"),
            hint,
            access.into(),
            true,
            density,
            tokens,
        )];
        if self.api_enabled() {
            let copy = |label: &'static str, msg: ApiMsg| {
                button(
                    row![
                        icons::icon(Icon::Copy, 12.0, tokens.text_muted),
                        text(label).size(12).font(tokens.font_regular()),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([6, 12])
                .style(theme::secondary_button)
                .on_press(Message::Api(msg))
                .into()
            };
            rows.push(settings_ui::settings_row(
                "Claude Code",
                tr("Cole num terminal uma vez. O Claude Code passa a ter as ferramentas do Orbit."),
                copy(tr("Copiar comando"), ApiMsg::CopyClaudeCode),
                narrow,
                density,
                tokens,
            ));
            rows.push(settings_ui::settings_row(
                "Claude Desktop",
                tr("Em Settings > Developer > Edit Config, junte este trecho ao arquivo e reabra o Claude."),
                copy(tr("Copiar configuração"), ApiMsg::CopyClaudeDesktop),
                narrow,
                density,
                tokens,
            ));
            rows.push(self.view_api_activity());
        }
        settings_ui::card(column![
            settings_ui::section_title(tr("API local e MCP"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(rows),
        ])
    }

    fn view_api_activity(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let small = |content: String, color: Color| {
            text(content)
                .size(12)
                .font(tokens.font_regular())
                .color(color)
        };
        let mut col = column![text(tr("Atividade recente"))
            .size(13)
            .font(tokens.font_medium())
            .color(tokens.text_primary)]
        .spacing(4);
        if let Some(err) = &self.api.error {
            col = col.push(small(
                trf("A API não ligou: {err}", &[("err", err)]),
                tokens.warning,
            ));
        } else if self.api.activity.is_empty() {
            col = col.push(small(
                tr("Nenhum programa usou a API desde que o Orbit abriu.").to_string(),
                tokens.text_muted,
            ));
        }
        for item in self.api.activity.iter().take(SHOWN_ACTIVITY) {
            let mut line = format!(
                "{}  {}  {}",
                item.at.format("%H:%M:%S"),
                item.client,
                item.tool
            );
            if !item.target.is_empty() {
                line.push_str(&format!("  {}", item.target));
            }
            if item.times > 1 {
                line.push_str(&format!("  ×{}", item.times));
            }
            if !item.ok {
                line.push_str(&format!("  {}", tr("recusado")));
            }
            col = col.push(
                small(
                    truncate_single_line(&line, 96),
                    if item.ok {
                        tokens.text_muted
                    } else {
                        tokens.warning
                    },
                )
                .wrapping(Wrapping::None),
            );
        }
        container(col).padding([10, 0]).width(Length::Fill).into()
    }
}

/// Pasta de configuração do Orbit: guarda o código de acesso da API e, sem chaveiro do
/// sistema, os valores do cofre. Um grupo pode ser a pasta pessoal inteira, com ela dentro.
fn private_folder(config_dir: &Path) -> PathBuf {
    std::fs::canonicalize(config_dir).unwrap_or_else(|_| config_dir.to_path_buf())
}

fn is_private(path: &Path, private: &Path) -> bool {
    std::fs::canonicalize(path).is_ok_and(|full| full.starts_with(private))
}

fn refuse_private(root: &Path, path: &str, private: &Path) -> Result<(), ApiError> {
    if is_private(&root.join(path), private) {
        return Err(ApiError::new(
            "private",
            "Orbit's own configuration folder is not readable through the API.",
        ));
    }
    Ok(())
}

/// `path` é um arquivo que o Git ainda não acompanha.
fn is_untracked(cwd: &Path, path: &str) -> bool {
    match orbit_core::remote::git_workspace_status(cwd, String::new()) {
        RemoteMessage::GitStatusResult { untracked, .. } => {
            untracked.iter().any(|change| change.path == path)
        }
        _ => false,
    }
}

/// Apaga um `api.json` deixado por uma execução que caiu.
pub(super) fn forget_stale_file(config_dir: &Path) {
    let _ = std::fs::remove_file(discovery::api_path(config_dir));
}

/// Na saída do app: o servidor pode não ter tempo de apagar o próprio arquivo.
pub(super) fn forget_own_file(config_dir: &Path) {
    if discovery::read(config_dir).is_some_and(|info| info.pid == std::process::id()) {
        forget_stale_file(config_dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_match_by_prefix_and_refuse_doubt() {
        let a: uuid::Uuid = "aaaa1111-0000-4000-8000-000000000000".parse().unwrap();
        let b: uuid::Uuid = "aaaa2222-0000-4000-8000-000000000000".parse().unwrap();
        let ids = || [a, b].into_iter();
        assert_eq!(match_id(ids(), "aaaa1"), Ok(a));
        assert_eq!(match_id(ids(), &short_id(b)), Ok(b));
        assert_eq!(match_id(ids(), &b.to_string().to_uppercase()), Ok(b));
        assert_eq!(match_id(ids(), "aaaa"), Err(true));
        assert_eq!(match_id(ids(), "aaa"), Err(false));
        assert_eq!(match_id(ids(), "bbbb"), Err(false));
    }

    #[test]
    fn long_output_keeps_the_end_from_a_line_start() {
        assert_eq!(tail("abc", 3), ("abc".to_string(), false));
        assert_eq!(tail("primeira\nsegunda", 10), ("segunda".to_string(), true));
        assert_eq!(tail("ção sem linha", 5), ("linha".to_string(), true));
        assert_eq!(last_lines("a\nb\nc\n\n", 2), "b\nc");
        assert_eq!(last_lines("", 2), "");
    }

    #[test]
    fn orbit_configuration_stays_out_of_reach() {
        let home = std::env::temp_dir().join(format!("orbit-api-{}", uuid::Uuid::new_v4()));
        let config = home.join("cfg");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("api.json"), "{}").unwrap();
        std::fs::write(home.join("a.txt"), "a").unwrap();
        let private = private_folder(&config);
        assert!(refuse_private(&home, "cfg/api.json", &private).is_err());
        assert!(refuse_private(&home, "cfg/../cfg/api.json", &private).is_err());
        assert!(refuse_private(&home, "a.txt", &private).is_ok());
        assert!(refuse_private(&home, "nao-existe", &private).is_ok());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn commands_are_one_clean_line() {
        assert!(check_command("cargo test && echo ok").is_ok());
        assert!(check_command("echo a\nrm -rf b").is_err());
        assert!(check_command("echo \u{1b}[A").is_err());
        assert!(check_command(&"a".repeat(MAX_COMMAND_BYTES + 1)).is_err());
    }

    #[test]
    fn setup_texts_carry_the_program_path() {
        let desktop = claude_desktop_config(r"C:\Program Files\Orbit\orbit.exe");
        let parsed: Value = serde_json::from_str(&desktop).unwrap();
        assert_eq!(
            parsed["mcpServers"]["orbit"]["command"],
            json!(r"C:\Program Files\Orbit\orbit.exe")
        );
        assert!(claude_code_command("/usr/bin/orbit").ends_with("mcp"));
        #[cfg(unix)]
        {
            assert_eq!(quote_path("/usr/bin/orbit"), "/usr/bin/orbit");
            assert_eq!(quote_path("/a b/o'c"), r"'/a b/o'\''c'");
        }
    }

    #[test]
    fn personal_commands_are_refused_and_the_rest_has_unique_ids() {
        assert!(command_is_personal(&Command::ShareTabByLink));
        assert!(command_is_personal(&Command::ToggleHideSecrets));
        assert!(command_is_personal(&Command::ActivateEnvProfile {
            name: None
        }));
        assert!(!command_is_personal(&Command::ToggleNotes));
        let commands = crate::palette::static_commands();
        let ids: HashSet<String> = commands.iter().map(|d| command_id(&d.command)).collect();
        assert_eq!(ids.len(), commands.len());
    }

    #[test]
    fn every_tool_has_a_handler_or_a_flow() {
        // Quem espera é resolvido em `orbit_api::flows`; o resto tem de estar em
        // `api_dispatch` ou `api_group_work`.
        let source = include_str!("api.rs");
        for tool in catalog::TOOLS {
            if matches!(tool.name, "run_command" | "wait_for") {
                continue;
            }
            assert!(
                source.contains(&format!("\"{}\"", tool.name)),
                "{} sem tratamento",
                tool.name
            );
        }
    }

    #[test]
    fn git_results_drop_drawing_data_and_failures_become_errors() {
        let failed = RemoteMessage::GitOpResult {
            workspace_id: "w".into(),
            op: "commit".into(),
            ok: false,
            message: "Possível segredo em a.env:1".into(),
            secret_warning: true,
        };
        assert_eq!(remote_value(failed).unwrap_err().code, "possible_secret");
        let diff = RemoteMessage::GitDiffResult {
            workspace_id: "w".into(),
            path: "a.rs".into(),
            side: "unstaged".into(),
            commit_oid: None,
            lines: vec![
                orbit_core::remote::RemoteDiffLine {
                    kind: "removed".into(),
                    old_no: Some(1),
                    new_no: None,
                    text: "a".into(),
                },
                orbit_core::remote::RemoteDiffLine {
                    kind: "added".into(),
                    old_no: None,
                    new_no: Some(1),
                    text: "b".into(),
                },
            ],
            additions: 1,
            deletions: 1,
            truncated: false,
            binary: false,
        };
        let value = remote_value(diff).unwrap();
        assert_eq!(value["diff"], json!("-a\n+b\n"));
        assert!(value.get("workspace_id").is_none());
    }
}
