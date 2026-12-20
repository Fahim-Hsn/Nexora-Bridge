//! Networking. v0.1: plain UDP sender/receiver for `Msg`.
//! v0.3: QUIC (quinn), PIN pairing, mDNS discovery. See docs/ARCHITECTURE.md.

/// Default port (UDP).
pub const DEFAULT_PORT: u16 = 47200;
