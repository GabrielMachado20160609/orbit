//! Update of `orbit-server` asked for by a paired device.
//!
//! Two ways to install: chosen at boot, and re-evaluated dynamically if the server started in
//! read-only mode before the systemd update helper was enabled. **In place**, when the folder of
//! the program accepts writes: atomic rename, graceful shutdown and `exec` of the new version, with
//! the previous one kept until the new one proves that it works. **Helper**, on the documented
//! systemd install, where the program belongs to root: the verified files are left for
//! `orbit-server apply-update` ([`crate::update_helper`]), which trusts none of them.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(test)]
use orbit_core::remote::SelfUpdatePhase;
use orbit_core::remote::{self_update_reasons, RemoteMessage};
use orbit_host::remote::SelfUpdateRequest;
use orbit_update::{
    Action, AssetTarget, Latest, Progress, Release, SelfUpdater, Staged, UpdateError, Updater, Work,
};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::security::{write_secret_file, AccessLog};

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const PENDING_FILE: &str = "update-pending.json";
const LAST_RESULT_FILE: &str = "update-last-result";
/// The start that brings the previous version back when none before it was confirmed.
#[cfg(target_os = "linux")]
const MAX_UNCONFIRMED_BOOTS: u32 = 3;
/// A new version that stays up this long works, even without a relay to connect to.
const CONFIRM_AFTER: Duration = Duration::from_secs(60);
const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(15);
/// The helper verifies, restarts and waits up to 30 seconds for each version.
const HELPER_TIMEOUT: Duration = Duration::from_secs(150);

/// Files that the server leaves in [`HelperPaths::spool`].
pub(crate) const SPOOL_DIR: &str = "update";
pub(crate) const REQUEST_FILE: &str = "request";
pub(crate) const BINARY_FILE: &str = "orbit-server";
pub(crate) const SUMS_FILE: &str = "SHA256SUMS";
pub(crate) const SIGNATURE_FILE: &str = "SHA256SUMS.asc";

/// What the helper is asked to do. Written by the unprivileged user, so never trusted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HelperRequest {
    pub id: uuid::Uuid,
    pub version: String,
}

/// How it went. Written by root in a folder that only root changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HelperResult {
    pub id: uuid::Uuid,
    /// Code of an [`UpdateError`]; `None` when the new version is running.
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperPaths {
    /// Folder of the server where the files are left.
    pub spool: PathBuf,
    /// Answer of the helper.
    pub result: PathBuf,
}

/// Settings of the update, decided before the server starts.
#[derive(Debug, Clone)]
pub struct UpdateOptions {
    /// Path of this program, taken at boot: after the rename Linux answers another one.
    pub exe: PathBuf,
    pub config_path: PathBuf,
    /// The owner did not opt out.
    pub allowed: bool,
    pub container: bool,
    pub helper: Option<HelperPaths>,
    pub target: Option<AssetTarget>,
    pub current_version: String,
    /// The official releases. Tests bring a local source and their own key.
    pub updater: Updater,
    pub boot: Boot,
}

impl UpdateOptions {
    pub fn new(exe: PathBuf, config_path: PathBuf, state_dir: &Path, boot: Boot) -> Self {
        Self {
            allowed: !orbit_update::remote_update_disabled(),
            container: in_container(),
            helper: installed_helper(&exe, state_dir),
            target: AssetTarget::server(),
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            updater: Updater::new(concat!("orbit-server/", env!("CARGO_PKG_VERSION"))),
            exe,
            config_path,
            boot,
        }
    }

    fn mode(&self) -> Mode {
        if self.container {
            return Mode::Unsupported(self_update_reasons::CONTAINER);
        }
        let Some(_) = self.target.filter(|_| cfg!(target_os = "linux")) else {
            return Mode::Unsupported(self_update_reasons::PLATFORM);
        };
        if let Some(helper) = &self.helper {
            return Mode::Helper(helper.clone());
        }
        match self.exe.parent() {
            Some(dir) if orbit_update::is_dir_writable(dir) => Mode::InPlace,
            _ => Mode::Unsupported(self_update_reasons::READ_ONLY),
        }
    }
}

