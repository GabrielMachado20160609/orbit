//! Update of this app, asked for here or by a paired device. Both share one download and one
//! installation: [`UpdatePhase`] holds the file and `OrbitApp::self_update` what devices are told.

use super::*;
use orbit_core::remote::SelfUpdatePhase;
use orbit_host::remote::SelfUpdateRequest;
use orbit_update::{Action, Latest, Progress, Release, SelfUpdater, Staged, UpdateError, Work};

/// Time for the last message to leave before the app closes.
const LAST_MESSAGE_WAIT: StdDuration = StdDuration::from_secs(2);

/// Download and installation of the update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum UpdatePhase {
    Idle,
    Downloading(u8),
    Ready(Staged),
}

/// Back to the start after a failed installation, so that the button never gets stuck on
/// "Restart to update".
pub(super) fn reset_update_after_error(phase: &mut UpdatePhase, download: &mut Option<Release>) {
    if let UpdatePhase::Ready(staged) = phase {
        staged.discard();
    }
    *phase = UpdatePhase::Idle;
    *download = None;
}

/// Updates asked for by paired devices.
pub(super) struct RemoteUpdates {
    pub machine: SelfUpdater,
    /// The person did not opt out.
    pub allowed: bool,
}

impl RemoteUpdates {
    pub fn new() -> Self {
        Self {
            machine: SelfUpdater::new(env!("CARGO_PKG_VERSION")),
            allowed: !orbit_update::remote_update_disabled(),
        }
    }
}

impl OrbitApp {
    fn unsaved_count(&self) -> u32 {
        self.editors.values().filter(|doc| doc.is_dirty()).count() as u32
    }

    /// What closing the app now would interrupt or lose.
    fn update_work(&self) -> Work {
        let sessions = self
            .workspace_tabs
            .values()
            .flat_map(|tabs| tabs.tabs())
            .flat_map(TerminalTab::session_ids)
            .filter_map(|id| self.session_activity(id));
        count_work(
            sessions,
            self.orchestrator.is_active(),
            self.unsaved_count(),
        )
    }

    /// A paired device (guests never get here) asked about the update.
    pub(super) fn on_self_update_request(
        &mut self,
        device: &str,
        request: SelfUpdateRequest,
    ) -> Task<Message> {
        if let Some((reason, command)) = crate::update_install::remote_unsupported() {
            self.self_update
                .machine
                .unsupported(device, reason, command);
            return self.tell_update_followers();
        }
        let work = self.update_work();
        let machine = &mut self.self_update.machine;
        let action = match request {
            SelfUpdateRequest::Check => machine.check(device, work),
            SelfUpdateRequest::Start { interrupt_sessions } => {
                machine.start(device, interrupt_sessions, work, std::time::Instant::now())
            }
        };
        let told = self.tell_update_followers();
        let work = match action {
            Action::None => Task::none(),
            // Always asks GitHub: the variable that fakes a version is only for the local notice.
            Action::Check => {
                Task::perform(crate::update_check::latest(), Message::RemoteUpdateChecked)
            }
            Action::Download(release) => self.download_for_device(release),
        };
        Task::batch([told, work])
    }

    pub(super) fn on_remote_update_checked(
        &mut self,
        result: Result<Latest, UpdateError>,
    ) -> Task<Message> {
        self.self_update
            .machine
            .checked(&result, std::time::Instant::now());
        let told = self.tell_update_followers();
        // The computer shows the same version as the phone.
        let shown = self.update(Message::UpdateChecked {
            manual: false,
            status: result.into(),
        });
        Task::batch([told, shown])
    }

    fn download_for_device(&mut self, release: Release) -> Task<Message> {
        if let UpdatePhase::Ready(staged) = &self.update_phase {
            if staged.version() == release.version() {
                return self.on_update_downloaded(staged.clone());
            }
            staged.discard();
        }
        self.update_available = Some((
            release.version().to_string(),
            crate::update_check::RELEASES_URL.to_string(),
        ));
        self.update_download = Some(release.clone());
        self.download_update(release)
    }

    /// The click on the local notice.
    pub(super) fn start_local_download(&mut self, release: Release) -> Task<Message> {
        if !self.self_update.machine.start_local(release.version()) {
            return Task::none();
        }
        let download = self.download_update(release);
        Task::batch([self.tell_update_followers(), download])
    }

    fn download_update(&mut self, release: Release) -> Task<Message> {
        use crate::update_install::DownloadEvent;
        self.update_phase = UpdatePhase::Downloading(0);
        Task::run(
            crate::update_install::download_stream(release),
            |event| match event {
                DownloadEvent::Progress(progress) => Message::UpdateDownloadProgress(progress),
                DownloadEvent::Done(staged) => Message::UpdateDownloadDone(staged),
                DownloadEvent::Failed(error) => Message::UpdateDownloadFailed(error),
            },
        )
    }

    pub(super) fn on_update_progress(&mut self, progress: Progress) -> Task<Message> {
        if let (UpdatePhase::Downloading(shown), Progress::Downloading(percent)) =
            (&mut self.update_phase, progress)
        {
            *shown = percent;
        }
        self.self_update.machine.progress(progress);
        self.tell_update_followers()
    }

