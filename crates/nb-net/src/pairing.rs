//! PIN pairing, like Bluetooth: both computers open one QUIC connection that trusts any
//! key, derive a 6-digit code from the TLS session, and show it. The user checks that both
//! screens show the same code and confirms on both. Each side then keeps the other's key.
//!
//! The code comes from the TLS exporter, which depends on the whole handshake, both device
//! certificates included. Someone in between would have two different TLS sessions, so the
//! two screens would show different codes.

use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::time::Duration;

use nb_protocol::PROTO_VERSION;
use quinn::{Connection, Endpoint, RecvStream, SendStream};
use tokio::time::{sleep, timeout_at, Instant};

use crate::identity::{DeviceId, Identity, CERT_NAME};
use crate::quic::{client_config, is_version_mismatch, peer_key, server_config};
use crate::trust::{PeerKey, Trust};

/// TLS exporter label (RFC 8446 7.5).
const LABEL: &[u8] = b"EXPORTER-nexora-bridge-pairing";
/// Time between connection attempts.
const RETRY: Duration = Duration::from_millis(500);
const YES: u8 = 1;
const NO: u8 = 2;

/// Pairing has its own ALPN, so it never meets a running daemon by mistake.
fn alpn() -> Vec<u8> {
    format!("nexora-bridge-pair/{PROTO_VERSION}").into_bytes()
}

/// The 6-digit code, shown as "482 913".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Code(pub u32);

impl Code {
    fn from_secret(secret: &[u8; 32]) -> Self {
        let mut first = [0; 8];
        first.copy_from_slice(&secret[..8]);
        // A 64-bit value modulo one million: the bias is far below one in a trillion.
        Self((u64::from_be_bytes(first) % 1_000_000) as u32)
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:03} {:03}", self.0 / 1000, self.0 % 1000)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PairError {
    #[error("no connection to {0} in time: is the other computer running --pair too?")]
    NoConnection(SocketAddr),
    #[error("the other computer runs another version of Nexora Bridge: update both")]
    WrongVersion,
    #[error("the code was not confirmed on this computer")]
    DeclinedHere,
    #[error("the code was not confirmed on the other computer")]
    DeclinedThere,
    #[error("no answer from the other computer in time")]
    NoAnswer,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// The peer that was paired with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paired {
    pub key: PeerKey,
    pub addr: SocketAddr,
}

/// Pair with the computer at `peer`, which must run this at the same time. `confirm` shows
/// the code and the other device's ID and returns the user's answer; it may block.
/// `port` is the local UDP port, normally the daemon's.
pub fn pair<F>(
    identity: &Identity,
    port: u16,
    peer: SocketAddr,
    time_limit: Duration,
    confirm: F,
) -> Result<Paired, PairError>
where
    F: FnOnce(Code, DeviceId) -> bool + Send + 'static,
{
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(pair_async(identity, port, peer, time_limit, confirm))
}