/// How this installation is updated.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Mode {
    InPlace,
    Helper(HelperPaths),
    /// One of [`self_update_reasons`].
    Unsupported(&'static str),
}

/// Replacing the file inside a container would be undone by the next deploy.
fn in_container() -> bool {
    std::env::var_os("container").is_some()
        || ["/.dockerenv", "/run/.containerenv"]
            .iter()
            .any(|path| Path::new(path).exists())
}

/// The helper only serves the documented install, with these exact paths.
fn installed_helper(exe: &Path, state_dir: &Path) -> Option<HelperPaths> {
    use crate::update_helper::{INSTALLED_EXE, RESULT_PATH, SERVER_STATE_DIR};
    if exe != Path::new(INSTALLED_EXE) || state_dir != Path::new(SERVER_STATE_DIR) {
        return None;
    }
    let active = Command::new("systemctl")
        .args(["is-active", "--quiet", "orbit-server-update.path"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    active.then(|| HelperPaths {
        spool: state_dir.join(SPOOL_DIR),
        result: PathBuf::from(RESULT_PATH),
    })
}

/// Update waiting for the new version to prove that it works.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Pending {
    to: String,
    boots: u32,
    #[serde(default)]
    rolled_back: bool,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl Pending {
    fn load(state_dir: &Path) -> Option<Self> {
        let text = std::fs::read(state_dir.join(PENDING_FILE)).ok()?;
        serde_json::from_slice(&text).ok()
    }

    fn save(&self, state_dir: &Path) -> std::io::Result<()> {
        write_secret_file(&state_dir.join(PENDING_FILE), &serde_json::to_vec(self)?)
    }

    fn remove(state_dir: &Path) {
        let _ = std::fs::remove_file(state_dir.join(PENDING_FILE));
    }
}

/// Where this start is in an update made in place.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Boot {
    #[default]
    Normal,
    /// First starts of a new version, not confirmed yet.
    Unconfirmed,
    /// The new version did not hold and this one came back.
    RolledBack,
}

/// Counts this start. Must run before anything that can fail. `None` means that the previous
/// version is back in place at `exe` and has to take over.
#[cfg(target_os = "linux")]
pub fn boot(state_dir: &Path, exe: &Path, current_version: &str) -> Option<Boot> {
    let Some(mut pending) = Pending::load(state_dir) else {
        return Some(Boot::Normal);
    };
    if pending.to != current_version {
        Pending::remove(state_dir);
        return Some(if pending.rolled_back {
            Boot::RolledBack
        } else {
            Boot::Normal
        });
    }
    pending.boots += 1;
    if pending.boots >= MAX_UNCONFIRMED_BOOTS && !pending.rolled_back {
        pending.rolled_back = true;
        if pending.save(state_dir).is_ok()
            && orbit_update::install_unix::restore_previous(exe).is_ok()
        {
            return None;
        }
    }
    let _ = pending.save(state_dir);
    Some(Boot::Unconfirmed)
}

#[cfg(not(target_os = "linux"))]
pub fn boot(_state_dir: &Path, _exe: &Path, _current_version: &str) -> Option<Boot> {
    Some(Boot::Normal)
}

/// Becomes the program at `exe`, with the same PID and arguments: it works alike in a shell and
/// under systemd, whatever its restart policy. Only returns if that fails.
#[cfg(target_os = "linux")]
pub fn exec_again(exe: &Path) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    reap_children(Duration::from_secs(2));
    keep_files_from_leaking();
    Command::new(exe).args(std::env::args_os().skip(1)).exec()
}

#[cfg(not(target_os = "linux"))]
pub fn exec_again(_exe: &Path) -> std::io::Error {
    std::io::ErrorKind::Unsupported.into()
}

/// The new program does not know the children of this one, which would stay as zombies.
#[cfg(target_os = "linux")]
fn reap_children(limit: Duration) {
    use rustix::process::{wait, WaitOptions};
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        match wait(WaitOptions::NOHANG) {
            Ok(Some(_)) => {}
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return,
        }
    }
}

