//! Networking: QUIC (quinn) between two peers. Later in v0.3: device identity, PIN
//! pairing and mDNS discovery. See docs/ARCHITECTURE.md.

mod quic;

pub use quic::{decode, Incoming, QuicReceiver, QuicSender, Replies};

/// Default port (UDP, used by QUIC).
pub const DEFAULT_PORT: u16 = 47200;
