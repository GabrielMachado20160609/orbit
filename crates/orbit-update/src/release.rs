//! The latest GitHub release: version, files for each platform and where to download them.

use std::io::Read;
use std::time::Duration;

use serde::Deserialize;

use crate::verify::is_sha256_hex;
use crate::{UpdateError, Updater};

const LATEST_RELEASE_API: &str = "https://api.github.com/repos/cpracideli/orbit/releases/latest";
const DOWNLOAD_BASE: &str = "https://github.com/cpracideli/orbit/releases/download";
/// Release page, for the person to open in a browser.
pub const RELEASES_URL: &str = "https://github.com/cpracideli/orbit/releases/latest";

/// Turns off every contact with GitHub about new versions.
pub const DISABLE_CHECK_ENV: &str = "ORBIT_NO_UPDATE_CHECK";
/// Turns off only the updates asked for by a paired device.
pub const DISABLE_REMOTE_ENV: &str = "ORBIT_NO_REMOTE_UPDATE";

pub(crate) const SUMS_ASSET_NAME: &str = "SHA256SUMS";
pub(crate) const SIGNATURE_ASSET_NAME: &str = "SHA256SUMS.asc";
/// File with the version and a line break. It is only read through its signed line.
pub(crate) const VERSION_ASSET_NAME: &str = "RELEASE_VERSION";

/// Largest answer accepted from the releases API.
const MAX_API_BYTES: u64 = 2 * 1024 * 1024;

/// A paired device may not update this host. Each variable counts as set whenever it is present.
pub fn remote_update_disabled() -> bool {
    disabled_by(|name| std::env::var_os(name).is_some())
}

fn disabled_by(is_set: impl Fn(&str) -> bool) -> bool {
    is_set(DISABLE_REMOTE_ENV) || is_set(DISABLE_CHECK_ENV)
}

/// Which published file replaces this installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetTarget {
    DesktopWindowsPortable,
    DesktopWindowsSetup,
    DesktopLinuxBinary,
    DesktopLinuxAppImage,
    ServerLinuxX64,
    ServerLinuxArm64,
}

impl AssetTarget {
    /// Name of the file in the release. Installed versions look for exactly these names, so they
    /// can never change.
    pub fn asset_name(self) -> &'static str {
        match self {
            Self::DesktopWindowsPortable => "orbit-windows-x86_64.exe",
            Self::DesktopWindowsSetup => "orbit-windows-x86_64-setup.exe",
            Self::DesktopLinuxBinary => "orbit-linux-x86_64",
            Self::DesktopLinuxAppImage => "orbit-linux-x86_64.AppImage",
            Self::ServerLinuxX64 => "orbit-server-linux-x86_64",
            Self::ServerLinuxArm64 => "orbit-server-linux-arm64",
        }
    }

    /// The `orbit-server` build for this machine.
    pub fn server() -> Option<Self> {
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some(Self::ServerLinuxX64)
        } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
            Some(Self::ServerLinuxArm64)
        } else {
            None
        }
    }

    /// `e_machine` of the ELF header; `None` for Windows files.
    pub(crate) fn elf_machine(self) -> Option<u16> {
        const EM_X86_64: u16 = 62;
        const EM_AARCH64: u16 = 183;
        match self {
            Self::DesktopWindowsPortable | Self::DesktopWindowsSetup => None,
            Self::DesktopLinuxBinary | Self::DesktopLinuxAppImage | Self::ServerLinuxX64 => {
                Some(EM_X86_64)
            }
            Self::ServerLinuxArm64 => Some(EM_AARCH64),
        }
    }

    pub(crate) fn staged_extension(self) -> &'static str {
        match self.elf_machine() {
            None => "exe",
            Some(_) => "bin",
        }
    }
}

/// A newer release with everything needed to install it here. Only [`Updater::latest`] builds one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub(crate) version: String,
    pub(crate) target: AssetTarget,
    pub(crate) url: String,
    pub(crate) size: Option<u64>,
    /// SHA-256 calculated by GitHub when the file was uploaded.
    pub(crate) sha256: String,
    pub(crate) sums_url: String,
    pub(crate) signature_url: String,
}

impl Release {
    pub fn version(&self) -> &str {
        &self.version
    }
}

/// Answer of [`Updater::latest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Latest {
    UpToDate,
    Newer {
        version: String,
        /// `None` when the release has no signed file for this platform.
        release: Option<Release>,
    },
}

impl Updater {
    /// Asks for the latest release. Blocking.
    pub fn latest(
        &self,
        current: &str,
        target: Option<AssetTarget>,
    ) -> Result<Latest, UpdateError> {
        evaluate(&self.source.latest()?, current, target)
    }
}

/// `candidate` is a final version, strictly newer than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (Version::parse(candidate), Version::parse(current)) {
        (Some(candidate), Some(current)) => !candidate.pre && candidate > current,
        _ => false,
    }
}

