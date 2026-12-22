//! Servidor HTTP da API, dentro do Orbit aberto.
//!
//! Só escuta em `127.0.0.1` e só responde a quem manda o código de `api.json`. Um navegador
//! nunca passa: todo pedido com `Origin` ou `Sec-Fetch-*` é recusado, `Host` tem de ser o
//! endereço local (contra DNS rebinding) e não há resposta de CORS.

use std::io::{self, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{json, Value};

use crate::discovery::{self, ApiInfo};
use crate::http::{self, Request};
use crate::{catalog, events, flows, masking, ApiError, ApiResult};

/// Pedidos ao mesmo tempo (as esperas longas ocupam um cada).
const MAX_CONNECTIONS: usize = 64;
/// A interface responde em milissegundos; passar disto é janela travada.
const UI_TIMEOUT: Duration = Duration::from_secs(20);
/// Cabeçalho com o nome do cliente, mostrado nas Configurações.
pub const CLIENT_HEADER: &str = "X-Orbit-Client";
/// Cabeçalho com que um cliente abre mão de escrever (`orbit mcp --read-only`).
pub const READ_ONLY_HEADER: &str = "X-Orbit-Read-Only";

pub enum ReplyBody {
    Done(ApiResult),
    /// Trabalho pesado (Git, arquivos, busca), feito fora da thread da interface.
    Work(Box<dyn FnOnce() -> ApiResult + Send>),
}

struct Reply {
    body: ReplyBody,
    secrets: Vec<String>,
}

/// Um pedido a caminho da interface.
#[derive(Clone)]
pub struct Call {
    pub tool: String,
    pub arguments: Value,
    pub client: String,
    pub read_only: bool,
    reply: Arc<Mutex<Option<Sender<Reply>>>>,
}

impl std::fmt::Debug for Call {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Sem os argumentos: um comando pode ter segredo.
        f.debug_struct("Call").field("tool", &self.tool).finish()
    }
}

impl Call {
    /// Responde (só a primeira vez vale). `secrets` são os valores do cofre em uso agora.
    pub fn respond(&self, body: ReplyBody, secrets: Vec<String>) {
        let tx = self
            .reply
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(tx) = tx {
            let _ = tx.send(Reply { body, secrets });
        }
    }
}

/// Entrega o pedido à interface; `false` quando ela já não ouve.
pub type Dispatch = Arc<dyn Fn(Call) -> bool + Send + Sync>;

struct Shared {
    port: u16,
    token: String,
    dispatch: Dispatch,
    /// Segredos do cofre já vistos: um terminal antigo pode ter o perfil anterior.
    secrets: Mutex<Vec<String>>,
    stop: AtomicBool,
    active: AtomicUsize,
}

/// Quem chama a interface, do ponto de vista de um pedido.
struct Caller<'a> {
    shared: &'a Shared,
    client: String,
    read_only: bool,
}

impl flows::Ui for Caller<'_> {
    fn call(&self, tool: &str, arguments: Value) -> ApiResult {
        let (tx, rx) = channel();
        let call = Call {
            tool: tool.to_string(),
            arguments,
            client: self.client.clone(),
            read_only: self.read_only,
            reply: Arc::new(Mutex::new(Some(tx))),
        };
        if !(self.shared.dispatch)(call) {
            return Err(ApiError::new("unavailable", "Orbit is closing."));
        }
        let reply = rx.recv_timeout(UI_TIMEOUT).map_err(|err| match err {
            RecvTimeoutError::Timeout => {
                ApiError::new("unavailable", "Orbit's window is not responding.")
            }
            RecvTimeoutError::Disconnected => {
                ApiError::new("unavailable", "Orbit did not answer this call.")
            }
        })?;
        let known = {
            let mut known = self
                .shared
                .secrets
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for secret in reply.secrets {
                if !known.contains(&secret) {
                    known.push(secret);
                }
            }
            known.clone()
        };
        let result = match reply.body {
            ReplyBody::Done(result) => result,
            ReplyBody::Work(work) => work(),
        };
        match result {
            Ok(mut value) => {
                masking::mask_value(&mut value, &known);
                Ok(value)
            }
            Err(mut err) => {
                err.message = masking::mask_text(&err.message, &known);
                Err(err)
            }
        }
    }
}

/// Servidor ligado. Soltar desliga: fecha a porta e apaga `api.json`.
pub struct Server {
    shared: Arc<Shared>,
    config_dir: PathBuf,
}

