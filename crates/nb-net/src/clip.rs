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
/// Contents and events waiting. They are rare.
const QUEUE: usize = 8;

#[derive(Debug, PartialEq, Eq)]
pub enum ClipEvent {
    /// The peer has started to send something.
    Started,
    Text(String),
    /// What was sent last may not have arrived.
    Failed,
}

/// The clipboard side of a `QuicSender` or `QuicReceiver`.
pub struct ClipLink {
    out: Sender<String>,
    shared: Arc<Shared>,
    pub events: Receiver<ClipEvent>,
}

impl ClipLink {
    /// Hand over a text without waiting. `false`: there is no connection, or too much is
    /// waiting.
    pub fn send(&self, text: String) -> bool {
        let sent = self.shared.connected.load(Ordering::SeqCst) && self.out.try_send(text).is_ok();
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
    out: Receiver<String>,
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
            while let Ok(text) = self.out.try_recv() {
                let mut transfer = Transfer(&self.events, false);
                let mut stream = conn.open_uni().await.map_err(io::Error::other)?;
                // Keys and buttons go first.
                let _ = stream.set_priority(-1);
                let sent = async {
                    stream.write_all(&[TEXT]).await?;
                    stream.write_all(text.as_bytes()).await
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
                    if let Some(text) = parse(bytes) {
                        let _ = self.events.try_send(ClipEvent::Text(text));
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

fn parse(mut bytes: Vec<u8>) -> Option<String> {
    if bytes.first() != Some(&TEXT) {
        return None;
    }
    bytes.remove(0);
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_valid_text_is_accepted() {
        assert_eq!(parse(b"\x01hi".to_vec()).as_deref(), Some("hi"));
        assert_eq!(parse(b"\x01".to_vec()).as_deref(), Some(""));
        for bad in [&b""[..], b"\x02hi", b"\x01\xff"] {
            assert_eq!(parse(bad.to_vec()), None, "{bad:?}");
        }
    }
}
