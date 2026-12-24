//! The daemon's logic, independent of the OS. See docs/ARCHITECTURE.md, "Core daemon".

pub mod config;
pub mod held;
pub mod layout;
pub mod peers;
pub mod receiver;
pub mod router;
pub mod sender;
pub mod target;

use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// How often the sending side pings.
pub const HEARTBEAT: Duration = Duration::from_millis(500);
/// Silence after which the other side counts as gone.
pub const PEER_TIMEOUT: Duration = Duration::from_secs(2);

/// What the two halves of one daemon tell each other.
#[derive(Debug, Default)]
pub struct Link {
    /// Set by the receiver while the peer controls this machine.
    pub controlled: AtomicBool,
    /// Set by the router when the user wants to end that with this machine's own mouse or
    /// keyboard. Cleared by the receiver.
    pub hand_back: AtomicBool,
}