    /// The verified file is here. A click here waits for another click; a device that asked for
    /// the update already agreed to the restart.
    pub(super) fn on_update_downloaded(&mut self, staged: Staged) -> Task<Message> {
        self.update_phase = UpdatePhase::Ready(staged);
        let work = self.update_work();
        if !self.self_update.machine.downloaded(work) {
            return self.tell_update_followers();
        }
        let messages = self.update_notifications();
        self.remote
            .send_within(messages, LAST_MESSAGE_WAIT)
            .map(|()| Message::RemoteUpdateInstall)
    }

    pub(super) fn on_update_download_failed(&mut self, error: UpdateError) -> Task<Message> {
        self.update_phase = UpdatePhase::Idle;
        self.self_update.machine.failed(error);
        let text = crate::update_install::error_text(error);
        let shown =
            self.flash_update_notice(&trf("Falha na atualização: {err}", &[("err", &text)]));
        Task::batch([self.tell_update_followers(), shown])
    }

    /// Last step of an update asked for by a device.
    pub(super) fn on_remote_update_install(&mut self) -> Task<Message> {
        if *self.self_update.machine.phase() != SelfUpdatePhase::Restarting {
            return Task::none();
        }
        let work = self.update_work();
        if work.unsaved_files > 0 {
            self.self_update.machine.block(work);
            return self.tell_update_followers();
        }
        self.install_update()
    }

    /// "Restart to update": asks about unsaved files first, like closing the window.
    pub(super) fn install_update_checking_dirty(&mut self) -> Task<Message> {
        if *self.self_update.machine.phase() == SelfUpdatePhase::Restarting {
            return Task::none();
        }
        let dirty_files = self.dirty_files();
        if !dirty_files.is_empty() {
            if self.pending_dirty_close.is_none() {
                self.pending_dirty_close = Some(DirtyCloseAction::InstallUpdate { dirty_files });
                self.sync_terminal_focus();
            }
            return Task::none();
        }
        self.install_update()
    }

    /// Saves everything, swaps the program and closes. If the swap fails, the app stays open.
    pub(super) fn install_update(&mut self) -> Task<Message> {
        let UpdatePhase::Ready(staged) = self.update_phase.clone() else {
            return Task::none();
        };
        self.save_before_exit();
        match crate::update_install::install(&staged) {
            Ok(()) => match self.main_window_id {
                Some(id) => self.finalize_window_close(id),
                None => iced::exit(),
            },
            Err(err) => {
                reset_update_after_error(&mut self.update_phase, &mut self.update_download);
                self.self_update.machine.failed(UpdateError::Install);
                Task::batch([self.tell_update_followers(), self.flash_update_notice(&err)])
            }
        }
    }

    fn update_notifications(&mut self) -> Vec<(String, RemoteMessage)> {
        let connected = self.remote.proto.connected_devices();
        self.self_update
            .machine
            .notifications(std::time::Instant::now(), |id| connected.contains(id))
            .into_iter()
            .map(|(device, status)| (device, RemoteMessage::SelfUpdate { status }))
            .collect()
    }

    fn tell_update_followers(&mut self) -> Task<Message> {
        let messages = self.update_notifications();
        Task::batch(
            messages
                .into_iter()
                .map(|(device, message)| self.send_remote_message(device, message)),
        )
    }
}

/// The Orchestrator runs its agents outside the tabs, so it counts as one more.
fn count_work(
    sessions: impl Iterator<Item = close_guard::Activity>,
    orchestrator: bool,
    unsaved_files: u32,
) -> Work {
    let mut work = Work {
        agents: u32::from(orchestrator),
        commands: 0,
        unsaved_files,
    };
    for activity in sessions {
        match activity {
            close_guard::Activity::Agent => work.agents += 1,
            close_guard::Activity::Command => work.commands += 1,
        }
    }
    work
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_update::testing::{elf, sums_for, Signer, TempDir};
    use orbit_update::AssetTarget;

    #[test]
    fn install_error_resets_update_phase_from_ready() {
        const TARGET: AssetTarget = AssetTarget::DesktopLinuxBinary;
        let dir = TempDir::new();
        let signer = Signer::generate();
        let file = elf(TARGET, b"new");
        let sums = sums_for("9.0.0", &[(TARGET, &file)]);
        let signature = signer.sign(sums.as_bytes());
        let staged = signer
            .updater_without_releases()
            .stage_copy(
                &mut &file[..],
                dir.path(),
                "9.0.0",
                TARGET,
                sums.into_bytes(),
                signature.into_bytes(),
            )
            .unwrap();
        let path = staged.path().to_path_buf();
        let mut phase = UpdatePhase::Ready(staged);
        let mut download = None;
        reset_update_after_error(&mut phase, &mut download);
        assert_eq!(phase, UpdatePhase::Idle);
        assert!(!path.exists());
        reset_update_after_error(&mut phase, &mut download);
        assert_eq!(phase, UpdatePhase::Idle);
    }

    #[test]
    fn work_counts_agents_commands_and_the_orchestrator() {
        use close_guard::Activity::{Agent, Command};
        assert_eq!(
            count_work([Agent, Command, Agent].into_iter(), true, 4),
            Work {
                agents: 3,
                commands: 1,
                unsaved_files: 4,
            }
        );
        assert_eq!(count_work([].into_iter(), false, 0), Work::default());
    }
}
