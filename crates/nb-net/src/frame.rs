//! v0.1 UDP framing.
//!
//! Layout: `"NB" | proto u16 LE | session u32 LE | ctrl_seq u32 LE | postcard(Msg)`.
//!
//! UDP may lose, duplicate or reorder packets, and a lost button-up means a stuck
//! button. So control messages carry `ctrl_seq` and are sent twice; [`Filter`] lets
//! each one through once. Motion/Scroll use their own `seq` and are dropped when late.

use nb_protocol::{Msg, MAX_MSG_LEN, PROTO_VERSION};

const MAGIC: [u8; 2] = *b"NB";
const HEADER_LEN: usize = 12;
pub const MAX_FRAME_LEN: usize = HEADER_LEN + MAX_MSG_LEN;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Changes every time the sender starts.
    pub session: u32,
    /// 1, 2, 3... for control messages, 0 for everything else.
    pub ctrl_seq: u32,
    pub msg: Msg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// Not a Nexora Bridge packet, or damaged.
    Malformed,
    /// The peer speaks another protocol version.
    Version(u16),
}

/// Must this message arrive, in order?
pub(crate) fn is_control(msg: &Msg) -> bool {
    !matches!(
        msg,
        Msg::Motion { .. } | Msg::Scroll { .. } | Msg::Ping { .. } | Msg::Pong { .. }
    )
}

impl Frame {
    /// Encode without allocating. Returns the number of bytes used.
    pub fn encode_into(&self, buf: &mut [u8; MAX_FRAME_LEN]) -> Option<usize> {
        buf[..2].copy_from_slice(&MAGIC);
        buf[2..4].copy_from_slice(&PROTO_VERSION.to_le_bytes());
        buf[4..8].copy_from_slice(&self.session.to_le_bytes());
        buf[8..12].copy_from_slice(&self.ctrl_seq.to_le_bytes());
        let n = nb_protocol::encode_into(&self.msg, &mut buf[HEADER_LEN..]).ok()?;
        Some(HEADER_LEN + n)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, FrameError> {
        if bytes.len() <= HEADER_LEN || bytes[..2] != MAGIC {
            return Err(FrameError::Malformed);
        }
        let version = u16::from_le_bytes([bytes[2], bytes[3]]);
        if version != PROTO_VERSION {
            return Err(FrameError::Version(version));
        }
        Ok(Self {
            session: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            ctrl_seq: u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
            msg: nb_protocol::decode(&bytes[HEADER_LEN..]).map_err(|_| FrameError::Malformed)?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Accept,
    /// Accepted, and the sender has (re)started: forget state of the old session.
    AcceptNewSession,
    /// Duplicate or late.
    Drop,
}

/// Drops duplicated and late frames.
#[derive(Debug, Default)]
pub struct Filter {
    session: Option<u32>,
    last_ctrl: u32,
    last_datagram: Option<u16>,
}

impl Filter {
    pub fn check(&mut self, frame: &Frame) -> Verdict {
        let new_session = self.session != Some(frame.session);
        if new_session {
            *self = Self {
                session: Some(frame.session),
                ..Self::default()
            };
        }
        let fresh = match frame.msg {
            Msg::Motion { seq, .. } | Msg::Scroll { seq, .. } => {
                // Wrapping comparison: "newer" means less than half the range ahead.
                let newer = self
                    .last_datagram
                    .is_none_or(|last| (seq.wrapping_sub(last) as i16) > 0);
                if newer {
                    self.last_datagram = Some(seq);
                }
                newer
            }
            Msg::Ping { .. } | Msg::Pong { .. } => true,
            _ => {
                let newer = frame.ctrl_seq > self.last_ctrl;
                if newer {
                    self.last_ctrl = frame.ctrl_seq;
                }
                newer
            }
        };
        match (fresh, new_session) {
            (false, _) => Verdict::Drop,
            (true, true) => Verdict::AcceptNewSession,
            (true, false) => Verdict::Accept,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nb_protocol::Button;
    use proptest::prelude::*;

    fn motion(session: u32, seq: u16) -> Frame {
        Frame {
            session,
            ctrl_seq: 0,
            msg: Msg::Motion { seq, dx: 1, dy: 1 },
        }
    }

    fn button(session: u32, ctrl_seq: u32, down: bool) -> Frame {
        Frame {
            session,
            ctrl_seq,
            msg: Msg::Button {
                btn: Button::Left,
                down,
            },
        }
    }

    #[test]
    fn roundtrip() {
        let f = button(7, 9, true);
        let mut buf = [0; MAX_FRAME_LEN];
        let n = f.encode_into(&mut buf).unwrap();
        assert_eq!(Frame::decode(&buf[..n]), Ok(f));
    }

    #[test]
    fn other_version_is_reported() {
        let mut buf = [0; MAX_FRAME_LEN];
        let n = motion(1, 1).encode_into(&mut buf).unwrap();
        buf[2] = 99;
        assert_eq!(Frame::decode(&buf[..n]), Err(FrameError::Version(99)));
    }

    #[test]
    fn duplicates_and_reordered_controls_pass_once() {
        let mut f = Filter::default();
        assert_eq!(f.check(&button(1, 1, true)), Verdict::AcceptNewSession);
        assert_eq!(f.check(&button(1, 2, false)), Verdict::Accept);
        // A late copy of "down" after "up" must not press the button again.
        assert_eq!(f.check(&button(1, 1, true)), Verdict::Drop);
        assert_eq!(f.check(&button(1, 2, false)), Verdict::Drop);
    }

    #[test]
    fn late_motion_is_dropped_across_wraparound() {
        let mut f = Filter::default();
        f.check(&motion(1, 65535));
        assert_eq!(f.check(&motion(1, 0)), Verdict::Accept);
        assert_eq!(f.check(&motion(1, 65534)), Verdict::Drop);
        assert_eq!(f.check(&motion(1, 0)), Verdict::Drop);
    }

    #[test]
    fn restarted_sender_is_accepted() {
        let mut f = Filter::default();
        f.check(&button(1, 500, true));
        assert_eq!(f.check(&button(2, 1, true)), Verdict::AcceptNewSession);
    }

    proptest! {
        #[test]
        fn decode_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..80)) {
            let _ = Frame::decode(&bytes);
        }

        #[test]
        fn decode_never_panics_after_valid_header(tail in proptest::collection::vec(any::<u8>(), 0..64)) {
            let mut bytes = b"NB".to_vec();
            bytes.extend(PROTO_VERSION.to_le_bytes());
            bytes.extend([0; 8]);
            bytes.extend(tail);
            let _ = Frame::decode(&bytes);
        }
    }
}
