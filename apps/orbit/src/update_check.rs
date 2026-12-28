//! Looks for a new version of the desktop app. The work is in `orbit_update`; here is only what
//! depends on this installation and on the interface.
//!
//! Any failure becomes `UpdateStatus::Failed`, which the interface keeps quiet about.

use std::sync::OnceLock;

use orbit_update::{AssetTarget, Latest, Release, UpdateError, Updater};

/// Turns off the automatic check at startup.
pub use orbit_update::DISABLE_CHECK_ENV as DISABLE_ENV;
pub use orbit_update::RELEASES_URL;

/// Shows the notice for this version without any network, to look at the interface. It never
/// gives a file to install, and updates asked for by a paired device ignore it.
pub const FAKE_LATEST_ENV: &str = "ORBIT_FAKE_LATEST_VERSION";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    UpToDate,
    Available {
        version: String,
        url: String,
        /// `None` when there is no verified file for this installation: the notice opens the page.
        download: Option<Release>,
    },
    Failed,
}

impl From<Result<Latest, UpdateError>> for UpdateStatus {
    fn from(result: Result<Latest, UpdateError>) -> Self {
        match result {
            Ok(Latest::UpToDate) => Self::UpToDate,
            Ok(Latest::Newer { version, release }) => Self::Available {
                version,
                url: RELEASES_URL.to_string(),
                download: release,
            },
            Err(_) => Self::Failed,
        }
    }
}

pub fn updater() -> &'static Updater {
    static UPDATER: OnceLock<Updater> = OnceLock::new();
    UPDATER.get_or_init(|| Updater::new(concat!("orbit/", env!("CARGO_PKG_VERSION"))))
}

/// Published file that replaces this installation (`None` = no automatic update).
pub fn platform_target() -> Option<AssetTarget> {
    if cfg!(windows) {
        Some(if crate::update_install::installed_by_setup() {
            AssetTarget::DesktopWindowsSetup
        } else {
            AssetTarget::DesktopWindowsPortable
        })
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(if std::env::var_os("APPIMAGE").is_some() {
            AssetTarget::DesktopLinuxAppImage
        } else {
            AssetTarget::DesktopLinuxBinary
        })
    } else {
        None
    }
}

/// Asks GitHub, on its own thread.
pub async fn latest() -> Result<Latest, UpdateError> {
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(updater().latest(env!("CARGO_PKG_VERSION"), platform_target()));
    });
    rx.await.unwrap_or(Err(UpdateError::Offline))
}

/// The check of the local interface.
pub async fn check_async() -> UpdateStatus {
    match std::env::var(FAKE_LATEST_ENV) {
        Ok(fake) if !fake.trim().is_empty() => fake_status(&fake),
        _ => latest().await.into(),
    }
}

fn fake_status(version: &str) -> UpdateStatus {
    if !orbit_update::is_newer(version, env!("CARGO_PKG_VERSION")) {
        return UpdateStatus::UpToDate;
    }
    UpdateStatus::Available {
        version: version.trim().trim_start_matches(['v', 'V']).to_string(),
        url: RELEASES_URL.to_string(),
        download: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fake_version_never_brings_a_file() {
        assert_eq!(
            fake_status("v999.0.0"),
            UpdateStatus::Available {
                version: "999.0.0".into(),
                url: RELEASES_URL.into(),
                download: None,
            }
        );
        assert_eq!(fake_status("0.0.1"), UpdateStatus::UpToDate);
    }

    #[test]
    fn answers_become_the_status_of_the_interface() {
        assert_eq!(
            UpdateStatus::from(Ok(Latest::UpToDate)),
            UpdateStatus::UpToDate
        );
        assert_eq!(
            UpdateStatus::from(Err(UpdateError::Offline)),
            UpdateStatus::Failed
        );
    }
}