impl Server {
    pub fn start(config_dir: &Path, version: &str, dispatch: Dispatch) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let token = discovery::random_token();
        let shared = Arc::new(Shared {
            port,
            token: token.clone(),
            dispatch,
            secrets: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
            active: AtomicUsize::new(0),
        });
        discovery::write(config_dir, &ApiInfo::new(port, token, version))?;
        let accept = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("orbit-api".to_string())
            .spawn(move || accept_loop(&listener, &accept))?;
        Ok(Self {
            shared,
            config_dir: config_dir.to_path_buf(),
        })
    }

    pub fn port(&self) -> u16 {
        self.shared.port
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        discovery::remove_own(&self.config_dir, &self.shared.token);
        events::bus().clear();
        // Acorda o `accept` para a thread sair e a porta fechar já.
        let _ = TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, self.shared.port).into(),
            Duration::from_millis(500),
        );
    }
}

fn accept_loop(listener: &TcpListener, shared: &Arc<Shared>) {
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else { continue };
        if shared.active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            shared.active.fetch_sub(1, Ordering::SeqCst);
            let err = ApiError::new("busy", "Too many requests at once.");
            let _ = write_error(&stream, 503, &err);
            continue;
        }
        let worker = Arc::clone(shared);
        std::thread::spawn(move || {
            struct Active<'a>(&'a AtomicUsize);
            impl Drop for Active<'_> {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::SeqCst);
                }
            }
            let _active = Active(&worker.active);
            let _ = handle(&stream, &worker);
        });
    }
}

fn write_error(stream: &TcpStream, status: u16, err: &ApiError) -> io::Result<()> {
    let body = json!({ "ok": false, "error": err });
    http::write_json(stream, status, body.to_string().as_bytes())
}

/// Recusa navegador, `Host` estranho e código errado, nesta ordem.
fn authorize(request: &Request, port: u16, token: &str) -> Result<(), (u16, ApiError)> {
    let from_browser = request.header("origin").is_some()
        || request
            .headers
            .iter()
            .any(|(name, _)| name.to_ascii_lowercase().starts_with("sec-fetch-"));
    if from_browser {
        return Err((
            403,
            ApiError::new("forbidden", "Requests from web pages are refused."),
        ));
    }
    let host_ok = request
        .header("host")
        .is_some_and(|h| h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"));
    if !host_ok {
        return Err((403, ApiError::new("forbidden", "Unexpected Host header.")));
    }
    let token_ok = request
        .header("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|got| discovery::token_matches(token, got.trim()));
    if !token_ok {
        return Err((
            401,
            ApiError::new(
                "unauthorized",
                "Send 'Authorization: Bearer <token>' with the token from api.json.",
            ),
        ));
    }
    Ok(())
}

/// Nome do cliente para mostrar: curto e sem caracteres de controle.
fn client_name(request: &Request) -> String {
    let name: String = request
        .header(CLIENT_HEADER)
        .or(request.header("user-agent"))
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect();
    if name.trim().is_empty() {
        "API".to_string()
    } else {
        name.trim().to_string()
    }
}

fn handle(stream: &TcpStream, shared: &Shared) -> io::Result<()> {
    stream.set_write_timeout(Some(Duration::from_secs(20)))?;
    let request = match http::read_request(stream) {
        Ok(request) => request,
        Err(err) => {
            return write_error(stream, 400, &ApiError::invalid(err.to_string()));
        }
    };
    if let Err((status, err)) = authorize(&request, shared.port, &shared.token) {
        return write_error(stream, status, &err);
    }
    let caller = Caller {
        shared,
        client: client_name(&request),
        read_only: request.header(READ_ONLY_HEADER).is_some(),
    };
    let path = request.path.split('?').next().unwrap_or("");
    let result = match (request.method.as_str(), path) {
        ("GET", "/v1/tools") => Ok(json!({ "tools": catalog::tools_json(false) })),
        ("GET", "/v1/status") => flows::call(&caller, "app_status", json!({})),
        ("GET", "/v1/events") => match flows::call(&caller, "app_status", json!({})) {
            Ok(_) => return stream_events(stream, shared, wanted_terminal(&request.path)),
            Err(err) => Err(err),
        },
        ("POST", "/v1/call") => {
            let is_json = request
                .header("content-type")
                .is_some_and(|t| t.to_ascii_lowercase().starts_with("application/json"));
            if !is_json {
                let err = ApiError::invalid("Send Content-Type: application/json.");
                return write_error(stream, 415, &err);
            }
            call_from_body(&caller, &request.body)
        }
        (_, "/v1/tools" | "/v1/status" | "/v1/events" | "/v1/call") => {
            return write_error(stream, 405, &ApiError::invalid("Method not allowed."));
        }
        _ => {
            return write_error(stream, 404, &ApiError::not_found("Unknown path."));
        }
    };
    match result {
        Ok(value) => {
            let body = json!({ "ok": true, "result": value });
            http::write_json(stream, 200, body.to_string().as_bytes())
        }
        Err(err) => write_error(stream, 400, &err),
    }
}

fn call_from_body(caller: &Caller<'_>, body: &[u8]) -> ApiResult {
    let body: Value = serde_json::from_slice(body)
        .map_err(|err| ApiError::invalid(format!("The body is not JSON: {err}")))?;
    let tool = body
        .get("tool")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::invalid("Missing 'tool'."))?;
    let arguments = body.get("arguments").cloned().unwrap_or_else(|| json!({}));
    flows::call(caller, tool, arguments)
}

/// `?terminal=<id>` de `/v1/events`.
fn wanted_terminal(path: &str) -> Option<&str> {
    let (_, query) = path.split_once('?')?;
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("terminal="))
        .filter(|id| !id.is_empty())
}

