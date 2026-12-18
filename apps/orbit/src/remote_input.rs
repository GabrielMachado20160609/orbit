//! Paces terminal input that arrives from the phone (Orbit Remoto) before it reaches the PTY.
//!
//! Agent TUIs such as Claude Code read the PTY in raw mode and treat a burst of bytes that ends
//! in Enter as pasted text: the Enter becomes a line break in the prompt instead of submitting
//! it. The phone already sends the text and the Enter (`\r`) as two messages, but the relay and
//! the mobile network can deliver both at once, and then they reach the PTY in one chunk. So the
//! desktop makes sure the Enter is written on its own, a short while after the text.
//!
//! Older phone builds sent `text\n` in a single message; the trailing newline is treated as
//! Enter too, so they submit as well.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::time::{Duration, Instant};

/// Minimum time between the last text written for a session and the Enter that follows it.
pub const ENTER_GAP: Duration = Duration::from_millis(200);

const ENTER: &[u8] = b"\r";

/// What to do now for one piece of remote input.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Bytes to write to the PTY right away (may be empty).
    pub write: Vec<u8>,
    /// When set, write Enter after this delay by calling [`RemoteInputPacer::enter_due`].
    pub enter_after: Option<Duration>,
}

#[derive(Debug, Default)]
struct SessionState {
    last_text: Option<Instant>,
    enter_pending: bool,
    /// Input that arrived while an Enter was waiting; it goes out after that Enter, in order.
    queued: VecDeque<String>,
}

#[derive(Debug)]
pub struct RemoteInputPacer<K> {
    sessions: HashMap<K, SessionState>,
}

impl<K> Default for RemoteInputPacer<K> {
    fn default() -> Self {
        Self {
            sessions: HashMap::new(),
        }
    }
}

impl<K: Hash + Eq + Copy> RemoteInputPacer<K> {
    /// Plans one `Input` message from the phone.
    pub fn input(&mut self, session: K, data: &str, now: Instant) -> Plan {
        let state = self.sessions.entry(session).or_default();
        if state.enter_pending {
            state.queued.push_back(data.to_string());
            return Plan::default();
        }
        let mut plan = Plan::default();
        Self::apply(state, data, now, &mut plan);
        plan
    }

    /// The delay asked for by a [`Plan`] has passed: returns what to write now (the Enter and
    /// any input queued behind it) and whether another Enter has to wait.
    pub fn enter_due(&mut self, session: K, now: Instant) -> Plan {
        let mut plan = Plan::default();
        let Some(state) = self.sessions.get_mut(&session) else {
            return plan;
        };
        if !state.enter_pending {
            return plan;
        }
        state.enter_pending = false;
        plan.write.extend_from_slice(ENTER);
        while !state.enter_pending {
            let Some(next) = state.queued.pop_front() else {
                break;
            };
            Self::apply(state, &next, now, &mut plan);
        }
        plan
    }

    /// Drops what is kept for a session that is gone.
    pub fn forget(&mut self, session: K) {
        self.sessions.remove(&session);
    }

    fn apply(state: &mut SessionState, data: &str, now: Instant, plan: &mut Plan) {
        let (text, enter) = split_enter(data);
        if !text.is_empty() {
            plan.write.extend_from_slice(text.as_bytes());
            state.last_text = Some(now);
        }
        if !enter {
            return;
        }
        let since = state.last_text.map(|at| now.saturating_duration_since(at));
        match since {
            Some(since) if since < ENTER_GAP => {
                state.enter_pending = true;
                plan.enter_after = Some(ENTER_GAP - since);
            }
            _ => plan.write.extend_from_slice(ENTER),
        }
    }
}

