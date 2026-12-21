//! Sender and receiver joined over loopback UDP, with a fake platform.

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use nb_core::held::Held;
use nb_core::layout::{Edge, Side};
use nb_core::receiver::{serve, Receiver, POLL};
use nb_core::router::Router;
use nb_core::sender;
use nb_net::{UdpReceiver, UdpSender};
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
    let mut server = UdpReceiver::bind(Ipv4Addr::LOCALHOST.into(), 0, POLL).unwrap();
    let mut client = UdpSender::connect(server.local_addr().unwrap()).unwrap();
    let (tx, rx) = crossbeam_channel::bounded(sender::CHANNEL_CAPACITY);

    std::thread::scope(|s| {
        let listener = s.spawn(|| {
            let held = Held::default();
            let mut r = Receiver::new(fake.clone(), fake.clone(), held, Side::Right);
            serve(&mut server, &mut r, &stop_rx).unwrap();
        });
        let controller = s.spawn(|| {
            let mut router = Router::new(Edge::of(&[SCREEN], Side::Left));
            sender::run(&mut client, &fake, &rx, &mut router, &stop_tx).unwrap();
        });

        // Pushing against the edge switches as soon as the peer has answered a ping.
        wait_for("switch", || {
            tx.send(RawEvent::MousePos { x: 0, y: 0 }).unwrap();
            tx.send(RawEvent::MouseDelta { dx: -1, dy: 0 }).unwrap();
            fake.is_grabbed()
        });
        wait_for("enter", || fake.has("abs 999 0"));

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