fn stream_events(
    mut stream: &TcpStream,
    shared: &Shared,
    terminal: Option<&str>,
) -> io::Result<()> {
    let rx = events::bus().subscribe(terminal);
    http::start_event_stream(stream)?;
    while !shared.stop.load(Ordering::SeqCst) {
        let line = match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(event) => {
                let mut value = serde_json::to_value(&event).unwrap_or_default();
                let known = shared
                    .secrets
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                masking::mask_value(&mut value, &known);
                format!("data: {value}\n\n")
            }
            // Sinal de vida; também descobre que o outro lado foi embora.
            Err(RecvTimeoutError::Timeout) => ": \n\n".to_string(),
            Err(RecvTimeoutError::Disconnected) => break,
        };
        stream.write_all(line.as_bytes())?;
        stream.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(headers: &[(&str, &str)]) -> Request {
        Request {
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..Request::default()
        }
    }

    #[test]
    fn only_local_non_browser_requests_with_the_token_pass() {
        let auth = ("Authorization", "Bearer segredo");
        let status = |headers: &[(&str, &str)]| {
            authorize(&request(headers), 80, "segredo")
                .err()
                .map(|(status, _)| status)
        };
        assert_eq!(status(&[("Host", "127.0.0.1:80"), auth]), None);
        assert_eq!(status(&[("Host", "localhost:80"), auth]), None);
        assert_eq!(status(&[("Host", "127.0.0.1:80")]), Some(401));
        assert_eq!(
            status(&[("Host", "127.0.0.1:80"), ("Authorization", "Bearer x")]),
            Some(401)
        );
        // DNS rebinding: o nome é do atacante, o IP é local.
        assert_eq!(status(&[("Host", "evil.example:80"), auth]), Some(403));
        assert_eq!(status(&[auth]), Some(403));
        // Página da web, mesmo com o código certo.
        for browser in [
            ("Origin", "https://evil.example"),
            ("Origin", "null"),
            ("Sec-Fetch-Site", "cross-site"),
        ] {
            assert_eq!(
                status(&[("Host", "127.0.0.1:80"), auth, browser]),
                Some(403)
            );
        }
    }

    #[test]
    fn events_can_be_limited_to_one_terminal() {
        assert_eq!(wanted_terminal("/v1/events"), None);
        assert_eq!(wanted_terminal("/v1/events?terminal="), None);
        assert_eq!(
            wanted_terminal("/v1/events?a=1&terminal=ab12"),
            Some("ab12")
        );
    }

    #[test]
    fn client_name_is_short_and_clean() {
        assert_eq!(client_name(&request(&[])), "API");
        assert_eq!(
            client_name(&request(&[(CLIENT_HEADER, "claude-code 2.1")])),
            "claude-code 2.1"
        );
        let long = "x".repeat(500);
        assert_eq!(client_name(&request(&[("User-Agent", &long)])).len(), 60);
    }
}
