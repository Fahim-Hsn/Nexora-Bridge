//! Networking: QUIC (quinn) between two peers. Later in v0.3: device identity, PIN
//! pairing and mDNS discovery. See docs/ARCHITECTURE.md.

mod clip;
mod discovery;
mod identity;
mod pairing;
mod quic;
mod trust;

pub use clip::{Clip, ClipEvent, ClipLink};
pub use discovery::{Announcement, Discovery, Peer, SERVICE_TYPE};
pub use identity::{DeviceId, Identity, IdentityError, KEY_NAME};
pub use pairing::{pair, Cancel, Code, PairError, Paired};
pub use quic::{decode, Allow, Incoming, QuicReceiver, QuicSender, Replies, Resolve};
pub use trust::{PeerKey, Trust};

/// Default port (UDP, used by QUIC).
pub const DEFAULT_PORT: u16 = 47200;