/// `major.minor.patch`, with or without a pre-release suffix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Version {
    parts: [u64; 3],
    pre: bool,
}

impl Version {
    fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let raw = raw.strip_prefix(['v', 'V']).unwrap_or(raw);
        let raw = raw.split('+').next().unwrap_or(raw);
        let (core, pre) = match raw.split_once('-') {
            Some((_, "")) => return None,
            Some((core, _)) => (core, true),
            None => (raw, false),
        };
        let mut pieces = core.split('.').map(|piece| piece.parse().ok());
        let parts = [pieces.next()??, pieces.next()??, pieces.next()??];
        pieces.next().is_none().then_some(Self { parts, pre })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [major, minor, patch] = self.parts;
        write!(f, "{major}.{minor}.{patch}")
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // A pre-release is older than the final version with the same number.
        self.parts
            .cmp(&other.parts)
            .then_with(|| other.pre.cmp(&self.pre))
    }
}

#[derive(Deserialize)]
struct ReleaseInfo {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Option<Vec<AssetInfo>>,
}

#[derive(Deserialize)]
struct AssetInfo {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: Option<u64>,
    /// `sha256:<hex>`.
    #[serde(default)]
    digest: Option<String>,
}

fn evaluate(body: &str, current: &str, target: Option<AssetTarget>) -> Result<Latest, UpdateError> {
    let info: ReleaseInfo = serde_json::from_str(body).map_err(|_| UpdateError::Offline)?;
    let latest = Version::parse(&info.tag_name).ok_or(UpdateError::Offline)?;
    if info.draft || info.prerelease || !is_newer(&info.tag_name, current) {
        return Ok(Latest::UpToDate);
    }
    let version = latest.to_string();
    let assets = info.assets.unwrap_or_default();
    let release = target.and_then(|target| find_release(&assets, &version, target));
    Ok(Latest::Newer { version, release })
}

/// The files of this platform, each at the only address it can have.
fn find_release(assets: &[AssetInfo], version: &str, target: AssetTarget) -> Option<Release> {
    let find = |name: &str| {
        let url = format!("{DOWNLOAD_BASE}/v{version}/{name}");
        assets
            .iter()
            .find(|asset| asset.name == name && asset.browser_download_url == url)
            .map(|asset| (asset, url))
    };
    let (binary, url) = find(target.asset_name())?;
    let sha256 = binary.digest.as_deref()?.trim().strip_prefix("sha256:")?;
    if !is_sha256_hex(sha256) {
        return None;
    }
    Some(Release {
        version: version.to_string(),
        target,
        url,
        size: binary.size.filter(|size| *size > 0),
        sha256: sha256.to_ascii_lowercase(),
        sums_url: find(SUMS_ASSET_NAME)?.1,
        signature_url: find(SIGNATURE_ASSET_NAME)?.1,
    })
}

/// Where releases come from. Private: other crates only get [`Updater::new`].
pub(crate) trait Source: Send + Sync {
    /// JSON of the latest release.
    fn latest(&self) -> Result<String, UpdateError>;
    fn open(&self, url: &str) -> Result<Box<dyn Read>, UpdateError>;
}

pub(crate) struct GitHub {
    user_agent: String,
}

impl GitHub {
    pub(crate) fn new(user_agent: &str) -> Self {
        Self {
            user_agent: user_agent.to_string(),
        }
    }

    fn get(
        &self,
        url: &str,
        timeout: Duration,
    ) -> Result<reqwest::blocking::Response, UpdateError> {
        let response = reqwest::blocking::Client::builder()
            // Also applies to every redirect.
            .https_only(true)
            .timeout(timeout)
            .user_agent(&self.user_agent)
            .build()
            .and_then(|client| {
                client
                    .get(url)
                    .header("Accept", "application/vnd.github+json, */*")
                    .send()
            })
            .map_err(|_| UpdateError::Offline)?;
        if !response.status().is_success() {
            return Err(UpdateError::Offline);
        }
        Ok(response)
    }
}

impl Source for GitHub {
    fn latest(&self) -> Result<String, UpdateError> {
        let response = self.get(LATEST_RELEASE_API, Duration::from_secs(10))?;
        let mut body = String::new();
        response
            .take(MAX_API_BYTES)
            .read_to_string(&mut body)
            .map_err(|_| UpdateError::Offline)?;
        Ok(body)
    }

