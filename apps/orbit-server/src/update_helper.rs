//! `orbit-server apply-update`: the root side of an update on the documented systemd install,
//! started by `packaging/orbit-server-update.path`.
//!
//! The server leaves the files in its own state folder, so anyone who controls that user controls
//! them. Nothing there is trusted: links are not followed, sizes are capped, the content is copied
//! next to the installed program (a folder that only root changes) and that copy goes through the
//! whole verification again. All that the unprivileged user gains is asking for a newer official
//! release.

pub(crate) const INSTALLED_EXE: &str = "/usr/local/bin/orbit-server";
pub(crate) const SERVER_STATE_DIR: &str = "/var/lib/orbit-server";
pub(crate) const RESULT_PATH: &str = "/var/lib/orbit-server-update/result.json";

pub const HELP: &str = "orbit-server apply-update — installs the update left by the server

USAGE:
  orbit-server apply-update

Started as root by orbit-server-update.service; not meant to be run by hand.";

#[cfg(target_os = "linux")]
pub use linux::run;

#[cfg(not(target_os = "linux"))]
pub async fn run() -> Result<(), String> {
    Err("apply-update only works on Linux.".to_string())
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::OwnedFd;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use orbit_update::{install_unix, is_newer, AssetTarget, UpdateError, Updater};
    use rustix::fs::{openat, unlinkat, AtFlags, Mode, OFlags, CWD};

    use crate::control::{send_control, ControlRequest, ControlResponse};
    use crate::self_update::{
        runs_as, HelperRequest, HelperResult, BINARY_FILE, REQUEST_FILE, SIGNATURE_FILE, SPOOL_DIR,
        SUMS_FILE,
    };

    const SOCKET: &str = "/run/orbit-server/orbit-server.sock";
    const START_TIMEOUT: Duration = Duration::from_secs(30);
    const MAX_REQUEST: u64 = 4 * 1024;
    const MAX_SUMS: u64 = 64 * 1024;

    /// The service being updated. Tests replace it.
    trait Service {
        fn restart(&self) -> bool;
        /// Waits for the running server to answer with `version`.
        fn runs(&self, version: &str) -> bool;
        /// Verifies that the staged binary executes and reports `version`.
        fn preflight(&self, program: &Path, version: &str) -> bool {
            runs_as(program, version)
        }
    }

    struct Helper<'a, S: Service> {
        /// State folder of the server.
        state_dir: &'a Path,
        result: &'a Path,
        exe: &'a Path,
        current_version: &'a str,
        target: orbit_update::AssetTarget,
        updater: orbit_update::Updater,
        service: S,
    }

    struct Systemd {
        runtime: tokio::runtime::Handle,
    }

    impl Service for Systemd {
        fn restart(&self) -> bool {
            std::process::Command::new("systemctl")
                .args(["restart", "orbit-server.service"])
                .status()
                .is_ok_and(|status| status.success())
        }

        fn runs(&self, version: &str) -> bool {
            let deadline = Instant::now() + START_TIMEOUT;
            while Instant::now() < deadline {
                let answer = self.runtime.block_on(tokio::time::timeout(
                    Duration::from_secs(2),
                    send_control(Path::new(SOCKET), ControlRequest::Status),
                ));
                if let Ok(Ok(ControlResponse::Status {
                    version: running, ..
                })) = answer
                {
                    if running == version {
                        return true;
                    }
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            false
        }
    }

    /// Installs what the server left, if it holds up.
    pub async fn run() -> Result<(), String> {
        if crate::security::current_uid() != Some(0) {
            return Err("apply-update has to run as root.".to_string());
        }
        let target = AssetTarget::server().ok_or("No release for this machine.")?;
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            Helper {
                state_dir: Path::new(SERVER_STATE_DIR),
                result: Path::new(RESULT_PATH),
                exe: Path::new(INSTALLED_EXE),
                current_version: env!("CARGO_PKG_VERSION"),
                target,
                updater: Updater::new("orbit-server"),
                service: Systemd { runtime },
            }
            .apply()
        })
        .await
        .map_err(|err| err.to_string())?
        .map_err(|error| error.to_string())
    }

    fn open_dir(at: impl std::os::fd::AsFd, path: &Path) -> Result<OwnedFd, UpdateError> {
        let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::RDONLY | OFlags::CLOEXEC;
        openat(at, path, flags, Mode::empty()).map_err(|_| UpdateError::Install)
    }

    /// A regular file directly inside `dir`. Never follows a link nor waits on a pipe.
    fn open_file(dir: &OwnedFd, name: &str) -> Result<File, UpdateError> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = openat(dir, name, flags, Mode::empty()).map_err(|_| UpdateError::Install)?;
        let file = File::from(file);
        match file.metadata() {
            Ok(meta) if meta.is_file() => Ok(file),
            _ => Err(UpdateError::Install),
        }
    }

    fn read_capped(file: File, cap: u64) -> Result<Vec<u8>, UpdateError> {
        let mut data = Vec::new();
        file.take(cap + 1)
            .read_to_end(&mut data)
            .map_err(|_| UpdateError::Install)?;
        if data.len() as u64 > cap {
            return Err(UpdateError::Install);
        }
        Ok(data)
    }

    impl<S: Service> Helper<'_, S> {
        pub(super) fn apply(&self) -> Result<(), UpdateError> {
            let state = open_dir(CWD, self.state_dir)?;
            let spool = open_dir(&state, Path::new(SPOOL_DIR))?;
            // Gone before any work: while it exists, systemd starts this again.
            let request = open_file(&spool, REQUEST_FILE);
            if unlinkat(&spool, REQUEST_FILE, AtFlags::empty()).is_err() {
                unlinkat(&spool, REQUEST_FILE, AtFlags::REMOVEDIR)
                    .map_err(|_| UpdateError::Install)?;
            }
            let request: HelperRequest =
                serde_json::from_slice(&read_capped(request?, MAX_REQUEST)?)
                    .map_err(|_| UpdateError::Install)?;
            let result = self.install(&spool, &request.version);
            if let Err(error) = result {
                // The server that asked is still running, or was not touched.
                self.write_result(&request, Some(error));
                return Err(error);
            }
            if self.service.restart() && self.service.runs(&request.version) {
                self.write_result(&request, None);
                return Ok(());
            }
            // Written before the old version starts, which reads it at boot.
            self.write_result(&request, Some(UpdateError::RolledBack));
            install_unix::restore_previous(self.exe)?;
            self.service.restart();
            Err(UpdateError::RolledBack)
        }

        fn install(&self, spool: &OwnedFd, version: &str) -> Result<(), UpdateError> {
            if !is_newer(version, self.current_version) {
                return Err(UpdateError::VersionMismatch);
            }
            let sums = read_capped(open_file(spool, SUMS_FILE)?, MAX_SUMS)?;
            let signature = read_capped(open_file(spool, SIGNATURE_FILE)?, MAX_SUMS)?;
            let mut binary = open_file(spool, BINARY_FILE)?;
            let dir = self.exe.parent().ok_or(UpdateError::Install)?;
            let staged =
                self.updater
                    .stage_copy(&mut binary, dir, version, self.target, sums, signature)?;
            for name in [BINARY_FILE, SUMS_FILE, SIGNATURE_FILE] {
                let _ = unlinkat(spool, name, AtFlags::empty());
            }
            let runs = install_unix::make_executable(&staged)
                .is_ok_and(|()| self.service.preflight(staged.path(), version));
            if !runs {
                staged.discard();
                return Err(UpdateError::Install);
            }
            install_unix::replace(&staged, self.exe, true)
        }

        fn write_result(&self, request: &HelperRequest, error: Option<UpdateError>) {
            use std::os::unix::fs::PermissionsExt;
            let result = HelperResult {
                id: request.id,
                error: error.map(|error| error.code().to_string()),
            };
            let temporary: PathBuf = self.result.with_extension("tmp");
            let written = serde_json::to_vec(&result)
                .map_err(std::io::Error::from)
                .and_then(|json| std::fs::write(&temporary, json))
                .and_then(|()| {
                    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o644))
                })
                .and_then(|()| std::fs::rename(&temporary, self.result));
            if let Err(err) = written {
                eprintln!("orbit-server: could not record the result: {err}");
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use orbit_update::testing::{sums_for, Signer, TempDir};
        use std::cell::RefCell;
        use std::os::unix::fs::symlink;

        /// Remembers what was installed at each restart.
        struct FakeService<'a> {
            exe: &'a Path,
            healthy: bool,
            skip_preflight: bool,
            restarts: RefCell<Vec<Vec<u8>>>,
        }

        impl Service for &FakeService<'_> {
            fn restart(&self) -> bool {
                let installed = std::fs::read(self.exe).unwrap();
                self.restarts.borrow_mut().push(installed);
                true
            }

            fn runs(&self, _version: &str) -> bool {
                self.healthy
            }

            fn preflight(&self, program: &Path, version: &str) -> bool {
                self.skip_preflight || runs_as(program, version)
            }
        }

        struct Setup {
            dir: TempDir,
            signer: Signer,
            exe: PathBuf,
            result: PathBuf,
            spool: PathBuf,
            id: uuid::Uuid,
        }

        fn target() -> AssetTarget {
            AssetTarget::server().unwrap()
        }

        /// Small native ELF that runs on this machine, padded above `MIN_DOWNLOAD_BYTES`, but
        /// does not answer `--version` like `orbit-server`.
        fn real_elf() -> Vec<u8> {
            let mut bytes = std::fs::read("/bin/true")
                .or_else(|_| std::fs::read("/usr/bin/true"))
                .expect("read /bin/true");
            if bytes.len() < 1024 * 1024 {
                bytes.resize(1024 * 1024, 0);
            }
            bytes
        }

        impl Setup {
            fn new(version: &str, signed_version: &str) -> Self {
                let dir = TempDir::new();
                let signer = Signer::generate();
                let exe = dir.path().join("bin/orbit-server");
                let spool = dir.path().join("state").join(SPOOL_DIR);
                std::fs::create_dir_all(&spool).unwrap();
                std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
                std::fs::write(&exe, b"old").unwrap();
                let file = real_elf();
                let sums = sums_for(signed_version, &[(target(), &file)]);
                std::fs::write(spool.join(BINARY_FILE), &file).unwrap();
                std::fs::write(spool.join(SIGNATURE_FILE), signer.sign(sums.as_bytes())).unwrap();
                std::fs::write(spool.join(SUMS_FILE), sums).unwrap();
                let id = uuid::Uuid::new_v4();
                let request = HelperRequest {
                    id,
                    version: version.into(),
                };
                std::fs::write(
                    spool.join(REQUEST_FILE),
                    serde_json::to_vec(&request).unwrap(),
                )
                .unwrap();
                Self {
                    result: dir.path().join("result.json"),
                    dir,
                    signer,
                    exe,
                    spool,
                    id,
                }
            }

            /// Runs the helper and checks what must hold after any refusal.
            fn refused_with(&self) -> UpdateError {
                let service = FakeService {
                    exe: &self.exe,
                    healthy: true,
                    skip_preflight: false,
                    restarts: RefCell::default(),
                };
                let error = Helper {
                    state_dir: &self.dir.path().join("state"),
                    result: &self.result,
                    exe: &self.exe,
                    current_version: "0.104.0",
                    target: target(),
                    updater: self.signer.updater_without_releases(),
                    service: &service,
                }
                .apply()
                .unwrap_err();
                assert_eq!(std::fs::read(&self.exe).unwrap(), b"old");
                assert_eq!(
                    std::fs::read_dir(self.exe.parent().unwrap())
                        .unwrap()
                        .count(),
                    1
                );
                assert!(service.restarts.borrow().is_empty());
                assert!(std::fs::symlink_metadata(self.spool.join(REQUEST_FILE)).is_err());
                error
            }

            fn answer(&self) -> Option<HelperResult> {
                serde_json::from_slice(&std::fs::read(&self.result).ok()?).ok()
            }
        }

        #[test]
        fn an_old_signed_release_is_refused() {
            let replay = Setup::new("0.105.0", "0.103.0");
            assert_eq!(replay.refused_with(), UpdateError::VersionMismatch);
            assert_eq!(
                replay.answer(),
                Some(HelperResult {
                    id: replay.id,
                    error: Some("version_mismatch".into()),
                })
            );
            for version in ["0.103.0", "0.104.0", "0.105.0-rc1", "../../x"] {
                let older = Setup::new(version, version);
                assert_eq!(older.refused_with(), UpdateError::VersionMismatch);
            }
        }

        #[test]
        fn a_program_that_does_not_say_its_version_is_not_installed() {
            let setup = Setup::new("0.105.0", "0.105.0");
            assert_eq!(setup.refused_with(), UpdateError::Install);
        }

        #[test]
        fn links_pipes_and_folders_are_not_followed() {
            for name in [BINARY_FILE, SUMS_FILE, SIGNATURE_FILE, REQUEST_FILE] {
                let setup = Setup::new("0.105.0", "0.105.0");
                let moved = setup.dir.path().join("elsewhere");
                std::fs::rename(setup.spool.join(name), &moved).unwrap();
                symlink(&moved, setup.spool.join(name)).unwrap();
                assert_eq!(setup.refused_with(), UpdateError::Install, "{name}");
                assert!(moved.exists(), "{name}");
            }
            let setup = Setup::new("0.105.0", "0.105.0");
            std::fs::remove_file(setup.spool.join(REQUEST_FILE)).unwrap();
            std::fs::create_dir(setup.spool.join(REQUEST_FILE)).unwrap();
            assert_eq!(setup.refused_with(), UpdateError::Install);

            // The whole folder pointing somewhere else: nothing there is read or removed.
            let setup = Setup::new("0.105.0", "0.105.0");
            let moved = setup.dir.path().join("elsewhere");
            std::fs::rename(&setup.spool, &moved).unwrap();
            symlink(&moved, &setup.spool).unwrap();
            let service = FakeService {
                exe: &setup.exe,
                healthy: true,
                skip_preflight: false,
                restarts: RefCell::default(),
            };
            let helper = Helper {
                state_dir: &setup.dir.path().join("state"),
                result: &setup.result,
                exe: &setup.exe,
                current_version: "0.104.0",
                target: target(),
                updater: setup.signer.updater_without_releases(),
                service: &service,
            };
            assert_eq!(helper.apply(), Err(UpdateError::Install));
            assert_eq!(std::fs::read_dir(&moved).unwrap().count(), 4);
        }

        #[test]
        fn changed_or_oversized_files_are_refused() {
            let setup = Setup::new("0.105.0", "0.105.0");
            let mut changed = real_elf();
            changed[4096] ^= 1;
            std::fs::write(setup.spool.join(BINARY_FILE), changed).unwrap();
            assert_eq!(setup.refused_with(), UpdateError::Checksum);

            let setup = Setup::new("0.105.0", "0.105.0");
            let forged = Signer::generate();
            let sums = std::fs::read(setup.spool.join(SUMS_FILE)).unwrap();
            std::fs::write(setup.spool.join(SIGNATURE_FILE), forged.sign(&sums)).unwrap();
            assert_eq!(setup.refused_with(), UpdateError::Signature);

            for (name, size) in [(REQUEST_FILE, MAX_REQUEST), (SUMS_FILE, MAX_SUMS)] {
                let setup = Setup::new("0.105.0", "0.105.0");
                let big = vec![b' '; size as usize + 1];
                std::fs::write(setup.spool.join(name), big).unwrap();
                assert_eq!(setup.refused_with(), UpdateError::Install, "{name}");
            }
        }

        #[test]
        fn valid_update_installs_restarts_and_records_success() {
            let setup = Setup::new("0.105.0", "0.105.0");
            let expected_new = std::fs::read(setup.spool.join(BINARY_FILE)).unwrap();
            let service = FakeService {
                exe: &setup.exe,
                healthy: true,
                skip_preflight: true,
                restarts: RefCell::default(),
            };
            let helper = Helper {
                state_dir: &setup.dir.path().join("state"),
                result: &setup.result,
                exe: &setup.exe,
                current_version: "0.104.0",
                target: target(),
                updater: setup.signer.updater_without_releases(),
                service: &service,
            };
            assert_eq!(helper.apply(), Ok(()));
            assert_eq!(std::fs::read(&setup.exe).unwrap(), expected_new);
            assert_eq!(
                std::fs::read(install_unix::previous_path(&setup.exe)).unwrap(),
                b"old"
            );
            assert_eq!(std::fs::read_dir(&setup.spool).unwrap().count(), 0);
            assert_eq!(service.restarts.borrow().len(), 1);
            assert_eq!(service.restarts.borrow()[0], expected_new);
            assert_eq!(
                setup.answer(),
                Some(HelperResult {
                    id: setup.id,
                    error: None,
                })
            );
        }

        #[test]
        fn unhealthy_new_version_rolls_back_and_records_failure() {
            let setup = Setup::new("0.105.0", "0.105.0");
            let expected_new = std::fs::read(setup.spool.join(BINARY_FILE)).unwrap();
            let service = FakeService {
                exe: &setup.exe,
                healthy: false,
                skip_preflight: true,
                restarts: RefCell::default(),
            };
            let helper = Helper {
                state_dir: &setup.dir.path().join("state"),
                result: &setup.result,
                exe: &setup.exe,
                current_version: "0.104.0",
                target: target(),
                updater: setup.signer.updater_without_releases(),
                service: &service,
            };
            assert_eq!(helper.apply(), Err(UpdateError::RolledBack));
            assert_eq!(std::fs::read(&setup.exe).unwrap(), b"old");
            assert!(std::fs::symlink_metadata(setup.spool.join(REQUEST_FILE)).is_err());
            let restarts = service.restarts.borrow();
            assert_eq!(restarts.len(), 2);
            assert_eq!(restarts[0], expected_new);
            assert_eq!(restarts[1], b"old");
            assert_eq!(
                setup.answer(),
                Some(HelperResult {
                    id: setup.id,
                    error: Some("rolled_back".into()),
                })
            );
        }
    }
}
