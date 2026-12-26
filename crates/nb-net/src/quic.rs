//! QUIC transport (`quinn`), one connection per direction of control: the controlling
//! side's [`QuicSender`] connects to the controlled side's [`QuicReceiver`].
//!
//! - Control messages (keys, buttons, `Enter`, `Leave` …) go over one bidirectional
//!   stream, so they arrive once and in order. The controlled side writes its replies
//!   (`Enter` back, `Leave`) on the other half of the same stream.
//! - Motion, scroll, `Ping` and `Pong` go as unreliable datagrams; late ones are dropped.
//!
//! Each side runs QUIC on its own thread with a small tokio runtime. The router and the
//! receiver talk to it over channels, so they never wait for the network.
//!
//! Both sides present a certificate made with their device key (see [`Identity`]) and
//! accept the other only if [`Trust`] does, which normally means a paired key. The
//! receiver also accepts one IP address only.

use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bytes::Bytes;
use crossbeam_channel::{bounded, Receiver, RecvTimeoutError, Sender, TrySendError};
use nb_protocol::{Msg, MAX_MSG_LEN, PROTO_VERSION};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::{
    ClientConfig, Connection, ConnectionError, Endpoint, RecvStream, SendStream, ServerConfig,
    TransportConfig, TransportErrorCode,
};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::CertificateDer;
use tokio::sync::Notify;

use crate::clip::{self, ClipLink, Clips};
use crate::identity::{Identity, CERT_NAME};
use crate::trust::{PeerKey, Trust, Verifier};

/// Messages waiting for the network thread. Same size as the capture channel.
const QUEUE: usize = 1024;
/// Waiting time after the first, second … failed connection attempt; the last one repeats.
const BACKOFF: [Duration; 4] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
];
/// How often a waiting sender looks whether the peer has a new address.
const LOOK: Duration = Duration::from_millis(500);
/// Keeps the connection alive through routers that forget idle UDP flows.
const KEEP_ALIVE: Duration = Duration::from_millis(500);
/// Silence after which QUIC drops the connection. Same as the heartbeat timeout.
const IDLE_TIMEOUT: Duration = Duration::from_secs(2);
/// An attempt without an answer ends after this. It sends packets at 0, 0.3 and 0.9 s.
const DIAL_TIMEOUT: Duration = Duration::from_millis(1500);
/// Assumed round trip until the first one is measured. Generous for a LAN.
const INITIAL_RTT: Duration = Duration::from_millis(100);
/// TLS alert "no_application_protocol": the peer speaks another protocol version.
const NO_APPLICATION_PROTOCOL: u8 = 120;

/// The protocol version is part of the ALPN, so a mismatch fails the handshake.
fn alpn() -> Vec<u8> {
    format!("nexora-bridge/{PROTO_VERSION}").into_bytes()
}

/// Must this message arrive, in order?
pub(crate) fn is_control(msg: &Msg) -> bool {
    !matches!(
        msg,
        Msg::Motion { .. } | Msg::Scroll { .. } | Msg::Ping { .. } | Msg::Pong { .. }
    )
}

/// What the router or receiver thread hands to the network thread.
struct Outbox {
    queue: Sender<Msg>,
    wake: Arc<Notify>,
}

impl Outbox {
    /// No allocation and no waiting.
    fn push(&self, msg: &Msg) -> io::Result<()> {
        match self.queue.try_send(msg.clone()) {
            Ok(()) => {
                self.wake.notify_one();
                Ok(())
            }
            Err(TrySendError::Full(_)) => Err(ErrorKind::WouldBlock.into()),
            Err(TrySendError::Disconnected(_)) => Err(ErrorKind::BrokenPipe.into()),
        }
    }
}

/// The network thread and how to stop it.
struct NetThread {
    shutdown: Arc<Notify>,
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl NetThread {
    fn spawn<F>(name: &str, task: F) -> io::Result<Self>
    where
        F: FnOnce(Arc<Notify>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>>
            + Send
            + 'static,
    {
        let shutdown = Arc::new(Notify::new());
        let stopped = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready) = bounded(1);
        let (s, done) = (shutdown.clone(), stopped.clone());
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(()));
                runtime.block_on(task(s));
                done.store(true, Ordering::SeqCst);
            })?;
        ready
            .recv()
            .map_err(|_| io::Error::other("network thread stopped"))??;
        Ok(Self {
            shutdown,
            stopped,
            thread: Some(thread),
        })
    }

    fn is_running(&self) -> bool {
        !self.stopped.load(Ordering::SeqCst)
    }
}

