//! Decides whether input stays local or goes to the peer. Pure logic: time comes in as
//! an argument and effects go out as [`Action`]s, so it can be tested without an OS.

use std::time::{Duration, Instant};

use nb_platform::{KeySet, RawEvent};
use nb_protocol::Msg;

use crate::config::Hotkey;
use crate::held::Held;
use crate::layout::Edge;

/// Motion is added up for this long and sent as one packet.
const COALESCE: Duration = Duration::from_millis(2);
/// Where the cursor appears when it comes back over the edge. Right at the edge, a tremble
/// would send it away again.
const RETURN_INSET: i32 = 10;
/// After the peer gave control straight back (no screen there, or it restarted), pushing on
/// against the edge does not try again for this long; it would bounce at every movement.
const REFUSED_HOLD: Duration = Duration::from_secs(1);
/// While neither machine controls the other, how often a moving mouse says that the cursor is
/// here. Once is enough unless something went wrong.
const CLAIM_AGAIN: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Send(Msg),
    /// Start (`true`) or stop swallowing local input.
    Grab(bool),
    /// Put the local cursor here.
    MoveCursor(i32, i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReturnReason {
    PanicHotkey,
    PeerEdge,
    PeerLost,
    PeerRestarted,
    /// Both sides switched at the same moment.
    PeerTookControl,
    Shutdown,
    /// This computer goes to sleep.
    Suspend,
    /// The user has to be able to unlock this computer with its own mouse and keyboard.
    ScreenLocked,
    /// The OS took away the permission to capture input, so the grab may no longer work.
    PermissionLost,
    /// The user asked for it in the UI.
    Requested,
}

/// Receives the router's actions, in order.
pub type Out<'a> = &'a mut dyn FnMut(Action);

pub struct Router {
    edge: Option<Edge>,
    /// Each of them returns control.
    hotkeys: Vec<Hotkey>,
    remote: bool,
    peer_alive: bool,
    /// The visit during which the peer controls this machine.
    visit: Option<u32>,
    /// This machine took control in the middle of this visit; it does not count any more, but
    /// the peer has not heard that yet.
    ended_visit: Option<u32>,
    /// The cursor is on the peer's screen: control it as soon as possible.
    join: bool,
    /// This session of control started with a [`Msg::Join`].
    joined: bool,
    /// When a movement may say again that the cursor is here.
    next_claim: Option<Instant>,

    cursor: Option<(i32, i32)>,
    held: Held,
    /// Keys that are down.
    keys: KeySet,
    /// Those of them that the peer knows about.
    sent: KeySet,
    /// Motion not sent yet.
    pending: (i32, i32),
    last_motion: Option<Instant>,
    /// Shared by motion and scroll, because the receiver drops late ones by one counter.
    datagram_seq: u16,
    switch_seq: u32,
    /// Why control came back the last time.
    returned: Option<ReturnReason>,
    /// No switch before this, see [`REFUSED_HOLD`].
    hold_until: Option<Instant>,
    /// The user locked the cursor to this machine; the return hotkeys still work.
    locked: bool,
    /// The lock screen is shown here.
    screen_locked: bool,
}

impl Router {
    pub fn new(edge: Option<Edge>, hotkeys: Vec<Hotkey>) -> Self {
        Self {
            edge,
            hotkeys,
            remote: false,
            peer_alive: false,
            visit: None,
            ended_visit: None,
            join: false,
            joined: false,
            next_claim: None,

            cursor: None,
            held: Held::default(),
            keys: KeySet::default(),
            sent: KeySet::default(),
            pending: (0, 0),
            last_motion: None,
            datagram_seq: 0,
            switch_seq: 0,
            returned: None,
            hold_until: None,
            locked: false,
            screen_locked: false,
        }
    }

    /// The other computer was moved in the layout.
    pub fn set_edge(&mut self, edge: Option<Edge>) {
        self.edge = edge;
    }

    /// They count from the next key press on.
    pub fn set_hotkeys(&mut self, hotkeys: Vec<Hotkey>) {
        self.hotkeys = hotkeys;
    }

    /// While locked, the cursor does not cross the edge.
    pub fn set_locked(&mut self, locked: bool) {
        self.locked = locked;
    }

    /// While the lock screen is shown, this machine's input stays here: it does not follow the
    /// cursor to the peer.
    pub fn set_screen_locked(&mut self, locked: bool, out: Out) {
        if locked && !self.screen_locked {
            self.return_home(ReturnReason::ScreenLocked, out);
        }
        self.screen_locked = locked;
    }

    /// Hand control to the peer without crossing the edge, as the UI asks. The cursor enters
    /// in the middle of the edge if this machine's cursor is not known.
    pub fn switch_to_peer(&mut self, out: Out) {
        let Some(edge) = self.edge else {
            return;
        };
        if self.remote || !self.peer_alive || self.held.any_button() {
            return;
        }
        let pos = self.cursor.map_or(edge.middle(), |c| edge.to_peer(c));
        self.enter(edge, pos, out);
    }

    /// Is the peer being controlled right now?
    pub fn is_remote(&self) -> bool {
        self.remote
    }

    /// Did that start without this machine's cursor going over?
    pub fn is_joined(&self) -> bool {
        self.remote && self.joined
    }

    /// The peer says that the cursor is on its screen. There is one cursor for both machines,
    /// so this machine's mouse and keyboard should work there too.
    pub fn peer_has_cursor(&mut self) {
        self.join = true;
    }

    /// Call regularly: does what [`Self::peer_has_cursor`] asked for. Waits for the end of a
    /// drag.
    pub fn try_join(&mut self, out: Out) {
        if !self.join || self.held.any_button() {
            return;
        }
        self.join = false;
        if self.remote || self.visit.is_some() || !self.peer_alive {
            return;
        }
        if self.locked || self.screen_locked {
            return;
        }
        self.start(true);
        out(Action::Grab(true));
        let seq = self.switch_seq;
        out(Action::Send(Msg::Join { seq }));
    }

    /// Why control came back the last time, for the log.
    pub fn last_return(&self) -> Option<ReturnReason> {
        self.returned
    }

    /// Control never goes to a peer that does not answer, and comes back from one that
    /// stops answering; otherwise the mouse would be grabbed with nowhere to go.
    pub fn set_peer_alive(&mut self, alive: bool, out: Out) {
        self.peer_alive = alive;
        if !alive {
            self.return_home(ReturnReason::PeerLost, out);
        }
    }

    /// Which visit of the peer is going on, if any. It never controls this machine while this
    /// one controls it: the newer one wins. `entry` is where the cursor came in; `None` if it
    /// was here already.
    pub fn set_controlled(&mut self, visit: Option<u32>, entry: Option<(i32, i32)>, out: Out) {
        if visit.is_none() {
            self.ended_visit = None;
        }
        self.visit = visit.filter(|v| Some(*v) != self.ended_visit);
        if self.visit.is_none() || !self.remote {
            return;
        }
        // The end of the grab shows the cursor, and it has to be at the right place then.
        if let Some((x, y)) = entry {
            out(Action::MoveCursor(x, y));
        }
        self.return_home(ReturnReason::PeerTookControl, out);
    }

    pub fn event(&mut self, event: RawEvent, now: Instant, out: Out) {
        match event {
            RawEvent::MousePos { x, y } => self.cursor = Some((x, y)),
            RawEvent::MouseDelta { dx, dy } if self.remote => {
                self.pending.0 = self.pending.0.saturating_add(dx);
                self.pending.1 = self.pending.1.saturating_add(dy);
                self.tick(now, out);
            }
            RawEvent::MouseDelta { dx, dy } => {
                self.maybe_switch((dx, dy), now, out);
                self.claim(now, out);
            }
            RawEvent::Button { btn, down } => {
                self.held.set_button(btn, down);
                if self.remote {
                    // First put the cursor where the user clicked.
                    self.flush(now, out);
                    out(Action::Send(Msg::Button { btn, down }));
                }
            }
            RawEvent::Key { hid, down } => self.key(hid, down, now, out),
            RawEvent::Scroll { dx, dy } if self.remote => {
                // First put the cursor over what the user scrolls.
                self.flush(now, out);
                let seq = self.next_seq();
                out(Action::Send(Msg::Scroll {
                    seq,
                    dx: clamp_i16(dx),
                    dy: clamp_i16(dy),
                }));
            }
            RawEvent::Scroll { .. } => {}
        }
    }

    /// Send pending motion if it is due.
    pub fn tick(&mut self, now: Instant, out: Out) {
        // The first motion after a switch has nothing to wait for.
        if self.last_motion.is_none_or(|t| now >= t + COALESCE) {
            self.flush(now, out);
        }
    }

    /// When [`Self::tick`] has to be called, if motion is waiting.
    pub fn flush_at(&self) -> Option<Instant> {
        if self.pending == (0, 0) {
            return None;
        }
        self.last_motion.map(|t| t + COALESCE)
    }

    /// The user pushed the cursor over the peer's edge towards this machine; `at` is `x` and `y`
    /// of its `Enter`. `seq` is the one of our `Enter`; an old one is ignored.
    pub fn peer_edge(&mut self, at: (i32, i32), seq: u32, out: Out) {
        if !self.remote || seq != self.switch_seq || self.held.any_button() {
            return;
        }
        if let Some(edge) = self.edge {
            let (x, y) = edge.point(edge.entered_at(at), RETURN_INSET);
            out(Action::MoveCursor(x, y));
        }
        self.return_home(ReturnReason::PeerEdge, out);
    }

    /// Take control back to this machine.
    pub fn return_home(&mut self, reason: ReturnReason, out: Out) {
        if !self.remote {
            return;
        }
        self.remote = false;
        self.ended_visit = None;
        self.pending = (0, 0);
        self.sent = KeySet::default(); // `ReleaseAll` takes care of them.
                                       // Wait for a fresh position, or the old one at the edge would switch right back.
        self.cursor = None;
        // Local input first: it must work even if sending fails.
        out(Action::Grab(false));
        out(Action::Send(Msg::ReleaseAll));
        out(Action::Send(Msg::Leave {
            seq: self.switch_seq,
        }));
        // The user brought the cursor here; the peer's input follows it.
        if matches!(
            reason,
            ReturnReason::PeerEdge | ReturnReason::PanicHotkey | ReturnReason::Requested
        ) {
            out(Action::Send(Msg::Here));
        }
        self.returned = Some(reason);
    }

    /// The peer gave control back at once: it has no screen to show the cursor on, or it was
    /// restarted while controlled.
    pub fn peer_refused(&mut self, now: Instant, out: Out) {
        if self.remote {
            self.hold_until = Some(now + REFUSED_HOLD);
        }
        self.return_home(ReturnReason::PeerRestarted, out);
    }

    fn maybe_switch(&mut self, delta: (i32, i32), now: Instant, out: Out) {
        let (Some(edge), Some(cursor)) = (self.edge, self.cursor) else {
            return;
        };
        if self.locked || self.hold_until.is_some_and(|t| now < t) {
            return;
        }
        // A held button means a drag is going on.
        if edge.outward(delta) <= 0
            || !self.peer_alive
            || self.held.any_button()
            || !edge.touches(cursor)
        {
            return;
        }
        self.enter(edge, edge.to_peer(cursor), out);
    }

    /// Neither machine controls the other, for example after connecting: the cursor is on the
    /// one whose mouse moves.
    fn claim(&mut self, now: Instant, out: Out) {
        if self.remote
            || self.visit.is_some()
            || !self.peer_alive
            || self.next_claim.is_some_and(|t| now < t)
        {
            return;
        }
        self.next_claim = Some(now + CLAIM_AGAIN);
        self.join = false;
        out(Action::Send(Msg::Here));
    }

    fn start(&mut self, joined: bool) {
        self.remote = true;
        self.joined = joined;
        self.join = false;
        self.ended_visit = self.visit.take();
        self.pending = (0, 0);
        self.last_motion = None;
        self.switch_seq += 1;
    }

    /// Control goes to the peer, entering at a position on its edge.
    fn enter(&mut self, edge: Edge, pos: i32, out: Out) {
        let (x, y) = edge.enter_at(pos);
        self.start(false);
        out(Action::Grab(true));
        out(Action::Send(Msg::Enter {
            x,
            y,
            mods: 0,
            seq: self.switch_seq,
        }));
    }

    fn key(&mut self, hid: u16, down: bool, now: Instant, out: Out) {
        let first = if down {
            self.keys.insert(hid)
        } else {
            self.keys.remove(hid);

            false
        };
        let is_held = |k| self.keys.contains(k);
        if down && self.hotkeys.iter().any(|h| h.is_completed_by(hid, is_held)) {
            self.return_home(ReturnReason::PanicHotkey, out);
            return;
        }
        // A key that was already down when control moved belongs to this machine until it
        // is released. The capture treats it the same way.
        let send = if down {
            self.remote && (first && self.sent.insert(hid) || self.sent.contains(hid))
        } else {
            self.sent.remove(hid)
        };
        if send {
            // First put the cursor where it was when the key was pressed.
            self.flush(now, out);
            out(Action::Send(Msg::Key { hid, down, mods: 0 }));
        }
    }

    fn next_seq(&mut self) -> u16 {
        self.datagram_seq = self.datagram_seq.wrapping_add(1);
        self.datagram_seq
    }

    fn flush(&mut self, now: Instant, out: Out) {
        while self.pending != (0, 0) {
            let dx = clamp_i16(self.pending.0);
            let dy = clamp_i16(self.pending.1);
            self.pending.0 -= i32::from(dx);
            self.pending.1 -= i32::from(dy);
            let seq = self.next_seq();
            self.last_motion = Some(now);
            out(Action::Send(Msg::Motion { seq, dx, dy }));
        }
    }
}

fn clamp_i16(v: i32) -> i16 {
    v.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::layout::{tests::display, Side, NORM_MAX};
    use nb_protocol::Button;

    const HID_LEFT_CTRL: u16 = 0xE0;
    const HID_HOME: u16 = 0x4A;
    const HID_ESCAPE: u16 = 0x29;

    struct Rig {
        router: Router,
        now: Instant,
    }

    impl Rig {
        fn new() -> Self {
            let edge = Edge::of(&[display(0, 0, 1920, 1080)], Side::Left);
            let mut router = Router::new(edge, Config::default().return_hotkeys);
            router.set_peer_alive(true, &mut |_| {});
            let now = Instant::now();
            // Most tests are not about this.
            router.next_claim = Some(now + 10 * REFUSED_HOLD);
            Self { router, now }
        }

        fn remote() -> Self {
            let mut r = Self::new();
            r.send(RawEvent::MousePos { x: 0, y: 0 });
            r.delta(-1, 0);
            assert!(r.router.is_remote());
            r
        }

        fn send(&mut self, e: RawEvent) -> Vec<Action> {
            let mut v = Vec::new();
            self.router.event(e, self.now, &mut |a| v.push(a));
            v
        }

        fn delta(&mut self, dx: i32, dy: i32) -> Vec<Action> {
            self.send(RawEvent::MouseDelta { dx, dy })
        }

        fn key(&mut self, hid: u16, down: bool) -> Vec<Action> {
            self.send(RawEvent::Key { hid, down })
        }
    }

    fn motion(seq: u16, dx: i16, dy: i16) -> Action {
        Action::Send(Msg::Motion { seq, dx, dy })
    }

    fn home_actions() -> Vec<Action> {
        vec![
            Action::Grab(false),
            Action::Send(Msg::ReleaseAll),
            Action::Send(Msg::Leave { seq: 1 }),
        ]
    }

    /// The same when the user brought the cursor back.
    fn brought_home() -> Vec<Action> {
        [home_actions(), vec![Action::Send(Msg::Here)]].concat()
    }

    #[test]
    fn switches_when_pushed_against_the_left_edge() {
        let mut r = Rig::new();
        r.send(RawEvent::MousePos { x: 500, y: 1079 });
        assert_eq!(r.delta(-5, 0), []);
        r.send(RawEvent::MousePos { x: 0, y: 1079 });
        assert_eq!(r.delta(0, 5), []);
        assert_eq!(r.delta(5, 0), []);
        assert_eq!(
            r.delta(-1, 0),
            [
                Action::Grab(true),
                Action::Send(Msg::Enter {
                    x: NORM_MAX,
                    y: NORM_MAX,
                    mods: 0,
                    seq: 1
                })
            ]
        );
    }

    #[test]
    fn a_peer_above_is_reached_only_where_it_is() {
        let mut r = Rig::new();
        let above = crate::layout::Layout {
            peer_side: Side::Top,
            shift: 500,
            rev: 1,
        };
        r.router
            .set_edge(Edge::of(&[display(0, 0, 1920, 1080)], above));
        r.send(RawEvent::MousePos { x: 0, y: 0 });
        assert_eq!(r.delta(-5, 0), [], "the old edge");
        assert_eq!(r.delta(0, -5), [], "the peer is further right");
        r.send(RawEvent::MousePos { x: 1919, y: 0 });
        assert_eq!(r.delta(5, 5), []);
        let actions = r.delta(5, -1);
        let Some(Action::Send(Msg::Enter { x, y, .. })) = actions.last() else {
            panic!("{actions:?}");
        };
        assert_eq!((*x, *y), (NORM_MAX - NORM_MAX / 2, NORM_MAX));
        // Back over the bottom edge of the peer, in the middle of ours.
        let mut back = Vec::new();
        r.router
            .peer_edge((NORM_MAX / 2, 0), 1, &mut |a| back.push(a));
        assert_eq!(back[0], Action::MoveCursor(959, RETURN_INSET));
    }

    #[test]
    fn a_locked_cursor_stays_but_the_hotkey_still_returns() {
        let mut r = Rig::new();
        r.router.set_locked(true);
        r.send(RawEvent::MousePos { x: 0, y: 10 });
        assert_eq!(r.delta(-5, 0), []);
        r.router.set_locked(false);
        assert!(r.delta(-5, 0).contains(&Action::Grab(true)));
        // Locking while remote does not trap the user over there.
        r.router.set_locked(true);
        r.key(HID_LEFT_CTRL, true);
        r.key(0xE2, true);
        assert_eq!(r.key(HID_HOME, true), brought_home());
    }

    #[test]
    fn the_ui_can_switch_without_the_edge() {
        let mut r = Rig::new();
        let mut actions = Vec::new();
        r.router.switch_to_peer(&mut |a| actions.push(a));
        let enter = Action::Send(Msg::Enter {
            x: NORM_MAX,
            y: NORM_MAX / 2,
            mods: 0,
            seq: 1,
        });
        assert_eq!(actions, [Action::Grab(true), enter], "middle of the edge");
        assert!(r.router.is_remote());
        actions.clear();
        r.router.switch_to_peer(&mut |a| actions.push(a));
        assert_eq!(actions, [], "already there");
        r.router
            .return_home(ReturnReason::Requested, &mut |a| actions.push(a));
        assert_eq!(actions, brought_home());
        assert_eq!(r.router.last_return(), Some(ReturnReason::Requested));

        // Also while the peer's input works here.
        actions.clear();
        r.router.set_controlled(Some(1), None, &mut |_| {});
        r.router.switch_to_peer(&mut |a| actions.push(a));
        assert_eq!(actions[0], Action::Grab(true));
        r.router.return_home(ReturnReason::Requested, &mut |_| {});
        // And never to a peer that does not answer.
        actions.clear();
        r.router.set_controlled(None, None, &mut |_| {});
        r.router.set_peer_alive(false, &mut |_| {});
        r.router.switch_to_peer(&mut |a| actions.push(a));
        assert_eq!(actions, []);
    }

    #[test]
    fn a_refused_switch_is_not_tried_again_at_once() {
        let mut r = Rig::new();
        r.send(RawEvent::MousePos { x: 0, y: 10 });
        assert!(r.delta(-5, 0).contains(&Action::Grab(true)));
        let now = r.now;
        r.router.peer_refused(now, &mut |_| {});
        assert!(!r.router.is_remote());
        r.send(RawEvent::MousePos { x: 0, y: 10 });
        assert_eq!(r.delta(-5, 0), [], "held off");
        r.now += REFUSED_HOLD;
        r.send(RawEvent::MousePos { x: 0, y: 10 });
        assert!(r.delta(-5, 0).contains(&Action::Grab(true)), "tries again");
    }

    #[test]
    fn does_not_switch_during_a_drag_or_to_a_silent_peer() {
        let mut r = Rig::new();
        r.send(RawEvent::MousePos { x: 0, y: 10 });
        let btn = Button::Left;
        r.send(RawEvent::Button { btn, down: true });
        assert_eq!(r.delta(-5, 0), []);
        r.send(RawEvent::Button { btn, down: false });
        r.router.set_peer_alive(false, &mut |_| {});
        assert_eq!(r.delta(-5, 0), []);
        assert!(!r.router.is_remote());
    }

    #[test]
    fn motion_is_coalesced() {
        let mut r = Rig::remote();
        assert_eq!(r.delta(1, 2), [motion(1, 1, 2)]);
        r.now += Duration::from_millis(1);
        assert_eq!(r.delta(3, 0), []);
        assert_eq!(r.router.flush_at(), Some(r.now + Duration::from_millis(1)));
        r.now += Duration::from_millis(1);
        assert_eq!(r.delta(4, -1), [motion(2, 7, -1)]);
        assert_eq!(r.router.flush_at(), None);
    }

    #[test]
    fn motion_is_flushed_before_a_button() {
        let mut r = Rig::remote();
        r.delta(1, 1);
        r.delta(5, 5);
        let (btn, down) = (Button::Left, true);
        assert_eq!(
            r.send(RawEvent::Button { btn, down }),
            [motion(2, 5, 5), Action::Send(Msg::Button { btn, down })]
        );
    }

    #[test]
    fn scroll_goes_to_the_peer_after_pending_motion() {
        let scroll = RawEvent::Scroll { dx: 0, dy: -120 };
        assert_eq!(Rig::new().send(scroll), []);
        let mut r = Rig::remote();
        r.delta(1, 1);
        r.delta(5, 5);
        let (seq, dx, dy) = (3, 0, -120);
        assert_eq!(
            r.send(scroll),
            [motion(2, 5, 5), Action::Send(Msg::Scroll { seq, dx, dy })]
        );
    }

    #[test]
    fn huge_motion_is_split_without_loss() {
        let mut r = Rig::remote();
        assert_eq!(
            r.delta(40_000, 0),
            [motion(1, 32_767, 0), motion(2, 7_233, 0)]
        );
    }

    #[test]
    fn panic_hotkey_returns_control_once() {
        for (ctrl, alt, key) in [(0xE0, 0xE2, HID_HOME), (0xE4, 0xE6, HID_ESCAPE)] {
            let mut r = Rig::remote();
            r.key(ctrl, true);
            r.key(alt, true);
            assert_eq!(r.key(key, true), brought_home());
            assert_eq!(r.key(key, true), []);
            // The remembered edge position is stale, so this must not switch.
            assert_eq!(r.delta(-5, 0), []);
        }
    }

    #[test]
    fn the_return_hotkey_can_be_changed() {
        let mut r = Rig::remote();
        let config = Config::parse("return_hotkeys = [\"Ctrl+F12\"]").unwrap();
        r.router.set_hotkeys(config.return_hotkeys);
        r.key(HID_LEFT_CTRL, true);
        r.key(0xE2, true);
        r.key(HID_HOME, true);
        assert!(r.router.is_remote());
        assert_eq!(r.key(0x45, true), brought_home());
    }

    #[test]
    fn keys_go_to_the_machine_they_were_pressed_for() {
        let sent = |hid, down| Action::Send(Msg::Key { hid, down, mods: 0 });
        let mut r = Rig::new();
        assert_eq!(r.key(0x04, true), []);
        r.send(RawEvent::MousePos { x: 0, y: 0 });
        r.delta(-1, 0);
        assert!(r.router.is_remote());
        // Still held from before: neither its repeats nor its release go to the peer.
        assert_eq!(r.key(0x04, true), []);
        assert_eq!(r.key(0x04, false), []);
        assert_eq!(r.key(0x04, true), [sent(0x04, true)]);
        assert_eq!(r.key(0x04, true), [sent(0x04, true)]);
        assert_eq!(r.key(0x04, false), [sent(0x04, false)]);
        // Ctrl+Esc without Alt is an ordinary shortcut.
        assert_eq!(r.key(HID_LEFT_CTRL, true), [sent(HID_LEFT_CTRL, true)]);
        assert_eq!(r.key(HID_ESCAPE, true), [sent(HID_ESCAPE, true)]);
        // After control has returned, releases stay here: the peer got `ReleaseAll`.
        r.router.return_home(ReturnReason::PeerLost, &mut |_| {});
        assert_eq!(r.key(HID_ESCAPE, false), []);
    }

    #[test]
    fn motion_is_flushed_before_a_key() {
        let mut r = Rig::remote();
        r.delta(1, 1);
        r.delta(5, 5);
        let key = Msg::Key {
            hid: 0x04,
            down: true,
            mods: 0,
        };
        assert_eq!(r.key(0x04, true), [motion(2, 5, 5), Action::Send(key)]);
    }

    #[test]
    fn the_peer_edge_returns_control_at_the_same_height() {
        let mut r = Rig::remote();
        let mut edge = |seq| {
            let mut v = Vec::new();
            r.router.peer_edge((0, NORM_MAX), seq, &mut |a| v.push(a));
            v
        };
        assert_eq!(edge(0), [], "from an earlier switch");
        let actions = edge(1);
        assert_eq!(actions[0], Action::MoveCursor(10, 1079));
        assert_eq!(actions[1..], brought_home());
        assert_eq!(edge(1), [], "already back");
    }

    #[test]
    fn the_newer_side_wins() {
        let mut r = Rig::remote();
        let mut v = Vec::new();
        // The peer's cursor comes in: this machine shows it there.
        r.router
            .set_controlled(Some(1), Some((3, 4)), &mut |a| v.push(a));
        assert_eq!(v[0], Action::MoveCursor(3, 4));
        assert_eq!(v[1..], home_actions());
        // Its own mouse moves the same cursor, and takes it over the edge at once.
        r.send(RawEvent::MousePos { x: 500, y: 0 });
        assert_eq!(r.delta(-5, 0), []);
        r.send(RawEvent::MousePos { x: 0, y: 0 });
        assert_eq!(r.delta(-5, 0)[0], Action::Grab(true));
        // Until the peer has heard of it, its visit seems to go on.
        r.router
            .set_controlled(Some(1), None, &mut |_| unreachable!());
        assert!(r.router.is_remote());
        // The next one counts, even if the end of the first was never seen.
        r.router.set_controlled(Some(2), None, &mut |_| {});
        assert!(!r.router.is_remote());
    }

    #[test]
    fn a_hotkey_brings_the_cursor_to_where_it_is_pressed() {
        let mut r = Rig::new();
        r.router.peer_has_cursor();
        r.router.try_join(&mut |_| {});
        assert!(r.router.is_joined());
        r.key(HID_LEFT_CTRL, true);
        r.key(0xE2, true);
        assert_eq!(r.key(HID_ESCAPE, true), brought_home());
        // The peer has joined; the cursor is here already.
        r.router.set_controlled(Some(1), None, &mut |_| {});
        assert_eq!(r.key(HID_ESCAPE, true), []);
    }

    #[test]
    fn the_input_follows_the_cursor() {
        let mut r = Rig::new();
        let join = |r: &mut Rig| {
            let mut v = Vec::new();
            r.router.try_join(&mut |a| v.push(a));
            v
        };
        assert_eq!(join(&mut r), [], "nobody asked");
        // Not in the middle of a drag.
        let btn = Button::Left;
        r.send(RawEvent::Button { btn, down: true });
        r.router.peer_has_cursor();
        assert_eq!(join(&mut r), []);
        r.send(RawEvent::Button { btn, down: false });
        let joined = [Action::Grab(true), Action::Send(Msg::Join { seq: 1 })];
        assert_eq!(join(&mut r), joined);
        assert_eq!(r.delta(2, 3), [motion(1, 2, 3)]);
        // Losing the peer frees it, and nothing joins an absent one.
        r.router.set_peer_alive(false, &mut |_| {});
        r.router.peer_has_cursor();
        assert_eq!(join(&mut r), []);
        r.router.set_peer_alive(true, &mut |_| {});
        assert_eq!(join(&mut r), [], "asked for again when it is there");
        // The user wants this mouse to stay here.
        r.router.set_locked(true);
        r.router.peer_has_cursor();
        assert_eq!(join(&mut r), []);
    }

    #[test]
    fn the_lock_screen_gets_the_input_of_its_own_machine() {
        let mut r = Rig::remote();
        let mut v = Vec::new();
        r.router.set_screen_locked(true, &mut |a| v.push(a));
        assert_eq!(v, home_actions(), "the cursor is not taken along");
        r.router.peer_has_cursor();
        r.router.try_join(&mut |_| unreachable!());
        r.router.set_screen_locked(false, &mut |_| unreachable!());
        r.router.peer_has_cursor();
        r.router.try_join(&mut |_| {});
        assert!(r.router.is_joined());
    }

    #[test]
    fn a_moving_mouse_claims_the_cursor_when_nobody_has_it() {
        let mut r = Rig::new();
        let here = [Action::Send(Msg::Here)];
        r.router.next_claim = None;
        r.send(RawEvent::MousePos { x: 500, y: 0 });
        assert_eq!(r.delta(1, 0), here);
        assert_eq!(r.delta(1, 0), []);
        r.now += CLAIM_AGAIN;
        assert_eq!(r.delta(1, 0), here, "nobody came");
        r.now += CLAIM_AGAIN;
        r.router.set_controlled(Some(1), None, &mut |_| {});
        assert_eq!(r.delta(1, 0), [], "the peer has joined");
    }

    #[test]
    fn losing_the_peer_returns_control() {
        let mut r = Rig::remote();
        let mut v = Vec::new();
        r.router.set_peer_alive(false, &mut |a| v.push(a));
        assert_eq!(v, home_actions());
    }
}
