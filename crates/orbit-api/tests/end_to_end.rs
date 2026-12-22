//! Servidor de verdade numa porta local, chamado pelo cliente do `orbit mcp`, com uma
//! interface de mentira no lugar do app.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use orbit_api::client::Client;
use orbit_api::events::{bus, Event};
use orbit_api::server::{Call, ReplyBody, Server};
use orbit_api::{discovery, ApiError};
use serde_json::json;

/// Os avisos são um canal só por processo, e desligar um servidor o limpa: um teste por vez.
fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ALONE.lock().unwrap_or_else(|err| err.into_inner())
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("orbit-api-{name}-{}", discovery::random_token()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fake_app(call: Call) -> bool {
    let body = match call.tool.as_str() {
        "app_status" => ReplyBody::Done(Ok(json!({
            "client": call.client, "read_only": call.read_only
        }))),
        "read_terminal" => {
            ReplyBody::Work(Box::new(|| Ok(json!({ "output": "TOKEN=valor-do-cofre" }))))
        }
        _ => ReplyBody::Done(Err(ApiError::new("read_only", "Read-only."))),
    };
    call.respond(body, vec!["valor-do-cofre".to_string()]);
    true
}

fn raw(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = stream.read_to_string(&mut out);
    out
}

#[test]
fn client_reaches_the_app_and_secrets_stay_inside() {
    let _alone = alone();
    let dir = temp_dir("client");
    let server = Server::start(&dir, "1.2.3", Arc::new(fake_app)).unwrap();
    let info = discovery::read(&dir).unwrap();
    assert_eq!(info.port, server.port());

    let client = Client {
        config_dir: dir.clone(),
        read_only: true,
    };
    let status = client.call("teste 1", "app_status", json!({})).unwrap();
    assert_eq!(status, json!({ "client": "teste 1", "read_only": true }));
    let read = client
        .call("teste", "read_terminal", json!({ "terminal": "a" }))
        .unwrap();
    assert_eq!(read["output"], json!("TOKEN=••••"));
    let err = client.call("teste", "rename_group", json!({})).unwrap_err();
    assert_eq!(err.code, "read_only");

    drop(server);
    assert!(discovery::read(&dir).is_none());
    let err = client.call("teste", "app_status", json!({})).unwrap_err();
    assert_eq!(err.code, "orbit_closed");
    std::thread::sleep(Duration::from_millis(100));
    assert!(TcpStream::connect(("127.0.0.1", info.port)).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn strangers_get_nothing() {
    let _alone = alone();
    let dir = temp_dir("auth");
    let server = Server::start(&dir, "1", Arc::new(|_| panic!("não pode chegar ao app"))).unwrap();
    let token = discovery::read(&dir).unwrap().token;
    let port = server.port();
    let get = |headers: &str| raw(port, &format!("GET /v1/status HTTP/1.1\r\n{headers}\r\n"));

    let host = format!("Host: 127.0.0.1:{port}\r\n");
    let auth = format!("Authorization: Bearer {token}\r\n");
    assert!(get(&host).starts_with("HTTP/1.1 401"));
    assert!(get(&format!("{host}Authorization: Bearer x\r\n")).starts_with("HTTP/1.1 401"));
    assert!(get(&format!("Host: evil.example\r\n{auth}")).starts_with("HTTP/1.1 403"));
    assert!(get(&format!("{host}{auth}Origin: http://localhost\r\n")).starts_with("HTTP/1.1 403"));
    // Pré-voo de CORS: sem nenhum cabeçalho que autorize a página.
    let preflight = raw(
        port,
        &format!("OPTIONS /v1/call HTTP/1.1\r\n{host}Origin: https://evil.example\r\n\r\n"),
    );
    assert!(preflight.starts_with("HTTP/1.1 403"));
    assert!(!preflight.to_ascii_lowercase().contains("access-control"));
    // Formulário de página (sem pré-voo) não passa nem com o código.
    let form = raw(
        port,
        &format!(
            "POST /v1/call HTTP/1.1\r\n{host}{auth}Content-Type: text/plain\r\n\
             Content-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert!(form.starts_with("HTTP/1.1 415"));
    assert!(raw(port, "lixo\r\n\r\n").starts_with("HTTP/1.1 400"));
    drop(server);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn events_stream_until_the_api_goes_off() {
    let _alone = alone();
    let dir = temp_dir("events");
    let server = Server::start(&dir, "1", Arc::new(fake_app)).unwrap();
    let info = discovery::read(&dir).unwrap();
    let mut stream = TcpStream::connect(("127.0.0.1", info.port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .write_all(
            format!(
                "GET /v1/events HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\n\r\n",
                info.port, info.token
            )
            .as_bytes(),
        )
        .unwrap();
    while !bus().has_subscribers() {
        std::thread::sleep(Duration::from_millis(5));
    }
    bus().publish(Event::PromptReady {
        terminal: "t1".into(),
    });
    std::thread::sleep(Duration::from_millis(100));
    drop(server);
    let mut out = String::new();
    let _ = stream.read_to_string(&mut out);
    assert!(out.contains("text/event-stream"));
    assert!(
        out.contains(r#"data: {"event":"prompt_ready","terminal":"t1"}"#),
        "{out}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
