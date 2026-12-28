//! `GET /api/version`: the relay version and the latest published release.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{RawQuery, State};
use axum::http::header::CACHE_CONTROL;
use axum::response::IntoResponse;
use axum::Json;
use chrono::{DateTime, SecondsFormat, Utc};
use orbit_core::remote::{is_newer_version, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tokio::time::Instant;
use tracing::debug;

use crate::state::RelayState;

const RELAY_VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES_PAGE: &str = "https://github.com/cpracideli/orbit/releases/latest";
const CACHE_TTL: Duration = Duration::from_secs(30 * 60);
const REFRESH_COOLDOWN: Duration = Duration::from_secs(60);
const FETCH_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Clone)]
struct Release {
    version: String,
    url: String,
    checked_at: DateTime<Utc>,
}

#[derive(Default)]
struct Cache {
    attempted_at: Option<Instant>,
    /// Last successful answer, kept when a later check fails.
    release: Option<Release>,
}

/// In-memory cache of the latest release. The lock is held during the fetch so
/// concurrent requests share a single call.
#[derive(Default)]
pub(crate) struct ReleaseCheck {
    cache: Arc<Mutex<Cache>>,
}

impl ReleaseCheck {
    async fn latest(&self, url: &str, refresh: bool) -> Option<Release> {
        let mut cache = self.cache.clone().lock_owned().await;
        if !is_due(cache.attempted_at.map(|at| at.elapsed()), refresh) {
            return cache.release.clone();
        }
        let url = url.to_string();
        // A separate task, so a client that disconnects does not abort the check.
        let task = tokio::spawn(async move {
            let fetched = fetch_release(&url).await;
            cache.attempted_at = Some(Instant::now());
            match fetched {
                Ok(release) => cache.release = Some(release),
                Err(error) => debug!(%error, "release check failed"),
            }
            cache.release.clone()
        });
        task.await.ok().flatten()
    }
}

/// Whether a new check is needed, given the age of the previous attempt.
fn is_due(age: Option<Duration>, refresh: bool) -> bool {
    let max_age = if refresh { REFRESH_COOLDOWN } else { CACHE_TTL };
    age.is_none_or(|age| age >= max_age)
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: Option<String>,
}

async fn fetch_release(url: &str) -> Result<Release, String> {
    let client = reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .user_agent(concat!("orbit-relay/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let body = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?
        .bytes()
        .await
        .map_err(|e| e.to_string())?;
    parse_release(&body).ok_or_else(|| "unexpected release payload".to_string())
}

fn parse_release(body: &[u8]) -> Option<Release> {
    let release: GithubRelease = serde_json::from_slice(body).ok()?;
    let tag = release.tag_name.trim();
    let version = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
    if version.is_empty() {
        return None;
    }
    Some(Release {
        version: version.to_string(),
        url: release
            .html_url
            .filter(|url| url.starts_with("https://"))
            .unwrap_or_else(|| RELEASES_PAGE.to_string()),
        checked_at: Utc::now(),
    })
}

#[derive(Serialize)]
struct VersionResponse {
    relay_version: &'static str,
    protocol_version: u32,
    latest_version: Option<String>,
    latest_url: Option<String>,
    relay_update_available: bool,
    /// Time of the last successful check (RFC 3339).
    checked_at: Option<String>,
}

pub(crate) async fn api_version(
    State(state): State<Arc<RelayState>>,
    RawQuery(query): RawQuery,
) -> impl IntoResponse {
    let refresh = query.is_some_and(|q| q.split('&').any(|pair| pair == "refresh=1"));
    let release = match &state.config.update_check_url {
        Some(url) => state.release_check.latest(url, refresh).await,
        None => None,
    };
    let response = VersionResponse {
        relay_version: RELAY_VERSION,
        protocol_version: PROTOCOL_VERSION,
        relay_update_available: release
            .as_ref()
            .is_some_and(|r| is_newer_version(RELAY_VERSION, &r.version)),
        checked_at: release
            .as_ref()
            .map(|r| r.checked_at.to_rfc3339_opts(SecondsFormat::Secs, true)),
        latest_version: release.as_ref().map(|r| r.version.clone()),
        latest_url: release.map(|r| r.url),
    };
    ([(CACHE_CONTROL, "no-store")], Json(response))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_is_due_after_ttl_or_refresh_cooldown() {
        let secs = Duration::from_secs;
        assert!(is_due(None, false));
        assert!(!is_due(Some(secs(29 * 60)), false));
        assert!(is_due(Some(CACHE_TTL), false));
        assert!(!is_due(Some(secs(59)), true));
        assert!(is_due(Some(REFRESH_COOLDOWN), true));
    }

    #[test]
    fn release_payload_is_normalized() {
        let release =
            parse_release(br#"{"tag_name":"v1.2.3","html_url":"https://example.com/r"}"#).unwrap();
        assert_eq!(release.version, "1.2.3");
        assert_eq!(release.url, "https://example.com/r");

        for body in [
            r#"{"tag_name":"1.2.3","html_url":"javascript:alert(1)"}"#,
            r#"{"tag_name":"1.2.3","html_url":null}"#,
            r#"{"tag_name":"1.2.3"}"#,
        ] {
            assert_eq!(parse_release(body.as_bytes()).unwrap().url, RELEASES_PAGE);
        }

        assert!(parse_release(br#"{"tag_name":"v"}"#).is_none());
        assert!(parse_release(br#"{"message":"rate limited"}"#).is_none());
        assert!(parse_release(b"<html>").is_none());
    }
}
