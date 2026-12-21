//! The daemon's logic, independent of the OS. See docs/ARCHITECTURE.md, "Core daemon".

pub mod config;
pub mod held;
pub mod layout;
pub mod receiver;
pub mod remap;
pub mod router;
pub mod sender;

use std::time::Duration;

/// How often the sending side pings.
pub const HEARTBEAT: Duration = Duration::from_millis(500);
/// Silence after which the other side counts as gone.
pub const PEER_TIMEOUT: Duration = Duration::from_secs(2);
