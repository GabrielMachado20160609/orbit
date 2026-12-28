//! State of the update of this host, shared by every device that follows it and by the local
//! button of the desktop. Pure: the host does the network, the installation and the sending.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use orbit_core::remote::{SelfUpdatePhase, SelfUpdateStatus};

use crate::{Latest, Progress, Release, UpdateError};

/// How long a device may start the version that it was shown.
pub const PIN_LIFETIME: Duration = Duration::from_secs(10 * 60);
/// Shortest time between two progress messages to the same device.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// What a restart would interrupt or lose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Work {
    pub agents: u32,
    pub commands: u32,
    pub unsaved_files: u32,
}

impl Work {
    /// Unsaved files always block: a remote device can neither see nor save them.
    fn allows(self, interrupt_sessions: bool) -> bool {
        self.unsaved_files == 0 && (interrupt_sessions || self.agents + self.commands == 0)
    }
}

/// What the host does next.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum Action {
    None,
    /// Look for the latest release and call [`SelfUpdater::checked`].
    Check,
    /// Download this release and call [`SelfUpdater::downloaded`].
    Download(Release),
}

#[derive(Debug)]
pub struct SelfUpdater {
    current_version: String,
    target_version: Option<String>,
    phase: SelfUpdatePhase,
    work: Work,
    /// Release that each device was shown.
    pins: HashMap<String, (Release, Instant)>,
    checking_for: BTreeSet<String>,
    /// A device asked for the installation, and whether it may interrupt sessions. `None` for a
    /// download started on the host itself, which waits for a click there.
    installing: Option<bool>,
    /// Devices that follow the update, with the last status each one got.
    watchers: BTreeMap<String, Option<(SelfUpdateStatus, Instant)>>,
    /// Failure of an earlier run, told to the first device that asks.
    earlier_failure: Option<UpdateError>,
}

impl SelfUpdater {
    pub fn new(current_version: &str) -> Self {
        Self {
            current_version: current_version.to_string(),
            target_version: None,
            phase: SelfUpdatePhase::Idle,
            work: Work::default(),
            pins: HashMap::new(),
            checking_for: BTreeSet::new(),
            installing: None,
            watchers: BTreeMap::new(),
            earlier_failure: None,
        }
    }

    pub fn phase(&self) -> &SelfUpdatePhase {
        &self.phase
    }

    /// Keeps a failure from before this process started for the next device that checks.
    pub fn report_earlier_failure(&mut self, error: UpdateError) {
        self.earlier_failure = Some(error);
    }

    fn is_busy(&self) -> bool {
        matches!(
            self.phase,
            SelfUpdatePhase::Checking
                | SelfUpdatePhase::Downloading { .. }
                | SelfUpdatePhase::Verifying
                | SelfUpdatePhase::Restarting
        )
    }

    /// The next [`SelfUpdater::notifications`] answers `device` even if nothing changed.
    fn watch(&mut self, device: &str) {
        self.watchers.insert(device.to_string(), None);
    }

    /// `device` asked about this installation, which cannot update itself.
    pub fn unsupported(&mut self, device: &str, reason: &str, command: Option<String>) {
        self.watch(device);
        self.phase = SelfUpdatePhase::Unsupported {
            reason: reason.to_string(),
            command,
        };
    }

    /// `device` asked for the latest version. While an update runs it only follows that one.
    pub fn check(&mut self, device: &str, work: Work) -> Action {
        self.watch(device);
        self.work = work;
        if self.phase == SelfUpdatePhase::Checking {
            self.checking_for.insert(device.to_string());
        }
        if self.is_busy() {
            return Action::None;
        }
        if let Some(error) = self.earlier_failure.take() {
            self.phase = failed(error);
            return Action::None;
        }
        self.checking_for.insert(device.to_string());
        self.target_version = None;
        self.phase = SelfUpdatePhase::Checking;
        Action::Check
    }

    /// `device` asked to install what it was shown. Without a recent check it gets a new one
    /// instead, and has to ask again.
    pub fn start(
        &mut self,
        device: &str,
        interrupt_sessions: bool,
        work: Work,
        now: Instant,
    ) -> Action {
        self.watch(device);
        self.work = work;
        if self.is_busy() {
            return Action::None;
        }
        self.pins
            .retain(|_, (_, at)| now.saturating_duration_since(*at) < PIN_LIFETIME);
        let Some((release, _)) = self.pins.get(device) else {
            return self.check(device, work);
        };
        self.target_version = Some(release.version().to_string());
        if !work.allows(interrupt_sessions) {
            self.phase = SelfUpdatePhase::Blocked;
            return Action::None;
        }
        self.installing = Some(interrupt_sessions);
        self.phase = SelfUpdatePhase::Downloading { percent: 0 };
        Action::Download(release.clone())
    }

