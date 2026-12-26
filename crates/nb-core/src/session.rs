//! State of the session with the peer, one per direction of control (see
//! docs/ARCHITECTURE.md, "Peer session state machine"). It decides nothing about input; it
//! keeps the state in one place and logs every change with its reason, which answers "why did
//! it stop?".
//!
//! `Discovered` is missing: pairing is a separate run of the daemon (`--pair`), so a session
//! starts as `Paired`.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::status::Direction;

/// After this long without the peer, `Reconnecting` becomes `Paired`. Dialing goes on.
pub const GIVE_UP: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// The peer is known but not there.
    Paired,
    Connected,
    /// Input crosses this session right now.
    Active,
    /// The peer was there a moment ago.
    Reconnecting,
}

#[derive(Debug)]
pub struct Session {
    /// Names the direction in the log.
    name: &'static str,
    state: State,
    since: Instant,
    /// Where the UI reads the state, see [`crate::status`].
    shown: Option<Arc<Direction>>,
}

impl Session {
    pub fn new(name: &'static str, now: Instant) -> Self {
        Self {
            name,
            state: State::Paired,
            since: now,
            shown: None,
        }
    }

    /// Keep `direction` up to date from now on.
    pub fn shown_in(mut self, direction: Arc<Direction>) -> Self {
        direction.set_state(self.state, self.since);
        self.shown = Some(direction);
        self
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn is_active(&self) -> bool {
        self.state == State::Active
    }

    /// The peer answers.
    pub fn connected(&mut self, now: Instant, reason: impl fmt::Display) {
        if matches!(self.state, State::Paired | State::Reconnecting) {
            self.go(State::Connected, now, reason);
        }
    }

    /// Input starts to cross.
    pub fn activate(&mut self, now: Instant, reason: impl fmt::Display) {
        if self.state == State::Connected {
            self.go(State::Active, now, reason);
        }
    }

    /// Input stays on its own machine again.
    pub fn deactivate(&mut self, now: Instant, reason: impl fmt::Display) {
        if self.state == State::Active {
            self.go(State::Connected, now, reason);
        }
    }

    /// The peer stopped answering.
    pub fn lost(&mut self, now: Instant, reason: impl fmt::Display) {
        if matches!(self.state, State::Connected | State::Active) {
            self.go(State::Reconnecting, now, reason);
        }
    }

    /// Call now and then.
    pub fn tick(&mut self, now: Instant) {
        if self.state == State::Reconnecting && now.duration_since(self.since) >= GIVE_UP {
            let reason = format_args!("still gone after {} s", GIVE_UP.as_secs());
            self.go(State::Paired, now, reason);
        }
    }

    fn go(&mut self, to: State, now: Instant, reason: impl fmt::Display) {
        let after = now.duration_since(self.since);
        tracing::info!(
            session = self.name,
            after_ms = after.as_millis() as u64,
            "{:?} → {to:?}: {reason}",
            self.state
        );
        self.state = to;
        self.since = now;
        if let Some(shown) = &self.shown {
            shown.set_state(to, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What each call does in each state, as in the table of ARCHITECTURE.md.
    #[test]
    fn follows_the_table() {
        use State::*;
        type Call = fn(&mut Session, Instant);
        let calls: [(Call, [State; 4]); 4] = [
            // From:                    Paired     Connected     Active        Reconnecting
            (
                |s, t| s.connected(t, ""),
                [Connected, Connected, Active, Connected],
            ),
            (
                |s, t| s.activate(t, ""),
                [Paired, Active, Active, Reconnecting],
            ),
            (
                |s, t| s.deactivate(t, ""),
                [Paired, Connected, Connected, Reconnecting],
            ),
            (
                |s, t| s.lost(t, ""),
                [Paired, Reconnecting, Reconnecting, Reconnecting],
            ),
        ];
        let now = Instant::now();
        for (i, (call, expected)) in calls.into_iter().enumerate() {
            for (from, to) in [Paired, Connected, Active, Reconnecting]
                .into_iter()
                .zip(expected)
            {
                let mut s = Session::new("test", now);
                s.state = from;
                call(&mut s, now);
                assert_eq!(s.state(), to, "call {i} from {from:?}");
            }
        }
    }

    #[test]
    fn a_peer_that_stays_away_is_only_paired() {
        let t = Instant::now();
        let mut s = Session::new("test", t);
        s.connected(t, "");
        s.tick(t + GIVE_UP);
        assert_eq!(s.state(), State::Connected);
        s.lost(t, "");
        s.tick(t + GIVE_UP - Duration::from_millis(1));
        assert_eq!(s.state(), State::Reconnecting);
        s.tick(t + GIVE_UP);
        assert_eq!(s.state(), State::Paired);
        s.connected(t + GIVE_UP, "");
        assert_eq!(s.state(), State::Connected);
    }
}
