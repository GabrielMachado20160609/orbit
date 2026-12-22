//! Hot reload of `config.toml` and the `themes/` folder.
//!
//! Pure helpers ([`parse_config`], [`evaluate_reload`], [`Debouncer`]) hold the decision logic and
//! are unit tested; [`ConfigWatcher`] feeds them with `notify` filesystem events.

use crate::i18n::trf;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::storage::{AppConfig, CONFIG_FILE_NAME};

/// Quiet period required after the last filesystem event before a reload runs.
pub const RELOAD_DEBOUNCE: Duration = Duration::from_millis(300);

/// Invalid `config.toml`, with the 1-based line of the problem when known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub line: Option<usize>,
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => f.write_str(&trf(
                "config.toml inválido na linha {line}: {message}",
                &[("line", &line), ("message", &self.message)],
            )),
            None => f.write_str(&trf(
                "config.toml inválido: {message}",
                &[("message", &self.message)],
            )),
        }
    }
}

/// Parse and sanitize a `config.toml` body.
pub fn parse_config(raw: &str) -> Result<AppConfig, ConfigError> {
    match toml::from_str::<AppConfig>(raw) {
        Ok(cfg) => Ok(cfg.sanitized()),
        Err(err) => {
            let line = err
                .span()
                .map(|span| raw[..span.start.min(raw.len())].matches('\n').count() + 1);
            Err(ConfigError {
                line,
                message: err.message().lines().next().unwrap_or("erro").to_string(),
            })
        }
    }
}

/// Result of comparing a freshly read `config.toml` with the running config.
#[derive(Debug, Clone, PartialEq)]
pub enum ReloadOutcome {
    /// New valid config that differs from the current one.
    Applied(Box<AppConfig>),
    /// Valid, but identical to the running config (e.g. our own save echoing back).
    Unchanged,
    /// Invalid: the caller must keep the previous config and surface the error.
    Rejected(ConfigError),
}

/// Decide what to do with `raw` given the running `current` config.
pub fn evaluate_reload(raw: &str, current: &AppConfig) -> ReloadOutcome {
    match parse_config(raw) {
        Ok(next) if &next == current => ReloadOutcome::Unchanged,
        Ok(next) => ReloadOutcome::Applied(Box::new(next)),
        Err(err) => ReloadOutcome::Rejected(err),
    }
}

/// Coalesces bursts of events into one trigger after [`RELOAD_DEBOUNCE`] of silence.
#[derive(Debug, Default, Clone)]
pub struct Debouncer {
    last_event: Option<Instant>,
}

impl Debouncer {
    pub fn note_event(&mut self, now: Instant) {
        self.last_event = Some(now);
    }

    /// `true` once, when the quiet window has elapsed since the last event.
    pub fn take_ready(&mut self, now: Instant) -> bool {
        match self.last_event {
            Some(at) if now.duration_since(at) >= RELOAD_DEBOUNCE => {
                self.last_event = None;
                true
            }
            _ => false,
        }
    }
}

/// What changed on disk since the last poll.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReloadTrigger {
    pub config: bool,
    pub themes: bool,
}

impl ReloadTrigger {
    pub fn any(self) -> bool {
        self.config || self.themes
    }
}

/// Which watched file an event is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watched {
    Config,
    Themes,
}

type Waker = Box<dyn Fn() + Send + Sync>;

/// `notify`-backed watcher for `config.toml` and `themes/`.
pub struct ConfigWatcher {
    _watcher: Option<RecommendedWatcher>,
    rx: Receiver<(Watched, Instant)>,
    waker: Arc<OnceLock<Waker>>,
    config_debounce: Debouncer,
    themes_debounce: Debouncer,
}

