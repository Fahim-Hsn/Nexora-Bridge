//! Clipboard contents on a QUIC connection: one unidirectional stream each, in either
//! direction, so that large ones never hold up the input. A content starts with a byte that
//! names its kind; a peer that does not know the kind ignores it.

use std::io::{self, ErrorKind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use crossbeam_channel::{bounded, Receiver, Sender};
use quinn::{Connection, ReadToEndError};
use tokio::sync::Notify;

/// UTF-8 with LF line ends.
const TEXT: u8 = 1;
/// One image, as a PNG file.
const PNG: u8 = 2;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
/// Contents and events waiting. They are rare.
const QUEUE: usize = 8;

/// One clipboard content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clip {
    Text(String),
    Png(Vec<u8>),
}

impl Clip {
    pub fn len(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Png(png) => png.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn kind(&self) -> u8 {
        match self {
            Self::Text(_) => TEXT,
            Self::Png(_) => PNG,
        }
    }

    fn bytes(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Png(png) => png,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ClipEvent {
    /// The peer has started to send something.
    Started,
    Received(Clip),
    /// What was sent last may not have arrived.
    Failed,
}

/// The clipboard side of a `QuicSender` or `QuicReceiver`.
pub struct ClipLink {
    out: Sender<Clip>,
    shared: Arc<Shared>,
    pub events: Receiver<ClipEvent>,
}

impl ClipLink {
    /// Hand over a content without waiting. `false`: there is no connection, or too much is
    /// waiting.
    pub fn send(&self, clip: Clip) -> bool {
        let sent = self.shared.connected.load(Ordering::SeqCst) && self.out.try_send(clip).is_ok();
        if sent {
            self.shared.wake.notify_one();
        }
        sent
    }

    /// Accept contents up to this many bytes. Nothing is accepted before this call.
    pub fn accept(&self, limit: usize) {
        self.shared.limit.store(limit, Ordering::SeqCst);
    }
}

struct Shared {
    connected: Arc<AtomicBool>,
    wake: Notify,
    limit: AtomicUsize,
}

/// The network thread's end.
#[derive(Clone)]
pub(crate) struct Clips {
    out: Receiver<Clip>,
    shared: Arc<Shared>,
    events: Sender<ClipEvent>,
}

pub(crate) fn link(connected: Arc<AtomicBool>) -> (ClipLink, Clips) {
    let (out_tx, out) = bounded(QUEUE);
    let (events_tx, events) = bounded(QUEUE);
    let shared = Arc::new(Shared {
        connected,
        wake: Notify::new(),
        limit: AtomicUsize::new(0),
    });
    let clips = Clips {
        out,
        shared: shared.clone(),
        events: events_tx,
    };
    let link = ClipLink {
        out: out_tx,
        shared,
        events,
    };
    (link, clips)
}

/// Reports a failure unless the transfer is done, also when the task is dropped halfway.
struct Transfer<'a>(&'a Sender<ClipEvent>, bool);

impl Drop for Transfer<'_> {
    fn drop(&mut self) {
        if !self.1 {
            let _ = self.0.try_send(ClipEvent::Failed);
        }
    }
}

impl Clips {
    /// Send and receive on this connection until it is lost.
    pub(crate) async fn run(&self, conn: &Connection) -> io::Result<()> {
        tokio::select! {
            r = self.send_all(conn) => r,
            r = self.receive_all(conn) => r,
        }
    }

    async fn send_all(&self, conn: &Connection) -> io::Result<()> {
        loop {
            while let Ok(clip) = self.out.try_recv() {
                let mut transfer = Transfer(&self.events, false);
                let mut stream = conn.open_uni().await.map_err(io::Error::other)?;
                // Keys and buttons go first.
                let _ = stream.set_priority(-1);
                let sent = async {
                    stream.write_all(&[clip.kind()]).await?;
                    stream.write_all(clip.bytes()).await
                };
                // The peer may refuse one content, for example because of its size. Sending
                // it again would not help.
                if let Err(quinn::WriteError::ConnectionLost(e)) = sent.await {
                    return Err(io::Error::other(e));
                }
                let _ = stream.finish();
                // Until everything has arrived.
                if stream.stopped().await.is_err() {
                    return Err(ErrorKind::ConnectionReset.into());
                }
                transfer.1 = true;
            }
            self.shared.wake.notified().await;
        }
    }

    async fn receive_all(&self, conn: &Connection) -> io::Result<()> {
        loop {
            let mut stream = conn.accept_uni().await.map_err(io::Error::other)?;
            let limit = self.shared.limit.load(Ordering::SeqCst);
            if limit == 0 {
                continue; // Dropping the stream tells the peer to stop.
            }
            let _ = self.events.try_send(ClipEvent::Started);
            match stream.read_to_end(limit.saturating_add(1)).await {
                Ok(bytes) => {
                    if let Some(clip) = parse(bytes) {
                        let _ = self.events.try_send(ClipEvent::Received(clip));
                    }
                }
                Err(ReadToEndError::TooLong) => {
                    tracing::warn!(limit, "the peer's clipboard is too large; not taken over");
                }
                Err(ReadToEndError::Read(quinn::ReadError::ConnectionLost(e))) => {
                    return Err(io::Error::other(e));
                }
                Err(ReadToEndError::Read(_)) => {}
            }
        }
    }
}

/// `None` for a kind this build does not know, or a content that is not what its kind says.
fn parse(mut bytes: Vec<u8>) -> Option<Clip> {
    let kind = *bytes.first()?;
    bytes.remove(0);
    match kind {
        TEXT => String::from_utf8(bytes).ok().map(Clip::Text),
        PNG if bytes.starts_with(PNG_SIGNATURE) => Some(Clip::Png(bytes)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_valid_contents_are_accepted() {
        assert_eq!(parse(b"\x01hi".to_vec()), Some(Clip::Text("hi".into())));
        assert_eq!(parse(b"\x01".to_vec()), Some(Clip::Text(String::new())));
        let png = b"\x02\x89PNG\r\n\x1a\nrest";
        assert_eq!(parse(png.to_vec()), Some(Clip::Png(png[1..].to_vec())));
        for bad in [&b""[..], b"\x02hi", b"\x01\xff", b"\x03\x89PNG\r\n\x1a\n"] {
            assert_eq!(parse(bad.to_vec()), None, "{bad:?}");
        }
    }
}
