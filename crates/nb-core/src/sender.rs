//! The controlling side: capture → router → network.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{select, Receiver};
use nb_net::{QuicSender, Replies};
use nb_platform::{InputCapture, RawEvent, ScreenInfo};
use nb_protocol::Msg;

use crate::clipboard::Leaving;
use crate::layout::{Edge, NORM_MAX};
use crate::router::{Action, Out, ReturnReason, Router};
use crate::session::Session;
use crate::status::Direction;
use crate::{Link, Seen, Switch, Waker, HEARTBEAT, PEER_TIMEOUT};

/// Time between pings until the peer answers.
const FIRST_PING: Duration = Duration::from_millis(100);
/// How often to look whether the displays have changed, while the cursor is on this computer.
const SCREEN_CHECK: Duration = Duration::from_secs(1);
/// Size of the capture → router channel.
pub const CHANNEL_CAPACITY: usize = 1024;

/// Route captured events to the peer until `stop` is set. `link` is the one of the
/// receiver in the same daemon, see `Receiver::link`.
pub fn run(
    net: &mut QuicSender,
    capture: &dyn InputCapture,
    screens: &dyn ScreenInfo,
    events: &Receiver<RawEvent>,
    router: &mut Router,
    link: &Link,
    stop: &AtomicBool,
) -> io::Result<()> {
    let start = Instant::now();
    let heartbeat = Heartbeat::spawn(
        net.replies(Duration::from_millis(250))?,
        start,
        link.outgoing.clone(),
        link.waker.clone(),
    );
    let mut next_ping = start;
    let mut was_alive = false;
    let mut session = Session::new("outgoing", start).shown_in(link.outgoing.clone());
    let mut dialed = Seen::new(&link.peer_dialed);
    let mut suspends = Seen::new(&link.suspends);
    let mut resumes = Seen::new(&link.resumes);
    let mut permission_lost = Seen::new(&link.permission_lost);
    let mut layout = link.layout.get();
    router.set_edge(Edge::of(&screens.displays(), layout));
    let mut next_screens = start + SCREEN_CHECK;

    let result = loop {
        let now = Instant::now();
        if stop.load(Ordering::Relaxed) {
            break Ok(());
        }
        // The pings wake this loop soon enough for this too.
        let current = link.layout.get();
        let rearranged = current != layout;
        if rearranged {
            layout = current;
            // Tell the peer now.
            next_ping = now;
        }
        // A display may have been added, removed or moved. Listing them allocates and can take
        // half a millisecond, so not while input goes to the peer.
        if rearranged || (now >= next_screens && !router.is_remote()) {
            router.set_edge(Edge::of(&screens.displays(), layout));
            next_screens = now + SCREEN_CHECK;
        }
        if now >= next_ping {
            let t = now.duration_since(start).as_micros() as u64;
            // Errors mean "nobody is listening"; the missing pong says the same.
            let _ = net.send(&Msg::Ping { t });
            // Every time, so that nobody has to keep track of what a reconnected or restarted
            // peer knows. It is a few bytes, and hearing the same again changes nothing.
            let _ = net.send(&layout.msg());
            // While the peer is away the first ping after a reconnect should not wait. Without
            // a connection nothing is sent.
            next_ping = now + if was_alive { HEARTBEAT } else { FIRST_PING };
        }

        // The peer reached this machine, so it can be reached too: do not sit out the backoff.
        if dialed.changed(&link.peer_dialed) && !net.is_connected() {
            net.redial();
        }
        // The pings wake this loop at least every 500 ms, soon enough for both.
        if suspends.changed(&link.suspends) {
            router.return_home(ReturnReason::Suspend, &mut |a| perform(a, net, capture));
        }
        if permission_lost.changed(&link.permission_lost) {
            router.return_home(ReturnReason::PermissionLost, &mut |a| {
                perform(a, net, capture)
            });
        }
        router.set_screen_locked(link.screen_locked.load(Ordering::SeqCst), &mut |a| {
            perform(a, net, capture)
        });
        if resumes.changed(&link.resumes) {
            tracing::info!("this computer woke up; connecting again");
            // The old connection may look alive, because some clocks stop during sleep.
            heartbeat.forget();
            net.reconnect();
        }

        let alive = heartbeat.is_alive(now);
        if alive != was_alive {
            was_alive = alive;
            let rtt = heartbeat.rtt_us();
            if alive {
                session.connected(now, format_args!("the peer answers, rtt {rtt} us"));
            } else {
                let ms = heartbeat.silent(now).as_millis();
                session.lost(
                    now,
                    format_args!("no answer for {ms} ms, last rtt {rtt} us"),
                );
            }
            router.set_peer_alive(alive, &mut |a| perform(a, net, capture));
        }
        session.tick(now);

        if let Some((at, seq)) = heartbeat.take_peer_edge() {
            router.peer_edge(at, seq, &mut |a| perform(a, net, capture));
        }

        if heartbeat.take_peer_restarted() {
            router.peer_refused(now, &mut |a| perform(a, net, capture));
        }
        look_at_visit(router, link, &mut |a| perform(a, net, capture));
        if let Some(hotkeys) = link.hotkeys.take() {
            router.set_hotkeys(hotkeys);
        }
        router.set_locked(link.locked.load(Ordering::Relaxed));
        match link.take_switch() {
            Switch::ToPeer => router.switch_to_peer(&mut |a| perform(a, net, capture)),
            Switch::ToLocal => {
                router.return_home(ReturnReason::Requested, &mut |a| perform(a, net, capture))
            }
            Switch::None => {}
        }
        if link.peer_has_cursor.swap(false, Ordering::SeqCst) {
            router.peer_has_cursor();
        }
        router.try_join(&mut |a| perform(a, net, capture));

        follow(&mut session, router, link, now);
        let wake = router.flush_at().map_or(next_ping, |at| at.min(next_ping));
        select! {
            recv(events) -> event => match event {
                Ok(event) => {
                    link.input_seen();
                    let out = &mut |a| perform(a, net, capture);
                    // May have changed during the wait.
                    look_at_visit(router, link, out);
                    router.event(event, Instant::now(), out);
                }
                Err(_) => break Err(io::Error::other("input capture stopped")),
            },
            // The other threads have news; the next round looks at them.
            recv(link.waker.rx) -> _ => {}
            default(wake.saturating_duration_since(Instant::now())) => {
                router.tick(Instant::now(), &mut |a| perform(a, net, capture));
            }
        }
        follow(&mut session, router, link, Instant::now());
    };
    router.return_home(ReturnReason::Shutdown, &mut |a| perform(a, net, capture));
    follow(&mut session, router, link, Instant::now());
    result
}

