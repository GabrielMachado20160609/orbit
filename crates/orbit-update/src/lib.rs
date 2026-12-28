//! Finds, verifies and installs Orbit releases. Blocking code, without Iced or tokio, shared by
//! the desktop app and `orbit-server`.
//!
//! Every download goes through the same chain and stops at the first failure: GPG signature over
//! `SHA256SUMS`, version binding (`RELEASE_VERSION`), size cap, SHA-256 equal to both the signed
//! line and the digest published by GitHub, and the executable header.

mod download;
mod error;
#[cfg(unix)]
pub mod install_unix;
mod machine;
mod release;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
mod verify;

pub use download::{clean_stale, is_dir_writable, Progress, Staged, MAX_DOWNLOAD_BYTES};
pub use error::UpdateError;
pub use machine::{Action, SelfUpdater, Work, PIN_LIFETIME, PROGRESS_INTERVAL};
pub use release::{
    is_newer, remote_update_disabled, AssetTarget, Latest, Release, DISABLE_CHECK_ENV,
    DISABLE_REMOTE_ENV, RELEASES_URL,
};

use std::sync::Arc;

use release::{GitHub, Source};

/// Talks to the release repository. The repository and the key are fixed at compile time.
#[derive(Clone)]
pub struct Updater {
    source: Arc<dyn Source>,
    key: Arc<str>,
}

impl std::fmt::Debug for Updater {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Updater")
    }
}

impl Updater {
    /// The official releases, verified with the key embedded in the program.
    pub fn new(user_agent: &str) -> Self {
        Self {
            source: Arc::new(GitHub::new(user_agent)),
            key: verify::RELEASE_KEY.into(),
        }
    }
}