    /// The answer to [`Action::Check`].
    pub fn checked(&mut self, result: &Result<Latest, UpdateError>, now: Instant) {
        if self.phase != SelfUpdatePhase::Checking {
            return;
        }
        let devices = std::mem::take(&mut self.checking_for);
        for device in &devices {
            self.pins.remove(device);
        }
        self.phase = match result {
            Ok(Latest::UpToDate) => SelfUpdatePhase::UpToDate,
            Ok(Latest::Newer { version, release }) => {
                self.target_version = Some(version.clone());
                match release {
                    Some(release) => {
                        for device in devices {
                            self.pins.insert(device, (release.clone(), now));
                        }
                        SelfUpdatePhase::Available
                    }
                    None => failed(UpdateError::NoAsset),
                }
            }
            Err(error) => failed(*error),
        };
    }

    /// A download started on the host itself. `false` when another update already runs.
    pub fn start_local(&mut self, version: &str) -> bool {
        if self.is_busy() {
            return false;
        }
        self.installing = None;
        self.target_version = Some(version.to_string());
        self.phase = SelfUpdatePhase::Downloading { percent: 0 };
        true
    }

    pub fn progress(&mut self, progress: Progress) {
        if matches!(
            self.phase,
            SelfUpdatePhase::Downloading { .. } | SelfUpdatePhase::Verifying
        ) {
            self.phase = match progress {
                Progress::Downloading(percent) => SelfUpdatePhase::Downloading { percent },
                Progress::Verifying => SelfUpdatePhase::Verifying,
            };
        }
    }

    /// The verified file is ready. `true` when the host must install it and restart now. Work may
    /// have started since the request, so it is looked at again.
    pub fn downloaded(&mut self, work: Work) -> bool {
        self.work = work;
        let installing = self.installing.take();
        self.phase = match installing {
            None => SelfUpdatePhase::Available,
            Some(interrupt) if work.allows(interrupt) => SelfUpdatePhase::Restarting,
            Some(_) => SelfUpdatePhase::Blocked,
        };
        self.phase == SelfUpdatePhase::Restarting
    }

    /// Unsaved files showed up at the last moment: the restart is off.
    pub fn block(&mut self, work: Work) {
        self.work = work;
        self.phase = SelfUpdatePhase::Blocked;
    }

    pub fn failed(&mut self, error: UpdateError) {
        self.installing = None;
        self.phase = failed(error);
    }

    pub fn status(&self) -> SelfUpdateStatus {
        SelfUpdateStatus {
            current_version: self.current_version.clone(),
            target_version: self.target_version.clone(),
            active_agents: self.work.agents,
            active_commands: self.work.commands,
            unsaved_files: self.work.unsaved_files,
            phase: self.phase.clone(),
        }
    }

    /// Who has to hear about the current status. Devices that disconnected are forgotten: they
    /// check again when they come back.
    pub fn notifications(
        &mut self,
        now: Instant,
        is_connected: impl Fn(&str) -> bool,
    ) -> Vec<(String, SelfUpdateStatus)> {
        if self.watchers.is_empty() {
            return Vec::new();
        }
        let status = self.status();
        let is_progress =
            |s: &SelfUpdateStatus| matches!(s.phase, SelfUpdatePhase::Downloading { .. });
        let mut out = Vec::new();
        self.watchers.retain(|device, last| {
            if !is_connected(device) {
                return false;
            }
            let wait = last.as_ref().is_some_and(|(sent, at)| {
                *sent == status
                    || (is_progress(sent)
                        && is_progress(&status)
                        && now.saturating_duration_since(*at) < PROGRESS_INTERVAL)
            });
            if !wait {
                *last = Some((status.clone(), now));
                out.push((device.clone(), status.clone()));
            }
            true
        });
        out
    }
}