/// Everything except stdin, stdout and stderr closes on `exec`.
#[cfg(target_os = "linux")]
fn keep_files_from_leaking() {
    use std::os::fd::BorrowedFd;
    let Ok(entries) = std::fs::read_dir("/proc/self/fd") else {
        return;
    };
    let open: Vec<i32> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter(|fd| *fd > 2)
        .collect();
    for fd in open {
        // SAFETY: the number was just listed as open; at worst it closed meanwhile and the call
        // answers EBADF. Nothing is read, written or closed through it.
        let fd = unsafe { BorrowedFd::borrow_raw(fd) };
        let _ = rustix::io::fcntl_setfd(fd, rustix::io::FdFlags::CLOEXEC);
    }
}

/// Tries the new version before it replaces anything: this catches a wrong loader or C library,
/// which would fail before `main` and out of reach of the rollback.
pub(crate) fn runs_as(program: &Path, version: &str) -> bool {
    run_briefly(program, &["--version".as_ref()])
        .is_some_and(|output| output.trim() == format!("orbit-server {version}"))
}

/// Output of a successful run that ends within [`PREFLIGHT_TIMEOUT`].
fn run_briefly(program: &Path, args: &[&std::ffi::OsStr]) -> Option<String> {
    use std::io::Read;
    let deadline = Instant::now() + PREFLIGHT_TIMEOUT;
    let mut child = loop {
        let spawned = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            Ok(child) => break child,
            // Another thread was starting a process while the file was still open for writing.
            Err(err)
                if err.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut output = String::new();
                child
                    .stdout
                    .take()?
                    .take(64 * 1024)
                    .read_to_string(&mut output)
                    .ok()?;
                return status.success().then_some(output);
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

enum Event {
    Checked(Result<Latest, UpdateError>),
    Progress(Progress),
    Downloaded(Result<Staged, UpdateError>),
}

/// What the server loop does after sending the messages of [`SelfUpdate::tick`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Next {
    Continue,
    /// The new version is in place: shut down and start it.
    Restart,
    /// Leave the files for the helper with [`SelfUpdate::hand_over`].
    HandOver(Staged),
}

type HelperDetector = Box<dyn Fn(&Path, &Path) -> Option<HelperPaths> + Send>;

/// The update of the running server.
pub(crate) struct SelfUpdate {
    options: UpdateOptions,
    mode: Mode,
    detect_helper: HelperDetector,
    state_dir: PathBuf,
    log: AccessLog,
    machine: SelfUpdater,
    tx: mpsc::Sender<Event>,
    rx: mpsc::Receiver<Event>,
    /// Verified file whose installation was blocked.
    ready: Option<Staged>,
    /// Request that the helper is working on.
    waiting: Option<(uuid::Uuid, Instant)>,
    started_at: Instant,
    unconfirmed: bool,
}

impl SelfUpdate {
    pub fn new(options: UpdateOptions, state_dir: &Path, log: AccessLog) -> Option<Self> {
        Self::with_helper_detector(options, state_dir, log, Box::new(installed_helper))
    }

    fn with_helper_detector(
        options: UpdateOptions,
        state_dir: &Path,
        log: AccessLog,
        detect_helper: HelperDetector,
    ) -> Option<Self> {
        if !options.allowed {
            info!("remote updates disabled");
            return None;
        }
        let unconfirmed = options.boot == Boot::Unconfirmed;
        let mode = options.mode();
        let (tx, rx) = mpsc::channel();
        let mut machine = SelfUpdater::new(&options.current_version);
        let earlier_failure = match (&options.boot, &mode) {
            (Boot::RolledBack, _) => Some(UpdateError::RolledBack),
            (_, Mode::Helper(paths)) => unseen_helper_failure(paths, state_dir),
            _ => None,
        };
        if let Some(error) = earlier_failure {
            warn!(%error, "the last update did not go through");
            log.record("self_update", &format!("result={}", error.code()));
            machine.report_earlier_failure(error);
        }
        info!(?mode, "remote updates enabled");
        Some(Self {
            unconfirmed,
            options,
            mode,
            detect_helper,
            state_dir: state_dir.to_path_buf(),
            log,
            machine,
            tx,
            rx,
            ready: None,
            waiting: None,
            started_at: Instant::now(),
        })
    }

    /// Re-checks whether the systemd update helper became active after boot.
    ///
    /// Running `install-server.sh --update-helper-only` enables `orbit-server-update.path`
    /// without restarting `orbit-server`. Re-evaluating on update requests lets a server that
    /// booted in `read_only` mode transition to helper mode without downtime.
    fn refresh_mode(&mut self) {
        if self.mode != Mode::Unsupported(self_update_reasons::READ_ONLY) {
            return;
        }
        let Some(paths) = (self.detect_helper)(&self.options.exe, &self.state_dir) else {
            return;
        };
        self.options.helper = Some(paths);
        let next = self.options.mode();
        if next == self.mode {
            return;
        }
        info!(previous = ?self.mode, current = ?next, "remote update mode updated");
        self.mode = next;
        if let Mode::Helper(ref helper_paths) = self.mode {
            if let Some(error) = unseen_helper_failure(helper_paths, &self.state_dir) {
                warn!(%error, "the last update did not go through");
                self.log
                    .record("self_update", &format!("result={}", error.code()));
                self.machine.report_earlier_failure(error);
            }
        }
    }

    pub fn request(&mut self, device: &str, request: SelfUpdateRequest, work: Work) {
        let detail = match request {
            SelfUpdateRequest::Check => format!("device={device} action=check"),
            SelfUpdateRequest::Start { interrupt_sessions } => {
                format!("device={device} action=start interrupt_sessions={interrupt_sessions}")
            }
        };
        self.log.record("self_update", &detail);
        self.refresh_mode();
        if let Mode::Unsupported(reason) = self.mode {
            return self.machine.unsupported(device, reason, None);
        }
        let action = match request {
            SelfUpdateRequest::Check => self.machine.check(device, work),
            SelfUpdateRequest::Start { interrupt_sessions } => {
                self.machine
                    .start(device, interrupt_sessions, work, Instant::now())
            }
        };
        match action {
            Action::None => {}
            Action::Check => {
                let options = self.options.clone();
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let latest = options
                        .updater
                        .latest(&options.current_version, options.target);
                    let _ = tx.send(Event::Checked(latest));
                });
            }
            Action::Download(release) => self.download(release),
        }
    }

    fn download(&mut self, release: Release) {
        if let Some(ready) = self.ready.take() {
            if ready.version() == release.version() {
                let _ = self.tx.send(Event::Downloaded(Ok(ready)));
                return;
            }
            ready.discard();
        }
        let dir = match &self.mode {
            Mode::Helper(paths) => paths.spool.clone(),
            _ => self
                .options
                .exe
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
        };
        let private = matches!(self.mode, Mode::Helper(_));
        let options = self.options.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                if private {
                    crate::config::ensure_private_dir(&dir).map_err(|_| UpdateError::Disk)?;
                }
                let staged = options.updater.download(&release, &dir, |progress| {
                    let _ = tx.send(Event::Progress(progress));
                })?;
                preflight(&staged, &options.config_path).inspect_err(|_| staged.discard())?;
                Ok(staged)
            })();
            let _ = tx.send(Event::Downloaded(result));
        });
    }

    /// Goes through what the threads and the helper finished, and says who has to hear about it.
    pub fn tick(
        &mut self,
        work: impl Fn() -> Work,
        is_connected: impl Fn(&str) -> bool,
    ) -> (Vec<(String, RemoteMessage)>, Next) {
        let now = Instant::now();
        let mut next = Next::Continue;
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Checked(result) => {
                    if let Err(error) = &result {
                        warn!(%error, "could not look for updates");
                    }
                    self.machine.checked(&result, now);
                }
                Event::Progress(progress) => self.machine.progress(progress),
                Event::Downloaded(Err(error)) => self.fail(error),
                Event::Downloaded(Ok(staged)) => next = self.downloaded(staged, work()),
            }
        }
        self.follow_helper(now);
        if self.unconfirmed && now.saturating_duration_since(self.started_at) >= CONFIRM_AFTER {
            self.confirm();
        }
        let messages = self
            .machine
            .notifications(now, is_connected)
            .into_iter()
            .map(|(device, status)| (device, RemoteMessage::SelfUpdate { status }))
            .collect();
        (messages, next)
    }

    fn downloaded(&mut self, staged: Staged, work: Work) -> Next {
        if !self.machine.downloaded(work) {
            self.log.record("self_update", "result=blocked");
            self.ready = Some(staged);
            return Next::Continue;
        }
        if let Mode::Helper(_) = self.mode {
            return Next::HandOver(staged);
        }
        match self.install_in_place(&staged) {
            Ok(()) => {
                let version = staged.version();
                self.log.record(
                    "self_update",
                    &format!("result=installed version={version}"),
                );
                Next::Restart
            }
            Err(error) => {
                self.fail(error);
                Next::Continue
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn install_in_place(&self, staged: &Staged) -> Result<(), UpdateError> {
        let pending = Pending {
            to: staged.version().to_string(),
            boots: 0,
            rolled_back: false,
        };
        pending.save(&self.state_dir).map_err(|_| {
            staged.discard();
            UpdateError::Disk
        })?;
        orbit_update::install_unix::replace(staged, &self.options.exe, true)
            .inspect_err(|_| Pending::remove(&self.state_dir))
    }

    #[cfg(not(target_os = "linux"))]
    fn install_in_place(&self, _staged: &Staged) -> Result<(), UpdateError> {
        Err(UpdateError::Install)
    }

    fn fail(&mut self, error: UpdateError) {
        warn!(%error, "update not installed");
        self.log
            .record("self_update", &format!("result={}", error.code()));
        self.machine.failed(error);
    }

    /// Leaves the verified files for the helper. The request comes last: it wakes the helper up.
    pub fn hand_over(&mut self, staged: &Staged) {
        let Mode::Helper(paths) = &self.mode else {
            return;
        };
        let request = HelperRequest {
            id: uuid::Uuid::new_v4(),
            version: staged.version().to_string(),
        };
        let spool = &paths.spool;
        let result = std::fs::rename(staged.path(), spool.join(BINARY_FILE))
            .and_then(|()| write_secret_file(&spool.join(SUMS_FILE), staged.sums()))
            .and_then(|()| write_secret_file(&spool.join(SIGNATURE_FILE), staged.signature()))
            .and_then(|()| {
                write_secret_file(&spool.join(REQUEST_FILE), &serde_json::to_vec(&request)?)
            });
        match result {
            Ok(()) => {
                self.log.record(
                    "self_update",
                    &format!("result=handed_over version={}", request.version),
                );
                self.waiting = Some((request.id, Instant::now()));
            }
            Err(_) => {
                staged.discard();
                self.fail(UpdateError::Disk);
            }
        }
    }

    /// The helper restarts this process when it installs; an answer that arrives here is a refusal.
    fn follow_helper(&mut self, now: Instant) {
        let (Mode::Helper(paths), Some((id, since))) = (&self.mode, self.waiting) else {
            return;
        };
        let error = match read_result(&paths.result).filter(|result| result.id == id) {
            Some(HelperResult {
                error: Some(code), ..
            }) => {
                mark_seen(&self.state_dir, id);
                UpdateError::from_code(&code).unwrap_or(UpdateError::Install)
            }
            _ if now.saturating_duration_since(since) >= HELPER_TIMEOUT => UpdateError::Install,
            _ => return,
        };
        self.waiting = None;
        self.fail(error);
    }

    /// The new version works: it connected to the relay or stayed up long enough.
    pub fn confirm(&mut self) {
        if std::mem::take(&mut self.unconfirmed) {
            Pending::remove(&self.state_dir);
            self.log.record("self_update", "result=confirmed");
        }
    }

    #[cfg(test)]
    fn phase(&self) -> &SelfUpdatePhase {
        self.machine.phase()
    }
}

fn preflight(staged: &Staged, config_path: &Path) -> Result<(), UpdateError> {
    #[cfg(target_os = "linux")]
    orbit_update::install_unix::make_executable(staged)?;
    if !runs_as(staged.path(), staged.version()) {
        warn!("the new version does not run on this machine");
        return Err(UpdateError::Install);
    }
    let args = [
        "check-config".as_ref(),
        "--config".as_ref(),
        config_path.as_os_str(),
    ];
    if run_briefly(staged.path(), &args).is_none() {
        warn!("the new version does not accept config.toml; see `orbit-server check-config`");
        return Err(UpdateError::Install);
    }
    Ok(())
}

fn read_result(path: &Path) -> Option<HelperResult> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn mark_seen(state_dir: &Path, id: uuid::Uuid) {
    let _ = write_secret_file(&state_dir.join(LAST_RESULT_FILE), id.to_string().as_bytes());
}

/// Failure that the helper left while this process was down.
fn unseen_helper_failure(paths: &HelperPaths, state_dir: &Path) -> Option<UpdateError> {
    let result = read_result(&paths.result)?;
    let error = result.error?;
    let seen = std::fs::read_to_string(state_dir.join(LAST_RESULT_FILE)).unwrap_or_default();
    if seen.trim() == result.id.to_string() {
        return None;
    }
    mark_seen(state_dir, result.id);
    Some(UpdateError::from_code(&error).unwrap_or(UpdateError::Install))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use orbit_update::testing::{elf, sums_for, Signer, TempDir};

    fn options(exe: &Path) -> UpdateOptions {
        UpdateOptions {
            exe: exe.to_path_buf(),
            config_path: PathBuf::from("/nonexistent"),
            allowed: true,
            container: false,
            helper: None,
            target: Some(AssetTarget::ServerLinuxX64),
            current_version: "0.104.0".into(),
            updater: Signer::generate().updater_without_releases(),
            boot: Boot::Normal,
        }
    }

    fn paths(dir: &Path) -> HelperPaths {
        HelperPaths {
            spool: dir.join(SPOOL_DIR),
            result: dir.join("result.json"),
        }
    }

    fn staged_in(dir: &Path) -> Staged {
        const TARGET: AssetTarget = AssetTarget::ServerLinuxX64;
        let signer = Signer::generate();
        let file = elf(TARGET, b"new");
        let sums = sums_for("0.105.0", &[(TARGET, &file)]);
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
    fn mode_prefers_container_then_helper_then_the_folder() {
        let dir = TempDir::new();
        let here = options(&dir.path().join("orbit-server"));
        assert_eq!(here.mode(), Mode::InPlace);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let elsewhere = options(&dir.path().join("missing/orbit-server"));
        assert_eq!(
            elsewhere.mode(),
            Mode::Unsupported(self_update_reasons::READ_ONLY)
        );
        let helper = UpdateOptions {
            helper: Some(paths(dir.path())),
            ..elsewhere.clone()
        };
        assert_eq!(helper.mode(), Mode::Helper(paths(dir.path())));
        let container = UpdateOptions {
            container: true,
            ..helper
        };
        assert_eq!(
            container.mode(),
            Mode::Unsupported(self_update_reasons::CONTAINER)
        );
        let platform = UpdateOptions {
            target: None,
            ..here
        };
        assert_eq!(
            platform.mode(),
            Mode::Unsupported(self_update_reasons::PLATFORM)
        );
    }

    #[test]
    fn the_third_unconfirmed_boot_brings_the_previous_version_back() {
        let dir = TempDir::new();
        let exe = dir.path().join("orbit-server");
        std::fs::write(&exe, b"new").unwrap();
        std::fs::write(dir.path().join("orbit-server.previous"), b"old").unwrap();
        assert_eq!(boot(dir.path(), &exe, "0.105.0"), Some(Boot::Normal));
        let pending = Pending {
            to: "0.105.0".into(),
            boots: 0,
            rolled_back: false,
        };
        pending.save(dir.path()).unwrap();
        for _ in 1..MAX_UNCONFIRMED_BOOTS {
            assert_eq!(boot(dir.path(), &exe, "0.105.0"), Some(Boot::Unconfirmed));
        }
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(boot(dir.path(), &exe, "0.105.0"), None);
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        // The previous version takes over and says so, once.
        assert_eq!(boot(dir.path(), &exe, "0.104.0"), Some(Boot::RolledBack));
        assert_eq!(boot(dir.path(), &exe, "0.104.0"), Some(Boot::Normal));
    }

    #[test]
    fn without_a_previous_version_the_new_one_keeps_trying() {
        let dir = TempDir::new();
        let exe = dir.path().join("orbit-server");
        std::fs::write(&exe, b"new").unwrap();
        let pending = Pending {
            to: "0.105.0".into(),
            boots: 9,
            rolled_back: false,
        };
        pending.save(dir.path()).unwrap();
        for _ in 0..3 {
            assert_eq!(boot(dir.path(), &exe, "0.105.0"), Some(Boot::Unconfirmed));
        }
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
    }

    #[test]
    fn a_confirmed_version_is_not_rolled_back() {
        let dir = TempDir::new();
        let pending = Pending {
            to: "0.104.0".into(),
            boots: 1,
            rolled_back: false,
        };
        pending.save(dir.path()).unwrap();
        let mut updates = SelfUpdate::new(
            UpdateOptions {
                boot: Boot::Unconfirmed,
                ..options(&dir.path().join("orbit-server"))
            },
            dir.path(),
            AccessLog::new(dir.path()),
        )
        .unwrap();
        assert!(Pending::load(dir.path()).is_some());
        updates.confirm();
        assert_eq!(Pending::load(dir.path()), None);
    }

    #[test]
    fn opt_out_disables_self_update_instance() {
        let dir = TempDir::new();
        assert!(SelfUpdate::new(
            UpdateOptions {
                allowed: false,
                ..options(&dir.path().join("orbit-server"))
            },
            dir.path(),
            AccessLog::new(dir.path()),
        )
        .is_none());
    }

    #[test]
    fn an_unsupported_install_answers_with_the_reason_and_downloads_nothing() {
        let dir = TempDir::new();
        let mut updates = SelfUpdate::new(
            UpdateOptions {
                container: true,
                ..options(&dir.path().join("orbit-server"))
            },
            dir.path(),
            AccessLog::new(dir.path()),
        )
        .unwrap();
        for request in [
            SelfUpdateRequest::Check,
            SelfUpdateRequest::Start {
                interrupt_sessions: true,
            },
        ] {
            updates.request("phone", request, Work::default());
            let (sent, next) = updates.tick(Work::default, |_| true);
            assert_eq!(next, Next::Continue);
            let [(to, RemoteMessage::SelfUpdate { status })] = sent.as_slice() else {
                panic!("expected one answer, got {sent:?}");
            };
            assert_eq!(to, "phone");
            assert_eq!(
                status.phase,
                SelfUpdatePhase::Unsupported {
                    reason: "container".into(),
                    command: None,
                }
            );
        }
    }

    #[test]
    fn the_helper_gets_the_files_and_its_refusal_reaches_the_phone() {
        let dir = TempDir::new();
        let paths = paths(dir.path());
        std::fs::create_dir(&paths.spool).unwrap();
        let options = UpdateOptions {
            helper: Some(paths.clone()),
            ..options(Path::new("/usr/local/bin/orbit-server"))
        };
        let log = AccessLog::new(dir.path());
        let mut updates = SelfUpdate::new(options.clone(), dir.path(), log.clone()).unwrap();
        updates.hand_over(&staged_in(&paths.spool));
        let request: HelperRequest =
            serde_json::from_slice(&std::fs::read(paths.spool.join(REQUEST_FILE)).unwrap())
                .unwrap();
        assert_eq!(request.version, "0.105.0");
        let mut left: Vec<_> = std::fs::read_dir(&paths.spool)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, [SUMS_FILE, SIGNATURE_FILE, BINARY_FILE, REQUEST_FILE]);

        let answer = |id| {
            let result = HelperResult {
                id,
                error: Some("signature".into()),
            };
            std::fs::write(&paths.result, serde_json::to_vec(&result).unwrap()).unwrap();
        };
        // An answer to another request is not this one's.
        answer(uuid::Uuid::new_v4());
        let _ = updates.tick(Work::default, |_| true);
        assert_eq!(*updates.phase(), SelfUpdatePhase::Idle);
        answer(request.id);
        let _ = updates.tick(Work::default, |_| true);
        let failed = |code: &str| SelfUpdatePhase::Failed { code: code.into() };
        assert_eq!(*updates.phase(), failed("signature"));

        // Told already: the next start says nothing. One that arrived while down is told once.
        assert_eq!(unseen_helper_failure(&paths, dir.path()), None);
        answer(uuid::Uuid::new_v4());
        let mut updates = SelfUpdate::new(options, dir.path(), log).unwrap();
        updates.request("phone", SelfUpdateRequest::Check, Work::default());
        assert_eq!(*updates.phase(), failed("signature"));
        assert_eq!(unseen_helper_failure(&paths, dir.path()), None);
    }

    #[test]
    fn only_a_program_that_says_the_right_version_passes() {
        let dir = TempDir::new();
        let script = |name: &str, body: &str| {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let good = script("good", "echo orbit-server 0.105.0");
        assert!(runs_as(&good, "0.105.0"));
        assert!(!runs_as(&good, "0.106.0"));
        assert!(!runs_as(
            &script("fails", "echo orbit-server 0.105.0; exit 1"),
            "0.105.0"
        ));
        assert!(!runs_as(&dir.path().join("missing"), "0.105.0"));
    }

    #[test]
    fn read_only_transitions_to_helper_without_restart() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let dir = TempDir::new();
        let helper_paths = paths(dir.path());
        let signer = Signer::generate();
        let target = AssetTarget::ServerLinuxX64;
        let file = elf(target, b"new");
        let updater = signer.release("0.105.0", target, &file).updater();
        let helper_active = Arc::new(AtomicBool::new(false));
        let detector_flag = Arc::clone(&helper_active);
        let detector_paths = helper_paths.clone();

        let opts = UpdateOptions {
            updater,
            ..options(&dir.path().join("missing/orbit-server"))
        };
        let mut updates = SelfUpdate::with_helper_detector(
            opts,
            dir.path(),
            AccessLog::new(dir.path()),
            Box::new(move |_, _| {
                detector_flag
                    .load(Ordering::Relaxed)
                    .then(|| detector_paths.clone())
            }),
        )
        .unwrap();

        // Initially read-only because the helper is not active yet.
        updates.request("phone", SelfUpdateRequest::Check, Work::default());
        let (sent, next) = updates.tick(Work::default, |_| true);
        assert_eq!(next, Next::Continue);
        let [(to, RemoteMessage::SelfUpdate { status })] = sent.as_slice() else {
            panic!("expected read_only answer, got {sent:?}");
        };
        assert_eq!(to, "phone");
        assert_eq!(
            status.phase,
            SelfUpdatePhase::Unsupported {
                reason: self_update_reasons::READ_ONLY.into(),
                command: None,
            }
        );

        // Enable the helper without restarting the server.
        helper_active.store(true, Ordering::Relaxed);
        updates.request("phone", SelfUpdateRequest::Check, Work::default());
        assert_eq!(updates.mode, Mode::Helper(helper_paths));

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut observed = None;
        while Instant::now() < deadline {
            let (sent, next) = updates.tick(Work::default, |_| true);
            assert_eq!(next, Next::Continue);
            for (_, message) in sent {
                if let RemoteMessage::SelfUpdate { status } = message {
                    if status.phase == SelfUpdatePhase::Available {
                        observed = Some(status);
                    }
                }
            }
            if observed.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let status = observed.expect("server should report Available once helper is active");
        assert_eq!(status.target_version.as_deref(), Some("0.105.0"));
    }

    #[test]
    fn container_stays_unsupported_even_if_helper_detector_returns_paths() {
        let dir = TempDir::new();
        let helper_paths = paths(dir.path());
        let mut updates = SelfUpdate::with_helper_detector(
            UpdateOptions {
                container: true,
                ..options(&dir.path().join("missing/orbit-server"))
            },
            dir.path(),
            AccessLog::new(dir.path()),
            Box::new(move |_, _| Some(helper_paths.clone())),
        )
        .unwrap();

        updates.request("phone", SelfUpdateRequest::Check, Work::default());
        let (sent, next) = updates.tick(Work::default, |_| true);
        assert_eq!(next, Next::Continue);
        let [(_, RemoteMessage::SelfUpdate { status })] = sent.as_slice() else {
            panic!("expected container answer, got {sent:?}");
        };
        assert_eq!(
            status.phase,
            SelfUpdatePhase::Unsupported {
                reason: self_update_reasons::CONTAINER.into(),
                command: None,
            }
        );
    }
}
