//! `--dry-run`: shows what this computer captures, to test capture without a peer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Context;
use crossbeam_channel::RecvTimeoutError;
use nb_core::sender::CHANNEL_CAPACITY;
use nb_platform::{RawEvent, ScreenInfo};

use crate::platform;

const REPORT: Duration = Duration::from_secs(1);

/// What happened since the last report.
#[derive(Default)]
struct Seen {
    moves: u32,
    dx: i64,
    dy: i64,
    pos: Option<(i32, i32)>,
    /// Never which keys, only how many events.
    keys: u32,
}

pub fn run(stop: &AtomicBool) -> anyhow::Result<()> {
    let mut capture = platform::capture().context(platform::CAPTURE_HELP)?;
    for d in platform::Screens.displays() {
        println!("{d:?}");
    }
    let (tx, rx) = crossbeam_channel::bounded(CHANNEL_CAPACITY);
    capture.start(tx)?;
    println!("Move and click the mouse. Ctrl+C stops.");
    let mut seen = Seen::default();
    let mut next = Instant::now() + REPORT;
    while !stop.load(Ordering::Relaxed) {
        match rx.recv_deadline(next) {
            Ok(RawEvent::MouseDelta { dx, dy }) => {
                seen.moves += 1;
                seen.dx += i64::from(dx);
                seen.dy += i64::from(dy);
            }
            Ok(RawEvent::MousePos { x, y }) => seen.pos = Some((x, y)),
            Ok(RawEvent::Key { .. }) => seen.keys += 1,
            Ok(event) => println!("{event:?}"),
            Err(RecvTimeoutError::Timeout) => {
                let s = std::mem::take(&mut seen);
                if s.moves > 0 || s.keys > 0 {
                    println!(
                        "{} moves, sum ({}, {}), cursor {:?}, {} hotkey key events",
                        s.moves, s.dx, s.dy, s.pos, s.keys
                    );
                }
                next += REPORT;
            }
            Err(RecvTimeoutError::Disconnected) => anyhow::bail!("input capture stopped"),
        }
    }
    capture.stop();
    Ok(())
}
