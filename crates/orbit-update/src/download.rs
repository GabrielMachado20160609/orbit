//! Downloads a release to a private file next to what it replaces.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::release::{AssetTarget, Release};
use crate::verify::{check_header, hex, HEADER_LEN};
use crate::{UpdateError, Updater};

/// Nothing larger than this is downloaded or copied.
pub const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;
/// Anything smaller cannot be Orbit.
const MIN_DOWNLOAD_BYTES: u64 = 1024 * 1024;
/// Cap for `SHA256SUMS` and its signature.
const MAX_SMALL_FILE: u64 = 64 * 1024;

const STAGED_PREFIX: &str = ".orbit-update-";
/// A staged file this old was left behind by an update that did not finish.
const STALE_AFTER: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Downloading(u8),
    Verifying,
}

/// A verified file waiting to be installed. Its content is checked again right before use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub(crate) path: PathBuf,
    pub(crate) version: String,
    pub(crate) target: AssetTarget,
    pub(crate) sha256: String,
    /// What a second verification of the same file needs, kept for the `orbit-server` helper.
    pub(crate) sums: Vec<u8>,
    pub(crate) signature: Vec<u8>,
}

impl Staged {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn sums(&self) -> &[u8] {
        &self.sums
    }

    pub fn signature(&self) -> &[u8] {
        &self.signature
    }

    /// Reads the whole file again and compares it with the signed SHA-256.
    pub fn verify_again(&self) -> Result<(), UpdateError> {
        self.open_verified().map(|_| ())
    }

    pub(crate) fn open_verified(&self) -> Result<File, UpdateError> {
        let mut file = open_no_follow(&self.path).map_err(|_| UpdateError::Checksum)?;
        let mut hasher = Sha256::new();
        std::io::copy(&mut file, &mut hasher).map_err(|_| UpdateError::Checksum)?;
        if hex(&hasher.finalize()) != self.sha256 {
            return Err(UpdateError::Checksum);
        }
        Ok(file)
    }

