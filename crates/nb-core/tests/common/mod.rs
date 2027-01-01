//! A fake platform for the integration tests.

// Each test uses a part of it.
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use nb_platform::{Button, Display, InputCapture, InputInjector, RawEvent, Result, ScreenInfo};

pub const SCREEN: Display = Display {
    id: 0,
    x: 0,
    y: 0,
    w: 1000,
    h: 1000,
    scale_milli: 1000,
};

/// Both fakes write here.
#[derive(Clone, Default)]
pub struct Fake {
    pub log: Arc<Mutex<Vec<String>>>,
    pub grabbed: Arc<AtomicBool>,
    /// Cursor of the controlled machine.
    pub pos: Arc<Mutex<(i32, i32)>>,
    /// A second display on the left is plugged in.
    pub second: Arc<AtomicBool>,
}

impl Fake {
    pub fn push(&self, s: String) -> Result<()> {
        self.log.lock().unwrap().push(s);
        Ok(())
    }

    pub fn has(&self, s: &str) -> bool {
        self.log.lock().unwrap().iter().any(|l| l == s)
    }

    pub fn is_grabbed(&self) -> bool {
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
        let mut displays = vec![SCREEN];
        if self.second.load(Ordering::SeqCst) {
            let x = -(SCREEN.w as i32);
            displays.push(Display { x, ..SCREEN });
        }
        displays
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

pub fn wait_for(what: &str, cond: impl Fn() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(start.elapsed() < Duration::from_secs(10), "timeout: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Stops the threads when a check fails; otherwise the test would hang instead of failing.
pub struct StopOnDrop<'a>(pub &'a AtomicBool);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}
