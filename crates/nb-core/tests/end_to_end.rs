//! Sender and receiver joined over loopback UDP, with a fake platform.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

mod common;
use common::{wait_for, Fake, StopOnDrop};
use crossbeam_channel::Sender;
use nb_core::config::{Config, Remap};
use nb_core::held::Held;
use nb_core::layout::{Layout, Side};
use nb_core::receiver::{serve, Receiver, POLL};
use nb_core::router::Router;
use nb_core::{sender, Link};
use nb_net::{Allow, Identity, QuicReceiver, QuicSender, Trust};
use nb_platform::{Button, PowerEvent, RawEvent};

#[test]
fn switch_click_and_lose_the_peer() {
    let fake = Fake::default();
    let (stop_rx, stop_tx) = (AtomicBool::new(false), AtomicBool::new(false));
    let mut server = QuicReceiver::bind(
        &Identity::ephemeral().unwrap(),
        Trust::Any,
        Allow::Loopback,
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
            let mut router = Router::new(None, Config::default().return_hotkeys);
            sender::run(
                &mut client,
                &fake,
                &fake,
                &rx,
                &mut router,
                &Link::new(Side::Left),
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

/// One of two linked machines. Its screen, cursor and grab are in `fake`.
struct Machine {
    fake: Fake,
    /// Where its own mouse and keyboard are plugged in.
    input: Sender<RawEvent>,
    link: Arc<Link>,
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
                Allow::Loopback,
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
            let shown = link.clone();
            let (f, stop) = (fake.clone(), &stop);
            s.spawn(move || serve(&mut net, &mut receiver, stop).unwrap());
            s.spawn(move || {
                let mut client =
                    QuicSender::connect(&Identity::ephemeral().unwrap(), Trust::Any, peer).unwrap();
                let mut router = Router::new(None, Config::default().return_hotkeys);
                sender::run(&mut client, &f, &f, &events, &mut router, &link, stop).unwrap();
            });
            Machine {
                fake,
                input,
                link: shown,
            }
        };
        let pc = start(Side::Left, addrs[1]);
        let mac = start(Side::Right, addrs[0]);

        // Whose mouse moves first has the cursor, and the other one hides its own.
        wait_for("the Mac to follow the PC's mouse", || {
            pc.push(500, 1);
            mac.fake.is_grabbed()
        });
        assert!(!pc.fake.is_grabbed());
        assert!(!pc.fake.has("abs 1 500"), "the cursor stays where it is");
        // Each knows where the other one connected from, and can dial it there.
        for link in [&pc.link, &mac.link] {
            let at = *link.peer_at.lock().unwrap();
            assert_eq!(at.map(|(ip, _)| ip), Some(addrs[0].ip()));
        }

        wait_for("PC controls the Mac", || {
            pc.push(0, -1);
            pc.fake.is_grabbed() && !mac.fake.is_grabbed()
        });
        wait_for("enter", || mac.fake.has("abs 998 500"));
        // The Mac's own mouse moves the same cursor. Over the edge it goes on on the PC, with
        // one push, and the PC shows it there without waiting for anything.
        mac.push(999, 20);
        let since = Instant::now();
        wait_for("the Mac to take over", || {
            mac.fake.is_grabbed() && !pc.fake.is_grabbed()
        });
        assert!(since.elapsed() < Duration::from_millis(200));
        assert!(pc.fake.has("local cursor 1 500"));
        // Back over the edge: the PC's input follows the cursor to the Mac by itself.
        wait_for("the PC to follow", || {
            let (dx, dy) = (-20, 0);
            mac.input.send(RawEvent::MouseDelta { dx, dy }).unwrap();
            pc.fake.is_grabbed()
        });
        assert!(!mac.fake.is_grabbed());
        assert!(mac.fake.has("local cursor 989 500"));
        let (dx, dy) = (-3, 7);
        pc.input.send(RawEvent::MouseDelta { dx, dy }).unwrap();
        wait_for("the PC's mouse to work there", || mac.fake.has("rel -3 7"));

        wait_for("the Mac to follow to the PC", || {
            let (dx, dy) = (20, 0);
            pc.input.send(RawEvent::MouseDelta { dx, dy }).unwrap();
            mac.fake.is_grabbed()
        });
        assert!(!pc.fake.is_grabbed());
        let (hid, down) = (0xE3, true);
        mac.input.send(RawEvent::Key { hid, down }).unwrap();
        wait_for("Cmd arrives as Ctrl", || pc.fake.has("key 0xe0 true"));
        // The PC's own mouse goes over the edge while that key is down.
        pc.push(0, -1);
        wait_for("release", || pc.fake.has("key 0xe0 false"));
        wait_for("PC controls the Mac again", || {
            pc.fake.is_grabbed() && !mac.fake.is_grabbed()
        });
        // A hotkey calls the cursor to the computer where it is pressed.
        for hid in [0xE0, 0xE2, 0x29] {
            pc.input.send(RawEvent::Key { hid, down }).unwrap();
        }
        wait_for("the hotkey", || {
            !pc.fake.is_grabbed() && mac.fake.is_grabbed()
        });
        for hid in [0xE0, 0xE2, 0x29] {
            let down = false;
            pc.input.send(RawEvent::Key { hid, down }).unwrap();
        }

        // The user puts the Mac above the PC, half an edge to the right, on the PC only.
        let above = pc.link.layout.get().changed_to(Side::Top, 500);
        pc.link.layout.set(above);
        let below = Layout {
            peer_side: Side::Bottom,
            shift: -500,
            rev: 1,
        };
        wait_for("the Mac to follow", || mac.link.layout.get() == below);
        let up = |x| {
            pc.input.send(RawEvent::MousePos { x, y: 0 }).unwrap();
            pc.input
                .send(RawEvent::MouseDelta { dx: 0, dy: -1 })
                .unwrap();
        };
        pc.push(0, -1);
        up(100);
        std::thread::sleep(Duration::from_millis(50));
        assert!(!pc.fake.is_grabbed(), "the Mac is not there any more");
        wait_for("PC controls the Mac above", || {
            up(750);
            pc.fake.is_grabbed()
        });
        wait_for("enter from below", || mac.fake.has("abs 251 998"));
        wait_for("back down to the PC", || {
            pc.input
                .send(RawEvent::MouseDelta { dx: 0, dy: 20 })
                .unwrap();
            !pc.fake.is_grabbed()
        });
        assert!(pc.fake.has("local cursor 750 10"));
    });
}

