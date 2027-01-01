//! The daemon's logic, independent of the OS. See docs/ARCHITECTURE.md, "Core daemon".

pub mod clipboard;
pub mod config;
pub mod diag;
pub mod held;
pub mod ipc;
pub mod layout;
pub mod logs;
pub mod pairing;
pub mod peers;
pub mod receiver;
pub mod reload;
pub mod router;
pub mod sender;
pub mod session;
pub mod status;
pub mod target;

use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, Receiver, Sender};
use nb_platform::PowerEvent;

use crate::clipboard::Leaving;
use crate::config::{Hotkey, Remap};
use crate::layout::{Layout, SharedLayout};
use crate::reload::Mailbox;

/// How often the sending side pings.
pub const HEARTBEAT: Duration = Duration::from_millis(500);
/// Silence after which the other side counts as gone.
pub const PEER_TIMEOUT: Duration = Duration::from_secs(2);

/// An address the peer was seen at, and when.
pub type PeerAt = Arc<Mutex<Option<(IpAddr, Instant)>>>;

/// What the two halves of one daemon tell each other.
#[derive(Debug, Default)]
pub struct Link {
    /// Set by the receiver while the peer controls this machine.
    pub controlled: AtomicBool,
    /// Counts the times the peer has taken control.
    pub visits: AtomicU32,
    /// Where the cursor came in with the current visit.
    pub entry: Mailbox<(i32, i32)>,
    /// Set by the receiver when the peer says that the cursor is on its screen.
    pub peer_has_cursor: AtomicBool,
    /// Wakes the router's loop, which otherwise sleeps until the next input or ping.
    pub waker: Waker,
    /// Counts how often the peer has connected to this machine. It is there then, so the other
    /// direction need not wait for its next attempt.
    pub peer_dialed: AtomicU32,
    /// Where it connected from the last time, and when. Not touched on the input path.
    pub peer_at: PeerAt,
    /// Count how often this computer went to sleep and woke up.
    pub suspends: AtomicU32,
    pub resumes: AtomicU32,
    /// This computer shows its lock screen.
    pub screen_locked: AtomicBool,
    /// Counts how often the OS took away the permission to capture and inject.
    pub permission_lost: AtomicU32,
    /// Set when the clipboard is synced.
    pub clipboard: OnceLock<Sender<Leaving>>,
    /// The same for a new size limit, in bytes.
    pub clip_limit: OnceLock<Sender<usize>>,
    /// Changed settings: new return hotkeys for the router, a new remap for the receiver.
    pub hotkeys: Mailbox<Vec<Hotkey>>,
    pub remap: Mailbox<Remap>,
    /// Where the peer is. The UI and the peer change it, the router and the receiver follow.
    pub layout: SharedLayout,
    /// What the UI sees of each direction.
    pub outgoing: Arc<status::Direction>,
    pub incoming: Arc<status::Direction>,
    /// The UI locked the cursor to this machine.
    pub locked: AtomicBool,
    /// A switch the UI asked for and the router has not done yet: one of [`Switch`].
    pub switch: AtomicU8,
    /// [`status::uptime_ms`] + 1 at the last captured input event; 0: none yet.
    pub last_input: AtomicU64,
    /// What crossed on the clipboard, and the pause from the UI.
    pub clip: Arc<clipboard::Activity>,
}

/// What the UI can ask the router for, see [`Link::switch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Switch {
    None = 0,
    ToPeer = 1,
    ToLocal = 2,
}

impl Switch {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::ToPeer,
            2 => Self::ToLocal,
            _ => Self::None,
        }
    }
}

impl Link {
    pub fn new(layout: impl Into<Layout>) -> Self {
        Self {
            layout: SharedLayout::new(layout.into()),
            ..Self::default()
        }
    }

    /// The visit of the peer that is going on.
    pub fn visit(&self) -> Option<u32> {
        let controlled = self.controlled.load(Ordering::SeqCst);
        controlled.then(|| self.visits.load(Ordering::SeqCst))
    }

    /// On the input path: one atomic store.
    pub(crate) fn input_seen(&self) {
        self.last_input
            .store(status::uptime_ms() + 1, Ordering::Relaxed);
        self.outgoing.count_event();
    }

    /// Milliseconds since the last captured input event.
    pub fn last_input_age_ms(&self) -> Option<u64> {
        match self.last_input.load(Ordering::Relaxed) {
            0 => None,
            at => Some(status::uptime_ms().saturating_sub(at - 1)),
        }
    }

    /// Control leaves this computer, and its clipboard goes along. Never waits.
    pub(crate) fn leaving(&self, way: Leaving) {
        if let Some(clipboard) = self.clipboard.get() {
            let _ = clipboard.try_send(way);
        }
    }

    /// Ask the router for a switch. Nothing happens if the cursor is there already.
    pub fn request(&self, switch: Switch) {
        self.switch.store(switch as u8, Ordering::SeqCst);
        self.waker.wake();
    }

    /// The switch asked for since the last call.
    pub fn take_switch(&self) -> Switch {
        Switch::from_u8(self.switch.swap(0, Ordering::SeqCst))
    }

    /// For the platform's power notifications. Never blocks.
    pub fn power(&self, event: PowerEvent) {
        match event {
            PowerEvent::Suspend => {
                self.suspends.fetch_add(1, Ordering::SeqCst);
            }
            PowerEvent::Resume => {
                self.resumes.fetch_add(1, Ordering::SeqCst);
            }
            PowerEvent::ScreenLocked => self.screen_locked.store(true, Ordering::SeqCst),
            PowerEvent::ScreenUnlocked => self.screen_locked.store(false, Ordering::SeqCst),
        }
        self.waker.wake();
    }
}

/// Ends the wait of another thread. Waking twice counts once; it never blocks.
#[derive(Debug, Clone)]
pub struct Waker {
    tx: Sender<()>,
    pub(crate) rx: Receiver<()>,
}

impl Default for Waker {
    fn default() -> Self {
        let (tx, rx) = bounded(1);
        Self { tx, rx }
    }
}

impl Waker {
    pub fn wake(&self) {
        let _ = self.tx.try_send(());
    }
}

/// Notices when a counter in [`Link`] has moved.
pub(crate) struct Seen(u32);

impl Seen {
    pub(crate) fn new(count: &AtomicU32) -> Self {
        Self(count.load(Ordering::SeqCst))
    }

    pub(crate) fn changed(&mut self, count: &AtomicU32) -> bool {
        let now = count.load(Ordering::SeqCst);
        std::mem::replace(&mut self.0, now) != now
    }
}