impl Drop for NetThread {
    fn drop(&mut self) {
        // `notify_one` keeps the signal if the task is not waiting right now.
        self.shutdown.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn transport() -> Arc<TransportConfig> {
    let mut t = TransportConfig::default();
    t.keep_alive_interval(Some(KEEP_ALIVE));
    // Two seconds always fit the limits of a QUIC varint.
    t.max_idle_timeout(IDLE_TIMEOUT.try_into().ok());
    // The first retransmission comes after three times this. The default suits the
    // internet: one lost packet would delay a reconnect by a second.
    t.initial_rtt(INITIAL_RTT);
    Arc::new(t)
}

/// `ring`, not the default `aws-lc-rs`, which needs cmake and nasm to build on Windows.
/// Deprecated because it has no post-quantum key exchange; between two devices on a LAN
/// that is accepted for now.
#[allow(deprecated)]
pub(crate) fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub(crate) fn server_config(
    identity: &Identity,
    trust: Trust,
    alpn: Vec<u8>,
) -> io::Result<ServerConfig> {
    let provider = provider();
    let mut tls = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .with_client_cert_verifier(Verifier::new(trust, provider))
        .with_single_cert(vec![identity.cert()], identity.private_key())
        .map_err(io::Error::other)?;
    tls.alpn_protocols = vec![alpn];
    let crypto = QuicServerConfig::try_from(tls).map_err(io::Error::other)?;
    let mut config = ServerConfig::with_crypto(Arc::new(crypto));
    config.transport_config(transport());
    Ok(config)
}

pub(crate) fn client_config(
    identity: &Identity,
    trust: Trust,
    alpn: Vec<u8>,
) -> io::Result<ClientConfig> {
    let provider = provider();
    let mut tls = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(Verifier::new(trust, provider))
        .with_client_auth_cert(vec![identity.cert()], identity.private_key())
        .map_err(io::Error::other)?;
    tls.alpn_protocols = vec![alpn];
    let crypto = QuicClientConfig::try_from(tls).map_err(io::Error::other)?;
    let mut config = ClientConfig::new(Arc::new(crypto));
    config.transport_config(transport());
    Ok(config)
}

/// The key the other side of a connection proved it owns.
pub(crate) fn peer_key(conn: &Connection) -> Option<PeerKey> {
    let certs = conn
        .peer_identity()?
        .downcast::<Vec<CertificateDer<'static>>>()
        .ok()?;
    PeerKey::of_cert(certs.first()?)
}

/// Did the handshake fail because the peer speaks another protocol version?
pub(crate) fn is_version_mismatch(e: &ConnectionError) -> bool {
    let code = match e {
        ConnectionError::TransportError(t) => t.code,
        ConnectionError::ConnectionClosed(c) => c.error_code,
        _ => return false,
    };
    code == TransportErrorCode::crypto(NO_APPLICATION_PROTOCOL)
}

/// Write one control message: a length byte, then the message. No allocation.
async fn write_frame(stream: &mut SendStream, msg: &Msg) -> io::Result<()> {
    let mut buf = [0; 1 + MAX_MSG_LEN];
    let n = nb_protocol::encode_into(msg, &mut buf[1..])
        .map_err(|_| io::Error::from(ErrorKind::InvalidInput))?;
    buf[0] = n as u8;
    stream.write_all(&buf[..=n]).await.map_err(io::Error::other)
}

/// Read the next control message. `Ok(None)`: the stream ended. A frame of length 0 is
/// skipped; the client sends one to open the stream, the server one to accept it.
async fn read_frame(stream: &mut RecvStream) -> io::Result<Option<Msg>> {
    let mut buf = [0; MAX_MSG_LEN];
    loop {
        let mut len = [0];
        match stream.read_exact(&mut len).await {
            Ok(()) => {}
            Err(quinn::ReadExactError::FinishedEarly(_)) => return Ok(None),
            Err(quinn::ReadExactError::ReadError(e)) => return Err(io::Error::other(e)),
        }
        let len = usize::from(len[0]);
        if len == 0 {
            continue;
        }
        let body = buf
            .get_mut(..len)
            .ok_or_else(|| io::Error::from(ErrorKind::InvalidData))?;
        stream.read_exact(body).await.map_err(io::Error::other)?;
        return decode(body).map(Some);
    }
}

/// Decode one message. Never panics.
pub fn decode(bytes: &[u8]) -> io::Result<Msg> {
    nb_protocol::decode(bytes).map_err(|_| ErrorKind::InvalidData.into())
}

/// Send a datagram. Allocates, but on the network thread.
fn send_datagram(conn: &Connection, msg: &Msg) {
    let mut buf = [0; MAX_MSG_LEN];
    if let Ok(n) = nb_protocol::encode_into(msg, &mut buf) {
        // A full buffer or a closed connection is the same as a lost packet.
        let _ = conn.send_datagram(Bytes::copy_from_slice(&buf[..n]));
    }
}

/// Drops motion and scroll that arrive after a newer one.
#[derive(Debug, Default)]
pub(crate) struct Late {
    last: Option<u16>,
}

impl Late {
    pub(crate) fn is_fresh(&mut self, msg: &Msg) -> bool {
        let (Msg::Motion { seq, .. } | Msg::Scroll { seq, .. }) = *msg else {
            return true;
        };
        // Wrapping comparison: "newer" means less than half the range ahead.
        let newer = self
            .last
            .is_none_or(|last| (seq.wrapping_sub(last) as i16) > 0);
        if newer {
            self.last = Some(seq);
        }
        newer
    }
}

// ---------------------------------------------------------------------------------------
// Controlling side

/// Sends messages to one peer and reads its replies. Connects in the background and
/// reconnects whenever the connection is lost.
/// Where to dial the peer, asked before every connection attempt, so a new address (from
/// mDNS, for example) is picked up at the next reconnect. `None`: not known right now.
pub type Resolve = Box<dyn FnMut() -> Option<SocketAddr> + Send>;

pub struct QuicSender {
    outbox: Outbox,
    connected: Arc<AtomicBool>,
    remote: Arc<Mutex<Option<SocketAddr>>>,
    hurry: Arc<Hurry>,
    clips: Option<ClipLink>,
    replies: Option<Receiver<Msg>>,
    // Last, so the thread stops before the channels go.
    _net: NetThread,
}

impl QuicSender {
    /// Dial one fixed address. Returns at once; until the peer answers,
    /// [`send`](Self::send) fails with `NotConnected`. Accepts the peer only if `trust`
    /// does, and presents `identity` to it.
    pub fn connect(identity: &Identity, trust: Trust, peer: SocketAddr) -> io::Result<Self> {
        let any: SocketAddr = if peer.is_ipv4() {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        };
        Self::start(identity, trust, any, Box::new(move || Some(peer)))
    }

    /// Dial wherever `resolve` says, over IPv4; addresses of the other family are skipped.
    pub fn connect_with(identity: &Identity, trust: Trust, resolve: Resolve) -> io::Result<Self> {
        Self::start(identity, trust, (Ipv4Addr::UNSPECIFIED, 0).into(), resolve)
    }

    fn start(
        identity: &Identity,
        trust: Trust,
        any: SocketAddr,
        resolve: Resolve,
    ) -> io::Result<Self> {
        let config = client_config(identity, trust, alpn())?;
        let (queue, out) = bounded(QUEUE);
        let (reply_tx, replies) = bounded(QUEUE);
        let wake = Arc::new(Notify::new());
        let connected = Arc::new(AtomicBool::new(false));
        let remote = Arc::new(Mutex::new(None));
        let hurry = Arc::new(Hurry::default());
        let (w, c, r) = (wake.clone(), connected.clone(), remote.clone());
        let h = hurry.clone();
        let (clip_link, clips) = clip::link(connected.clone());
        let (endpoint_tx, endpoint_rx) = bounded(1);
        let net = NetThread::spawn("net-send", move |shutdown| {
            Box::pin(async move {
                let endpoint = match Endpoint::client(any) {
                    Ok(mut endpoint) => {
                        endpoint.set_default_client_config(config);
                        let _ = endpoint_tx.send(Ok(()));
                        endpoint
                    }
                    Err(e) => {
                        let _ = endpoint_tx.send(Err(e));
                        return;
                    }
                };
                let client = Client {
                    endpoint: endpoint.clone(),
                    ipv4: any.is_ipv4(),
                    resolve,
                    out,
                    wake: w,
                    replies: reply_tx,
                    connected: c,
                    remote: r,
                    hurry: h,
                    clips,
                };
                tokio::select! {
                    () = client.run() => {}
                    () = shutdown.notified() => {}
                }
                endpoint.close(0u32.into(), b"bye");
                // Let the close reach the peer, so it does not wait for the idle timeout.
                let _ =
                    tokio::time::timeout(Duration::from_millis(100), endpoint.wait_idle()).await;
            })
        })?;
        endpoint_rx
            .recv()
            .map_err(|_| io::Error::other("network thread stopped"))??;
        Ok(Self {
            outbox: Outbox { queue, wake },
            connected,
            remote,
            hurry,
            clips: Some(clip_link),
            replies: Some(replies),
            _net: net,
        })
    }

    /// Send one message without waiting and without allocating.
    pub fn send(&mut self, msg: &Msg) -> io::Result<()> {
        if !self.connected.load(Ordering::SeqCst) {
            return Err(ErrorKind::NotConnected.into());
        }
        self.outbox.push(msg)
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    /// Dial now instead of waiting for the next attempt or for one that got no answer yet.
    /// Does not touch a connection.
    pub fn redial(&self) {
        self.hurry.redial.notify_one();
    }

    /// Drop the connection, if there is one, and dial at once. For a connection that is
    /// known to be dead, for example after sleep.
    pub fn reconnect(&self) {
        self.hurry.reconnect.notify_one();
    }

    /// The clipboard of this connection. Only one handle exists.
    pub fn clipboard(&mut self) -> Option<ClipLink> {
        self.clips.take()
    }

    /// The address of the current connection.
    pub fn remote(&self) -> Option<SocketAddr> {
        *self.remote.lock().ok()?
    }

    /// A handle that reads [`remote`](Self::remote) from another thread.
    pub fn remote_handle(&self) -> Arc<Mutex<Option<SocketAddr>>> {
        self.remote.clone()
    }

    /// Wait until connected, for tools that send right away.
    pub fn wait_connected(&self, timeout: Duration) -> bool {
        let end = Instant::now() + timeout;
        while !self.is_connected() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.is_connected()
    }

    /// The handle for reading replies on another thread. Only one exists.
    pub fn replies(&mut self, timeout: Duration) -> io::Result<Replies> {
        let rx = self
            .replies
            .take()
            .ok_or_else(|| io::Error::other("replies are already taken"))?;
        Ok(Replies { rx, timeout })
    }
}

/// Reads the peer's replies (`Pong`, `Enter`, `Leave`).
pub struct Replies {
    rx: Receiver<Msg>,
    timeout: Duration,
}

impl Replies {
    /// Next reply, or `None` after the timeout.
    pub fn recv(&self) -> Option<Msg> {
        self.rx.recv_timeout(self.timeout).ok()
    }
}

/// Ways to end a wait early.
#[derive(Default)]
struct Hurry {
    redial: Notify,
    reconnect: Notify,
}

struct Client {
    endpoint: Endpoint,
    ipv4: bool,
    resolve: Resolve,
    out: Receiver<Msg>,
    wake: Arc<Notify>,
    replies: Sender<Msg>,
    connected: Arc<AtomicBool>,
    remote: Arc<Mutex<Option<SocketAddr>>>,
    hurry: Arc<Hurry>,
    clips: Clips,
}

impl Client {
    fn peer(&mut self) -> Option<SocketAddr> {
        (self.resolve)().filter(|a| a.is_ipv4() == self.ipv4)
    }

    /// Wait before the next attempt, unless someone knows better or the peer turns up at
    /// another address than `dialed`.
    async fn wait(&mut self, time: Duration, dialed: Option<SocketAddr>) {
        let end = tokio::time::Instant::now() + time;
        loop {
            let look = end.min(tokio::time::Instant::now() + LOOK);
            tokio::select! {
                () = tokio::time::sleep_until(look) => {}
                () = self.hurry.redial.notified() => return,
                () = self.hurry.reconnect.notified() => return,
            }
            if look == end || self.peer() != dialed {
                return;
            }
        }
    }

    async fn run(mut self) {
        let mut reported = false;
        let mut failures = 0;
        loop {
            let peer = self.peer();
            match peer {
                None => {
                    if !reported {
                        tracing::debug!("no address for the peer yet");
                    }
                    reported = true;
                }
                Some(peer) => match self.session_or_hurry(peer).await {
                    Ok(()) => reported = false,
                    Err(e) => {
                        if !reported {
                            tracing::debug!(%peer, error = %e, "no QUIC connection");
                        }
                        reported = true;
                    }
                },
            }
            if self.connected.swap(false, Ordering::SeqCst) || peer.is_none() {
                failures = 0;
            }
            if let Ok(mut remote) = self.remote.lock() {
                *remote = None;
            }
            let time = BACKOFF[failures.min(BACKOFF.len() - 1)];
            failures += 1;
            self.wait(time, peer).await;
        }
    }

    /// [`session`](Self::session), cut short by [`QuicSender::reconnect`].
    async fn session_or_hurry(&self, peer: SocketAddr) -> io::Result<()> {
        let mut session = std::pin::pin!(self.session(peer));
        loop {
            tokio::select! {
                result = &mut session => return result,
                () = self.hurry.redial.notified() => {
                    if self.connected.load(Ordering::SeqCst) {
                        continue;
                    }
                }
                () = self.hurry.reconnect.notified() => {}
            }
            // Skips the wait that follows.
            self.hurry.redial.notify_one();
            return Err(io::Error::other("dialing again on request"));
        }
    }

    /// Connect, and wait until the peer has let us in.
    async fn dial(&self, peer: SocketAddr) -> io::Result<(Connection, SendStream, RecvStream)> {
        let connecting = self
            .endpoint
            .connect(peer, CERT_NAME)
            .map_err(io::Error::other)?;
        let conn = match connecting.await {
            Ok(conn) => conn,
            Err(e) if is_version_mismatch(&e) => {
                tracing::error!(
                    ours = PROTO_VERSION,
                    "protocol version mismatch: update both sides"
                );
                return Err(io::Error::other(e));
            }
            Err(e) => return Err(io::Error::other(e)),
        };
        let (mut send, mut recv) = conn.open_bi().await.map_err(io::Error::other)?;
        // The peer only sees the stream once something is written on it.
        send.write_all(&[0]).await.map_err(io::Error::other)?;
        // In TLS 1.3 the client's handshake ends before the server has checked the
        // client's certificate, so only the receiver's empty frame says it let us in.
        let mut accepted = [1];
        recv.read_exact(&mut accepted)
            .await
            .map_err(io::Error::other)?;
        if accepted != [0] {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok((conn, send, recv))
    }

    /// One connection, until it is lost.
    async fn session(&self, peer: SocketAddr) -> io::Result<()> {
        let (conn, mut send, mut recv) = tokio::time::timeout(DIAL_TIMEOUT, self.dial(peer))
            .await
            .map_err(|_| io::Error::from(ErrorKind::TimedOut))??;
        // Whatever waited from the last connection is stale now.
        while self.out.try_recv().is_ok() {}
        if let Ok(mut remote) = self.remote.lock() {
            *remote = Some(peer);
        }
        self.connected.store(true, Ordering::SeqCst);
        if let Some(key) = peer_key(&conn) {
            tracing::debug!(%peer, device = %key.device_id(), "QUIC connected");
        }

        let writer = async {
            loop {
                self.wake.notified().await;
                while let Ok(msg) = self.out.try_recv() {
                    if is_control(&msg) {
                        write_frame(&mut send, &msg).await?;
                    } else {
                        send_datagram(&conn, &msg);
                    }
                }
            }
        };
        let streamed = async {
            while let Some(msg) = read_frame(&mut recv).await? {
                let _ = self.replies.try_send(msg);
            }
            Ok::<(), io::Error>(())
        };
        let datagrams = async {
            loop {
                let bytes = conn.read_datagram().await.map_err(io::Error::other)?;
                if let Ok(msg) = decode(&bytes) {
                    let _ = self.replies.try_send(msg);
                }
            }
        };
        let result: io::Result<()> = tokio::select! {
            r = writer => r,
            r = streamed => r,
            r = datagrams => r,
            r = self.clips.run(&conn) => r,
        };
        conn.close(0u32.into(), b"");
        result
    }
}

// ---------------------------------------------------------------------------------------
// Controlled side

/// Who may connect to a [`QuicReceiver`], besides passing the [`Trust`] check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allow {
    /// Only this computer: the socket is bound to loopback.
    Loopback,
    /// Only this address.
    Ip(IpAddr),
    /// Any address: the paired key decides, so a peer with a new address still gets in.
    AnyAddress,
}

/// What [`QuicReceiver::recv`] returned.
#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    Msg {
        msg: Msg,
        from: SocketAddr,
        /// The first message of a new connection: the sender has (re)started.
        new_session: bool,
    },
    /// Nothing within the timeout.
    Nothing,
    /// A connection attempt from an address that is not allowed.
    Rejected(IpAddr),
    /// The peer speaks another protocol version.
    WrongVersion,
}

/// Accepts one connection at a time, from the addresses [`Allow`] names. A new connection
/// replaces the old one, because the sender must have restarted.
pub struct QuicReceiver {
    incoming: Receiver<Incoming>,
    timeout: Duration,
    outbox: Outbox,
    local: SocketAddr,
    clips: Option<ClipLink>,
    net: NetThread,
}

impl QuicReceiver {
    pub fn bind(
        identity: &Identity,
        trust: Trust,
        allow: Allow,
        port: u16,
        timeout: Duration,
    ) -> io::Result<Self> {
        let local: IpAddr = match allow {
            Allow::Loopback => Ipv4Addr::LOCALHOST.into(),
            Allow::Ip(ip) if ip.is_loopback() => ip,
            Allow::Ip(IpAddr::V6(_)) => Ipv6Addr::UNSPECIFIED.into(),
            Allow::Ip(IpAddr::V4(_)) | Allow::AnyAddress => Ipv4Addr::UNSPECIFIED.into(),
        };
        // Loopback is only reachable from this computer anyway.
        let allowed = match allow {
            Allow::Ip(ip) => Some(ip),
            Allow::Loopback | Allow::AnyAddress => None,
        };
        let config = server_config(identity, trust, alpn())?;
        let (incoming_tx, incoming) = bounded(QUEUE);
        let (queue, out) = bounded(QUEUE);
        let wake = Arc::new(Notify::new());
        let w = wake.clone();
        let connected = Arc::new(AtomicBool::new(false));
        let (clip_link, clips) = clip::link(connected.clone());
        let (bound_tx, bound) = bounded(1);
        let net = NetThread::spawn("net-recv", move |shutdown| {
            Box::pin(async move {
                let endpoint = match Endpoint::server(config, (local, port).into()) {
                    Ok(endpoint) => endpoint,
                    Err(e) => {
                        let _ = bound_tx.send(Err(e));
                        return;
                    }
                };
                let _ = bound_tx.send(endpoint.local_addr());
                let server = Server {
                    allowed,
                    incoming: incoming_tx,
                    current: Arc::default(),
                    sessions: AtomicU64::new(0),
                    connected,
                    clips,
                };
                tokio::select! {
                    () = server.run(&endpoint, out, w) => {}
                    () = shutdown.notified() => {}
                }
                endpoint.close(0u32.into(), b"bye");
                let _ =
                    tokio::time::timeout(Duration::from_millis(100), endpoint.wait_idle()).await;
            })
        })?;
        let local = bound
            .recv()
            .map_err(|_| io::Error::other("network thread stopped"))??;
        Ok(Self {
            incoming,
            timeout,
            outbox: Outbox { queue, wake },
            local,
            clips: Some(clip_link),
            net,
        })
    }

