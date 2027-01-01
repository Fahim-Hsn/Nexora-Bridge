//! The controlled side: turns messages into injected input.

use std::io;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use nb_net::{Incoming, QuicReceiver};
use nb_platform::{InputInjector, Result, ScreenInfo};
use nb_protocol::Msg;

use crate::clipboard::Leaving;
use crate::config::Remap;
use crate::held::{Held, KEY_LIMIT};
use crate::layout::{Edge, Layout};
use crate::session::Session;
use crate::{Link, Seen, PEER_TIMEOUT};

/// Socket timeout for [`serve`]: how often it looks at `stop` and the heartbeat.
pub const POLL: Duration = Duration::from_millis(250);

/// Where the cursor appears. Not on the edge itself, which programs like Barrier may block; the
/// cursor would stay wherever it was.
const ENTER_INSET: i32 = 1;
/// How far the cursor has to be pushed against the edge to leave. It enters at that edge, so
/// a tremble must not send it back.
const PUSH_TO_LEAVE: i32 = 10;
/// After this many movements without an `Enter`, this machine must have been restarted while it
/// was controlled. A few can simply have overtaken the `Enter`.
const STRAY_LIMIT: u32 = 20;
/// How often the screens are looked at again while this machine is controlled. A closed lid
/// takes the built-in display away, and another display may take its place.
const SCREEN_CHECK: Duration = Duration::from_secs(1);
/// How often the motion summary is logged at debug level while this machine is controlled.
const MOTION_REPORT: Duration = Duration::from_secs(1);

/// What arrived as motion since the last report: enough to tell a stuck cursor from odd
/// deltas, without logging every event.
#[derive(Default)]
struct MotionStats {
    n: u32,
    sum: (i64, i64),
    min: (i32, i32),
    max: (i32, i32),
    since: Option<Instant>,
}

impl MotionStats {
    fn add(&mut self, dx: i32, dy: i32) {
        if self.n == 0 {
            (self.min, self.max) = ((dx, dy), (dx, dy));
        }
        self.n += 1;
        self.sum = (self.sum.0 + i64::from(dx), self.sum.1 + i64::from(dy));
        self.min = (self.min.0.min(dx), self.min.1.min(dy));
        self.max = (self.max.0.max(dx), self.max.1.max(dy));
    }
}

pub struct Receiver<I, S> {
    injector: I,
    screens: S,
    held: Held,
    remap: Remap,
    /// While this machine is controlled: the `seq` of the `Enter`, and the edge to leave by.
    control: Option<(u32, Edge)>,
    /// How far the cursor has been pushed against that edge.
    push: i32,
    /// Movements since the start of the session without any `Enter`. `None` after the first.
    strays: Option<u32>,
    link: Arc<Link>,
    last_heard: Option<Instant>,
    session: Session,
    /// An injection failed during this visit; logged once per visit, because it can happen
    /// hundreds of times per second. A failure at sleep, when Windows already shows the
    /// secure desktop, must not hide a later one.
    inject_failed: bool,
    /// When the screens were last looked at while controlled.
    screens_checked: Option<Instant>,
    /// Control was refused because no screen is on; logged once until a screen is back.
    no_screen: bool,
    motion: MotionStats,
}

impl<I: InputInjector, S: ScreenInfo> Receiver<I, S> {
    /// `layout` is where the controlling machine is. `held` is shared so that a panic hook can
    /// release the buttons too.
    pub fn new(
        injector: I,
        screens: S,
        held: Held,
        layout: impl Into<Layout>,
        remap: Remap,
    ) -> Self {
        let link = Arc::new(Link::new(layout));
        Self {
            injector,
            screens,
            held,
            remap,
            control: None,
            push: 0,
            strays: Some(0),
            link: link.clone(),
            last_heard: None,
            session: Session::new("incoming", Instant::now()).shown_in(link.incoming.clone()),
            inject_failed: false,
            screens_checked: None,
            no_screen: false,
            motion: MotionStats::default(),
        }
    }