/// Tell the router whether the peer controls this machine.
fn look_at_visit(router: &mut Router, link: &Link, out: Out) {
    let visit = link.visit();
    let entry = visit.and_then(|_| link.entry.take());
    router.set_controlled(visit, entry, out);
}

/// Bring the session in line with what the router decided.
fn follow(session: &mut Session, router: &Router, link: &Link, now: Instant) {
    if router.is_remote() == session.is_active() {
        return;
    }
    if router.is_remote() {
        if router.is_joined() {
            // The clipboard crossed when the cursor did.
            session.activate(now, "this computer's input follows the cursor to the peer");
        } else {
            // By the edge or by control.switch from the UI.
            session.activate(now, "control went to the peer");
            link.leaving(Leaving::ToPeer);
        }
    } else if let Some(reason) = router.last_return() {
        session.deactivate(now, format_args!("{reason:?}"));
    }
}

fn perform(action: Action, net: &mut QuicSender, capture: &dyn InputCapture) {
    match action {
        // Errors are left to the heartbeat, which returns control if the peer is gone.
        Action::Send(msg) => drop(net.send(&msg)),
        Action::Grab(grab) => capture.set_grab(grab),
        Action::MoveCursor(x, y) => capture.move_cursor(x, y),
    }
}

/// Reads the peer's replies on its own thread.
struct Heartbeat {
    shared: Arc<Shared>,
    start: Instant,
}

#[derive(Default)]
struct Shared {
    /// Microseconds after `start` of the last pong, 0 = none yet.
    last_pong: AtomicU64,
    rtt: AtomicU64,
    /// The last `Enter` from the peer: `seq` in the upper half, `x` and `y` with 16 bits each in
    /// the lower. 0 = none, because `seq` starts at 1.
    peer_edge: AtomicU64,
    /// The peer does not know that it is controlled.
    peer_restarted: AtomicBool,
    stop: AtomicBool,
}

impl Heartbeat {
    /// Round trips also go to `shown`, for the UI.
    fn spawn(replies: Replies, start: Instant, shown: Arc<Direction>, waker: Waker) -> Self {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        std::thread::spawn(move || {
            while !s.stop.load(Ordering::Relaxed) {
                let asked = Instant::now();
                match replies.recv() {
                    Some(Msg::Pong { t }) => {
                        let now = start.elapsed().as_micros() as u64;
                        let rtt = now.saturating_sub(t);
                        s.rtt.store(rtt, Ordering::Relaxed);
                        shown.set_rtt_us(rtt.max(1));
                        s.last_pong.store(now.max(1), Ordering::Relaxed);
                    }
                    Some(Msg::Enter { x, y, seq, .. }) => {
                        let bits = |v: i32| v.clamp(0, NORM_MAX) as u64;
                        let value = u64::from(seq) << 32 | bits(x) << 16 | bits(y);
                        s.peer_edge.store(value, Ordering::Relaxed);
                        waker.wake();
                    }
                    Some(Msg::Leave { seq: 0 }) => {
                        s.peer_restarted.store(true, Ordering::Relaxed);
                        waker.wake();
                    }
                    // "Port unreachable" returns at once; do not spin on it.
                    None if asked.elapsed() < Duration::from_millis(1) => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    _ => {}
                }
            }
        });
        Self { shared, start }
    }

    fn is_alive(&self, now: Instant) -> bool {
        self.shared.last_pong.load(Ordering::Relaxed) != 0 && self.silent(now) < PEER_TIMEOUT
    }

    /// The peer counts as gone until the next pong.
    fn forget(&self) {
        self.shared.last_pong.store(0, Ordering::Relaxed);
    }

    /// Time since the last pong.
    fn silent(&self, now: Instant) -> Duration {
        let last = Duration::from_micros(self.shared.last_pong.load(Ordering::Relaxed));
        now.duration_since(self.start).saturating_sub(last)
    }

    fn take_peer_edge(&self) -> Option<((i32, i32), u32)> {
        let value = self.shared.peer_edge.swap(0, Ordering::Relaxed);
        let bits = |v: u64| i32::from(v as u16);
        (value != 0).then_some(((bits(value >> 16), bits(value)), (value >> 32) as u32))
    }

    fn take_peer_restarted(&self) -> bool {
        self.shared.peer_restarted.swap(false, Ordering::Relaxed)
    }

    fn rtt_us(&self) -> u64 {
        self.shared.rtt.load(Ordering::Relaxed)
    }
}

impl Drop for Heartbeat {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}