async fn pair_async<F>(
    identity: &Identity,
    port: u16,
    peer: SocketAddr,
    time_limit: Duration,
    confirm: F,
) -> Result<Paired, PairError>
where
    F: FnOnce(Code, DeviceId) -> bool + Send + 'static,
{
    let deadline = Instant::now() + time_limit;
    let local: IpAddr = match peer.ip() {
        ip if ip.is_loopback() => ip,
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let mut endpoint = Endpoint::server(
        server_config(identity, Trust::Any, alpn())?,
        (local, port).into(),
    )?;
    endpoint.set_default_client_config(client_config(identity, Trust::Any, alpn())?);
    let port = endpoint.local_addr()?.port();

    let connected = timeout_at(deadline, async {
        if dials(source_ip(peer)?, port, peer)? {
            dial(&endpoint, peer).await
        } else {
            wait_for(&endpoint, peer.ip()).await
        }
    })
    .await;
    let (conn, mut send, mut recv) = match connected {
        Ok(result) => result?,
        Err(_) => return Err(PairError::NoConnection(peer)),
    };

    let key = peer_key(&conn).ok_or_else(|| io::Error::other("the peer sent no device key"))?;
    let mut secret = [0; 32];
    conn.export_keying_material(&mut secret, LABEL, b"")
        .map_err(|_| io::Error::other("TLS exporter failed"))?;
    let code = Code::from_secret(&secret);
    let id = key.device_id();
    let yes = tokio::task::spawn_blocking(move || confirm(code, id))
        .await
        .map_err(io::Error::other)?;

    send.write_all(&[if yes { YES } else { NO }])
        .await
        .map_err(io::Error::other)?;
    let _ = send.finish();
    let mut theirs = [0];
    let answered = timeout_at(deadline, recv.read_exact(&mut theirs)).await;
    // Let our answer arrive before the connection closes.
    let _ = tokio::time::timeout(Duration::from_secs(2), send.stopped()).await;
    conn.close(0u32.into(), b"done");
    let _ = tokio::time::timeout(Duration::from_millis(300), endpoint.wait_idle()).await;

    if !yes {
        return Err(PairError::DeclinedHere);
    }
    match answered {
        Ok(Ok(())) if theirs[0] == YES => Ok(Paired { key, addr: peer }),
        Ok(Ok(())) => Err(PairError::DeclinedThere),
        // The other side closed without a yes.
        Ok(Err(_)) => Err(PairError::DeclinedThere),
        Err(_) => Err(PairError::NoAnswer),
    }
}

/// The address this computer uses to reach `peer`. Sends nothing.
fn source_ip(peer: SocketAddr) -> io::Result<IpAddr> {
    let any: SocketAddr = if peer.is_ipv4() {
        (Ipv4Addr::UNSPECIFIED, 0).into()
    } else {
        (Ipv6Addr::UNSPECIFIED, 0).into()
    };
    let socket = UdpSocket::bind(any)?;
    socket.connect(peer)?;
    Ok(socket.local_addr()?.ip())
}

/// Exactly one side dials: the one with the lower address. Both sides see the same two
/// addresses, so they always agree, and only one connection is ever made.
fn dials(me: IpAddr, my_port: u16, peer: SocketAddr) -> io::Result<bool> {
    match (me, my_port).cmp(&(peer.ip(), peer.port())) {
        std::cmp::Ordering::Less => Ok(true),
        std::cmp::Ordering::Greater => Ok(false),
        std::cmp::Ordering::Equal => Err(io::Error::other("cannot pair a computer with itself")),
    }
}

type Opened = (Connection, SendStream, RecvStream);

async fn dial(endpoint: &Endpoint, peer: SocketAddr) -> Result<Opened, PairError> {
    loop {
        let attempt = endpoint
            .connect(peer, CERT_NAME)
            .map_err(io::Error::other)?;
        match attempt.await {
            Ok(conn) => {
                let (mut send, recv) = conn.open_bi().await.map_err(io::Error::other)?;
                // The other side only sees the stream once something is written on it.
                send.write_all(&[0]).await.map_err(io::Error::other)?;
                return Ok((conn, send, recv));
            }
            Err(e) if is_version_mismatch(&e) => return Err(PairError::WrongVersion),
            Err(_) => sleep(RETRY).await,
        }
    }
}

async fn wait_for(endpoint: &Endpoint, peer: IpAddr) -> Result<Opened, PairError> {
    while let Some(attempt) = endpoint.accept().await {
        if attempt.remote_address().ip() != peer {
            attempt.ignore();
            continue;
        }
        let conn = match attempt.await {
            Ok(conn) => conn,
            Err(e) if is_version_mismatch(&e) => return Err(PairError::WrongVersion),
            Err(_) => continue,
        };
        let Ok((send, mut recv)) = conn.accept_bi().await else {
            continue;
        };
        let mut hello = [0];
        if recv.read_exact(&mut hello).await.is_ok() {
            return Ok((conn, send, recv));
        }
    }
    Err(io::Error::other("the endpoint closed").into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
    const LIMIT: Duration = Duration::from_secs(10);

    /// Two free ports on loopback.
    fn ports() -> (u16, u16) {
        let a = UdpSocket::bind((LOCAL, 0)).unwrap();
        let b = UdpSocket::bind((LOCAL, 0)).unwrap();
        (
            a.local_addr().unwrap().port(),
            b.local_addr().unwrap().port(),
        )
    }

    /// Pair two identities on loopback; returns both results and the codes shown.
    fn run(
        answers: (bool, bool),
    ) -> (
        Result<Paired, PairError>,
        Result<Paired, PairError>,
        Vec<Code>,
    ) {
        let (pa, pb) = ports();
        let shown = Arc::new(Mutex::new(Vec::new()));
        let side = |port, peer, answer| {
            let shown = shown.clone();
            std::thread::spawn(move || {
                let id = Identity::ephemeral().unwrap();
                let key = PeerKey(id.public_key().try_into().unwrap());
                let result = pair(&id, port, (LOCAL, peer).into(), LIMIT, move |code, _| {
                    shown.lock().unwrap().push(code);
                    answer
                });
                (key, result)
            })
        };
        let a = side(pa, pb, answers.0);
        let b = side(pb, pa, answers.1);
        let ((ka, ra), (kb, rb)) = (a.join().unwrap(), b.join().unwrap());
        if let (Ok(ra), Ok(rb)) = (&ra, &rb) {
            assert_eq!(ra.key, kb, "a got b's key");
            assert_eq!(rb.key, ka, "b got a's key");
        }
        let codes = shown.lock().unwrap().clone();
        (ra, rb, codes)
    }

    #[test]
    fn both_screens_show_the_same_code_and_both_get_the_other_key() {
        let (a, b, codes) = run((true, true));
        assert!(a.is_ok() && b.is_ok(), "{a:?} {b:?}");
        assert_eq!(codes.len(), 2);
        assert_eq!(codes[0], codes[1]);
    }

    #[test]
    fn a_no_on_either_side_pairs_nobody() {
        let (a, b, _) = run((true, false));
        assert!(matches!(a, Err(PairError::DeclinedThere)), "{a:?}");
        assert!(matches!(b, Err(PairError::DeclinedHere)), "{b:?}");
    }

    #[test]
    fn nobody_there_ends_in_time() {
        let (pa, pb) = ports();
        let id = Identity::ephemeral().unwrap();
        let limit = Duration::from_millis(800);
        let peer = (LOCAL, pb).into();
        let result = pair(&id, pa, peer, limit, |_, _| true);
        assert!(
            matches!(result, Err(PairError::NoConnection(_))),
            "{result:?}"
        );
    }

    #[test]
    fn the_lower_address_dials() {
        let peer: SocketAddr = (LOCAL, 2000).into();
        assert!(dials(LOCAL, 1000, peer).unwrap());
        assert!(!dials(LOCAL, 3000, peer).unwrap());
        assert!(dials(LOCAL, 2000, peer).is_err());
        let far = SocketAddr::from(([192, 168, 0, 100], 47200));
        assert!(dials([192, 168, 0, 12].into(), 47200, far).unwrap());
    }

    #[test]
    fn codes_have_six_digits() {
        assert_eq!(Code(42).to_string(), "000 042");
        assert_eq!(Code(482_913).to_string(), "482 913");
        assert!(Code::from_secret(&[0xff; 32]).0 < 1_000_000);
    }
}