#[test]
fn sleep_a_lost_permission_and_a_new_monitor() {
    let fake = Fake::default();
    let (stop_rx, stop_tx) = (AtomicBool::new(false), AtomicBool::new(false));
    let mut server = QuicReceiver::bind(
        &Identity::ephemeral().unwrap(),
        Trust::Any,
        Allow::Loopback,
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
    let link = Link::new(Side::Left);

    std::thread::scope(|s| {
        let _stop = (StopOnDrop(&stop_rx), StopOnDrop(&stop_tx));
        s.spawn(|| {
            let mut r = Receiver::new(
                fake.clone(),
                fake.clone(),
                Held::default(),
                Side::Right,
                Remap::default(),
            );
            serve(&mut server, &mut r, &stop_rx).unwrap();
        });
        s.spawn(|| {
            let mut router = Router::new(None, Config::default().return_hotkeys);
            sender::run(&mut client, &fake, &fake, &rx, &mut router, &link, &stop_tx).unwrap();
        });
        let switch = || {
            wait_for("switch", || {
                tx.send(RawEvent::MousePos { x: 0, y: 0 }).unwrap();
                tx.send(RawEvent::MouseDelta { dx: -1, dy: 0 }).unwrap();
                fake.is_grabbed()
            });
        };

        for (what, count) in [
            ("sleep", &link.suspends),
            ("lost permission", &link.permission_lost),
        ] {
            switch();
            count.fetch_add(1, Ordering::SeqCst);
            let since = Instant::now();
            wait_for(what, || !fake.is_grabbed());
            // The sender's loop wakes at least with every heartbeat.
            assert!(since.elapsed() < Duration::from_secs(1), "{what}");
        }
        switch();
        link.power(PowerEvent::ScreenLocked);
        wait_for("the lock screen", || !fake.is_grabbed());
        link.power(PowerEvent::ScreenUnlocked);

        // A second monitor on the left takes over the edge.
        fake.second.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(1600));
        let push = |x| {
            tx.send(RawEvent::MousePos { x, y: 500 }).unwrap();
            tx.send(RawEvent::MouseDelta { dx: -1, dy: 0 }).unwrap();
        };
        push(0);
        std::thread::sleep(Duration::from_millis(50));
        assert!(!fake.is_grabbed(), "the second monitor is there");
        wait_for("switch from the second monitor", || {
            push(-1000);
            fake.is_grabbed()
        });
    });
}
