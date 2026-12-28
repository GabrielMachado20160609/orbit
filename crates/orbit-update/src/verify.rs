//! Signature, version binding, checksums and executable header.

use sha2::{Digest, Sha256};

use crate::release::{AssetTarget, VERSION_ASSET_NAME};
use crate::{UpdateError, Updater};

/// Public GPG key that signs the releases (fingerprint ABAF67223F22E2EAF7543702F2D581D8563F8510).
pub(crate) const RELEASE_KEY: &str = include_str!("release_key.asc");

/// Bytes at the start of a file that [`check_header`] needs.
pub(crate) const HEADER_LEN: usize = 20;

impl Updater {
    /// Checks the signed `SHA256SUMS` against the release `version` and returns the SHA-256 it
    /// lists for `target`. The signature alone does not name a version, so an old signed set could
    /// be served under a newer tag; the signed line of `RELEASE_VERSION` closes that.
    pub fn verify_sums(
        &self,
        sums: &[u8],
        signature: &[u8],
        version: &str,
        target: AssetTarget,
    ) -> Result<String, UpdateError> {
        verify_signature(&self.key, sums, signature)?;
        let sums = std::str::from_utf8(sums).map_err(|_| UpdateError::Checksum)?;
        let signed_version =
            listed_sha256(sums, VERSION_ASSET_NAME).ok_or(UpdateError::VersionMismatch)?;
        if signed_version != sha256_hex(format!("{version}\n").as_bytes()) {
            return Err(UpdateError::VersionMismatch);
        }
        listed_sha256(sums, target.asset_name()).ok_or(UpdateError::NoAsset)
    }
}

/// Detached GPG signature of `sums`, made by `key`.
fn verify_signature(key: &str, sums: &[u8], signature: &[u8]) -> Result<(), UpdateError> {
    use pgp::composed::{Deserializable, DetachedSignature, SignedPublicKey};
    let signature = std::str::from_utf8(signature).map_err(|_| UpdateError::Signature)?;
    let (key, _) = SignedPublicKey::from_string(key).map_err(|_| UpdateError::Signature)?;
    let (signature, _) =
        DetachedSignature::from_string(signature).map_err(|_| UpdateError::Signature)?;
    signature
        .verify(&key, sums)
        .map_err(|_| UpdateError::Signature)
}

/// Lowercase SHA-256 that `sums` lists for the file `name`.
fn listed_sha256(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let listed = parts.next()?.trim_start_matches('*');
        (listed == name && is_sha256_hex(hash)).then(|| hash.to_ascii_lowercase())
    })
}

pub(crate) fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

pub(crate) fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The file is an executable for `target`: PE on Windows, 64-bit little-endian ELF of the right
/// architecture on Linux.
pub(crate) fn check_header(head: &[u8], target: AssetTarget) -> Result<(), UpdateError> {
    let ok = match target.elf_machine() {
        None => head.starts_with(b"MZ"),
        Some(machine) => {
            head.starts_with(b"\x7fELF\x02\x01") && head.get(18..20) == Some(&machine.to_le_bytes())
        }
    };
    ok.then_some(()).ok_or(UpdateError::Checksum)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{elf, sums_for, Signer};

    const SUMS: &str = include_str!("../testdata/SHA256SUMS");
    const SIG: &str = include_str!("../testdata/SHA256SUMS.asc");
    const TARGET: AssetTarget = AssetTarget::ServerLinuxX64;

    #[test]
    fn embedded_key_is_the_published_one() {
        assert_eq!(RELEASE_KEY, include_str!("../../../docs/release-key.asc"));
    }

    #[test]
    fn accepts_a_release_signed_with_the_embedded_key_only() {
        let check =
            |sums: &str, sig: &str| verify_signature(RELEASE_KEY, sums.as_bytes(), sig.as_bytes());
        assert_eq!(check(SUMS, SIG), Ok(()));
        let tampered = SUMS.replace("f20016f9", "00000000");
        assert_eq!(check(&tampered, SIG), Err(UpdateError::Signature));
        assert_eq!(check(SUMS, "not a signature"), Err(UpdateError::Signature));
        let stranger = Signer::generate();
        let forged = stranger.sign(SUMS.as_bytes());
        assert_eq!(check(SUMS, &forged), Err(UpdateError::Signature));
    }

    #[test]
    fn a_signed_release_without_its_version_is_refused() {
        // The real files of an old release: the signature is good, nothing says the version.
        let updater = Updater::new("test");
        let result = updater.verify_sums(
            SUMS.as_bytes(),
            SIG.as_bytes(),
            "9.9.9",
            AssetTarget::DesktopLinuxBinary,
        );
        assert_eq!(result, Err(UpdateError::VersionMismatch));
    }

    #[test]
    fn signed_sums_only_serve_their_own_version_and_files() {
        let signer = Signer::generate();
        let updater = signer.updater_without_releases();
        let verify = |sums: &str, version: &str| {
            let sig = signer.sign(sums.as_bytes());
            updater.verify_sums(sums.as_bytes(), sig.as_bytes(), version, TARGET)
        };
        let file = elf(TARGET, b"new");
        let good = sums_for("0.105.0", &[(TARGET, &file)]);
        assert_eq!(verify(&good, "0.105.0"), Ok(sha256_hex(&file)));
        // An old signed set under a newer tag.
        assert_eq!(verify(&good, "0.106.0"), Err(UpdateError::VersionMismatch));
        let unbound: String = good
            .lines()
            .filter(|line| !line.contains(VERSION_ASSET_NAME))
            .map(|line| format!("{line}\n"))
            .collect();
        assert_eq!(
            verify(&unbound, "0.105.0"),
            Err(UpdateError::VersionMismatch)
        );
        let other = sums_for("0.105.0", &[(AssetTarget::ServerLinuxArm64, &file)]);
        assert_eq!(verify(&other, "0.105.0"), Err(UpdateError::NoAsset));
    }

    #[test]
    fn listed_hash_needs_the_exact_name_and_a_whole_hash() {
        let hash = "f20016f9c8e33305c3a0852765315044b623200c9f8d7a96e635c0901f169cb5";
        assert_eq!(
            listed_sha256(SUMS, "orbit-linux-x86_64").as_deref(),
            Some(hash)
        );
        assert_eq!(listed_sha256(SUMS, "orbit-linux"), None);
        assert_eq!(listed_sha256("abc  orbit", "orbit"), None);
        let binary_mode = format!("{} *orbit", hash.to_ascii_uppercase());
        assert_eq!(listed_sha256(&binary_mode, "orbit").as_deref(), Some(hash));
    }

    #[test]
    fn header_must_match_platform_and_architecture() {
        let arm = elf(AssetTarget::ServerLinuxArm64, b"");
        assert!(check_header(&arm, AssetTarget::ServerLinuxArm64).is_ok());
        for wrong in [&arm[..], b"MZ\x90\0", b"\x7fELF", b"<html>", b""] {
            assert_eq!(check_header(wrong, TARGET), Err(UpdateError::Checksum));
        }
        assert!(check_header(b"MZ\x90\0", AssetTarget::DesktopWindowsSetup).is_ok());
        assert!(check_header(b"\x7fELF", AssetTarget::DesktopWindowsPortable).is_err());
    }
}