fn failed(error: UpdateError) -> SelfUpdatePhase {
    SelfUpdatePhase::Failed {
        code: error.code().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{elf, Signer};
    use crate::AssetTarget;

    const IDLE: Work = Work {
        agents: 0,
        commands: 0,
        unsaved_files: 0,
    };
    const BUSY: Work = Work {
        agents: 2,
        commands: 1,
        unsaved_files: 0,
    };
    const UNSAVED: Work = Work {
        agents: 0,
        commands: 0,
        unsaved_files: 3,
    };

    fn newer(version: &str) -> Result<Latest, UpdateError> {
        const TARGET: AssetTarget = AssetTarget::ServerLinuxX64;
        Signer::generate()
            .release(version, TARGET, &elf(TARGET, b"x"))
            .updater()
            .latest("0.104.0", Some(TARGET))
    }

    fn version_of(action: Action) -> String {
        match action {
            Action::Download(release) => release.version().to_string(),
            other => panic!("expected a download, got {other:?}"),
        }
    }

    /// Phases that each device receives now.
    fn sent(machine: &mut SelfUpdater, now: Instant) -> Vec<(String, SelfUpdatePhase)> {
        let sent = machine.notifications(now, |_| true);
        sent.into_iter().map(|(to, s)| (to, s.phase)).collect()
    }

    fn available(now: Instant) -> SelfUpdater {
        let mut machine = SelfUpdater::new("0.104.0");
        assert_eq!(machine.check("phone", IDLE), Action::Check);
        machine.checked(&newer("0.105.0"), now);
        assert_eq!(*machine.phase(), SelfUpdatePhase::Available);
        machine
    }

    #[test]
    fn a_check_and_a_start_install_and_restart() {
        let now = Instant::now();
        let mut machine = available(now);
        let status = &machine.notifications(now, |_| true)[0].1;
        assert_eq!(status.target_version.as_deref(), Some("0.105.0"));
        assert_eq!(status.current_version, "0.104.0");
        assert_eq!(
            version_of(machine.start("phone", false, IDLE, now)),
            "0.105.0"
        );
        machine.progress(Progress::Verifying);
        assert!(machine.downloaded(IDLE));
        assert_eq!(*machine.phase(), SelfUpdatePhase::Restarting);
        // Restarting is final: nothing starts over it.
        assert_eq!(machine.check("phone", IDLE), Action::None);
        assert_eq!(*machine.phase(), SelfUpdatePhase::Restarting);
    }

    #[test]
    fn two_starts_give_one_download() {
        let now = Instant::now();
        let mut machine = SelfUpdater::new("0.104.0");
        assert_eq!(machine.check("a", IDLE), Action::Check);
        assert_eq!(machine.check("b", IDLE), Action::None);
        machine.checked(&newer("0.105.0"), now);
        version_of(machine.start("a", false, IDLE, now));
        assert_eq!(machine.start("b", true, IDLE, now), Action::None);
        assert_eq!(machine.start("a", true, IDLE, now), Action::None);
        assert!(!machine.start_local("0.105.0"));
        let downloading = SelfUpdatePhase::Downloading { percent: 0 };
        assert_eq!(
            sent(&mut machine, now),
            [("a".into(), downloading.clone()), ("b".into(), downloading)]
        );
    }

    #[test]
    fn a_start_without_a_recent_check_only_checks() {
        let now = Instant::now();
        let mut machine = SelfUpdater::new("0.104.0");
        assert_eq!(machine.start("phone", true, IDLE, now), Action::Check);
        machine.checked(&newer("0.105.0"), now);
        // The pin belongs to the device that checked.
        assert_eq!(machine.start("other", true, IDLE, now), Action::Check);
        machine.checked(&newer("0.106.0"), now);
        // The first device still gets what it was shown, not what came later.
        let late = now + PIN_LIFETIME;
        let before = late - Duration::from_secs(1);
        assert_eq!(
            version_of(machine.start("phone", true, IDLE, before)),
            "0.105.0"
        );
        machine.failed(UpdateError::Offline);
        assert_eq!(machine.start("phone", true, IDLE, late), Action::Check);
        machine.checked(&newer("0.106.0"), late);
        assert_eq!(*machine.phase(), SelfUpdatePhase::Available);
    }

    #[test]
    fn active_work_needs_consent_and_unsaved_files_always_block() {
        let now = Instant::now();
        let mut machine = available(now);
        assert_eq!(machine.start("phone", false, BUSY, now), Action::None);
        let status = machine.status();
        assert_eq!(status.phase, SelfUpdatePhase::Blocked);
        assert_eq!((status.active_agents, status.active_commands), (2, 1));
        assert_eq!(machine.start("phone", true, UNSAVED, now), Action::None);
        assert_eq!(machine.status().unsaved_files, 3);
        version_of(machine.start("phone", true, BUSY, now));
        assert!(machine.downloaded(BUSY));
    }

    #[test]
    fn work_that_starts_during_the_download_stops_the_restart() {
        let now = Instant::now();
        for (interrupt, work) in [(false, BUSY), (true, UNSAVED)] {
            let mut machine = available(now);
            version_of(machine.start("phone", interrupt, IDLE, now));
            assert!(!machine.downloaded(work));
            assert_eq!(*machine.phase(), SelfUpdatePhase::Blocked);
        }
        let mut machine = available(now);
        version_of(machine.start("phone", true, IDLE, now));
        assert!(machine.downloaded(IDLE));
        machine.block(UNSAVED);
        assert_eq!(machine.status().unsaved_files, 3);
        version_of(machine.start("phone", true, IDLE, now));
    }

    #[test]
    fn a_local_download_is_followed_but_never_installed_by_itself() {
        let now = Instant::now();
        let mut machine = SelfUpdater::new("0.104.0");
        assert!(machine.start_local("0.105.0"));
        assert_eq!(machine.check("phone", IDLE), Action::None);
        machine.progress(Progress::Downloading(40));
        assert_eq!(
            sent(&mut machine, now),
            [("phone".into(), SelfUpdatePhase::Downloading { percent: 40 })]
        );
        assert!(!machine.downloaded(IDLE));
        assert_eq!(*machine.phase(), SelfUpdatePhase::Available);
    }

    #[test]
    fn failures_carry_only_a_code_and_allow_another_try() {
        let now = Instant::now();
        let mut machine = SelfUpdater::new("0.104.0");
        for (result, phase) in [
            (Err(UpdateError::Offline), failed(UpdateError::Offline)),
            (
                Ok(Latest::Newer {
                    version: "0.105.0".into(),
                    release: None,
                }),
                failed(UpdateError::NoAsset),
            ),
            (Ok(Latest::UpToDate), SelfUpdatePhase::UpToDate),
        ] {
            assert_eq!(machine.check("phone", IDLE), Action::Check);
            machine.checked(&result, now);
            assert_eq!(*machine.phase(), phase);
        }
        // An answer that nobody waits for changes nothing.
        machine.checked(&newer("0.105.0"), now);
        assert_eq!(*machine.phase(), SelfUpdatePhase::UpToDate);
    }

    #[test]
    fn a_rollback_is_told_once() {
        let mut machine = SelfUpdater::new("0.104.0");
        machine.report_earlier_failure(UpdateError::RolledBack);
        assert_eq!(machine.check("phone", IDLE), Action::None);
        assert_eq!(*machine.phase(), failed(UpdateError::RolledBack));
        assert_eq!(machine.check("phone", IDLE), Action::Check);
    }

    #[test]
    fn only_devices_that_asked_hear_and_progress_is_limited() {
        let now = Instant::now();
        let mut machine = available(now);
        assert_eq!(sent(&mut machine, now).len(), 1);
        assert!(sent(&mut machine, now).is_empty());
        // Asking again always gets an answer.
        assert_eq!(machine.start("phone", false, BUSY, now), Action::None);
        assert_eq!(sent(&mut machine, now).len(), 1);
        assert_eq!(machine.start("phone", false, BUSY, now), Action::None);
        assert_eq!(sent(&mut machine, now).len(), 1);

        version_of(machine.start("phone", true, BUSY, now));
        assert_eq!(sent(&mut machine, now).len(), 1);
        machine.progress(Progress::Downloading(1));
        assert!(sent(&mut machine, now).is_empty());
        machine.progress(Progress::Downloading(2));
        let later = now + PROGRESS_INTERVAL;
        assert_eq!(
            sent(&mut machine, later),
            [("phone".into(), SelfUpdatePhase::Downloading { percent: 2 })]
        );
        machine.progress(Progress::Verifying);
        assert_eq!(
            sent(&mut machine, later),
            [("phone".into(), SelfUpdatePhase::Verifying)]
        );
        // Gone: nothing more until it asks again.
        machine.progress(Progress::Downloading(3));
        assert!(machine.notifications(later, |_| false).is_empty());
        assert!(sent(&mut machine, later).is_empty());
    }

    #[test]
    fn an_unsupported_installation_says_why() {
        let mut machine = SelfUpdater::new("0.104.0");
        machine.unsupported("phone", "winget", Some("winget upgrade".into()));
        assert_eq!(
            sent(&mut machine, Instant::now()),
            [(
                "phone".into(),
                SelfUpdatePhase::Unsupported {
                    reason: "winget".into(),
                    command: Some("winget upgrade".into()),
                }
            )]
        );
    }
}
