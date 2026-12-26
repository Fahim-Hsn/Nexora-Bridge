//! What the UI sees of each direction of control (see docs/IPC.md, `status.get`). The threads
//! that own the sessions write it with plain atomic stores; the IPC thread only reads it. No
//! lock, so the input path never waits for the UI.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

use crate::session::State;

/// Milliseconds since the daemon started; the time base of everything the UI is told.
pub fn uptime_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The milliseconds of [`uptime_ms`] at `at`, which may lie before the first call.
pub fn ms_at(at: Instant) -> u64 {
    let now = Instant::now();
    uptime_ms().saturating_sub(now.saturating_duration_since(at).as_millis() as u64)
}

/// One direction: `outgoing` (this computer controls the other) or `incoming`.
#[derive(Debug, Default)]
pub struct Direction {
    /// This daemon runs this direction at all.
    present: AtomicBool,
    state: AtomicU8,
    /// [`uptime_ms`] when the state last changed.
    since_ms: AtomicU64,
    /// Last round trip; 0 for none.
    rtt_us: AtomicU64,
    /// Moves with every new round trip.
    rtt_samples: AtomicU32,
    /// Moves with every change of the state, so a reader can tell a change it slept through.
    changes: AtomicU32,
    /// Input events carried in this direction: counted, never which.
    events: AtomicU64,
}

/// What [`Direction::read`] returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectionView {
    pub state: State,
    pub since_ms: u64,
    pub rtt_us: Option<u64>,
    pub rtt_samples: u32,
    pub changes: u32,
}

impl Direction {
    pub fn set_state(&self, state: State, at: Instant) {
        self.since_ms.store(ms_at(at), Ordering::Relaxed);
        self.state.store(code(state), Ordering::Relaxed);
        self.present.store(true, Ordering::Relaxed);
        self.changes.fetch_add(1, Ordering::Release);
    }

    /// On the input path: one atomic add.
    pub fn count_event(&self) {
        self.events.fetch_add(1, Ordering::Relaxed);
    }

    pub fn events(&self) -> u64 {
        self.events.load(Ordering::Relaxed)
    }

    pub fn set_rtt_us(&self, rtt_us: u64) {
        self.rtt_us.store(rtt_us, Ordering::Relaxed);
        self.rtt_samples.fetch_add(1, Ordering::Relaxed);
    }

    /// `None` if this daemon does not run this direction.
    pub fn read(&self) -> Option<DirectionView> {
        let changes = self.changes.load(Ordering::Acquire);
        if !self.present.load(Ordering::Relaxed) {
            return None;
        }
        let rtt = self.rtt_us.load(Ordering::Relaxed);
        Some(DirectionView {
            state: state(self.state.load(Ordering::Relaxed)),
            since_ms: self.since_ms.load(Ordering::Relaxed),
            rtt_us: (rtt != 0).then_some(rtt),
            rtt_samples: self.rtt_samples.load(Ordering::Relaxed),
            changes,
        })
    }
}

fn code(state: State) -> u8 {
    match state {
        State::Paired => 0,
        State::Connected => 1,
        State::Active => 2,
        State::Reconnecting => 3,
    }
}

fn state(code: u8) -> State {
    match code {
        1 => State::Connected,
        2 => State::Active,
        3 => State::Reconnecting,
        _ => State::Paired,
    }
}

/// The name in docs/IPC.md.
pub fn state_name(state: State) -> &'static str {
    match state {
        State::Paired => "paired",
        State::Connected => "connected",
        State::Active => "active",
        State::Reconnecting => "reconnecting",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_direction_shows_its_last_state() {
        let d = Direction::default();
        assert_eq!(d.read(), None, "not run by this daemon");
        let before = Instant::now() - Duration::from_millis(5);
        d.set_state(State::Connected, before);
        let first = d.read().unwrap();
        assert_eq!(first.state, State::Connected);
        assert_eq!(first.rtt_us, None);
        assert!(first.since_ms <= uptime_ms());
        d.set_rtt_us(2400);
        d.set_state(State::Active, Instant::now());
        let second = d.read().unwrap();
        assert_eq!((second.state, second.rtt_us), (State::Active, Some(2400)));
        assert!(second.changes > first.changes);
        for s in [
            State::Paired,
            State::Connected,
            State::Active,
            State::Reconnecting,
        ] {
            assert_eq!(state(code(s)), s);
        }
    }
}
