//! Configuration for the Orbit Relay server, loaded from environment variables.
//!
//! # TLS note
//!
//! `orbit-relay` binds plain HTTP/WebSocket by default and is intended to run
//! behind a TLS-terminating reverse proxy (e.g. Caddy, Traefik, Nginx) in
//! production. Native/optional TLS termination is intentionally deferred as a
//! documented follow-up.

use std::path::PathBuf;
use std::time::Duration;

pub const DEFAULT_BIND: &str = "0.0.0.0:8787";
pub const DEFAULT_WEB_DIR: &str = "./web";
pub const DEFAULT_PAIR_TTL_SECS: u64 = 300;
pub const DEFAULT_MAX_FRAME_BYTES: usize = 256 * 1024;
pub const DEFAULT_RATE_PER_SEC: u32 = 60;
pub const DEFAULT_MAX_DEVICES: usize = 8;
pub const DEFAULT_MAX_PAIR_ATTEMPTS: u32 = 5;
pub const DEFAULT_PING_INTERVAL_SECS: u64 = 30;
pub const DEFAULT_PING_TIMEOUT_SECS: u64 = 60;
pub const DEFAULT_UPDATE_URL: &str =
    "https://api.github.com/repos/cpracideli/orbit/releases/latest";

/// String whose `Debug` output never reveals the value (keeps secrets out of logs).
#[derive(Clone)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretString(<redacted>)")
    }
}

/// Runtime configuration for [`crate::RelayServer`].
#[derive(Debug, Clone)]
pub struct RelayConfig {
    /// Socket address to bind (env: `ORBIT_RELAY_BIND`, default `0.0.0.0:8787`).
    pub bind: String,
    /// Public base URL embedded in pairing QR links
    /// (env: `ORBIT_RELAY_PUBLIC_URL`, defaults to `http://localhost:<port>`).
    pub public_url: String,
    /// Directory served as static files at `/`
    /// (env: `ORBIT_RELAY_WEB_DIR`, default `./web`).
    pub web_dir: PathBuf,
    /// Expiration duration for single-use pairing codes
    /// (env: `ORBIT_RELAY_PAIR_TTL_SECS`, default `300`).
    pub pair_ttl: Duration,
    /// Maximum WebSocket frame/message size in bytes
    /// (env: `ORBIT_RELAY_MAX_FRAME`, default `262144` = 256 KiB).
    pub max_frame_bytes: usize,
    /// Sustained per-connection message rate limit (messages per second)
    /// (env: `ORBIT_RELAY_RATE_PER_SEC`, default `60`).
    pub rate_per_sec: u32,
    /// Maximum simultaneous connected mobile devices per desktop
    /// (env: `ORBIT_RELAY_MAX_DEVICES`, default `8`).
    pub max_devices_per_desktop: usize,
    /// Maximum failed pairing attempts allowed per code before invalidation.
    pub max_pair_attempts: u32,
    /// Interval between server WebSocket pings.
    pub ping_interval: Duration,
    /// Maximum silence before a non-responsive WebSocket is closed.
    pub ping_timeout: Duration,
    /// Base64url P-256 private scalar for VAPID (env: `ORBIT_VAPID_PRIVATE_KEY`).
    /// When absent an ephemeral key is generated at startup.
    pub vapid_private_key: Option<SecretString>,
    /// VAPID `sub` claim (env: `ORBIT_VAPID_SUBJECT`, e.g. `mailto:you@example.com`).
    pub vapid_subject: Option<String>,
    /// Accept plain-http / loopback push endpoints. Never enabled from the
    /// environment: only integration tests set it.
    pub push_allow_insecure_endpoints: bool,
    /// Latest-release endpoint queried by `GET /api/version`
    /// (env: `ORBIT_RELAY_UPDATE_URL`). `None` disables the check
    /// (env: `ORBIT_RELAY_DISABLE_UPDATE_CHECK=1`).
    pub update_check_url: Option<String>,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            bind: DEFAULT_BIND.to_string(),
            public_url: "http://localhost:8787".to_string(),
            web_dir: PathBuf::from(DEFAULT_WEB_DIR),
            pair_ttl: Duration::from_secs(DEFAULT_PAIR_TTL_SECS),
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            rate_per_sec: DEFAULT_RATE_PER_SEC,
            max_devices_per_desktop: DEFAULT_MAX_DEVICES,
            max_pair_attempts: DEFAULT_MAX_PAIR_ATTEMPTS,
            ping_interval: Duration::from_secs(DEFAULT_PING_INTERVAL_SECS),
            ping_timeout: Duration::from_secs(DEFAULT_PING_TIMEOUT_SECS),
            vapid_private_key: None,
            vapid_subject: None,
            push_allow_insecure_endpoints: false,
            update_check_url: Some(DEFAULT_UPDATE_URL.to_string()),
        }
    }
}

