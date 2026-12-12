//! Keeps Windows from idling into sleep while an agent works or a command runs for a while.
//!
//! The decision is a pure function ([`should_inhibit`]); the Win32 calls live in `platform` and
//! compile to no-ops on other systems. Only the system sleep timer is inhibited
//! (`ES_SYSTEM_REQUIRED`): the display may still turn off.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use orbit_core::{KeepAwakeMode, SessionId};

/// A command counts as long-running after this much time.
pub const LONG_COMMAND: Duration = Duration::from_secs(10);

/// True when this build can actually inhibit sleep.
pub const SUPPORTED: bool = cfg!(windows);

/// Decides whether idle sleep must be inhibited.
///
/// `on_ac` is `None` when the power source is unknown; the default mode then errs on the side of
/// not holding the machine awake (a laptop on battery is never kept awake by surprise).
pub fn should_inhibit(
    mode: KeepAwakeMode,
    on_ac: Option<bool>,
    agent_active: bool,
    longest_command: Option<Duration>,
) -> bool {
    let busy = agent_active || longest_command.is_some_and(|d| d >= LONG_COMMAND);
    if !busy {
        return false;
    }
    match mode {
        KeepAwakeMode::Never => false,
        KeepAwakeMode::Always => true,
        KeepAwakeMode::OnAc => on_ac == Some(true),
    }
}

/// Tracks running commands and holds/releases the OS inhibitor.
#[derive(Default)]
pub struct KeepAwake {
    held: bool,
    running_since: HashMap<SessionId, Instant>,
}

impl KeepAwake {
    /// Whether sleep is currently being inhibited (drives the status bar icon).
    pub fn is_active(&self) -> bool {
        self.held
    }

    /// Longest running command age among the sessions in `running`, forgetting the others.
    fn longest_command(&mut self, running: &HashSet<SessionId>, now: Instant) -> Option<Duration> {
        self.running_since.retain(|sid, _| running.contains(sid));
        for sid in running {
            self.running_since.entry(*sid).or_insert(now);
        }
        self.running_since
            .values()
            .map(|since| now.saturating_duration_since(*since))
            .max()
    }

    /// Re-evaluates the policy; cheap enough to call once a second.
    pub fn update(
        &mut self,
        mode: KeepAwakeMode,
        agent_active: bool,
        running: &HashSet<SessionId>,
        now: Instant,
    ) {
        self.update_with(SUPPORTED, mode, agent_active, running, now);
    }

    fn update_with(
        &mut self,
        supported: bool,
        mode: KeepAwakeMode,
        agent_active: bool,
        running: &HashSet<SessionId>,
        now: Instant,
    ) {
        let longest = self.longest_command(running, now);
        let busy = agent_active || longest.is_some_and(|d| d >= LONG_COMMAND);
        // Only query the power source when it can change the answer.
        let on_ac = if busy && mode == KeepAwakeMode::OnAc {
            platform::on_ac_power()
        } else {
            None
        };
        let want = supported && should_inhibit(mode, on_ac, agent_active, longest);
        if want != self.held {
            platform::set_inhibit(want);
            self.held = want;
        }
    }

    /// Releases the inhibitor (call before exiting).
    pub fn release(&mut self) {
        if self.held {
            platform::set_inhibit(false);
            self.held = false;
        }
        self.running_since.clear();
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::System::Power::{
        GetSystemPowerStatus, SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
        SYSTEM_POWER_STATUS,
    };

    /// `ES_CONTINUOUS` state is per thread: callers must use the same (UI) thread.
    pub fn set_inhibit(on: bool) {
        let flags = if on {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        // SAFETY: plain Win32 call with valid flag constants.
        unsafe {
            SetThreadExecutionState(flags);
        }
    }

    pub fn on_ac_power() -> Option<bool> {
        let mut status = SYSTEM_POWER_STATUS {
            ACLineStatus: 255,
            BatteryFlag: 0,
            BatteryLifePercent: 0,
            SystemStatusFlag: 0,
            BatteryLifeTime: 0,
            BatteryFullLifeTime: 0,
        };
        // SAFETY: `status` is a valid, writable SYSTEM_POWER_STATUS.
        let ok = unsafe { GetSystemPowerStatus(&mut status) };
        if ok == 0 {
            return None;
        }
        match status.ACLineStatus {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn set_inhibit(_on: bool) {}

    pub fn on_ac_power() -> Option<bool> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Option<Duration> = Some(Duration::from_secs(11));
    const SHORT: Option<Duration> = Some(Duration::from_secs(3));

    #[test]
    fn idle_never_inhibits() {
        for mode in [
            KeepAwakeMode::OnAc,
            KeepAwakeMode::Always,
            KeepAwakeMode::Never,
        ] {
            assert!(!should_inhibit(mode, Some(true), false, None));
            assert!(!should_inhibit(mode, Some(true), false, SHORT));
        }
    }

    #[test]
    fn agent_or_long_command_counts_as_busy() {
        assert!(should_inhibit(KeepAwakeMode::Always, None, true, None));
        assert!(should_inhibit(KeepAwakeMode::Always, None, false, LONG));
        assert!(should_inhibit(
            KeepAwakeMode::Always,
            None,
            false,
            Some(LONG_COMMAND)
        ));
    }

    #[test]
    fn on_ac_mode_depends_on_power_source() {
        assert!(should_inhibit(KeepAwakeMode::OnAc, Some(true), true, None));
        assert!(!should_inhibit(
            KeepAwakeMode::OnAc,
            Some(false),
            true,
            None
        ));
        assert!(!should_inhibit(KeepAwakeMode::OnAc, None, true, None));
    }

    #[test]
    fn never_mode_never_inhibits() {
        assert!(!should_inhibit(
            KeepAwakeMode::Never,
            Some(true),
            true,
            LONG
        ));
    }

    #[test]
    fn longest_command_tracks_and_forgets_sessions() {
        let mut ka = KeepAwake::default();
        let t0 = Instant::now();
        let a = SessionId::from_u128(1);
        let b = SessionId::from_u128(2);
        let running: HashSet<_> = [a].into_iter().collect();
        assert_eq!(ka.longest_command(&running, t0), Some(Duration::ZERO));
        let t1 = t0 + Duration::from_secs(12);
        let both: HashSet<_> = [a, b].into_iter().collect();
        assert_eq!(ka.longest_command(&both, t1), Some(Duration::from_secs(12)));
        let only_b: HashSet<_> = [b].into_iter().collect();
        assert_eq!(ka.longest_command(&only_b, t1), Some(Duration::ZERO));
        assert_eq!(ka.longest_command(&HashSet::new(), t1), None);
    }

    #[test]
    fn update_sets_and_clears_held_flag() {
        let mut ka = KeepAwake::default();
        let now = Instant::now();
        let none = HashSet::new();
        ka.update_with(true, KeepAwakeMode::Always, true, &none, now);
        assert!(ka.is_active());
        ka.update_with(true, KeepAwakeMode::Always, false, &none, now);
        assert!(!ka.is_active());
        ka.update_with(true, KeepAwakeMode::Always, true, &none, now);
        ka.update_with(true, KeepAwakeMode::Never, true, &none, now);
        assert!(!ka.is_active());
        // Unsupported platforms never hold (and never show the indicator).
        ka.update_with(false, KeepAwakeMode::Always, true, &none, now);
        assert!(!ka.is_active());
    }
}
