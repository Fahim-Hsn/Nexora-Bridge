//! Sender and receiver with a bad network between them: packets get lost, arrive late and in
//! another order, and sometimes nothing arrives for seconds. Whatever happens, no key or
//! button may stay down, and the connection has to come back by itself.

mod common;

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use common::{wait_for, Fake, StopOnDrop, SCREEN};
use crossbeam_channel::Sender;
use nb_core::config::{Config, Remap};
use nb_core::held::Held;
use nb_core::layout::{Edge, Side};
use nb_core::receiver::{serve, Receiver, POLL};
use nb_core::router::Router;
use nb_core::{sender, Link};
use nb_net::{Allow, Identity, QuicReceiver, QuicSender, Trust};
use nb_platform::{Button, RawEvent};

const LOSS_PERCENT: u64 = 5;
const MAX_DELAY_MS: u64 = 25;
/// From AGENT_PLAN.md: how fast the connection must be back.
const RECONNECT: Duration = Duration::from_secs(3);
/// The heartbeat timeout plus the time to notice it.
const RELEASE: Duration = Duration::from_secs(3);

/// xorshift; the same decisions in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }
}

/// Pass packets from one socket to the other, badly.
fn carry(
    from: &UdpSocket,
    to: &UdpSocket,
    // Where packets go, and where to note who sent them.
    target: impl Fn() -> Option<SocketAddr>,
    seen: impl Fn(SocketAddr),
    seed: u64,
    cut: &AtomicBool,
    stop: &AtomicBool,
) {
    from.set_read_timeout(Some(Duration::from_millis(1)))
        .unwrap();
    let mut dice = Dice(seed);
    let mut waiting: Vec<(Instant, Vec<u8>)> = Vec::new();
    let mut buf = [0; 65536];
    while !stop.load(Ordering::Relaxed) {
        // Errors are timeouts, or Windows reporting that nobody listens.
        if let Ok((n, sender)) = from.recv_from(&mut buf) {
            seen(sender);
            let lost = cut.load(Ordering::SeqCst) || dice.roll(100) < LOSS_PERCENT;
            let delay = Duration::from_millis(dice.roll(MAX_DELAY_MS));
            if !lost {
                waiting.push((Instant::now() + delay, buf[..n].to_vec()));
            }
        }
        let now = Instant::now();
        waiting.retain(|(due, packet)| {
            if *due > now {
                return true;
            }
            if let Some(target) = target() {
                let _ = to.send_to(packet, target);
            }
            false
        });
    }
}

/// Keys and buttons that are down on the controlled machine.
fn down(fake: &Fake) -> BTreeSet<String> {
    let mut down = BTreeSet::new();
    for line in fake.log.lock().unwrap().iter() {
        if let Some(what) = line.strip_suffix(" true") {
            down.insert(what.to_owned());
        } else if let Some(what) = line.strip_suffix(" false") {
            down.remove(what);
        }
    }
    down
}

/// Push against the edge until control has moved. Returns how long it took.
fn switch(input: &Sender<RawEvent>, fake: &Fake) -> Duration {
    let start = Instant::now();
    wait_for("switch", || {
        input.send(RawEvent::MousePos { x: 0, y: 500 }).unwrap();
        input.send(RawEvent::MouseDelta { dx: -1, dy: 0 }).unwrap();
        fake.is_grabbed()
    });
    start.elapsed()
}

/// Press or release some keys and a button, moving the mouse meanwhile.
fn press(input: &Sender<RawEvent>, down: bool) {
    for hid in [0xE1, 0x04, 0x05] {
        input.send(RawEvent::Key { hid, down }).unwrap();
        input.send(RawEvent::MouseDelta { dx: -3, dy: 1 }).unwrap();
    }
    let btn = Button::Left;
    input.send(RawEvent::Button { btn, down }).unwrap();
}

/// Press everything and wait until it is down on the other side.
fn hold(input: &Sender<RawEvent>, pc: &Fake, mac: &Fake) {
    press(input, true);
    wait_for("the keys to arrive", || {
        // Enough lost pings in a row end the visit, which is allowed.
        down(mac).len() == 4 || !pc.is_grabbed()
    });
}

/// Two machines with a bad network in between. `test` gets the controlling machine's input,
/// both machines (controlling first) and the switch that cuts the network.
fn with_bad_network(test: impl FnOnce(&Sender<RawEvent>, &Fake, &Fake, &AtomicBool)) {
    // The controlled and the controlling machine.
    let (mac, pc) = (Fake::default(), Fake::default());
    let id = || Identity::ephemeral().unwrap();
    let mut server = QuicReceiver::bind(&id(), Trust::Any, Allow::Loopback, 0, POLL).unwrap();
    let server_addr = server.local_addr().unwrap();
    let front = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let back = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let proxy = front.local_addr().unwrap();
    let mut client = QuicSender::connect(&id(), Trust::Any, proxy).unwrap();
    let client_addr = Mutex::new(None);
    let (cut, stop) = (AtomicBool::new(false), AtomicBool::new(false));
    let (input, events) = crossbeam_channel::bounded(sender::CHANNEL_CAPACITY);

    std::thread::scope(|s| {
        let _stop = StopOnDrop(&stop);
        s.spawn(|| {
            let note = |from| *client_addr.lock().unwrap() = Some(from);
            carry(&front, &back, || Some(server_addr), note, 7, &cut, &stop);
        });
        s.spawn(|| {
            let target = || *client_addr.lock().unwrap();
            carry(&back, &front, target, |_| {}, 11, &cut, &stop);
        });
        s.spawn(|| {
            let (side, remap) = (Side::Right, Remap::default());
            let mut r = Receiver::new(mac.clone(), mac.clone(), Held::default(), side, remap);
            serve(&mut server, &mut r, &stop).unwrap();
        });
        s.spawn(|| {
            let edge = Edge::of(&[SCREEN], Side::Left);
            let mut router = Router::new(edge, Config::default().return_hotkeys);
            let link = Link::default();
            sender::run(&mut client, &pc, &events, &mut router, &link, &stop).unwrap();
        });

        test(&input, &pc, &mac, &cut);
    });
}

#[test]
fn every_press_gets_its_release_despite_loss_and_delay() {
    with_bad_network(|input, pc, mac, _| {
        for _ in 0..5 {
            switch(input, pc);
            hold(input, pc, mac);
            press(input, false);
            wait_for("release", || down(mac).is_empty());
        }
    });
}

/// Nothing gets through for a while, with everything held down.
fn outage(time: Duration) {
    with_bad_network(|input, pc, mac, cut| {
        switch(input, pc);
        hold(input, pc, mac);
        cut.store(true, Ordering::SeqCst);
        let start = Instant::now();
        if time > nb_core::PEER_TIMEOUT {
            wait_for("both sides to notice", || {
                !pc.is_grabbed() && down(mac).is_empty()
            });
            assert!(start.elapsed() < RELEASE, "{:?}", start.elapsed());
        }
        std::thread::sleep(time.saturating_sub(start.elapsed()));
        // The user lets go, wherever that is noticed.
        press(input, false);
        cut.store(false, Ordering::SeqCst);
        let back = switch(input, pc);
        assert!(back < RECONNECT, "{back:?} after an outage of {time:?}");
        wait_for("release", || down(mac).is_empty());
    });
}

#[test]
fn a_short_outage() {
    outage(Duration::from_millis(300));
}

#[test]
fn an_outage_longer_than_the_heartbeat_timeout() {
    outage(Duration::from_millis(2500));
}

#[test]
fn an_outage_with_failed_attempts_to_reconnect() {
    outage(Duration::from_millis(4000));
}
