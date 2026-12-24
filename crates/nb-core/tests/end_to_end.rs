//! Sender and receiver joined over loopback UDP, with a fake platform.

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use nb_core::config::{Config, Remap};
use nb_core::held::Held;
use nb_core::layout::{Edge, Side};
use nb_core::receiver::{serve, Receiver, POLL};
use nb_core::router::Router;
use nb_core::{sender, Link};
use nb_net::{Identity, QuicReceiver, QuicSender, Trust};
use nb_platform::{Button, Display, InputCapture, InputInjector, RawEvent, Result, ScreenInfo};

const SCREEN: Display = Display {
    id: 0,
    x: 0,
    y: 0,
    w: 1000,
    h: 1000,
    scale_milli: 1000,
};

/// Both fakes write here.
#[derive(Clone, Default)]
struct Fake {
    log: Arc<Mutex<Vec<String>>>,
    grabbed: Arc<AtomicBool>,
    /// Cursor of the controlled machine.
    pos: Arc<Mutex<(i32, i32)>>,
}

impl Fake {
    fn push(&self, s: String) -> Result<()> {
        self.log.lock().unwrap().push(s);
        Ok(())
    }

    fn has(&self, s: &str) -> bool {
        self.log.lock().unwrap().iter().any(|l| l == s)
    }

    fn is_grabbed(&self) -> bool {
        self.grabbed.load(Ordering::SeqCst)
    }
}

impl InputInjector for Fake {
    fn cursor_pos(&self) -> Option<(i32, i32)> {
        Some(*self.pos.lock().unwrap())
    }
    fn key(&mut self, hid: u16, down: bool) -> Result<()> {
        self.push(format!("key {hid:#x} {down}"))
    }
    fn mouse_move_rel(&mut self, dx: i32, dy: i32) -> Result<()> {
        let mut p = self.pos.lock().unwrap();
        *p = ((p.0 + dx).clamp(0, 999), (p.1 + dy).clamp(0, 999));
        self.push(format!("rel {dx} {dy}"))
    }
    fn mouse_move_abs(&mut self, x: i32, y: i32) -> Result<()> {
        *self.pos.lock().unwrap() = (x, y);
        self.push(format!("abs {x} {y}"))
    }
    fn button(&mut self, btn: Button, down: bool) -> Result<()> {
        self.push(format!("{btn:?} {down}"))
    }
    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.push(format!("scroll {dx} {dy}"))
    }
}

impl ScreenInfo for Fake {
    fn displays(&self) -> Vec<Display> {
        vec![SCREEN]
    }
    fn cursor_pos(&self) -> (i32, i32) {
        (0, 0)
    }
}

impl InputCapture for Fake {
    fn start(&mut self, _: Sender<RawEvent>) -> Result<()> {
        Ok(())
    }
    fn set_grab(&self, grab: bool) {
        self.grabbed.store(grab, Ordering::SeqCst);
    }
    fn move_cursor(&self, x: i32, y: i32) {
        self.push(format!("local cursor {x} {y}")).unwrap();
    }
    fn stop(&mut self) {}
}

fn wait_for(what: &str, cond: impl Fn() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(start.elapsed() < Duration::from_secs(10), "timeout: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn switch_click_and_lose_the_peer() {
    let fake = Fake::default();
    let (stop_rx, stop_tx) = (AtomicBool::new(false), AtomicBool::new(false));
    let mut server = QuicReceiver::bind(
        &Identity::ephemeral().unwrap(),
        Trust::Any,
        Ipv4Addr::LOCALHOST.into(),
        0,
        POLL,
    )
    .unwrap();
    let mut client = QuicSender::connect(
        &Identity::ephemeral().unwrap(),
        Trust::Any,
        server.local_addr().unwrap(),
    )
    .unwrap();
    let (tx, rx) = crossbeam_channel::bounded(sender::CHANNEL_CAPACITY);

    std::thread::scope(|s| {
        let _stop = (StopOnDrop(&stop_rx), StopOnDrop(&stop_tx));
        let listener = s.spawn(|| {
            let held = Held::default();
            let mut r = Receiver::new(
                fake.clone(),
                fake.clone(),
                held,
                Side::Right,
                Remap::default(),
            );
            serve(&mut server, &mut r, &stop_rx).unwrap();
        });
        let controller = s.spawn(|| {
            let mut router = Router::new(
                Edge::of(&[SCREEN], Side::Left),
                Config::default().return_hotkeys,
            );
            sender::run(
                &mut client,
                &fake,
                &rx,
                &mut router,
                &Link::default(),
                &stop_tx,
            )
            .unwrap();
        });

        // Pushing against the edge switches as soon as the peer has answered a ping.
        wait_for("switch", || {
            tx.send(RawEvent::MousePos { x: 0, y: 0 }).unwrap();
            tx.send(RawEvent::MouseDelta { dx: -1, dy: 0 }).unwrap();
            fake.is_grabbed()
        });
        wait_for("enter", || fake.has("abs 998 0"));

        // Down the edge and against it: control comes back at the same height.
        wait_for("return over the edge", || {
            tx.send(RawEvent::MouseDelta { dx: 4, dy: 999 }).unwrap();
            !fake.is_grabbed()
        });
        assert!(fake.has("local cursor 10 999"));
        wait_for("switch again", || {
            tx.send(RawEvent::MousePos { x: 0, y: 0 }).unwrap();
            tx.send(RawEvent::MouseDelta { dx: -1, dy: 0 }).unwrap();
            fake.is_grabbed()
        });

        let (btn, down) = (Button::Left, true);
        tx.send(RawEvent::MouseDelta { dx: -7, dy: 9 }).unwrap();
        tx.send(RawEvent::Button { btn, down }).unwrap();
        wait_for("press", || fake.has("Left true"));
        tx.send(RawEvent::Scroll { dx: 0, dy: -120 }).unwrap();
        wait_for("scroll", || fake.has("scroll 0 -120"));

        // Ctrl on Windows is Cmd on the Mac.
        let (hid, down) = (0xE0, true);
        tx.send(RawEvent::Key { hid, down }).unwrap();
        wait_for("key", || fake.has("key 0xe3 true"));

        // The listener goes away with the button held: it releases the button, and the
        // controlling side gets its mouse back.
        stop_rx.store(true, Ordering::Relaxed);
        listener.join().unwrap();
        assert!(fake.has("Left false"));
        assert!(fake.has("key 0xe3 false"));
        let lost = Instant::now();
        wait_for("ungrab", || !fake.is_grabbed());
        assert!(lost.elapsed() < Duration::from_secs(3));

        stop_tx.store(true, Ordering::Relaxed);
        controller.join().unwrap();
    });
}

/// Stops the threads when a check fails; otherwise the test would hang instead of failing.
struct StopOnDrop<'a>(&'a AtomicBool);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// One of two linked machines. Its screen, cursor and grab are in `fake`.
struct Machine {
    fake: Fake,
    /// Where its own mouse and keyboard are plugged in.
    input: Sender<RawEvent>,
}