    /// For the router of the same daemon.
    pub fn link(&self) -> Arc<Link> {
        self.link.clone()
    }

    /// The edge that touches the controlling machine. Listing displays allocates.
    fn edge(&self) -> Option<Edge> {
        Edge::of(&self.screens.displays(), self.link.layout.get())
    }

    fn set_control(&mut self, control: Option<(u32, Edge)>) {
        self.push = 0;
        self.control = control;
        let controlled = control.is_some();
        if controlled {
            self.link.visits.fetch_add(1, Ordering::SeqCst);
        } else {
            self.link.entry.take();
        }
        self.link.controlled.store(controlled, Ordering::SeqCst);
        self.link.waker.wake();
    }

    /// The peer takes control. `at` is where the cursor comes in, `None` if it is here already.
    fn enter(
        &mut self,
        at: Option<(i32, i32)>,
        seq: u32,
        now: Instant,
    ) -> (Result<()>, Option<Msg>) {
        self.release_all("control entered");
        self.strays = None;
        let Some(edge) = self.edge() else {
            // Asleep with the lid closed, or all displays off: there is no edge to come back
            // by, so the peer would be stuck here. It keeps control.
            self.refuse_control("no screen is on");
            return (Ok(()), Some(Msg::Leave { seq: 0 }));
        };
        self.screen_found();
        self.screens_checked = Some(now);
        self.inject_failed = false;
        let result = match at {
            Some(at) => {
                self.session.activate(now, "the peer took control");
                let (x, y) = edge.point(edge.entered_at(at), ENTER_INSET);
                self.link.entry.put((x, y));
                self.injector.mouse_move_abs(x, y)
            }
            None => {
                let reason = "the peer's input follows the cursor to this computer";
                self.session.activate(now, reason);
                Ok(())
            }
        };
        self.set_control(Some((seq, edge)));
        (result, None)
    }

    /// Forget what the peer did before.
    fn reset_session(&mut self) {
        self.set_control(None);
        self.strays = Some(0);
    }