impl RelayConfig {
    /// Loads relay configuration from process environment variables.
    pub fn from_env() -> Self {
        Self::from_env_with(|key| std::env::var(key).ok())
    }

    /// Loads relay configuration from an injected environment source.
    ///
    /// Split out from [`Self::from_env`] so tests can supply variables
    /// without mutating the process-global environment (which would race
    /// between tests running in parallel).
    fn from_env_with(get_env: impl Fn(&str) -> Option<String>) -> Self {
        let bind =
            env_string(&get_env, "ORBIT_RELAY_BIND").unwrap_or_else(|| DEFAULT_BIND.to_string());
        let public_url = env_string(&get_env, "ORBIT_RELAY_PUBLIC_URL")
            .unwrap_or_else(|| default_public_url_for_bind(&bind));
        let web_dir = env_string(&get_env, "ORBIT_RELAY_WEB_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_WEB_DIR));
        let pair_ttl_secs = env_parse::<u64>(&get_env, "ORBIT_RELAY_PAIR_TTL_SECS")
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_PAIR_TTL_SECS);
        let max_frame_bytes = env_parse::<usize>(&get_env, "ORBIT_RELAY_MAX_FRAME")
            .filter(|&v| v >= 1024)
            .unwrap_or(DEFAULT_MAX_FRAME_BYTES);
        let rate_per_sec = env_parse::<u32>(&get_env, "ORBIT_RELAY_RATE_PER_SEC")
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_RATE_PER_SEC);
        let max_devices_per_desktop = env_parse::<usize>(&get_env, "ORBIT_RELAY_MAX_DEVICES")
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_MAX_DEVICES);

        Self {
            bind,
            public_url,
            web_dir,
            pair_ttl: Duration::from_secs(pair_ttl_secs),
            max_frame_bytes,
            rate_per_sec,
            max_devices_per_desktop,
            vapid_private_key: env_string(&get_env, "ORBIT_VAPID_PRIVATE_KEY")
                .map(SecretString::new),
            vapid_subject: env_string(&get_env, "ORBIT_VAPID_SUBJECT"),
            update_check_url: (env_string(&get_env, "ORBIT_RELAY_DISABLE_UPDATE_CHECK").as_deref()
                != Some("1"))
            .then(|| {
                env_string(&get_env, "ORBIT_RELAY_UPDATE_URL")
                    .unwrap_or_else(|| DEFAULT_UPDATE_URL.to_string())
            }),
            ..Self::default()
        }
    }
}

