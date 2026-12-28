//! Swaps an executable in place on Linux.

use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::download::create_private;
use crate::{Staged, UpdateError};

/// Where [`replace`] keeps the version it replaced: `orbit-server` becomes `orbit-server.previous`.
pub fn previous_path(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".previous");
    target.with_file_name(name)
}

/// Lets the staged file run, for a trial before [`replace`].
pub fn make_executable(staged: &Staged) -> Result<(), UpdateError> {
    set_executable(&staged.open_verified()?)
}

fn set_executable(file: &File) -> Result<(), UpdateError> {
    file.set_permissions(fs::Permissions::from_mode(0o755))
        .map_err(|_| UpdateError::Install)
}

/// Puts `staged` in the place of `target` with an atomic rename. The content is checked again
/// first. Linux allows this while the old file is running. With `keep_previous`, the old file
/// stays at [`previous_path`].
pub fn replace(staged: &Staged, target: &Path, keep_previous: bool) -> Result<(), UpdateError> {
    let result = (|| {
        if staged.path().parent() != target.parent() {
            return Err(UpdateError::Install);
        }
        if keep_previous {
            copy_atomic(target, &previous_path(target))?;
        }
        let file = staged.open_verified()?;
        set_executable(&file)?;
        file.sync_all().map_err(|_| UpdateError::Disk)?;
        fs::rename(staged.path(), target).map_err(|_| UpdateError::Install)
    })();
    match result {
        Ok(()) => sync_parent(target),
        Err(_) => staged.discard(),
    }
    result
}

/// Brings back the version saved by [`replace`].
pub fn restore_previous(target: &Path) -> Result<(), UpdateError> {
    let previous = previous_path(target);
    let usable = fs::symlink_metadata(&previous).is_ok_and(|meta| meta.is_file());
    if !usable {
        return Err(UpdateError::Install);
    }
    fs::rename(&previous, target).map_err(|_| UpdateError::Install)?;
    sync_parent(target);
    Ok(())
}

fn copy_atomic(from: &Path, to: &Path) -> Result<(), UpdateError> {
    let dir = to.parent().ok_or(UpdateError::Install)?;
    let (mut copy, path) = create_private(dir, "bin")?;
    let result = File::open(from)
        .and_then(|mut source| std::io::copy(&mut source, &mut copy))
        .and_then(|_| copy.set_permissions(fs::Permissions::from_mode(0o755)))
        .and_then(|()| copy.sync_all())
        .and_then(|()| fs::rename(&path, to));
    if result.is_err() {
        let _ = fs::remove_file(&path);
    }
    result.map_err(|_| UpdateError::Disk)
}

fn sync_parent(path: &Path) {
    if let Some(dir) = path.parent().and_then(|dir| File::open(dir).ok()) {
        let _ = dir.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{elf, sums_for, Signer, TempDir};
    use crate::AssetTarget;

    const TARGET: AssetTarget = AssetTarget::ServerLinuxX64;

    fn staged_in(dir: &Path, file: &[u8]) -> Staged {
        let signer = Signer::generate();
        let sums = sums_for("0.105.0", &[(TARGET, file)]);
        let signature = signer.sign(sums.as_bytes());
        signer
            .updater_without_releases()
            .stage_copy(
                &mut &file[..],
                dir,
                "0.105.0",
                TARGET,
                sums.into_bytes(),
                signature.into_bytes(),
            )
            .unwrap()
    }

    #[test]
    fn replaces_keeps_the_previous_and_restores_it() {
        let dir = TempDir::new();
        let target = dir.path().join("orbit-server");
        fs::write(&target, b"old").unwrap();
        let new = elf(TARGET, b"new");
        replace(&staged_in(dir.path(), &new), &target, true).unwrap();
        assert_eq!(fs::read(&target).unwrap(), new);
        let mode = fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert_eq!(
            fs::read(dir.path().join("orbit-server.previous")).unwrap(),
            b"old"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);

        restore_previous(&target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(restore_previous(&target), Err(UpdateError::Install));
    }

    #[test]
    fn a_file_changed_after_the_checks_is_not_installed() {
        let dir = TempDir::new();
        let target = dir.path().join("orbit-server");
        fs::write(&target, b"old").unwrap();
        let staged = staged_in(dir.path(), &elf(TARGET, b"new"));
        let mut changed = fs::read(staged.path()).unwrap();
        changed[500] = 1;
        fs::write(staged.path(), changed).unwrap();
        assert_eq!(replace(&staged, &target, false), Err(UpdateError::Checksum));
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert!(!staged.path().exists());
    }

    #[test]
    fn a_file_staged_elsewhere_is_not_renamed_across_folders() {
        let (dir, other) = (TempDir::new(), TempDir::new());
        let target = dir.path().join("orbit-server");
        fs::write(&target, b"old").unwrap();
        let staged = staged_in(other.path(), &elf(TARGET, b"new"));
        assert_eq!(replace(&staged, &target, true), Err(UpdateError::Install));
        assert_eq!(fs::read(&target).unwrap(), b"old");
    }
}