    pub fn discard(&self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn open_no_follow(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

impl Updater {
    /// Downloads and verifies `release` into `dir`. Blocking. On failure nothing is left there.
    pub fn download(
        &self,
        release: &Release,
        dir: &Path,
        progress: impl Fn(Progress),
    ) -> Result<Staged, UpdateError> {
        let sums = self.fetch_small(&release.sums_url)?;
        let signature = self.fetch_small(&release.signature_url)?;
        let signed = self.verify_sums(&sums, &signature, &release.version, release.target)?;
        if signed != release.sha256 {
            return Err(UpdateError::Checksum);
        }
        if release.size.is_some_and(|size| size > MAX_DOWNLOAD_BYTES) {
            return Err(UpdateError::Checksum);
        }
        let mut reader = self.source.open(&release.url)?;
        self.stage(
            &mut reader,
            dir,
            release.size,
            &release.version,
            release.target,
            (sums, signature),
            progress,
        )
    }

    /// Copies a file received from somewhere else (never trusted) into `dir`, after the same
    /// checks as a download.
    pub fn stage_copy(
        &self,
        reader: &mut impl Read,
        dir: &Path,
        version: &str,
        target: AssetTarget,
        sums: Vec<u8>,
        signature: Vec<u8>,
    ) -> Result<Staged, UpdateError> {
        self.stage(
            reader,
            dir,
            None,
            version,
            target,
            (sums, signature),
            |_| {},
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn stage(
        &self,
        reader: &mut impl Read,
        dir: &Path,
        size: Option<u64>,
        version: &str,
        target: AssetTarget,
        (sums, signature): (Vec<u8>, Vec<u8>),
        progress: impl Fn(Progress),
    ) -> Result<Staged, UpdateError> {
        let sha256 = self.verify_sums(&sums, &signature, version, target)?;
        clean_stale(dir);
        let (mut file, path) = create_private(dir, target.staged_extension())?;
        let staged = Staged {
            path,
            version: version.to_string(),
            target,
            sha256,
            sums,
            signature,
        };
        let result = write_capped(reader, &mut file, size, &progress).and_then(|head| {
            progress(Progress::Verifying);
            // Closed before anything runs it: Linux refuses to start a file open for writing.
            drop(file);
            staged.verify_again()?;
            check_header(&head, target)
        });
        if let Err(error) = result {
            staged.discard();
            return Err(error);
        }
        Ok(staged)
    }

    fn fetch_small(&self, url: &str) -> Result<Vec<u8>, UpdateError> {
        let mut data = Vec::new();
        self.source
            .open(url)?
            .take(MAX_SMALL_FILE + 1)
            .read_to_end(&mut data)
            .map_err(|_| UpdateError::Offline)?;
        if data.len() as u64 > MAX_SMALL_FILE {
            return Err(UpdateError::Signature);
        }
        Ok(data)
    }
}

/// Writes at most [`MAX_DOWNLOAD_BYTES`] and returns the first bytes of the file.
fn write_capped(
    reader: &mut impl Read,
    file: &mut File,
    size: Option<u64>,
    progress: &impl Fn(Progress),
) -> Result<Vec<u8>, UpdateError> {
    let mut buffer = vec![0u8; 64 * 1024];
    let mut head = Vec::with_capacity(HEADER_LEN);
    let mut done = 0u64;
    let mut shown = 0;
    progress(Progress::Downloading(0));
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(UpdateError::Offline),
        };
        done += read as u64;
        if done > size.unwrap_or(MAX_DOWNLOAD_BYTES).min(MAX_DOWNLOAD_BYTES) {
            return Err(UpdateError::Checksum);
        }
        head.extend_from_slice(&buffer[..read.min(HEADER_LEN - head.len())]);
        file.write_all(&buffer[..read])
            .map_err(|_| UpdateError::Disk)?;
        if let Some(size) = size.filter(|&size| size > 0) {
            let percent = (done * 100 / size) as u8;
            if percent != shown {
                shown = percent;
                progress(Progress::Downloading(percent));
            }
        }
    }
    if done < MIN_DOWNLOAD_BYTES || size.is_some_and(|size| size != done) {
        return Err(UpdateError::Checksum);
    }
    file.sync_all().map_err(|_| UpdateError::Disk)?;
    Ok(head)
}

/// New file with a random name that only this user can read.
pub(crate) fn create_private(dir: &Path, extension: &str) -> Result<(File, PathBuf), UpdateError> {
    let path = dir.join(format!(
        "{STAGED_PREFIX}{}.{extension}",
        uuid::Uuid::new_v4().simple()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path).map_err(|_| UpdateError::Disk)?;
    Ok((file, path))
}

/// Removes what interrupted updates left in `dir`.
pub fn clean_stale(dir: &Path) {
    remove_staged(dir, STALE_AFTER);
}

fn remove_staged(dir: &Path, older_than: Duration) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let ours = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(STAGED_PREFIX));
        let old = entry
            .metadata()
            .ok()
            .filter(|meta| meta.is_file())
            .and_then(|meta| meta.modified().ok())
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age >= older_than);
        if ours && old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// A new file can be created in `dir`. Tries for real, which also catches read-only mounts.
pub fn is_dir_writable(dir: &Path) -> bool {
    match create_private(dir, "probe") {
        Ok((_, path)) => {
            let _ = fs::remove_file(path);
            true
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{elf, sums_for, Signer, TempDir};
    use crate::Latest;
    use std::cell::RefCell;

    const TARGET: AssetTarget = AssetTarget::ServerLinuxX64;

    fn release_of(updater: &Updater) -> Release {
        match updater.latest("0.104.0", Some(TARGET)) {
            Ok(Latest::Newer {
                release: Some(release),
                ..
            }) => release,
            other => panic!("expected a release, got {other:?}"),
        }
    }

    fn files_in(dir: &Path) -> usize {
        fs::read_dir(dir).unwrap().count()
    }

    #[test]
    fn a_good_release_is_staged_privately_with_progress() {
        let dir = TempDir::new();
        let signer = Signer::generate();
        let file = elf(TARGET, b"new version");
        let updater = signer.release("0.105.0", TARGET, &file).updater();
        let seen = RefCell::new(Vec::new());
        let staged = updater
            .download(&release_of(&updater), dir.path(), |p| {
                seen.borrow_mut().push(p)
            })
            .unwrap();
        assert_eq!(fs::read(staged.path()).unwrap(), file);
        assert_eq!(staged.path().parent(), Some(dir.path()));
        assert_eq!(staged.version(), "0.105.0");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(staged.path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let seen = seen.into_inner();
        assert_eq!(seen.first(), Some(&Progress::Downloading(0)));
        assert!(seen.contains(&Progress::Downloading(100)));
        assert_eq!(seen.last(), Some(&Progress::Verifying));

        fs::write(staged.path(), b"swapped").unwrap();
        assert_eq!(staged.verify_again(), Err(UpdateError::Checksum));
        staged.discard();
        assert_eq!(files_in(dir.path()), 0);
    }

    #[test]
    fn every_broken_link_of_the_chain_stops_the_download() {
        let signer = Signer::generate();
        let file = elf(TARGET, b"new version");
        let good = || signer.release("0.105.0", TARGET, &file);
        let mut swapped = file.clone();
        swapped[100] ^= 1;
        let mut long = file.clone();
        long.push(0);
        let wrong_arch = elf(AssetTarget::ServerLinuxArm64, b"arm");
        let small = b"\x7fELF".to_vec();
        let stranger = Signer::generate();
        let good_sums = sums_for("0.105.0", &[(TARGET, &file)]);
        let old_sums = sums_for("0.103.0", &[(TARGET, &file)]);
        let other_sums = sums_for("0.105.0", &[(TARGET, &swapped)]);
        for (case, releases, error) in [
            (
                "wrong key",
                good().signed_sums(&good_sums, &stranger),
                UpdateError::Signature,
            ),
            (
                "altered sums",
                good().sums(&other_sums),
                UpdateError::Signature,
            ),
            (
                "old release under a newer tag",
                good().signed_sums(&old_sums, &signer),
                UpdateError::VersionMismatch,
            ),
            (
                "digest different from the signed line",
                good().signed_sums(&other_sums, &signer),
                UpdateError::Checksum,
            ),
            (
                "swapped file",
                good().served(&swapped),
                UpdateError::Checksum,
            ),
            (
                "file longer than announced",
                good().served(&long),
                UpdateError::Checksum,
            ),
            (
                "announced size over the cap",
                good().announced_size(MAX_DOWNLOAD_BYTES + 1),
                UpdateError::Checksum,
            ),
            (
                "wrong architecture",
                signer.release("0.105.0", TARGET, &wrong_arch),
                UpdateError::Checksum,
            ),
            (
                "too small",
                signer.release("0.105.0", TARGET, &small),
                UpdateError::Checksum,
            ),
            (
                "missing file",
                good().without("SHA256SUMS.asc"),
                UpdateError::Offline,
            ),
        ] {
            let dir = TempDir::new();
            let updater = releases.updater();
            let result = updater.download(&release_of(&updater), dir.path(), |_| {});
            assert_eq!(result, Err(error), "{case}");
            assert_eq!(files_in(dir.path()), 0, "{case}");
        }
    }

    #[test]
    fn an_endless_answer_stops_at_the_cap() {
        let dir = TempDir::new();
        let (mut file, _) = create_private(dir.path(), "bin").unwrap();
        let result = write_capped(&mut std::io::repeat(0), &mut file, Some(1 << 20), &|_| {});
        assert_eq!(result, Err(UpdateError::Checksum));
        assert!(file.metadata().unwrap().len() <= 1 << 20);
    }

    #[test]
    fn a_folder_that_does_not_accept_files_is_a_disk_error() {
        let dir = TempDir::new();
        let missing = dir.path().join("missing");
        assert!(is_dir_writable(dir.path()));
        assert!(!is_dir_writable(&missing));
        assert_eq!(files_in(dir.path()), 0);
        let updater = Signer::generate()
            .release("0.105.0", TARGET, &elf(TARGET, b"x"))
            .updater();
        let result = updater.download(&release_of(&updater), &missing, |_| {});
        assert_eq!(result, Err(UpdateError::Disk));
    }

    #[test]
    fn cleaning_only_removes_our_old_files() {
        let dir = TempDir::new();
        fs::write(dir.path().join("orbit"), b"x").unwrap();
        create_private(dir.path(), "bin").unwrap();
        clean_stale(dir.path());
        assert_eq!(files_in(dir.path()), 2);
        remove_staged(dir.path(), Duration::ZERO);
        assert_eq!(files_in(dir.path()), 1);
        assert!(dir.path().join("orbit").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_staged_file_swapped_by_a_link_is_refused() {
        let dir = TempDir::new();
        let file = elf(TARGET, b"new");
        let updater = Signer::generate()
            .release("0.105.0", TARGET, &file)
            .updater();
        let staged = updater
            .download(&release_of(&updater), dir.path(), |_| {})
            .unwrap();
        let copy = dir.path().join("copy");
        fs::rename(staged.path(), &copy).unwrap();
        std::os::unix::fs::symlink(&copy, staged.path()).unwrap();
        assert_eq!(staged.verify_again(), Err(UpdateError::Checksum));
    }
}