    /// The clipboard of whatever connection there is. Only one handle exists.
    pub fn clipboard(&mut self) -> Option<ClipLink> {
        self.clips.take()
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local)
    }

    /// The next message, or `Nothing` after the timeout.
    pub fn recv(&mut self) -> io::Result<Incoming> {
        match self.incoming.recv_timeout(self.timeout) {
            Ok(incoming) => Ok(incoming),
            Err(RecvTimeoutError::Timeout) if self.net.is_running() => Ok(Incoming::Nothing),
            Err(_) => Err(io::Error::other("the network thread stopped")),
        }
    }

    /// Reply to the connected peer. `to` is where the message came from; replies always
    /// go to the current connection.
    pub fn reply(&self, _to: SocketAddr, msg: &Msg) -> io::Result<()> {
        self.outbox.push(msg)
    }
}

/// The connection that replies go to.
type Current = Arc<Mutex<Option<(u64, Connection, Arc<tokio::sync::Mutex<SendStream>>)>>>;

struct Server {
    /// `None`: any address.
    allowed: Option<IpAddr>,
    incoming: Sender<Incoming>,
    current: Current,
    sessions: AtomicU64,
    /// Is there a `current`?
    connected: Arc<AtomicBool>,
    clips: Clips,
}

impl Server {
    async fn run(&self, endpoint: &Endpoint, out: Receiver<Msg>, wake: Arc<Notify>) {
        let replies = async {
            loop {
                wake.notified().await;
                while let Ok(msg) = out.try_recv() {
                    self.send_reply(&msg).await;
                }
            }
        };
        let accept = async {
            let mut connections = tokio::task::JoinSet::new();
            while let Some(attempt) = endpoint.accept().await {
                let ip = attempt.remote_address().ip();
                if self.allowed.is_some_and(|allowed| ip != allowed) {
                    let _ = self.incoming.try_send(Incoming::Rejected(ip));
                    attempt.ignore();
                    continue;
                }
                connections.spawn(serve_connection(
                    attempt,
                    Served {
                        id: self.sessions.fetch_add(1, Ordering::SeqCst) + 1,
                        incoming: self.incoming.clone(),
                        current: self.current.clone(),
                        connected: self.connected.clone(),
                        clips: self.clips.clone(),
                    },
                ));
                // Forget the tasks that ended.
                while connections.try_join_next().is_some() {}
            }
        };
        tokio::select! {
            () = replies => {}
            () = accept => {}
        }
    }

