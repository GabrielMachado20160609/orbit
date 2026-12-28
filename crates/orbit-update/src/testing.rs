//! Releases signed with a throwaway key, for tests here and in the apps.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pgp::composed::{
    ArmorOptions, DetachedSignature, KeyType, SecretKeyParamsBuilder, SignedSecretKey,
};
use pgp::crypto::hash::HashAlgorithm;
use pgp::types::Password;

use crate::release::{AssetTarget, Source, SIGNATURE_ASSET_NAME, SUMS_ASSET_NAME};
use crate::verify::sha256_hex;
use crate::{UpdateError, Updater};

pub struct TempDir(PathBuf);

impl TempDir {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!("orbit-update-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Smallest file with the header of `target` that passes for a program, ending in `tail`.
pub fn elf(target: AssetTarget, tail: &[u8]) -> Vec<u8> {
    let mut file = vec![0u8; 1024 * 1024];
    file[..6].copy_from_slice(b"\x7fELF\x02\x01");
    file[18..20].copy_from_slice(&target.elf_machine().unwrap().to_le_bytes());
    file.extend_from_slice(tail);
    file
}

/// `SHA256SUMS` as CI writes it.
pub fn sums_for(version: &str, files: &[(AssetTarget, &[u8])]) -> String {
    let mut sums = format!(
        "{}  RELEASE_VERSION\n",
        sha256_hex(format!("{version}\n").as_bytes())
    );
    for (target, file) in files {
        sums.push_str(&format!("{}  {}\n", sha256_hex(file), target.asset_name()));
    }
    sums
}

pub struct Signer(SignedSecretKey);

impl Signer {
    pub fn generate() -> Self {
        let mut params = SecretKeyParamsBuilder::default();
        params
            .key_type(KeyType::Ed25519Legacy)
            .can_certify(true)
            .can_sign(true)
            .primary_user_id("Orbit test <test@example.com>".into());
        let params = params.build().unwrap();
        Self(params.generate(rand::thread_rng()).unwrap())
    }

    pub fn public_key(&self) -> String {
        self.0
            .to_public_key()
            .to_armored_string(ArmorOptions::default())
            .unwrap()
    }

    pub fn sign(&self, data: &[u8]) -> String {
        DetachedSignature::sign_binary_data(
            rand::thread_rng(),
            &self.0.primary_key,
            &Password::empty(),
            HashAlgorithm::Sha256,
            data,
        )
        .unwrap()
        .to_armored_string(ArmorOptions::default())
        .unwrap()
    }

    /// A correct release of `file`. The methods of [`TestRelease`] then break it.
    pub fn release(&self, version: &str, target: AssetTarget, file: &[u8]) -> TestRelease {
        let sums = sums_for(version, &[(target, file)]);
        TestRelease {
            key: self.public_key(),
            version: version.to_string(),
            target,
            size: file.len() as u64,
            digest: sha256_hex(file),
            files: HashMap::from([
                (target.asset_name().to_string(), file.to_vec()),
                (
                    SIGNATURE_ASSET_NAME.to_string(),
                    self.sign(sums.as_bytes()).into_bytes(),
                ),
                (SUMS_ASSET_NAME.to_string(), sums.into_bytes()),
            ]),
        }
    }

    /// Trusts this key and never finds a release.
    pub fn updater_without_releases(&self) -> Updater {
        Updater {
            source: Arc::new(Memory::default()),
            key: self.public_key().into(),
        }
    }
}

pub struct TestRelease {
    key: String,
    version: String,
    target: AssetTarget,
    size: u64,
    digest: String,
    files: HashMap<String, Vec<u8>>,
}

impl TestRelease {
    pub fn sums(mut self, sums: &str) -> Self {
        self.files
            .insert(SUMS_ASSET_NAME.to_string(), sums.as_bytes().to_vec());
        self
    }

    pub fn signed_sums(mut self, sums: &str, signer: &Signer) -> Self {
        self.files.insert(
            SIGNATURE_ASSET_NAME.to_string(),
            signer.sign(sums.as_bytes()).into_bytes(),
        );
        self.sums(sums)
    }

    /// Serves another content without changing what the release announces.
    pub fn served(mut self, file: &[u8]) -> Self {
        self.files
            .insert(self.target.asset_name().to_string(), file.to_vec());
        self
    }

    pub fn announced_size(mut self, size: u64) -> Self {
        self.size = size;
        self
    }

    pub fn without(mut self, name: &str) -> Self {
        self.files.remove(name);
        self
    }

    fn latest_json(&self) -> String {
        let assets: Vec<_> = [
            self.target.asset_name(),
            SUMS_ASSET_NAME,
            SIGNATURE_ASSET_NAME,
        ]
        .into_iter()
        .map(|name| {
            serde_json::json!({
                "name": name,
                "browser_download_url": format!(
                    "https://github.com/cpracideli/orbit/releases/download/v{}/{name}",
                    self.version
                ),
                "size": self.size,
                "digest": format!("sha256:{}", self.digest),
            })
        })
        .collect();
        serde_json::json!({ "tag_name": format!("v{}", self.version), "assets": assets })
            .to_string()
    }

    pub fn updater(self) -> Updater {
        Updater {
            key: self.key.as_str().into(),
            source: Arc::new(Memory {
                latest: Some(self.latest_json()),
                files: self.files,
            }),
        }
    }

    /// Saves the release for another process to open with [`updater_from_dir`].
    pub fn write_to(&self, dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("latest.json"), self.latest_json()).unwrap();
        std::fs::write(dir.join("key.asc"), &self.key).unwrap();
        for (name, content) in &self.files {
            std::fs::write(dir.join(name), content).unwrap();
        }
    }
}

/// Reads and trusts the release saved by [`TestRelease::write_to`].
pub fn updater_from_dir(dir: &Path) -> Updater {
    let key = std::fs::read_to_string(dir.join("key.asc")).unwrap();
    Updater {
        source: Arc::new(Folder(dir.to_path_buf())),
        key: key.into(),
    }
}

#[derive(Default)]
struct Memory {
    latest: Option<String>,
    files: HashMap<String, Vec<u8>>,
}

fn file_name(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or_default()
}

impl Source for Memory {
    fn latest(&self) -> Result<String, UpdateError> {
        self.latest.clone().ok_or(UpdateError::Offline)
    }

    fn open(&self, url: &str) -> Result<Box<dyn Read>, UpdateError> {
        let file = self.files.get(file_name(url)).cloned();
        let file = file.ok_or(UpdateError::Offline)?;
        Ok(Box::new(std::io::Cursor::new(file)))
    }
}

struct Folder(PathBuf);

impl Source for Folder {
    fn latest(&self) -> Result<String, UpdateError> {
        std::fs::read_to_string(self.0.join("latest.json")).map_err(|_| UpdateError::Offline)
    }

    fn open(&self, url: &str) -> Result<Box<dyn Read>, UpdateError> {
        let file = std::fs::File::open(self.0.join(file_name(url)));
        Ok(Box::new(file.map_err(|_| UpdateError::Offline)?))
    }
}
