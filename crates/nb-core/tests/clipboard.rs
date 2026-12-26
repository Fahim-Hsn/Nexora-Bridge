//! The clipboard goes along when control moves, both ways over one connection.

mod common;

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{wait_for, Fake, StopOnDrop};
use nb_core::config::{Config, Remap};
use nb_core::held::Held;
use nb_core::layout::Side;
use nb_core::receiver::{serve, Receiver, POLL};
use nb_core::router::Router;
use nb_core::{clipboard, sender, Link};
use nb_net::{Allow, Identity, QuicReceiver, QuicSender, Trust};
use nb_platform::{Clipboard, RawEvent, Result};

/// Every text that was put on it. The last one is the content.
#[derive(Clone, Default)]
struct Board(Arc<Mutex<Vec<String>>>);

impl Board {
    fn copy(&self, text: &str) {
        self.0.lock().unwrap().push(text.into());
    }
    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

impl Clipboard for Board {
    fn change_count(&self) -> u64 {
        self.all().len() as u64
    }
    fn read_text(&mut self) -> Result<Option<String>> {
        Ok(self.all().pop())
    }
    fn write_text(&mut self, text: &str) -> Result<()> {
        self.copy(text);
        Ok(())
    }
}

#[test]
fn the_clipboard_follows_control() {
    let id = || Identity::ephemeral().unwrap();
    let (fake, stop) = (Fake::default(), AtomicBool::new(false));
    let mut server = QuicReceiver::bind(&id(), Trust::Any, Allow::Loopback, 0, POLL).unwrap();
    let addr = server.local_addr().unwrap();
    let mut client = QuicSender::connect(&id(), Trust::Any, addr).unwrap();
    let (input, events) = crossbeam_channel::bounded(sender::CHANNEL_CAPACITY);
    let (pc, mac) = (Board::default(), Board::default());
    pc.copy("copied before the start");

    let (side, remap) = (Side::Right, Remap::default());
    let mut receiver = Receiver::new(fake.clone(), fake.clone(), Held::default(), side, remap);
    let (pc_link, mac_link) = (Link::new(Side::Left), receiver.link());
    let limit = 1 << 20;
    let board = Box::new(pc.clone());
    clipboard::start(board, &pc_link, client.clipboard(), None, limit).unwrap();
    let board = Box::new(mac.clone());
    clipboard::start(board, &mac_link, None, server.clipboard(), limit).unwrap();

    std::thread::scope(|s| {
        let _stop = StopOnDrop(&stop);
        s.spawn(|| serve(&mut server, &mut receiver, &stop).unwrap());
        s.spawn(|| {
            let mut router = Router::new(None, Config::default().return_hotkeys);
            sender::run(
                &mut client,
                &fake,
                &fake,
                &events,
                &mut router,
                &pc_link,
                &stop,
            )
            .unwrap();
        });
        let to_mac = || {
            wait_for("switch", || {
                input.send(RawEvent::MousePos { x: 0, y: 500 }).unwrap();
                input.send(RawEvent::MouseDelta { dx: -1, dy: 0 }).unwrap();
                fake.is_grabbed()
            });
        };
        let to_pc = || {
            wait_for("return", || {
                input.send(RawEvent::MouseDelta { dx: 20, dy: 0 }).unwrap();
                !fake.is_grabbed()
            });
        };

        to_mac();
        to_pc();
        pc.copy("আমি from the PC\n");
        to_mac();
        wait_for("the PC's text", || mac.all() == ["আমি from the PC\n"]);
        mac.copy("from the Mac");
        to_pc();
        wait_for("the Mac's text", || pc.all().len() == 3);
        assert_eq!(pc.all()[2], "from the Mac");

        // Turned off and on again while running.
        let set_limit = |limit| {
            pc_link.clip_limit.get().unwrap().send(limit).unwrap();
            mac_link.clip_limit.get().unwrap().send(limit).unwrap();
            std::thread::sleep(Duration::from_millis(100));
        };
        set_limit(0);
        pc.copy("while turned off");
        to_mac();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(mac.all().last().unwrap(), "from the Mac");
        to_pc();
        set_limit(limit);
        to_mac();
        wait_for("the text after turning it on", || {
            mac.all().last().unwrap() == "while turned off"
        });
        to_pc();

        // Nothing new: nothing is sent, and nothing goes round in circles.
        for _ in 0..3 {
            to_mac();
            to_pc();
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!((pc.all().len(), mac.all().len()), (4, 3));
    });
}