    fn open(&self, url: &str) -> Result<Box<dyn Read>, UpdateError> {
        Ok(Box::new(self.get(url, Duration::from_secs(300))?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: AssetTarget = AssetTarget::DesktopLinuxBinary;
    const DIGEST: &str = "F36C959A80D05AAC31348528B07E91DFECBD73BA2EC5F787DA8146FFFB1828EA";
    const BASE: &str = "https://github.com/cpracideli/orbit/releases/download/v0.26.0";

    fn asset(name: &str, base: &str, digest: &str) -> String {
        format!(
            r#"{{"name":"{name}","browser_download_url":"{base}/{name}","size":5242880,"digest":{digest}}}"#
        )
    }

    fn body(binary: &str) -> String {
        let sums = asset(SUMS_ASSET_NAME, BASE, "null");
        let sig = asset(SIGNATURE_ASSET_NAME, BASE, "null");
        format!(r#"{{"tag_name":"v0.26.0","assets":[{binary},{sums},{sig}]}}"#)
    }

    fn release_in(body: &str) -> Option<Release> {
        match evaluate(body, "0.25.0", Some(TARGET)) {
            Ok(Latest::Newer { version, release }) => {
                assert_eq!(version, "0.26.0");
                release
            }
            other => panic!("expected a newer version, got {other:?}"),
        }
    }

    #[test]
    fn finds_the_file_of_this_platform() {
        let digest = format!(r#""sha256:{DIGEST}""#);
        let release = release_in(&body(&asset(TARGET.asset_name(), BASE, &digest))).unwrap();
        assert_eq!(release.version(), "0.26.0");
        assert_eq!(release.url, format!("{BASE}/orbit-linux-x86_64"));
        assert_eq!(release.size, Some(5_242_880));
        assert_eq!(release.sha256, DIGEST.to_ascii_lowercase());
    }

    #[test]
    fn a_foreign_address_or_another_tag_gives_no_download() {
        let digest = format!(r#""sha256:{DIGEST}""#);
        for base in [
            "https://example.com/cpracideli/orbit/releases/download/v0.26.0",
            "http://github.com/cpracideli/orbit/releases/download/v0.26.0",
            "https://github.com/someone/orbit/releases/download/v0.26.0",
            "https://github.com/cpracideli/orbit/releases/download/v0.25.0",
            "https://github.com/cpracideli/orbit/releases/download/v0.26.0/../v0.1.0",
        ] {
            let body = body(&asset(TARGET.asset_name(), base, &digest));
            assert_eq!(release_in(&body), None, "{base}");
        }
    }

    #[test]
    fn a_missing_digest_signature_or_file_still_reports_the_version() {
        for digest in [
            "null".to_string(),
            r#""md5:abc""#.to_string(),
            r#""sha256:1234""#.to_string(),
            format!(r#""sha256:{}zz""#, &DIGEST[..62]),
        ] {
            let body = body(&asset(TARGET.asset_name(), BASE, &digest));
            assert_eq!(release_in(&body), None, "{digest}");
        }
        let digest = format!(r#""sha256:{DIGEST}""#);
        let unsigned = format!(
            r#"{{"tag_name":"v0.26.0","assets":[{}]}}"#,
            asset(TARGET.asset_name(), BASE, &digest)
        );
        assert_eq!(release_in(&unsigned), None);
        assert_eq!(
            release_in(&body(&asset("orbit-linux-x86_64.sha256", BASE, &digest))),
            None
        );
        for rest in ["", r#","assets":null"#, r#","assets":[]"#] {
            assert_eq!(
                release_in(&format!(r#"{{"tag_name":"v0.26.0"{rest}}}"#)),
                None
            );
        }
    }

    #[test]
    fn only_a_strictly_newer_final_version_is_an_update() {
        for (candidate, current) in [
            ("v0.10.0", "0.9.9"),
            ("v1.0.0", "0.99.99"),
            ("v1.0.0", "1.0.0-rc1"),
        ] {
            assert!(is_newer(candidate, current), "{candidate} > {current}");
        }
        for (candidate, current) in [
            ("v1.0.0", "1.0.0"),
            ("v0.9.0", "1.0.0"),
            ("v1.0.0-rc1", "1.0.0"),
            ("v1.1.0-rc1", "1.0.0"),
            ("latest", "1.0.0"),
            ("v1.2", "1.0.0"),
            ("v1.2.x", "1.0.0"),
            ("v1.2.3.4", "1.0.0"),
            ("v2.0.0-", "1.0.0"),
        ] {
            assert!(!is_newer(candidate, current), "{candidate} > {current}");
        }
        for flag in ["draft", "prerelease"] {
            let body = format!(r#"{{"tag_name":"v9.0.0","{flag}":true}}"#);
            assert_eq!(evaluate(&body, "1.0.0", None), Ok(Latest::UpToDate));
        }
    }

    #[test]
    fn an_unreadable_answer_is_a_failure() {
        for body in [
            "not json",
            r#"{"message":"rate limit exceeded"}"#,
            r#"{"tag_name":"latest"}"#,
        ] {
            assert_eq!(evaluate(body, "0.24.0", None), Err(UpdateError::Offline));
        }
    }

    #[test]
    fn either_variable_turns_remote_updates_off() {
        assert!(!disabled_by(|_| false));
        assert!(!disabled_by(|name| name == "ORBIT_OTHER"));
        assert!(disabled_by(|name| name == "ORBIT_NO_REMOTE_UPDATE"));
        assert!(disabled_by(|name| name == "ORBIT_NO_UPDATE_CHECK"));
    }
}