fn env_string(get_env: &impl Fn(&str) -> Option<String>, key: &str) -> Option<String> {
    get_env(key)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn env_parse<T: std::str::FromStr>(
    get_env: &impl Fn(&str) -> Option<String>,
    key: &str,
) -> Option<T> {
    env_string(get_env, key)?.parse::<T>().ok()
}

fn default_public_url_for_bind(bind: &str) -> String {
    if let Some(port) = bind.strip_prefix("0.0.0.0:") {
        format!("http://localhost:{port}")
    } else if let Some(port) = bind.strip_prefix("[::]:") {
        format!("http://localhost:{port}")
    } else {
        format!("http://{bind}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Builds a config from an in-memory environment, so tests never touch
    /// (or race on) the process-global environment.
    fn config_from(vars: &[(&str, &str)]) -> RelayConfig {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        RelayConfig::from_env_with(|key| map.get(key).cloned())
    }

    fn assert_defaults(config: &RelayConfig) {
        assert_eq!(config.bind, DEFAULT_BIND);
        assert_eq!(config.public_url, "http://localhost:8787");
        assert_eq!(config.web_dir, PathBuf::from(DEFAULT_WEB_DIR));
        assert_eq!(config.pair_ttl, Duration::from_secs(DEFAULT_PAIR_TTL_SECS));
        assert_eq!(config.max_frame_bytes, DEFAULT_MAX_FRAME_BYTES);
        assert_eq!(config.rate_per_sec, DEFAULT_RATE_PER_SEC);
        assert_eq!(config.max_devices_per_desktop, DEFAULT_MAX_DEVICES);
        assert_eq!(config.max_pair_attempts, DEFAULT_MAX_PAIR_ATTEMPTS);
        assert_eq!(
            config.ping_interval,
            Duration::from_secs(DEFAULT_PING_INTERVAL_SECS)
        );
        assert_eq!(
            config.ping_timeout,
            Duration::from_secs(DEFAULT_PING_TIMEOUT_SECS)
        );
        assert!(config.vapid_private_key.is_none());
        assert!(config.vapid_subject.is_none());
        assert!(!config.push_allow_insecure_endpoints);
        assert_eq!(config.update_check_url.as_deref(), Some(DEFAULT_UPDATE_URL));
    }

    #[test]
    fn update_check_url_can_be_overridden_or_disabled() {
        let url = ("ORBIT_RELAY_UPDATE_URL", "http://127.0.0.1:9/latest");
        assert_eq!(config_from(&[url]).update_check_url.as_deref(), Some(url.1));
        let disabled = config_from(&[url, ("ORBIT_RELAY_DISABLE_UPDATE_CHECK", "1")]);
        assert_eq!(disabled.update_check_url, None);
        let not_disabled = config_from(&[("ORBIT_RELAY_DISABLE_UPDATE_CHECK", "0")]);
        assert!(not_disabled.update_check_url.is_some());
    }

    #[test]
    fn empty_environment_yields_defaults() {
        assert_defaults(&config_from(&[]));
    }

    #[test]
    fn default_impl_matches_empty_environment() {
        assert_defaults(&RelayConfig::default());
    }

    #[test]
    fn all_variables_are_read() {
        let config = config_from(&[
            ("ORBIT_RELAY_BIND", "127.0.0.1:9000"),
            ("ORBIT_RELAY_PUBLIC_URL", "https://relay.example.com"),
            ("ORBIT_RELAY_WEB_DIR", "/srv/orbit/web"),
            ("ORBIT_RELAY_PAIR_TTL_SECS", "60"),
            ("ORBIT_RELAY_MAX_FRAME", "65536"),
            ("ORBIT_RELAY_RATE_PER_SEC", "10"),
            ("ORBIT_RELAY_MAX_DEVICES", "3"),
            ("ORBIT_VAPID_PRIVATE_KEY", "private-scalar"),
            ("ORBIT_VAPID_SUBJECT", "mailto:ops@example.com"),
        ]);
        assert_eq!(config.bind, "127.0.0.1:9000");
        assert_eq!(config.public_url, "https://relay.example.com");
        assert_eq!(config.web_dir, PathBuf::from("/srv/orbit/web"));
        assert_eq!(config.pair_ttl, Duration::from_secs(60));
        assert_eq!(config.max_frame_bytes, 65536);
        assert_eq!(config.rate_per_sec, 10);
        assert_eq!(config.max_devices_per_desktop, 3);
        assert_eq!(
            config.vapid_private_key.as_ref().map(|k| k.expose()),
            Some("private-scalar")
        );
        assert_eq!(
            config.vapid_subject.as_deref(),
            Some("mailto:ops@example.com")
        );
        // Fields without an environment variable keep their defaults.
        assert_eq!(config.max_pair_attempts, DEFAULT_MAX_PAIR_ATTEMPTS);
        assert_eq!(
            config.ping_interval,
            Duration::from_secs(DEFAULT_PING_INTERVAL_SECS)
        );
        assert_eq!(
            config.ping_timeout,
            Duration::from_secs(DEFAULT_PING_TIMEOUT_SECS)
        );
        assert!(!config.push_allow_insecure_endpoints);
    }

    #[test]
    fn values_are_trimmed() {
        let config = config_from(&[
            ("ORBIT_RELAY_BIND", "  127.0.0.1:9001\t"),
            ("ORBIT_RELAY_PUBLIC_URL", " https://relay.example.com "),
            ("ORBIT_RELAY_WEB_DIR", "  ./public "),
            ("ORBIT_RELAY_PAIR_TTL_SECS", " 45 "),
            ("ORBIT_VAPID_PRIVATE_KEY", " key "),
            ("ORBIT_VAPID_SUBJECT", " mailto:ops@example.com "),
        ]);
        assert_eq!(config.bind, "127.0.0.1:9001");
        assert_eq!(config.public_url, "https://relay.example.com");
        assert_eq!(config.web_dir, PathBuf::from("./public"));
        assert_eq!(config.pair_ttl, Duration::from_secs(45));
        assert_eq!(
            config.vapid_private_key.as_ref().map(|k| k.expose()),
            Some("key")
        );
        assert_eq!(
            config.vapid_subject.as_deref(),
            Some("mailto:ops@example.com")
        );
    }

    #[test]
    fn empty_and_whitespace_values_fall_back_to_defaults() {
        for blank in ["", " ", "\t\n"] {
            let config = config_from(&[
                ("ORBIT_RELAY_BIND", blank),
                ("ORBIT_RELAY_PUBLIC_URL", blank),
                ("ORBIT_RELAY_WEB_DIR", blank),
                ("ORBIT_RELAY_PAIR_TTL_SECS", blank),
                ("ORBIT_RELAY_MAX_FRAME", blank),
                ("ORBIT_RELAY_RATE_PER_SEC", blank),
                ("ORBIT_RELAY_MAX_DEVICES", blank),
                ("ORBIT_VAPID_PRIVATE_KEY", blank),
                ("ORBIT_VAPID_SUBJECT", blank),
            ]);
            assert_defaults(&config);
        }
    }

    #[test]
    fn invalid_numbers_fall_back_to_defaults() {
        // Non-numeric, fractional, signed-negative, internally spaced and
        // overflowing values are all rejected by the parser.
        for invalid in [
            "abc",
            "1.5",
            "-1",
            "6 0",
            "0x10",
            "99999999999999999999999999999999",
        ] {
            let config = config_from(&[
                ("ORBIT_RELAY_PAIR_TTL_SECS", invalid),
                ("ORBIT_RELAY_MAX_FRAME", invalid),
                ("ORBIT_RELAY_RATE_PER_SEC", invalid),
                ("ORBIT_RELAY_MAX_DEVICES", invalid),
            ]);
            assert_eq!(
                config.pair_ttl,
                Duration::from_secs(DEFAULT_PAIR_TTL_SECS),
                "pair_ttl for {invalid:?}"
            );
            assert_eq!(
                config.max_frame_bytes, DEFAULT_MAX_FRAME_BYTES,
                "max_frame_bytes for {invalid:?}"
            );
            assert_eq!(
                config.rate_per_sec, DEFAULT_RATE_PER_SEC,
                "rate_per_sec for {invalid:?}"
            );
            assert_eq!(
                config.max_devices_per_desktop, DEFAULT_MAX_DEVICES,
                "max_devices_per_desktop for {invalid:?}"
            );
        }
    }

    #[test]
    fn rate_per_sec_overflow_of_u32_falls_back() {
        // One past u32::MAX: valid for the wider types, invalid for u32.
        let config = config_from(&[("ORBIT_RELAY_RATE_PER_SEC", "4294967296")]);
        assert_eq!(config.rate_per_sec, DEFAULT_RATE_PER_SEC);
        let config = config_from(&[("ORBIT_RELAY_RATE_PER_SEC", "4294967295")]);
        assert_eq!(config.rate_per_sec, u32::MAX);
    }

    #[test]
    fn zero_and_below_minimum_values_fall_back() {
        let config = config_from(&[
            ("ORBIT_RELAY_PAIR_TTL_SECS", "0"),
            ("ORBIT_RELAY_MAX_FRAME", "1023"),
            ("ORBIT_RELAY_RATE_PER_SEC", "0"),
            ("ORBIT_RELAY_MAX_DEVICES", "0"),
        ]);
        assert_eq!(config.pair_ttl, Duration::from_secs(DEFAULT_PAIR_TTL_SECS));
        assert_eq!(config.max_frame_bytes, DEFAULT_MAX_FRAME_BYTES);
        assert_eq!(config.rate_per_sec, DEFAULT_RATE_PER_SEC);
        assert_eq!(config.max_devices_per_desktop, DEFAULT_MAX_DEVICES);

        let config = config_from(&[("ORBIT_RELAY_MAX_FRAME", "0")]);
        assert_eq!(config.max_frame_bytes, DEFAULT_MAX_FRAME_BYTES);
    }

    #[test]
    fn minimum_valid_values_are_accepted() {
        let config = config_from(&[
            ("ORBIT_RELAY_PAIR_TTL_SECS", "1"),
            ("ORBIT_RELAY_MAX_FRAME", "1024"),
            ("ORBIT_RELAY_RATE_PER_SEC", "1"),
            ("ORBIT_RELAY_MAX_DEVICES", "1"),
        ]);
        assert_eq!(config.pair_ttl, Duration::from_secs(1));
        assert_eq!(config.max_frame_bytes, 1024);
        assert_eq!(config.rate_per_sec, 1);
        assert_eq!(config.max_devices_per_desktop, 1);
    }

    #[test]
    fn signed_and_zero_padded_numbers_are_accepted() {
        // Current parser behaviour: Rust's integer FromStr accepts a
        // leading '+' and leading zeros.
        let config = config_from(&[
            ("ORBIT_RELAY_PAIR_TTL_SECS", "+90"),
            ("ORBIT_RELAY_RATE_PER_SEC", "0060"),
        ]);
        assert_eq!(config.pair_ttl, Duration::from_secs(90));
        assert_eq!(config.rate_per_sec, 60);
    }

    #[test]
    fn one_invalid_variable_does_not_affect_the_others() {
        let config = config_from(&[
            ("ORBIT_RELAY_BIND", "127.0.0.1:9002"),
            ("ORBIT_RELAY_PAIR_TTL_SECS", "not-a-number"),
            ("ORBIT_RELAY_MAX_DEVICES", "2"),
        ]);
        assert_eq!(config.bind, "127.0.0.1:9002");
        assert_eq!(config.public_url, "http://127.0.0.1:9002");
        assert_eq!(config.pair_ttl, Duration::from_secs(DEFAULT_PAIR_TTL_SECS));
        assert_eq!(config.max_devices_per_desktop, 2);
    }

    #[test]
    fn public_url_defaults_from_bind() {
        for (bind, expected) in [
            ("0.0.0.0:8787", "http://localhost:8787"),
            ("0.0.0.0:9000", "http://localhost:9000"),
            ("[::]:9000", "http://localhost:9000"),
            ("127.0.0.1:9000", "http://127.0.0.1:9000"),
            ("localhost:9000", "http://localhost:9000"),
            ("[::1]:9000", "http://[::1]:9000"),
        ] {
            let config = config_from(&[("ORBIT_RELAY_BIND", bind)]);
            assert_eq!(config.public_url, expected, "bind {bind:?}");
        }
    }

    #[test]
    fn explicit_public_url_wins_over_bind_derivation() {
        let config = config_from(&[
            ("ORBIT_RELAY_BIND", "0.0.0.0:9000"),
            ("ORBIT_RELAY_PUBLIC_URL", "https://relay.example.com/"),
        ]);
        // Kept verbatim (trailing slash included): no normalisation today.
        assert_eq!(config.public_url, "https://relay.example.com/");
    }

    #[test]
    fn fields_without_env_vars_ignore_the_environment() {
        // No variable is read for these fields today, even plausibly named
        // ones; they always keep their defaults.
        let config = config_from(&[
            ("ORBIT_RELAY_MAX_PAIR_ATTEMPTS", "99"),
            ("ORBIT_RELAY_PING_INTERVAL_SECS", "1"),
            ("ORBIT_RELAY_PING_TIMEOUT_SECS", "2"),
            ("ORBIT_RELAY_PUSH_ALLOW_INSECURE_ENDPOINTS", "true"),
        ]);
        assert_eq!(config.max_pair_attempts, DEFAULT_MAX_PAIR_ATTEMPTS);
        assert_eq!(
            config.ping_interval,
            Duration::from_secs(DEFAULT_PING_INTERVAL_SECS)
        );
        assert_eq!(
            config.ping_timeout,
            Duration::from_secs(DEFAULT_PING_TIMEOUT_SECS)
        );
        assert!(!config.push_allow_insecure_endpoints);
    }

    #[test]
    fn vapid_values_are_not_validated_here() {
        // Any non-blank string is stored as-is; key/subject validation
        // happens later (push setup), not in config loading.
        let config = config_from(&[
            ("ORBIT_VAPID_PRIVATE_KEY", "not-a-real-key"),
            ("ORBIT_VAPID_SUBJECT", "not-a-mailto"),
        ]);
        assert_eq!(
            config.vapid_private_key.as_ref().map(|k| k.expose()),
            Some("not-a-real-key")
        );
        assert_eq!(config.vapid_subject.as_deref(), Some("not-a-mailto"));
    }

    #[test]
    fn secret_string_debug_never_reveals_the_value() {
        let secret = SecretString::new("super-secret-value");
        assert_eq!(format!("{secret:?}"), "SecretString(<redacted>)");
        assert_eq!(secret.expose(), "super-secret-value");

        let config = config_from(&[("ORBIT_VAPID_PRIVATE_KEY", "super-secret-value")]);
        let debug = format!("{config:?}");
        assert!(!debug.contains("super-secret-value"), "debug: {debug}");
        assert!(debug.contains("SecretString(<redacted>)"), "debug: {debug}");
    }

    #[test]
    fn unvalidated_bind_is_kept_verbatim_current_behaviour() {
        // Characterization of current behaviour (declared in the PR, not
        // fixed here): the bind string is not validated at load time, and
        // an unbracketed IPv6 bind produces a malformed derived public URL.
        // The invalid bind only surfaces later, when the server binds.
        let config = config_from(&[("ORBIT_RELAY_BIND", "not-an-address")]);
        assert_eq!(config.bind, "not-an-address");
        assert_eq!(config.public_url, "http://not-an-address");

        let config = config_from(&[("ORBIT_RELAY_BIND", "::1:9000")]);
        assert_eq!(config.bind, "::1:9000");
        assert_eq!(config.public_url, "http://::1:9000");
    }
}
