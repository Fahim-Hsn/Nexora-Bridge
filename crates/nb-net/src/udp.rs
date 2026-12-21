//! Plain UDP transport (v0.1 only, replaced by QUIC in v0.3). Not encrypted or
//! authenticated, so the receiver accepts packets from one IP address only.

use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nb_protocol::Msg;

use crate::frame::{is_control, Filter, Frame, FrameError, Verdict, MAX_FRAME_LEN};

/// Copies of each control message. See [`crate::frame`].
const CONTROL_COPIES: usize = 2;

/// Sends messages to one peer and reads its replies.
pub struct UdpSender {
    sock: UdpSocket,
    session: u32,
    ctrl_seq: u32,
}

impl UdpSender {
    pub fn connect(peer: SocketAddr) -> io::Result<Self> {
        let any: SocketAddr = if peer.is_ipv4() {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            (std::net::Ipv6Addr::UNSPECIFIED, 0).into()
        };
        let sock = UdpSocket::bind(any)?;
        sock.connect(peer)?;
        // Only has to differ between two runs of the sender.
        let session = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u32);
        Ok(Self {
            sock,
            session,
            ctrl_seq: 0,
        })
    }

    /// Send one message. No allocation. Control messages go out twice.
    pub fn send(&mut self, msg: &Msg) -> io::Result<()> {
        let control = is_control(msg);
        if control {
            self.ctrl_seq += 1;
        }
        let frame = Frame {
            session: self.session,
            ctrl_seq: if control { self.ctrl_seq } else { 0 },
            msg: msg.clone(),
        };
        let mut buf = [0; MAX_FRAME_LEN];
        let n = frame
            .encode_into(&mut buf)
            .ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
        let mut result = Ok(());
        for _ in 0..if control { CONTROL_COPIES } else { 1 } {
            result = self.sock.send(&buf[..n]).map(|_| ());
        }
        result
    }

    /// A second handle for reading replies on another thread.
    pub fn replies(&self, timeout: Duration) -> io::Result<Replies> {
        let sock = self.sock.try_clone()?;
        sock.set_read_timeout(Some(timeout))?;
        Ok(Replies { sock })
    }
}

/// Reads the peer's replies (`Pong`).
pub struct Replies {
    sock: UdpSocket,
}

impl Replies {
    /// Next reply, or `None` on timeout, bad packet, or "port unreachable"
    /// (the peer is not listening yet).
    pub fn recv(&self) -> Option<Msg> {
        let mut buf = [0; MAX_FRAME_LEN];
        let n = self.sock.recv(&mut buf).ok()?;
        Frame::decode(&buf[..n]).ok().map(|f| f.msg)
    }
}

/// What [`UdpReceiver::recv`] returned.
#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    Msg {
        msg: Msg,
        from: SocketAddr,
        /// The sender has (re)started since the previous message.
        new_session: bool,
    },
    /// Nothing usable: timeout, duplicate, or damaged packet.
    Nothing,
    /// A packet from an address that is not allowed.
    Rejected(IpAddr),
    /// The peer speaks another protocol version.
    WrongVersion(u16),
}

/// Receives messages from one allowed IP address.
pub struct UdpReceiver {
    sock: UdpSocket,
    allowed: IpAddr,
    filter: Filter,
}

impl UdpReceiver {
    /// With a loopback `allowed` address only this computer can reach the socket.
    pub fn bind(allowed: IpAddr, port: u16, timeout: Duration) -> io::Result<Self> {
        let local: IpAddr = match allowed {
            ip if ip.is_loopback() => ip,
            IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
            IpAddr::V6(_) => std::net::Ipv6Addr::UNSPECIFIED.into(),
        };
        let sock = UdpSocket::bind((local, port))?;
        sock.set_read_timeout(Some(timeout))?;
        Ok(Self {
            sock,
            allowed,
            filter: Filter::default(),
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.sock.local_addr()
    }

    pub fn recv(&mut self) -> io::Result<Incoming> {
        let mut buf = [0; MAX_FRAME_LEN];
        let (n, from) = match self.sock.recv_from(&mut buf) {
            Ok(ok) => ok,
            Err(e) if is_transient(&e) => return Ok(Incoming::Nothing),
            Err(e) => return Err(e),
        };
        if from.ip() != self.allowed {
            return Ok(Incoming::Rejected(from.ip()));
        }
        let frame = match Frame::decode(&buf[..n]) {
            Ok(f) => f,
            Err(FrameError::Version(v)) => return Ok(Incoming::WrongVersion(v)),
            Err(FrameError::Malformed) => return Ok(Incoming::Nothing),
        };
        let new_session = match self.filter.check(&frame) {
            Verdict::Drop => return Ok(Incoming::Nothing),
            v => v == Verdict::AcceptNewSession,
        };
        Ok(Incoming::Msg {
            msg: frame.msg,
            from,
            new_session,
        })
    }

    /// Reply to the peer (used for `Pong`).
    pub fn reply(&self, to: SocketAddr, msg: &Msg) -> io::Result<()> {
        let frame = Frame {
            session: 0,
            ctrl_seq: 0,
            msg: msg.clone(),
        };
        let mut buf = [0; MAX_FRAME_LEN];
        if let Some(n) = frame.encode_into(&mut buf) {
            self.sock.send_to(&buf[..n], to)?;
        }
        Ok(())
    }
}

/// Errors that say nothing about the health of our own socket.
fn is_transient(e: &io::Error) -> bool {
    /// Windows reports a (foreign) packet larger than our buffer as an error.
    const WSAEMSGSIZE: i32 = 10040;
    matches!(
        e.kind(),
        ErrorKind::WouldBlock
            | ErrorKind::TimedOut
            | ErrorKind::Interrupted
            // An earlier reply hit a closed port.
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionRefused
    ) || (cfg!(windows) && e.raw_os_error() == Some(WSAEMSGSIZE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nb_protocol::Button;

    const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    fn pair() -> (UdpSender, UdpReceiver) {
        let rx = UdpReceiver::bind(LOCAL, 0, Duration::from_millis(300)).unwrap();
        let tx = UdpSender::connect(rx.local_addr().unwrap()).unwrap();
        (tx, rx)
    }

    #[test]
    fn control_message_arrives_exactly_once() {
        let (mut tx, mut rx) = pair();
        let msg = Msg::Button {
            btn: Button::Left,
            down: true,
        };
        tx.send(&msg).unwrap();
        assert!(matches!(
            rx.recv().unwrap(),
            Incoming::Msg { msg: m, new_session: true, .. } if m == msg
        ));
        // The second copy is filtered out, and then there is nothing left.
        assert_eq!(rx.recv().unwrap(), Incoming::Nothing);
        assert_eq!(rx.recv().unwrap(), Incoming::Nothing);
    }

    #[test]
    fn ping_gets_its_pong() {
        let (mut tx, mut rx) = pair();
        let replies = tx.replies(Duration::from_secs(2)).unwrap();
        tx.send(&Msg::Ping { t: 5 }).unwrap();
        let Incoming::Msg { from, .. } = rx.recv().unwrap() else {
            panic!("no ping");
        };
        rx.reply(from, &Msg::Pong { t: 5 }).unwrap();
        assert_eq!(replies.recv(), Some(Msg::Pong { t: 5 }));
    }

    #[test]
    fn other_addresses_are_rejected() {
        let (mut tx, mut rx) = pair();
        rx.allowed = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
        tx.send(&Msg::Ping { t: 1 }).unwrap();
        assert_eq!(rx.recv().unwrap(), Incoming::Rejected(LOCAL));
    }
}
