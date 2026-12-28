//! `GET /api/version` against a local mock of the GitHub release endpoint.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::Router;
use orbit_relay::{RelayConfig, RelayServer};
use serde_json::Value;
use tokio::net::TcpListener;

/// Serves `body` with `status` and counts the calls.
async fn spawn_mock(status: StatusCode, body: &'static str) -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let app = Router::new().route(
        "/latest",
        get(move |headers: HeaderMap| async move {
            counter.fetch_add(1, Ordering::SeqCst);
            let agent = headers["user-agent"].to_str().unwrap();
            assert_eq!(agent, concat!("orbit-relay/", env!("CARGO_PKG_VERSION")));
            (status, body)
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/latest", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, hits)
}

async fn spawn_relay(update_check_url: Option<String>) -> String {
    let config = RelayConfig {
        bind: "127.0.0.1:0".to_string(),
        update_check_url,
        ..RelayConfig::default()
    };
    let server = RelayServer::bind(config, None).await.unwrap();
    let base = format!("http://{}", server.local_addr);
    tokio::spawn(server.serve_with_shutdown(std::future::pending()));
    base
}

async fn version(url: String) -> Value {
    let response = reqwest::get(url).await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    serde_json::from_slice(&response.bytes().await.unwrap()).unwrap()
}

fn assert_no_release(body: &Value) {
    assert_eq!(body["relay_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(body["protocol_version"], 2);
    assert_eq!(body["latest_version"], Value::Null);
    assert_eq!(body["latest_url"], Value::Null);
    assert_eq!(body["relay_update_available"], false);
    assert_eq!(body["checked_at"], Value::Null);
}

#[tokio::test]
async fn reports_newer_release_and_caches_it() {
    let (url, hits) = spawn_mock(
        StatusCode::OK,
        r#"{"tag_name":"v999.0.0","html_url":"https://example.com/release"}"#,
    )
    .await;
    let base = spawn_relay(Some(url)).await;

    let first = version(format!("{base}/api/version")).await;
    assert_eq!(first["relay_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(first["latest_version"], "999.0.0");
    assert_eq!(first["latest_url"], "https://example.com/release");
    assert_eq!(first["relay_update_available"], true);
    assert!(first["checked_at"].is_string());

    // Cache hit, including a forced refresh inside the cooldown.
    assert_eq!(version(format!("{base}/api/version")).await, first);
    assert_eq!(
        version(format!("{base}/api/version?refresh=1")).await,
        first
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn concurrent_requests_share_one_check() {
    let (url, hits) = spawn_mock(StatusCode::OK, r#"{"tag_name":"v0.0.1"}"#).await;
    let base = spawn_relay(Some(url)).await;
    let endpoint = format!("{base}/api/version");

    let (a, b) = tokio::join!(version(endpoint.clone()), version(endpoint));
    assert_eq!(a, b);
    assert_eq!(a["relay_update_available"], false);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn unreachable_or_failing_upstream_is_not_an_error() {
    // Bind and drop, so nothing listens on the port.
    let closed = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let base = spawn_relay(Some(format!("http://{closed}/latest"))).await;
    assert_no_release(&version(format!("{base}/api/version")).await);

    let (url, hits) = spawn_mock(StatusCode::FORBIDDEN, r#"{"tag_name":"v999.0.0"}"#).await;
    let base = spawn_relay(Some(url)).await;
    assert_no_release(&version(format!("{base}/api/version")).await);
    // Failures are cached too.
    assert_no_release(&version(format!("{base}/api/version?refresh=1")).await);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn disabled_check_reports_no_release() {
    let base = spawn_relay(None).await;
    assert_no_release(&version(format!("{base}/api/version?refresh=1")).await);
}