impl ConfigWatcher {
    /// Start watching. Failure to attach (unsupported FS, missing dir) leaves an inert watcher.
    pub fn new(config_dir: &Path, themes_dir: &Path) -> Self {
        let (tx, rx) = channel();
        let waker: Arc<OnceLock<Waker>> = Arc::default();
        let on_change = Arc::clone(&waker);
        let config_path = config_dir.join(CONFIG_FILE_NAME);
        let themes = themes_dir.to_path_buf();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else { return };
            if event.kind.is_access() {
                return;
            }
            // The folder also holds state.json, written after every command: only the
            // files that matter here may wake the app.
            let mut relevant = false;
            for path in &event.paths {
                let what = if path == &config_path {
                    Watched::Config
                } else if path.starts_with(&themes) {
                    Watched::Themes
                } else {
                    continue;
                };
                relevant = true;
                let _ = tx.send((what, Instant::now()));
            }
            if let Some(wake) = on_change.get().filter(|_| relevant) {
                wake();
            }
        })
        .ok()
        .and_then(|mut w| {
            w.watch(config_dir, RecursiveMode::NonRecursive).ok()?;
            let _ = w.watch(themes_dir, RecursiveMode::NonRecursive);
            Some(w)
        });
        Self {
            _watcher: watcher,
            rx,
            waker,
            config_debounce: Debouncer::default(),
            themes_debounce: Debouncer::default(),
        }
    }

    pub fn is_active(&self) -> bool {
        self._watcher.is_some()
    }

    /// Call `wake` (from the watcher's thread) whenever a watched file changes, so nobody has
    /// to poll on a timer. The reload is due [`RELOAD_DEBOUNCE`] later. Only the first call
    /// counts.
    pub fn set_waker(&self, wake: impl Fn() + Send + Sync + 'static) {
        let _ = self.waker.set(Box::new(wake));
    }

    /// Drain pending events and report what is due for reload (debounced).
    pub fn poll(&mut self) -> ReloadTrigger {
        self.poll_at(Instant::now())
    }

    pub fn poll_at(&mut self, now: Instant) -> ReloadTrigger {
        while let Ok((what, at)) = self.rx.try_recv() {
            match what {
                Watched::Config => self.config_debounce.note_event(at),
                Watched::Themes => self.themes_debounce.note_event(at),
            }
        }
        ReloadTrigger {
            config: self.config_debounce.take_ready(now),
            themes: self.themes_debounce.take_ready(now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_config_is_applied() {
        let current = AppConfig::default();
        let out = evaluate_reload("accent = \"#ff8800\"\n", &current);
        match out {
            ReloadOutcome::Applied(cfg) => assert_eq!(cfg.accent.as_deref(), Some("#ff8800")),
            other => panic!("esperado Applied, veio {other:?}"),
        }
    }

    #[test]
    fn identical_config_is_unchanged() {
        let current = AppConfig::default();
        assert_eq!(evaluate_reload("", &current), ReloadOutcome::Unchanged);
    }

    #[test]
    fn invalid_toml_is_rejected_with_line_number() {
        let current = AppConfig::default();
        let raw = "font_size = 14\ntheme = \"orbit-dark\"\naccent = [not valid\n";
        match evaluate_reload(raw, &current) {
            ReloadOutcome::Rejected(err) => {
                assert_eq!(err.line, Some(3));
                assert!(err.to_string().contains("linha 3"), "{err}");
            }
            other => panic!("esperado Rejected, veio {other:?}"),
        }
    }

    #[test]
    fn wrong_type_reports_its_line() {
        let err = parse_config("theme = \"orbit-dark\"\nfont_size = \"grande\"\n").unwrap_err();
        assert_eq!(err.line, Some(2));
    }

    #[test]
    fn debouncer_fires_once_after_quiet_window() {
        let t0 = Instant::now();
        let mut d = Debouncer::default();
        assert!(!d.take_ready(t0));
        d.note_event(t0);
        d.note_event(t0 + Duration::from_millis(200));
        assert!(!d.take_ready(t0 + Duration::from_millis(400)));
        assert!(d.take_ready(t0 + Duration::from_millis(500)));
        assert!(!d.take_ready(t0 + Duration::from_millis(900)));
    }

    #[test]
    fn watcher_detects_config_and_theme_writes() {
        let dir = std::env::temp_dir().join(format!("orbit-reload-{}", std::process::id()));
        let themes = dir.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        let mut w = ConfigWatcher::new(&dir, &themes);
        if !w.is_active() {
            return;
        }
        let (woken_tx, woken) = channel();
        w.set_waker(move || {
            let _ = woken_tx.send(());
        });
        std::fs::write(dir.join("state.json"), "{}").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(woken.try_recv().is_err(), "state.json must not wake");

        std::fs::write(dir.join(CONFIG_FILE_NAME), "font_size = 15\n").unwrap();
        std::fs::write(themes.join("x.toml"), "a = 1\n").unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(woken.try_recv().is_ok(), "config.toml must wake");
        let trig = w.poll_at(Instant::now() + Duration::from_millis(400));
        assert!(trig.config && trig.themes, "{trig:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