/// Splits one trailing Enter (`\r`, `\n` or `\r\n`) off the input.
fn split_enter(data: &str) -> (&str, bool) {
    if let Some(text) = data.strip_suffix("\r\n") {
        (text, true)
    } else if let Some(text) = data.strip_suffix(['\r', '\n']) {
        (text, true)
    } else {
        (data, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn enter_right_after_text_waits_for_the_gap() {
        let mut pacer = RemoteInputPacer::default();
        let t0 = Instant::now();
        let plan = pacer.input(1, "fix the test", t0);
        assert_eq!(plan.write, b"fix the test");
        assert_eq!(plan.enter_after, None);

        // The phone's separate "\r" arrives in the same burst.
        let plan = pacer.input(1, "\r", t0 + ms(5));
        assert!(plan.write.is_empty());
        assert_eq!(plan.enter_after, Some(ENTER_GAP - ms(5)));

        let plan = pacer.enter_due(1, t0 + ENTER_GAP);
        assert_eq!(plan.write, b"\r");
        assert_eq!(plan.enter_after, None);
    }

    #[test]
    fn text_and_newline_in_one_message_submit_with_a_separate_enter() {
        let mut pacer = RemoteInputPacer::default();
        let t0 = Instant::now();
        let plan = pacer.input(1, "cargo test\n", t0);
        assert_eq!(plan.write, b"cargo test");
        assert_eq!(plan.enter_after, Some(ENTER_GAP));
        assert_eq!(pacer.enter_due(1, t0 + ENTER_GAP).write, b"\r");

        let plan = pacer.input(1, "ls\r\n", t0 + ms(1000));
        assert_eq!(plan.write, b"ls");
        assert_eq!(plan.enter_after, Some(ENTER_GAP));
    }

    #[test]
    fn enter_long_after_text_goes_out_at_once() {
        let mut pacer = RemoteInputPacer::default();
        let t0 = Instant::now();
        pacer.input(1, "hello", t0);
        let plan = pacer.input(1, "\r", t0 + ENTER_GAP + ms(1));
        assert_eq!(plan.write, b"\r");
        assert_eq!(plan.enter_after, None);
    }

    #[test]
    fn lone_enter_and_keys_are_not_delayed() {
        let mut pacer = RemoteInputPacer::default();
        let t0 = Instant::now();
        assert_eq!(pacer.input(1, "\r", t0).write, b"\r");
        assert_eq!(pacer.input(1, "\x1b[A", t0).write, b"\x1b[A");
        assert_eq!(pacer.input(1, "\x03", t0).write, b"\x03");
    }

    #[test]
    fn input_behind_a_waiting_enter_keeps_its_order() {
        let mut pacer = RemoteInputPacer::default();
        let t0 = Instant::now();
        pacer.input(1, "first", t0);
        assert_eq!(pacer.input(1, "\r", t0).enter_after, Some(ENTER_GAP));
        assert!(pacer.input(1, "second", t0 + ms(10)).write.is_empty());
        assert!(pacer.input(1, "\r", t0 + ms(20)).write.is_empty());

        let plan = pacer.enter_due(1, t0 + ENTER_GAP);
        assert_eq!(plan.write, b"\rsecond");
        assert_eq!(plan.enter_after, Some(ENTER_GAP));
        assert_eq!(pacer.enter_due(1, t0 + ENTER_GAP * 2).write, b"\r");
    }

    #[test]
    fn sessions_are_paced_on_their_own() {
        let mut pacer = RemoteInputPacer::default();
        let t0 = Instant::now();
        pacer.input(1, "a", t0);
        assert_eq!(pacer.input(1, "\r", t0).enter_after, Some(ENTER_GAP));
        assert_eq!(pacer.input(2, "\r", t0).write, b"\r");
    }

    #[test]
    fn forgotten_or_unknown_sessions_write_nothing_when_due() {
        let mut pacer = RemoteInputPacer::default();
        let t0 = Instant::now();
        pacer.input(1, "a\n", t0);
        pacer.forget(1);
        assert_eq!(pacer.enter_due(1, t0 + ENTER_GAP), Plan::default());
        assert_eq!(pacer.enter_due(7, t0), Plan::default());
    }

    #[test]
    fn only_one_trailing_enter_is_split() {
        assert_eq!(split_enter("a\n\n"), ("a\n", true));
        assert_eq!(split_enter("a\nb"), ("a\nb", false));
        assert_eq!(split_enter("\n"), ("", true));
        assert_eq!(split_enter(""), ("", false));
    }
}