impl Machine {
    /// Push its own mouse sideways while the cursor is at `x`.
    fn push(&self, x: i32, dx: i32) {
        self.input.send(RawEvent::MousePos { x, y: 500 }).unwrap();
        self.input.send(RawEvent::MouseDelta { dx, dy: 0 }).unwrap();
    }
}

#[test]
fn both_machines_can_control_each_other() {
    let stop = AtomicBool::new(false);
    let mut nets: Vec<_> = (0..2)
        .map(|_| {
            QuicReceiver::bind(
                &Identity::ephemeral().unwrap(),
                Trust::Any,
                Ipv4Addr::LOCALHOST.into(),
                0,
                POLL,
            )
            .unwrap()
        })
        .collect();
    let addrs: Vec<_> = nets.iter().map(|n| n.local_addr().unwrap()).collect();
    // Keeps the channels open until the threads have stopped; a closed one is an error.
    let mut inputs = Vec::new();

    std::thread::scope(|s| {
        let _stop = StopOnDrop(&stop);
        // The PC has its peer on the left, the Mac on the right.
        let mut start = |side, peer| {
            let (input, events) = crossbeam_channel::bounded(sender::CHANNEL_CAPACITY);
            inputs.push(input.clone());
            let fake = Fake::default();
            let mut net = nets.remove(0);
            let mut receiver = Receiver::new(
                fake.clone(),
                fake.clone(),
                Held::default(),
                side,
                Remap::default(),
            );
            let link = receiver.link();
            let (f, stop) = (fake.clone(), &stop);
            s.spawn(move || serve(&mut net, &mut receiver, stop).unwrap());
            s.spawn(move || {
                let mut client =
                    QuicSender::connect(&Identity::ephemeral().unwrap(), Trust::Any, peer).unwrap();
                let mut router =
                    Router::new(Edge::of(&[SCREEN], side), Config::default().return_hotkeys);
                sender::run(&mut client, &f, &events, &mut router, &link, stop).unwrap();
            });
            Machine { fake, input }
        };
        let pc = start(Side::Left, addrs[1]);
        let mac = start(Side::Right, addrs[0]);

        wait_for("PC controls the Mac", || {
            pc.push(0, -1);
            pc.fake.is_grabbed()
        });
        wait_for("enter", || mac.fake.has("abs 998 500"));
        // The Mac's own mouse cannot take control now, or both would be grabbed. It ends the
        // visit, and pushing on switches.
        wait_for("the Mac's own mouse takes over", || {
            mac.push(999, 20);
            assert!(!(mac.fake.is_grabbed() && pc.fake.is_grabbed()));
            mac.fake.is_grabbed()
        });
        assert!(!pc.fake.is_grabbed());
        wait_for("back to the Mac again", || {
            let (dx, dy) = (-20, 0);
            mac.input.send(RawEvent::MouseDelta { dx, dy }).unwrap();
            !mac.fake.is_grabbed()
        });
        wait_for("PC controls the Mac again", || {
            pc.push(0, -1);
            pc.fake.is_grabbed()
        });

        wait_for("back to the PC", || {
            let (dx, dy) = (20, 0);
            pc.input.send(RawEvent::MouseDelta { dx, dy }).unwrap();
            !pc.fake.is_grabbed()
        });
        wait_for("Mac controls the PC", || {
            mac.push(999, 1);
            mac.fake.is_grabbed()
        });
        wait_for("enter the PC", || pc.fake.has("abs 1 500"));
        let (hid, down) = (0xE3, true);
        mac.input.send(RawEvent::Key { hid, down }).unwrap();
        wait_for("Cmd arrives as Ctrl", || pc.fake.has("key 0xe0 true"));
        wait_for("back to the Mac", || {
            let (dx, dy) = (-20, 0);
            mac.input.send(RawEvent::MouseDelta { dx, dy }).unwrap();
            !mac.fake.is_grabbed()
        });
        assert!(mac.fake.has("local cursor 989 500"));
        wait_for("release", || pc.fake.has("key 0xe0 false"));
    });
}
