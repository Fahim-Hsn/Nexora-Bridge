//! The capture side of the capture → router channel. Never blocks.

use std::collections::VecDeque;

use crossbeam_channel::{Sender, TrySendError};
use nb_platform::RawEvent;

/// More than this many waiting buttons and keys would allocate. That takes a router that
/// has been stuck for a long time.
const BACKLOG: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    /// Everything has been delivered, or was motion that may be dropped.
    Done,
    /// Buttons or keys are waiting: call [`Outbox::flush`] soon.
    Waiting,
    /// The router is gone.
    Closed,
}

pub struct Outbox {
    tx: Sender<RawEvent>,
    /// Buttons and keys that did not fit into the channel, oldest first.
    backlog: VecDeque<RawEvent>,
}

impl Outbox {
    pub fn new(tx: Sender<RawEvent>) -> Self {
        Self {
            tx,
            backlog: VecDeque::with_capacity(BACKLOG),
        }
    }

    /// Send an event. If the channel is full, motion is dropped and the rest is kept.
    pub fn push(&mut self, event: RawEvent) -> Sent {
        let state = self.flush();
        if state == Sent::Closed {
            return state;
        }
        let full = state == Sent::Waiting
            || match self.tx.try_send(event) {
                Ok(()) => false,
                Err(TrySendError::Full(_)) => true,
                Err(TrySendError::Disconnected(_)) => return Sent::Closed,
            };
        if full && matches!(event, RawEvent::Button { .. } | RawEvent::Key { .. }) {
            self.backlog.push_back(event);
            return Sent::Waiting;
        }
        state
    }

    /// Retry what is waiting.
    pub fn flush(&mut self) -> Sent {
        while let Some(&event) = self.backlog.front() {
            match self.tx.try_send(event) {
                Ok(()) => self.backlog.pop_front(),
                Err(TrySendError::Full(_)) => return Sent::Waiting,
                Err(TrySendError::Disconnected(_)) => return Sent::Closed,
            };
        }
        Sent::Done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::bounded;
    use nb_platform::Button;

    const MOVE: RawEvent = RawEvent::MouseDelta { dx: 1, dy: 0 };

    fn left(down: bool) -> RawEvent {
        let btn = Button::Left;
        RawEvent::Button { btn, down }
    }

    #[test]
    fn full_channel_drops_motion_but_keeps_buttons_in_order() {
        let (tx, rx) = bounded(1);
        let mut out = Outbox::new(tx);
        assert_eq!(out.push(MOVE), Sent::Done);
        assert_eq!(out.push(MOVE), Sent::Done);
        assert_eq!(out.push(left(true)), Sent::Waiting);
        assert_eq!(out.push(left(false)), Sent::Waiting);

        assert_eq!(rx.try_recv(), Ok(MOVE));
        // The press takes the free slot; new motion must not overtake the release.
        assert_eq!(out.push(MOVE), Sent::Waiting);
        assert_eq!(rx.try_recv(), Ok(left(true)));
        assert_eq!(out.flush(), Sent::Done);
        assert_eq!(rx.try_recv(), Ok(left(false)));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn reports_a_missing_router() {
        let (tx, rx) = bounded(1);
        let mut out = Outbox::new(tx);
        drop(rx);
        assert_eq!(out.push(MOVE), Sent::Closed);
    }
}