    async fn send_reply(&self, msg: &Msg) {
        let current = self.current.lock().ok().and_then(|c| c.clone());
        let Some((_, conn, stream)) = current else {
            return;
        };
        if is_control(msg) {
            let mut stream = stream.lock().await;
            // A failure closes the connection, which the reader notices.
            let _ = write_frame(&mut stream, msg).await;
        } else {
            send_datagram(&conn, msg);
        }
    }
}

/// What the task of one connection needs.
struct Served {
    id: u64,
    incoming: Sender<Incoming>,
    current: Current,
    connected: Arc<AtomicBool>,
    clips: Clips,
}

async fn serve_connection(attempt: quinn::Incoming, served: Served) {
    let Served {
        id,
        incoming,
        current,
        connected,
        clips,
    } = served;
    let from = attempt.remote_address();
    let conn = match attempt.await {
        Ok(conn) => conn,
        Err(e) if is_version_mismatch(&e) => {
            let _ = incoming.try_send(Incoming::WrongVersion);
            return;
        }
        Err(e) => {
            tracing::debug!(%from, error = %e, "QUIC handshake failed");
            return;
        }
    };
    let Ok((mut send, mut recv)) = conn.accept_bi().await else {
        return;
    };
    // Tells the sender that its certificate was accepted.
    if send.write_all(&[0]).await.is_err() {
        return;
    }
    let send = Arc::new(tokio::sync::Mutex::new(send));
    let old = current
        .lock()
        .ok()
        .and_then(|mut c| c.replace((id, conn.clone(), send)));
    if let Some((_, old, _)) = old {
        old.close(0u32.into(), b"replaced");
    }
    connected.store(true, Ordering::SeqCst);
    let new_session = AtomicBool::new(true);
    let deliver = |msg: Msg| {
        let new_session = new_session.swap(false, Ordering::SeqCst);
        let _ = incoming.try_send(Incoming::Msg {
            msg,
            from,
            new_session,
        });
    };
    let streamed = async {
        while let Ok(Some(msg)) = read_frame(&mut recv).await {
            deliver(msg);
        }
    };
    let datagrams = async {
        let mut late = Late::default();
        while let Ok(bytes) = conn.read_datagram().await {
            if let Ok(msg) = decode(&bytes) {
                if late.is_fresh(&msg) {
                    deliver(msg);
                }
            }
        }
    };
    tokio::select! {
        () = streamed => {}
        () = datagrams => {}
        _ = clips.run(&conn) => {}
    }
    conn.close(0u32.into(), b"");
    if let Ok(mut c) = current.lock() {
        if c.as_ref().is_some_and(|(cur, _, _)| *cur == id) {
            *c = None;
            connected.store(false, Ordering::SeqCst);
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use nb_protocol::Button;

    const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
    const WAIT: Duration = Duration::from_secs(5);

    fn id() -> Identity {
        Identity::ephemeral().unwrap()
    }

    fn pair() -> (QuicSender, QuicReceiver) {
        let rx = QuicReceiver::bind(
            &id(),
            Trust::Any,
            Allow::Ip(LOCAL),
            0,
            Duration::from_millis(300),
        )
        .unwrap();
        let tx = QuicSender::connect(&id(), Trust::Any, rx.local_addr().unwrap()).unwrap();
        assert!(tx.wait_connected(WAIT), "no connection");
        (tx, rx)
    }

    /// The next message, skipping timeouts.
    fn next(rx: &mut QuicReceiver) -> Incoming {
        let end = Instant::now() + WAIT;
        loop {
            match rx.recv().unwrap() {
                Incoming::Nothing if Instant::now() < end => {}
                other => return other,
            }
        }
    }

    #[test]
    fn control_messages_arrive_once_and_in_order() {
        let (mut tx, mut rx) = pair();
        let press = |down| Msg::Button {
            btn: Button::Left,
            down,
        };
        for down in [true, false, true, false] {
            tx.send(&press(down)).unwrap();
        }
        for (i, down) in [true, false, true, false].into_iter().enumerate() {
            assert!(matches!(
                next(&mut rx),
                Incoming::Msg { msg, new_session, .. } if msg == press(down) && new_session == (i == 0)
            ));
        }
        assert_eq!(rx.recv().unwrap(), Incoming::Nothing);
    }

    #[test]
    fn ping_gets_its_pong_and_control_replies_come_back() {
        let (mut tx, mut rx) = pair();
        let replies = tx.replies(WAIT).unwrap();
        tx.send(&Msg::Ping { t: 5 }).unwrap();
        let Incoming::Msg { from, .. } = next(&mut rx) else {
            panic!("no ping");
        };
        rx.reply(from, &Msg::Pong { t: 5 }).unwrap();
        assert_eq!(replies.recv(), Some(Msg::Pong { t: 5 }));
        rx.reply(from, &Msg::Leave { seq: 0 }).unwrap();
        assert_eq!(replies.recv(), Some(Msg::Leave { seq: 0 }));
    }

    #[test]
    fn clipboard_texts_cross_in_both_directions_up_to_the_limit() {
        use crate::Clip::{Png, Text};
        use crate::ClipEvent::{Received, Started};
        let (mut tx, mut rx) = pair();
        let (a, b) = (tx.clipboard().unwrap(), rx.clipboard().unwrap());
        let large = "আ".repeat(1_000_000); // 3 MB, more than the flow control window
        a.accept(large.len());
        b.accept(large.len());
        // A content that is too large is refused, and the next one still arrives.
        assert!(a.send(Text(format!("{large}x"))));
        assert!(a.send(Text(large.clone())));
        assert!(b.send(Text("back\n".into())));
        let png = b"\x89PNG\r\n\x1a\nimage".to_vec();
        assert!(b.send(Png(png.clone())));
        let get = |link: &ClipLink| link.events.recv_timeout(WAIT).unwrap();
        assert_eq!(get(&b), Started);
        assert_eq!(get(&b), Started);
        assert!(get(&b) == Received(Text(large)));
        assert_eq!(get(&a), Started);
        assert_eq!(get(&a), Received(Text("back\n".into())));
        assert_eq!(get(&a), Started);
        assert_eq!(get(&a), Received(Png(png)));
        // Input still works afterwards.
        tx.send(&Msg::ReleaseAll).unwrap();
        assert!(matches!(next(&mut rx), Incoming::Msg { .. }));
    }

    #[test]
    fn a_clipboard_that_nobody_accepts_is_no_failure_and_a_lost_one_is() {
        let (mut tx, mut rx) = pair();
        let a = tx.clipboard().unwrap();
        assert!(a.send(crate::Clip::Text("ignored".into())));
        tx.send(&Msg::ReleaseAll).unwrap();
        next(&mut rx);
        assert!(a.events.recv_timeout(Duration::from_millis(200)).is_err());
        drop(rx);
        let end = Instant::now() + WAIT;
        while tx.is_connected() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!a.send(crate::Clip::Text("nobody there".into())));
    }

    #[test]
    fn a_restarted_sender_starts_a_new_session() {
        let (tx, mut rx) = pair();
        drop(tx);
        let mut tx = QuicSender::connect(&id(), Trust::Any, rx.local_addr().unwrap()).unwrap();
        assert!(tx.wait_connected(WAIT));
        tx.send(&Msg::ReleaseAll).unwrap();
        assert!(matches!(
            next(&mut rx),
            Incoming::Msg {
                msg: Msg::ReleaseAll,
                new_session: true,
                ..
            }
        ));
    }

    #[test]
    fn the_sender_reconnects_when_the_receiver_comes_back() {
        let rx = QuicReceiver::bind(
            &id(),
            Trust::Any,
            Allow::Ip(LOCAL),
            0,
            Duration::from_millis(300),
        )
        .unwrap();
        let addr = rx.local_addr().unwrap();
        let tx = QuicSender::connect(&id(), Trust::Any, addr).unwrap();
        assert!(tx.wait_connected(WAIT));
        drop(rx);
        let end = Instant::now() + WAIT;
        while tx.is_connected() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!tx.is_connected(), "the closed receiver was not noticed");
        let _rx = QuicReceiver::bind(
            &id(),
            Trust::Any,
            Allow::Ip(LOCAL),
            addr.port(),
            Duration::from_millis(300),
        )
        .unwrap();
        assert!(tx.wait_connected(WAIT), "no reconnect");
    }

    #[test]
    fn a_waiting_sender_can_be_hurried() {
        let rx = QuicReceiver::bind(&id(), Trust::Any, Allow::Loopback, 0, WAIT).unwrap();
        let addr = rx.local_addr().unwrap();
        drop(rx);
        let tx = QuicSender::connect(&id(), Trust::Any, addr).unwrap();
        // The first attempt has sent its last packet and ends at 1.5 s; the next one would
        // start at 2 s.
        std::thread::sleep(Duration::from_millis(1100));
        let _rx =
            QuicReceiver::bind(&id(), Trust::Any, Allow::Loopback, addr.port(), WAIT).unwrap();
        tx.redial();
        assert!(
            tx.wait_connected(Duration::from_millis(700)),
            "still dialing"
        );
    }

    #[test]
    fn a_sender_that_backs_off_can_be_hurried() {
        let nobody = Trust::paired([key(&id())]);
        let rx = QuicReceiver::bind(&id(), nobody, Allow::Loopback, 0, WAIT).unwrap();
        let addr = rx.local_addr().unwrap();
        let tx = QuicSender::connect(&id(), Trust::Any, addr).unwrap();
        // Refused at 0, 0.5 and 1.5 s; the next attempt would be at 3.5 s.
        std::thread::sleep(Duration::from_millis(2000));
        drop(rx);
        let _rx =
            QuicReceiver::bind(&id(), Trust::Any, Allow::Loopback, addr.port(), WAIT).unwrap();
        tx.redial();
        assert!(
            tx.wait_connected(Duration::from_millis(700)),
            "still waiting"
        );
    }

    #[test]
    fn a_dead_connection_is_replaced_on_request() {
        let (mut tx, mut rx) = pair();
        tx.send(&Msg::ReleaseAll).unwrap();
        next(&mut rx);
        tx.reconnect();
        let end = Instant::now() + WAIT;
        while tx.is_connected() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(tx.wait_connected(Duration::from_secs(1)));
        tx.send(&Msg::ReleaseAll).unwrap();
        assert!(matches!(
            next(&mut rx),
            Incoming::Msg {
                new_session: true,
                ..
            }
        ));
    }

    #[test]
    fn sending_without_a_peer_fails_at_once() {
        let mut tx = QuicSender::connect(&id(), Trust::Any, (LOCAL, 9).into()).unwrap();
        let err = tx.send(&Msg::ReleaseAll).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotConnected);
    }

    #[test]
    fn other_addresses_are_rejected() {
        let allowed = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
        let mut rx = QuicReceiver::bind(
            &id(),
            Trust::Any,
            Allow::Ip(allowed),
            0,
            Duration::from_millis(300),
        )
        .unwrap();
        let port = rx.local_addr().unwrap().port();
        let tx = QuicSender::connect(&id(), Trust::Any, (LOCAL, port).into()).unwrap();
        assert_eq!(next(&mut rx), Incoming::Rejected(LOCAL));
        assert!(!tx.is_connected());
    }

    #[test]
    fn paired_devices_connect() {
        let (mac, pc) = (id(), id());
        let rx =
            QuicReceiver::bind(&pc, Trust::paired([key(&mac)]), Allow::Ip(LOCAL), 0, WAIT).unwrap();
        let tx = QuicSender::connect(&mac, Trust::paired([key(&pc)]), rx.local_addr().unwrap());
        assert!(tx.unwrap().wait_connected(WAIT));
    }

    #[test]
    fn an_unpaired_device_is_refused_on_both_ends() {
        let (mac, pc, stranger) = (id(), id(), id());
        // The receiver does not know the sender.
        let rx =
            QuicReceiver::bind(&pc, Trust::paired([key(&mac)]), Allow::Ip(LOCAL), 0, WAIT).unwrap();
        let tx = QuicSender::connect(&stranger, Trust::Any, rx.local_addr().unwrap()).unwrap();
        assert!(!tx.wait_connected(Duration::from_secs(1)));
        // The sender does not know the receiver.
        let rx = QuicReceiver::bind(&stranger, Trust::Any, Allow::Ip(LOCAL), 0, WAIT).unwrap();
        let tx = QuicSender::connect(&mac, Trust::paired([key(&pc)]), rx.local_addr().unwrap());
        assert!(!tx.unwrap().wait_connected(Duration::from_secs(1)));
    }

    fn key(identity: &Identity) -> PeerKey {
        PeerKey(identity.public_key().try_into().unwrap())
    }

    #[test]
    fn a_resolver_is_asked_again_after_the_connection_is_lost() {
        let rx = QuicReceiver::bind(&id(), Trust::Any, Allow::Loopback, 0, WAIT).unwrap();
        // Unknown at first, then known, as with mDNS; later the peer moves.
        let known = Arc::new(Mutex::new(None));
        let k = known.clone();
        let resolve = Box::new(move || *k.lock().unwrap());
        let mut tx = QuicSender::connect_with(&id(), Trust::Any, resolve).unwrap();
        assert!(!tx.wait_connected(Duration::from_millis(700)));
        *known.lock().unwrap() = Some(rx.local_addr().unwrap());
        assert!(tx.wait_connected(WAIT));
        assert_eq!(tx.remote(), rx.local_addr().ok());

        drop(rx);
        let moved = QuicReceiver::bind(&id(), Trust::Any, Allow::Loopback, 0, WAIT).unwrap();
        *known.lock().unwrap() = Some(moved.local_addr().unwrap());
        let end = Instant::now() + WAIT;
        while tx.remote() != moved.local_addr().ok() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            tx.remote(),
            moved.local_addr().ok(),
            "did not follow the move"
        );
        tx.send(&Msg::ReleaseAll).unwrap();
    }

    #[test]
    fn any_address_lets_a_paired_peer_in() {
        let (mac, pc) = (id(), id());
        let rx = QuicReceiver::bind(&pc, Trust::paired([key(&mac)]), Allow::AnyAddress, 0, WAIT)
            .unwrap();
        let port = rx.local_addr().unwrap().port();
        let tx = QuicSender::connect(&mac, Trust::paired([key(&pc)]), (LOCAL, port).into());
        assert!(tx.unwrap().wait_connected(WAIT));
    }

    #[test]
    fn late_motion_is_dropped_across_wraparound() {
        let motion = |seq| Msg::Motion { seq, dx: 1, dy: 1 };
        let mut late = Late::default();
        assert!(late.is_fresh(&motion(65535)));
        assert!(late.is_fresh(&motion(0)));
        assert!(!late.is_fresh(&motion(65534)));
        assert!(!late.is_fresh(&motion(0)));
        assert!(late.is_fresh(&Msg::Ping { t: 1 }));
    }

    proptest::proptest! {
        #[test]
        fn decode_never_panics(bytes in proptest::collection::vec(0u8..=255, 0..64)) {
            let _ = decode(&bytes);
        }
    }
}
