//! Nexora Bridge wire protocol.
//!
//! `no_std` + `alloc` so the same code can later run on the ESP32-S3 / RP2040 dongle.
//! See docs/ARCHITECTURE.md, section "Wire protocol".
#![no_std]

extern crate alloc;

pub mod keymap;

use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

/// Protocol version, checked in the first handshake.
pub const PROTO_VERSION: u16 = 3;

/// Mouse buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

/// Where the other computer is, seen from the one that says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    /// The name in `layout.toml` and docs/IPC.md.
    pub fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Top => "top",
            Self::Bottom => "bottom",
        }
    }

    pub fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
        }
    }

    /// Is the other computer above or below? Then the edge between them runs along x.
    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

/// Messages exchanged between two peers.
///
/// v0.1 only needs `Motion`, `Button`, `Enter`, `Leave`. The rest will be filled in
/// milestone by milestone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Msg {
    // ---- Control stream (reliable, ordered) ----
    /// Control moved to this peer; cursor enters at (x, y), each normalized to
    /// 0..=65535 across the receiver's entry display (see docs/DECISIONS.md).
    Enter {
        x: i32,
        y: i32,
        mods: u16,
        seq: u32,
    },
    /// Control left this peer.
    Leave {
        seq: u32,
    },
    /// Key press/release as a USB HID usage code.
    Key {
        hid: u16,
        down: bool,
        mods: u16,
    },
    Button {
        btn: Button,
        down: bool,
    },
    /// Release every held key and button.
    ReleaseAll,
    Ping {
        t: u64,
    },
    Pong {
        t: u64,
    },

    // ---- Datagram (unreliable) ----
    /// Relative mouse movement.
    Motion {
        seq: u16,
        dx: i16,
        dy: i16,
    },
    /// Scroll in 1/120-notch units: positive `dy` is up, positive `dx` is right.
    Scroll {
        seq: u16,
        dx: i16,
        dy: i16,
    },

    // ---- Control stream, since version 2 ----
    /// The sender's layout: where it has this peer, how far shifted along the edge (in
    /// thousandths), and a number that goes up with every change by the user.
    Layout {
        side: Side,
        shift: i16,
        rev: u32,
    },

    // ---- Control stream, since version 3 ----
    /// The cursor is on the sender's screen: the peer may hide its own and [`Msg::Join`].
    Here,
    /// Like `Enter`, but the cursor is there already and stays where it is.
    Join {
        seq: u32,
    },
}

/// Encode a message to bytes.
pub fn encode(msg: &Msg) -> Result<Vec<u8>, postcard::Error> {
    postcard::to_allocvec(msg)
}

/// Upper bound on the encoded size of any v0.1 message.
pub const MAX_MSG_LEN: usize = 32;

/// Encode into a caller-provided buffer (no allocation, for the hot path).
/// Returns the number of bytes written.
pub fn encode_into(msg: &Msg, buf: &mut [u8]) -> Result<usize, postcard::Error> {
    postcard::to_slice(msg, buf).map(|used| used.len())
}

/// Decode a message from bytes. Never panics on malformed input.
pub fn decode(bytes: &[u8]) -> Result<Msg, postcard::Error> {
    postcard::from_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_roundtrip_is_small() {
        let m = Msg::Motion {
            seq: 42,
            dx: -3,
            dy: 7,
        };
        let bytes = encode(&m).unwrap();
        assert!(bytes.len() <= 9, "motion was {} bytes", bytes.len());
        assert_eq!(decode(&bytes).unwrap(), m);
    }

    #[test]
    fn largest_messages_fit_the_buffer() {
        let msgs = [
            Msg::Enter {
                x: i32::MIN,
                y: i32::MIN,
                mods: u16::MAX,
                seq: u32::MAX,
            },
            Msg::Ping { t: u64::MAX },
            Msg::Layout {
                side: Side::Bottom,
                shift: i16::MIN,
                rev: u32::MAX,
            },
            Msg::Motion {
                seq: u16::MAX,
                dx: i16::MIN,
                dy: i16::MIN,
            },
        ];
        for m in msgs {
            let mut buf = [0u8; MAX_MSG_LEN];
            let n = encode_into(&m, &mut buf).unwrap();
            assert_eq!(decode(&buf[..n]).unwrap(), m);
        }
    }

    proptest::proptest! {
        #[test]
        fn decode_never_panics(bytes in proptest::collection::vec(0u8..=255, 0..64)) {
            let _ = decode(&bytes);
        }

        #[test]
        fn motion_roundtrips(seq: u16, dx: i16, dy: i16) {
            let m = Msg::Motion { seq, dx, dy };
            proptest::prop_assert_eq!(decode(&encode(&m).unwrap()).unwrap(), m);
        }
    }
}