    /// Returns a message for the controlling machine, if there is something to say.
    pub fn handle(&mut self, msg: &Msg, new_session: bool, now: Instant) -> Option<Msg> {
        let mut reply = None;
        if new_session {
            self.reset_session();
            self.release_all("sender started");
            self.session.deactivate(now, "the peer started again");
            self.link.peer_dialed.fetch_add(1, Ordering::SeqCst);
        }
        if self.last_heard.replace(now).is_none() {
            self.session.connected(now, "the peer answers");
        }
        if matches!(
            msg,
            Msg::Motion { .. } | Msg::Scroll { .. } | Msg::Button { .. } | Msg::Key { .. }
        ) {
            self.link.incoming.count_event();
        }
        // Not while a key is held: its release has to become the same key as its press.
        if self.link.remap.is_full() && !self.held.any() {
            if let Some(remap) = self.link.remap.take() {
                self.remap = remap;
            }
        }
        let result = match *msg {
            Msg::Motion { dx, dy, .. } => {
                let before = self.injector.cursor_pos();
                let result = self.injector.mouse_move_rel(dx.into(), dy.into());
                self.motion.add(dx.into(), dy.into());
                reply = self.pushed_over_the_edge(before, (dx.into(), dy.into()));
                result
            }
            Msg::Scroll { dx, dy, .. } => self.injector.scroll(dx.into(), dy.into()),
            // Repeated presses or releases are ignored.
            Msg::Button { btn, down } if self.held.set_button(btn, down) => {
                self.injector.button(btn, down)
            }
            Msg::Key { hid, down, .. } if hid < KEY_LIMIT => {
                let hid = self.remap.to_local(hid);
                // Repeated presses are key repeat; repeated releases are ignored.
                if self.held.set_key(hid, down) || down {
                    self.injector.key(hid, down)
                } else {
                    Ok(())
                }
            }
            Msg::Enter { x, y, seq, .. } => {
                let (result, refused) = self.enter(Some((x, y)), seq, now);
                reply = refused;
                result
            }
            Msg::Join { seq } => {
                let (result, refused) = self.enter(None, seq, now);
                reply = refused;
                result
            }
            Msg::Here => {
                self.link.peer_has_cursor.store(true, Ordering::SeqCst);
                self.link.waker.wake();
                Ok(())
            }
            Msg::Leave { .. } => {
                if self.session.is_active() {
                    self.link.leaving(Leaving::BackToPeer);
                }
                self.set_control(None);
                self.release_all("control left");
                self.session.deactivate(now, "the peer took its input back");
                Ok(())
            }
            Msg::ReleaseAll => {
                self.release_all("requested by the peer");
                Ok(())
            }
            Msg::Layout { side, shift, rev } => {
                let theirs = Layout {
                    peer_side: side,
                    shift,
                    rev,
                };
                if let Some(ours) = self.link.layout.hear(theirs) {
                    tracing::info!(?ours, "the layout was changed on the other computer");
                }
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(error) = result {
            // Once is enough; this can happen hundreds of times per second.
            if !self.inject_failed {
                tracing::error!(%error, "could not inject input");
            }
            self.inject_failed = true;
        }
        reply
    }

    /// Call after each injected motion, with the cursor position before it. Returns the `Enter`
    /// that hands control back. It is repeated while the user keeps pushing, so losing one
    /// does not matter.
    fn pushed_over_the_edge(
        &mut self,
        before: Option<(i32, i32)>,
        delta: (i32, i32),
    ) -> Option<Msg> {
        let Some((seq, edge)) = self.control else {
            return self.stray();
        };
        // Where the movement was going, not where it ended: programs like Barrier swallow
        // every movement to the edge, so the cursor may never get there.
        let cursor = edge.aim(before?, delta, self.injector.cursor_pos()?);
        let outward = edge.outward(delta);
        // A held button means a drag is going on. A locked cursor stays on this machine.
        let locked = self.link.locked.load(Ordering::Relaxed);
        if outward < 0 || !edge.touches(cursor) || self.held.any_button() || locked {
            self.push = 0;
            return None;
        }
        self.push = self.push.saturating_add(outward);
        (self.push >= PUSH_TO_LEAVE).then(|| leave_by(edge, cursor, seq))
    }

    /// Call regularly. While controlled, looks at the screens at most every `SCREEN_CHECK`:
    /// follows a changed edge, and returns the `Leave` that hands control back once no screen
    /// is left. Not on every message, because listing displays allocates.
    pub fn check_screens(&mut self, now: Instant) -> Option<Msg> {
        let (seq, edge) = self.control?;
        if self
            .screens_checked
            .is_some_and(|t| now.duration_since(t) < SCREEN_CHECK)
        {
            return None;
        }
        self.screens_checked = Some(now);
        match self.edge() {
            Some(new) if new == edge => None,
            Some(new) => {
                tracing::info!("the screens or the layout changed; leaving by the new edge");
                self.control = Some((seq, new));
                self.push = 0;
                None
            }
            None => {
                self.set_control(None);
                self.release_all("no screen is on");
                self.session.deactivate(now, "no screen is on");
                self.refuse_control("the last screen went off");
                Some(Msg::Leave { seq: 0 })
            }
        }
    }

    /// Call regularly. Logs, at debug level and at most every `MOTION_REPORT`, the motion
    /// that arrived while controlled and where the cursor is now.
    pub fn report_motion(&mut self, now: Instant) {
        let since = *self.motion.since.get_or_insert(now);
        if now.duration_since(since) < MOTION_REPORT {
            return;
        }
        let m = std::mem::take(&mut self.motion);
        self.motion.since = Some(now);
        if m.n == 0 || self.control.is_none() || !tracing::enabled!(tracing::Level::DEBUG) {
            return;
        }
        tracing::debug!(
            n = m.n,
            sum = ?m.sum,
            min = ?m.min,
            max = ?m.max,
            tracked = ?self.injector.cursor_pos(),
            real = ?self.screens.cursor_pos(),
            "motion while controlled"
        );
    }

    fn refuse_control(&mut self, why: &str) {
        if !self.no_screen {
            tracing::warn!(
                why,
                "giving control back to the peer: no screen to show the cursor on"
            );
        }
        self.no_screen = true;
    }

    fn screen_found(&mut self) {
        if std::mem::take(&mut self.no_screen) {
            tracing::info!("a screen is on again; the peer may take control");
        }
    }

    /// The peer moves the cursor of a machine that it never entered. `Leave` with `seq` 0
    /// tells it to take control back, because the way over the edge is unknown here.
    fn stray(&mut self) -> Option<Msg> {
        let strays = self.strays.as_mut()?;
        *strays = strays.saturating_add(1);
        (*strays > STRAY_LIMIT).then_some(Msg::Leave { seq: 0 })
    }

    /// Release everything if the peer has gone silent.
    pub fn check_timeout(&mut self, now: Instant) {
        if let Some(t) = self.last_heard {
            let silent = now.duration_since(t);
            if silent > PEER_TIMEOUT {
                let ms = silent.as_millis();
                self.peer_gone(now, format_args!("nothing heard for {ms} ms"));
            }
        }
        self.session.tick(now);
    }

    fn peer_gone(&mut self, now: Instant, reason: impl std::fmt::Display) {
        self.last_heard = None;
        self.reset_session();
        self.session.lost(now, reason);
        self.release_all("peer lost");
    }

    pub fn release_all(&mut self, reason: &str) {
        let count = self.held.release_all(&mut self.injector);
        if count > 0 {
            tracing::info!(count, reason, "released held keys and buttons");
        }
    }
}

fn leave_by(edge: Edge, cursor: (i32, i32), seq: u32) -> Msg {
    let (x, y) = edge.enter_at(edge.to_peer(cursor));
    Msg::Enter { x, y, mods: 0, seq }
}

/// Receive and inject until `stop` is set. Injecting on the receiving thread avoids a
/// thread switch per event.
pub fn serve<I: InputInjector, S: ScreenInfo>(
    net: &mut QuicReceiver,
    receiver: &mut Receiver<I, S>,
    stop: &AtomicBool,
) -> io::Result<()> {
    let mut last_rejected: Option<IpAddr> = None;
    let mut version_logged = false;
    let mut peer = None;
    let link = receiver.link();
    let mut suspends = Seen::new(&link.suspends);
    let result = loop {
        if stop.load(Ordering::Relaxed) {
            break Ok(());
        }
        match net.recv() {
            Ok(Incoming::Msg {
                msg,
                from,
                new_session,
            }) => {
                peer = Some(from);
                if new_session {
                    // Before `handle`, which makes the other direction dial.
                    let mut at = link.peer_at.lock().unwrap_or_else(PoisonError::into_inner);
                    *at = Some((from.ip(), Instant::now()));
                }
                if let Some(reply) = receiver.handle(&msg, new_session, Instant::now()) {
                    let _ = net.reply(from, &reply);
                }
                if let Msg::Ping { t } = msg {
                    // A lost pong looks like a lost packet; the sender copes with that.
                    let _ = net.reply(from, &Msg::Pong { t });
                }
            }
            Ok(Incoming::Nothing) => {}
            Ok(Incoming::Rejected(ip)) => {
                if last_rejected.replace(ip) != Some(ip) {
                    tracing::warn!(%ip, "refused a connection from an address that is not allowed");
                }
            }
            Ok(Incoming::WrongVersion) => {
                if !version_logged {
                    let ours = nb_protocol::PROTO_VERSION;
                    tracing::error!(ours, "protocol version mismatch: update both sides");
                }
                version_logged = true;
            }
            Err(e) => break Err(e),
        }
        if let (Some(to), Some(msg)) = (peer, receiver.check_screens(Instant::now())) {
            let _ = net.reply(to, &msg);
        }
        receiver.report_motion(Instant::now());
        if suspends.changed(&link.suspends) {
            receiver.peer_gone(Instant::now(), "this computer goes to sleep");
        }
        receiver.check_timeout(Instant::now());
    };
    receiver.release_all("shutting down");
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_stats_keep_sums_and_extremes() {
        let mut m = MotionStats::default();
        for (dx, dy) in [(3, -2), (-7, 5), (1, 0)] {
            m.add(dx, dy);
        }
        assert_eq!(m.n, 3);
        assert_eq!(m.sum, (-3, 3));
        assert_eq!(m.min, (-7, -2));
        assert_eq!(m.max, (3, 5));
    }
    use crate::layout::{tests::display, Side, NORM_MAX};
    use nb_platform::{Button, Display, Result};

    #[derive(Debug, PartialEq)]
    enum Did {
        Rel(i32, i32),
        Abs(i32, i32),
        Button(Button, bool),
        Key(u16, bool),
    }

    /// The third field makes every relative movement fail.
    #[derive(Default)]
    struct Recorder(Vec<Did>, Option<(i32, i32)>, bool);

    impl InputInjector for Recorder {
        fn key(&mut self, hid: u16, down: bool) -> Result<()> {
            self.0.push(Did::Key(hid, down));
            Ok(())
        }
        fn mouse_move_rel(&mut self, dx: i32, dy: i32) -> Result<()> {
            if self.2 {
                return Err(nb_platform::PlatformError::Os("refused".into()));
            }
            self.0.push(Did::Rel(dx, dy));
            Ok(())
        }
        fn mouse_move_abs(&mut self, x: i32, y: i32) -> Result<()> {
            self.0.push(Did::Abs(x, y));
            Ok(())
        }
        fn button(&mut self, btn: Button, down: bool) -> Result<()> {
            self.0.push(Did::Button(btn, down));
            Ok(())
        }
        fn cursor_pos(&self) -> Option<(i32, i32)> {
            self.1
        }
        fn scroll(&mut self, _: i32, _: i32) -> Result<()> {
            Ok(())
        }
    }

    struct Screens(Vec<Display>);

    impl ScreenInfo for Screens {
        fn displays(&self) -> Vec<Display> {
            self.0.clone()
        }
        fn cursor_pos(&self) -> (i32, i32) {
            (0, 0)
        }
    }

    fn receiver() -> Receiver<Recorder, Screens> {
        let (held, remap) = (Held::default(), Remap::default());
        let screens = Screens(vec![display(0, 0, 1440, 900)]);
        Receiver::new(Recorder::default(), screens, held, Side::Right, remap)
    }

    fn press(btn: Button) -> Msg {
        Msg::Button { btn, down: true }
    }

    #[test]
    fn enter_move_click() {
        let (mut r, now) = (receiver(), Instant::now());
        let btn = Button::Left;
        for msg in [
            Msg::Enter {
                x: NORM_MAX,
                y: 0,
                mods: 0,
                seq: 1,
            },
            Msg::Motion {
                seq: 1,
                dx: -3,
                dy: 4,
            },
            press(btn),
            press(btn),
            Msg::Button { btn, down: false },
            Msg::Button { btn, down: false },
        ] {
            r.handle(&msg, false, now);
        }
        assert_eq!(
            r.injector.0,
            [
                Did::Abs(1438, 0),
                Did::Rel(-3, 4),
                Did::Button(btn, true),
                Did::Button(btn, false),
            ]
        );
    }

    #[test]
    fn pushing_against_the_edge_hands_control_back() {
        let (mut r, now) = (receiver(), Instant::now());
        let push =
            |r: &mut Receiver<_, _>, dx| r.handle(&Msg::Motion { seq: 1, dx, dy: 0 }, false, now);
        let enter = |x, y, seq| Msg::Enter { x, y, mods: 0, seq };
        r.injector.1 = Some((1439, 899));
        assert_eq!(push(&mut r, 50), None, "not controlled");
        r.handle(&enter(NORM_MAX, 0, 7), false, now);
        assert_eq!(push(&mut r, 9), None);
        assert_eq!(push(&mut r, -1), None);
        assert_eq!(push(&mut r, 9), None);
        assert_eq!(push(&mut r, 1), Some(enter(0, NORM_MAX, 7)));
        assert_eq!(push(&mut r, 1), Some(enter(0, NORM_MAX, 7)), "repeated");
        // Not in the middle of the screen, and not during a drag.
        r.injector.1 = Some((700, 899));
        assert_eq!(push(&mut r, 50), None);
        r.injector.1 = Some((1439, 899));
        r.handle(&press(Button::Left), false, now);
        assert_eq!(push(&mut r, 50), None);
        r.handle(&Msg::Leave { seq: 7 }, false, now);
        assert_eq!(push(&mut r, 50), None);
    }

    #[test]
    fn an_edge_the_cursor_cannot_reach_still_hands_control_back() {
        let (mut r, now) = (receiver(), Instant::now());
        let (x, y, mods, seq) = (NORM_MAX, 0, 0, 7);
        r.handle(&Msg::Enter { x, y, mods, seq }, false, now);
        // The recorder never moves the cursor, like Windows when a hook swallows the movement.
        r.injector.1 = Some((1434, 0));
        let mut push = |dx| r.handle(&Msg::Motion { seq: 1, dx, dy: 0 }, false, now);
        assert_eq!(push(4), None, "does not reach the edge");
        assert_eq!(push(7), None);
        assert!(push(7).is_some());
    }

    #[test]
    fn a_layout_changed_on_the_other_computer_is_followed() {
        let (mut r, now) = (receiver(), Instant::now());
        let enter = |x, y| Msg::Enter {
            x,
            y,
            mods: 0,
            seq: 7,
        };
        r.handle(&enter(NORM_MAX, 0), false, now);
        // The other computer has this one above it, so it is below this one.
        let (side, shift, rev) = (Side::Top, 0, 1);
        r.handle(&Msg::Layout { side, shift, rev }, false, now);
        assert_eq!(r.link().layout.get().peer_side, Side::Bottom);
        // The visit that is going on ends over the new edge.
        r.check_screens(now + SCREEN_CHECK);
        r.injector.1 = Some((1439, 899));
        let mut push = |dx, dy| r.handle(&Msg::Motion { seq: 1, dx, dy }, false, now);
        assert_eq!(push(50, 0), None);
        assert_eq!(push(3, 9), None);
        assert_eq!(push(0, 1), Some(enter(NORM_MAX, 0)));
        // And the next one starts there.
        r.handle(&enter(0, NORM_MAX), false, now);
        assert_eq!(r.injector.0.last(), Some(&Did::Abs(0, 898)));
    }

    #[test]
    fn the_peer_can_join_without_moving_the_cursor() {
        let (mut r, now) = (receiver(), Instant::now());
        r.injector.1 = Some((700, 400));
        assert_eq!(r.handle(&Msg::Join { seq: 4 }, false, now), None);
        assert!(r.injector.0.is_empty());
        assert_eq!(r.link().visit(), Some(1));
        assert_eq!(r.link().entry.take(), None);
        // It leaves over the edge like any other visit, unless the cursor is locked.
        r.injector.1 = Some((1439, 0));
        let (dx, dy) = (50, 0);
        let push = Msg::Motion { seq: 1, dx, dy };
        r.link().locked.store(true, Ordering::Relaxed);
        assert_eq!(r.handle(&push, false, now), None);
        r.link().locked.store(false, Ordering::Relaxed);
        assert!(matches!(
            r.handle(&push, false, now),
            Some(Msg::Enter { seq: 4, .. })
        ));
        r.handle(&Msg::Leave { seq: 4 }, false, now);
        r.handle(&Msg::Here, false, now);
        assert_eq!(r.link().visit(), None);
        assert!(r.link().peer_has_cursor.load(Ordering::SeqCst));
        // For the router: where the cursor comes in, and that this is another visit.
        let (x, y, mods, seq) = (NORM_MAX, 0, 0, 5);
        r.handle(&Msg::Enter { x, y, mods, seq }, false, now);
        assert_eq!(r.link().visit(), Some(2));
        assert_eq!(r.link().entry.take(), Some((1438, 0)));
    }

    #[test]
    fn a_restarted_receiver_hands_control_back() {
        let (mut r, now) = (receiver(), Instant::now());
        let motion = Msg::Motion {
            seq: 1,
            dx: 1,
            dy: 0,
        };
        for _ in 0..STRAY_LIMIT {
            assert_eq!(r.handle(&motion, false, now), None);
        }
        assert_eq!(r.handle(&motion, false, now), Some(Msg::Leave { seq: 0 }));
        // After a regular visit, late movements are nothing special.
        let (x, y, mods, seq) = (0, 0, 0, 1);
        r.handle(&Msg::Enter { x, y, mods, seq }, false, now);
        assert!(r.link().controlled.load(Ordering::SeqCst));
        r.handle(&Msg::Leave { seq }, false, now);
        assert!(!r.link().controlled.load(Ordering::SeqCst));
        for _ in 0..=STRAY_LIMIT {
            assert_eq!(r.handle(&motion, false, now), None);
        }
    }

    #[test]
    fn without_a_screen_control_is_refused() {
        let (mut r, now) = (receiver(), Instant::now());
        r.screens.0.clear();
        let (x, y, mods, seq) = (NORM_MAX, 0, 0, 3);
        let enter = Msg::Enter { x, y, mods, seq };
        assert_eq!(r.handle(&enter, false, now), Some(Msg::Leave { seq: 0 }));
        assert!(!r.link().controlled.load(Ordering::SeqCst));
        assert!(r.injector.0.is_empty(), "the cursor is not moved");
        // Once the lid is open again, the next visit works.
        r.screens.0.push(display(0, 0, 1440, 900));
        assert_eq!(r.handle(&enter, false, now), None);
        assert!(r.link().controlled.load(Ordering::SeqCst));
    }

    #[test]
    fn a_closed_lid_hands_control_back_and_a_new_edge_is_followed() {
        let (mut r, now) = (receiver(), Instant::now());
        let (x, y, mods, seq) = (NORM_MAX, 0, 0, 5);
        r.handle(&Msg::Enter { x, y, mods, seq }, false, now);
        r.handle(&press(Button::Left), false, now);
        // An external display to the right takes the edge.
        r.screens.0.push(display(1440, 0, 1920, 1080));
        let first = r.control.map(|c| c.1);
        assert_eq!(r.check_screens(now), None);
        assert_eq!(r.control.map(|c| c.1), first, "not looked at again yet");
        let later = now + SCREEN_CHECK;
        assert_eq!(r.check_screens(later), None);
        assert_eq!(
            r.control.map(|c| c.1),
            Edge::of(&r.screens.0, Side::Right),
            "the new edge"
        );
        r.injector.1 = Some((3359, 500));
        r.handle(
            &Msg::Button {
                btn: Button::Left,
                down: false,
            },
            false,
            later,
        );
        let push = Msg::Motion {
            seq: 1,
            dx: 20,
            dy: 0,
        };
        assert!(matches!(
            r.handle(&push, false, later),
            Some(Msg::Enter { .. })
        ));
        // The lid closes and no display is left.
        r.screens.0.clear();
        r.handle(&press(Button::Left), false, later);
        let gone = later + SCREEN_CHECK;
        assert_eq!(r.check_screens(gone), Some(Msg::Leave { seq: 0 }));
        assert!(!r.link().controlled.load(Ordering::SeqCst));
        assert_eq!(r.injector.0.last(), Some(&Did::Button(Button::Left, false)));
        assert_eq!(r.check_screens(gone + SCREEN_CHECK), None, "said once");
    }

    #[test]
    fn an_injection_failure_is_reported_again_on_the_next_visit() {
        let (mut r, now) = (receiver(), Instant::now());
        let enter = Msg::Enter {
            x: NORM_MAX,
            y: 0,
            mods: 0,
            seq: 1,
        };
        let motion = Msg::Motion {
            seq: 1,
            dx: -1,
            dy: 0,
        };
        r.handle(&enter, false, now);
        r.injector.2 = true;
        r.handle(&motion, false, now);
        assert!(r.inject_failed);
        r.handle(&Msg::Leave { seq: 1 }, false, now);
        assert!(r.inject_failed, "still quiet until the next visit");
        r.handle(&enter, false, now);
        assert!(!r.inject_failed);
    }

    #[test]
    fn a_new_remap_waits_until_no_key_is_held() {
        let (mut r, now) = (receiver(), Instant::now());
        let link = r.link();
        let mut key = |down| {
            let msg = Msg::Key {
                hid: 0xE0,
                down,
                mods: 0,
            };
            r.handle(&msg, false, now);
        };
        key(true);
        link.remap
            .put(crate::config::Config::parse("[remap]").unwrap().remap);
        key(false);
        key(true);
        key(false);
        assert_eq!(
            r.injector.0,
            [
                Did::Key(0xE3, true),
                Did::Key(0xE3, false),
                Did::Key(0xE0, true),
                Did::Key(0xE0, false),
            ]
        );
    }

    #[test]
    fn keys_are_remapped_repeated_and_released() {
        let (mut r, now) = (receiver(), Instant::now());
        let mods = 0;
        for (hid, down) in [
            (0xE0, true),
            (0x06, true),
            (0x06, true),
            (0x06, false),
            (0x06, false),
            (0x300, true),
            (0x07, true),
        ] {
            r.handle(&Msg::Key { hid, down, mods }, false, now);
        }
        r.handle(&Msg::ReleaseAll, false, now);
        assert_eq!(
            r.injector.0,
            [
                Did::Key(0xE3, true),
                Did::Key(0x06, true),
                Did::Key(0x06, true),
                Did::Key(0x06, false),
                Did::Key(0x07, true),
                // Modifiers last.
                Did::Key(0x07, false),
                Did::Key(0xE3, false),
            ]
        );
    }

    #[test]
    fn held_buttons_are_released_whenever_control_ends() {
        let now = Instant::now();
        type End = fn(&mut Receiver<Recorder, Screens>, Instant);
        let ends: [End; 4] = [
            |r, t| {
                r.handle(&Msg::Leave { seq: 1 }, false, t);
            },
            |r, t| {
                r.handle(&Msg::ReleaseAll, false, t);
            },
            |r, t| {
                r.handle(&Msg::Ping { t: 0 }, true, t);
            },
            |r, t| r.check_timeout(t + PEER_TIMEOUT + Duration::from_millis(1)),
        ];
        for (i, end) in ends.into_iter().enumerate() {
            let mut r = receiver();
            r.handle(&press(Button::Left), false, now);
            r.handle(&press(Button::Forward), false, now);
            r.check_timeout(now + PEER_TIMEOUT);
            assert_eq!(r.injector.0.len(), 2);
            end(&mut r, now);
            assert_eq!(
                r.injector.0[2..],
                [
                    Did::Button(Button::Left, false),
                    Did::Button(Button::Forward, false)
                ],
                "end {i}"
            );
        }
    }
}
