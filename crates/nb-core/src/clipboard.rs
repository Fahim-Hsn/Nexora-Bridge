//! Clipboard sync. The clipboard follows control: when control moves to the other computer,
//! the one it leaves sends its clipboard, if that has changed since the last time. Until then
//! copying costs nothing. Text goes first; an image is sent only when there is no text.
//!
//! All of it runs on one thread, because the clipboard can be slow: another program may have
//! it open. Contents are never logged, only their size.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crossbeam_channel::{bounded, never, select, Receiver};
use nb_net::{Clip, ClipEvent, ClipLink};
use nb_platform::{Clipboard, Result};

use crate::Link;

/// Control moves are rare; more waiting than this means the clipboard hangs.
const QUEUE: usize = 8;
/// What `clipboard.get` remembers, newest first.
const RECENT: usize = 20;

/// One content that crossed: what kind, how large and when, never what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crossed {
    pub sent: bool,
    pub kind: &'static str,
    pub bytes: usize,
    /// Unix time in milliseconds.
    pub t_ms: u64,
}

/// What the UI sees of the sync, and its pause. Written by the clipboard thread only.
#[derive(Debug, Default)]
pub struct Activity {
    paused: AtomicBool,
    recent: Mutex<VecDeque<Crossed>>,
    /// How many have crossed since the daemon started.
    count: AtomicU64,
}

impl Activity {
    /// Nothing is sent or taken over while paused; the newest copy goes at the next move
    /// after resuming. Not saved: a restart resumes.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    /// Newest first.
    pub fn recent(&self) -> Vec<Crossed> {
        self.recent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Those that crossed after `count` was `seen`, oldest first.
    pub fn since(&self, seen: u64) -> Vec<Crossed> {
        let new = self.count().saturating_sub(seen) as usize;
        let mut items: Vec<Crossed> = self.recent().into_iter().take(new).collect();
        items.reverse();
        items
    }

    /// Called by the sync for each content that crossed.
    pub fn record(&self, sent: bool, clip: &Clip) {
        let t_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let item = Crossed {
            sent,
            kind: kind(clip),
            bytes: clip.len(),
            t_ms,
        };
        let mut recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        recent.push_front(item);
        recent.truncate(RECENT);
        // Counted under the lock, so `since` never sees the count ahead of the list.
        self.count.fetch_add(1, Ordering::Relaxed);
    }
}

/// Control has left this computer: its clipboard is wanted on the other side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaving {
    /// It went out to the peer, over the outgoing session.
    ToPeer,
    /// It went back to the peer, over the incoming session.
    BackToPeer,
}

/// Sync until the daemon ends. `outgoing` and `incoming` are the sessions this daemon has.
/// Contents above `limit` bytes are not synced; 0 turns the sync off. `Link::clip_limit` changes
/// the limit later.
pub fn start(
    clipboard: Box<dyn Clipboard>,
    link: &Link,
    outgoing: Option<ClipLink>,
    incoming: Option<ClipLink>,
    limit: usize,
) -> io::Result<()> {
    let (tx, leaving) = bounded(QUEUE);
    let (limit_tx, limits) = bounded(QUEUE);
    for net in outgoing.iter().chain(&incoming) {
        net.accept(limit);
    }
    let sync = Sync {
        // What was copied before the daemon started is not synced.
        synced: clipboard.change_count(),
        started: 0,
        clipboard,
        limit,
        activity: link.clip.clone(),
    };
    std::thread::Builder::new()
        .name("clipboard".into())
        .spawn(move || sync.run(&leaving, &limits, outgoing.as_ref(), incoming.as_ref()))?;
    let _ = link.clipboard.set(tx);
    let _ = link.clip_limit.set(limit_tx);
    Ok(())
}

struct Sync {
    clipboard: Box<dyn Clipboard>,
    /// The change count of the content that both sides have.
    synced: u64,
    /// The change count when the peer started to send.
    started: u64,
    limit: usize,
    activity: Arc<Activity>,
}

impl Sync {
    fn run(
        mut self,
        leaving: &Receiver<Leaving>,
        limits: &Receiver<usize>,
        outgoing: Option<&ClipLink>,
        incoming: Option<&ClipLink>,
    ) {
        let never = never();
        let out_events = outgoing.map_or(&never, |l| &l.events);
        let in_events = incoming.map_or(&never, |l| &l.events);
        loop {
            // An error means that the daemon is stopping.
            let result = select! {
                recv(leaving) -> way => match way {
                    Ok(way) => {
                        let net = match way {
                            Leaving::ToPeer => outgoing,
                            Leaving::BackToPeer => incoming,
                        };
                        self.send(|clip| net.is_some_and(|net| net.send(clip)))
                    }
                    Err(_) => return,
                },
                recv(limits) -> limit => match limit {
                    Ok(limit) => {
                        self.limit = limit;
                        for net in outgoing.iter().chain(&incoming) {
                            net.accept(limit);
                        }
                        Ok(())
                    }
                    Err(_) => return,
                },
                recv(out_events) -> event => match event {
                    Ok(event) => self.event(event),
                    Err(_) => return,
                },
                recv(in_events) -> event => match event {
                    Ok(event) => self.event(event),
                    Err(_) => return,
                },
            };
            if let Err(e) = result {
                tracing::warn!("clipboard: {e}");
            }
        }
    }

    fn send(&mut self, send: impl FnOnce(Clip) -> bool) -> Result<()> {
        let count = self.clipboard.change_count();
        if count == self.synced || self.limit == 0 || self.activity.is_paused() {
            return Ok(());
        }
        let clip = match self.clipboard.read_text()? {
            Some(text) => Clip::Text(text),
            None => match self.clipboard.read_png()? {
                Some(png) => Clip::Png(png),
                None => {
                    // Nothing we sync, or secret. Looking again would give the same answer.
                    tracing::info!(
                        "the new clipboard holds no text or image we sync, or is private"
                    );
                    self.synced = count;
                    return Ok(());
                }
            },
        };
        let (bytes, kind) = (clip.len(), kind(&clip));
        if bytes > self.limit {
            tracing::warn!(
                bytes,
                kind,
                limit = self.limit,
                "the clipboard is too large to sync"
            );
            self.synced = count;
        } else {
            let copy = clip.clone();
            if send(clip) {
                tracing::info!(bytes, kind, "clipboard sent");
                self.activity.record(true, &copy);
                self.synced = count;
            }
        }
        Ok(())
    }

    fn event(&mut self, event: ClipEvent) -> Result<()> {
        match event {
            ClipEvent::Started => self.started = self.clipboard.change_count(),
            ClipEvent::Received(clip) => {
                if self.activity.is_paused() {
                    tracing::info!(
                        "the clipboard sync is paused; the peer's clipboard was not taken"
                    );
                    return Ok(());
                }
                // A large content takes a while. What the user copied meanwhile is newer.
                if self.clipboard.change_count() != self.started {
                    tracing::info!("the peer's clipboard came too late; kept this one");
                    return Ok(());
                }
                match &clip {
                    Clip::Text(text) => self.clipboard.write_text(text)?,
                    Clip::Png(png) => self.clipboard.write_png(png)?,
                }
                // Our own write must not go back to the peer.
                self.synced = self.clipboard.change_count();
                tracing::info!(bytes = clip.len(), kind = kind(&clip), "clipboard received");
                self.activity.record(false, &clip);
            }
            // Send it again the next time.
            ClipEvent::Failed => self.synced = self.clipboard.change_count().wrapping_sub(1),
        }
        Ok(())
    }
}

/// For the log: what kind of content, never what it says.
fn kind(clip: &Clip) -> &'static str {
    match clip {
        Clip::Text(_) => "text",
        Clip::Png(_) => "image",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<(u64, Option<Clip>)>>);

    impl Fake {
        fn put(&self, clip: Option<Clip>) {
            let mut c = self.0.lock().unwrap();
            c.0 += 1;
            c.1 = clip;
        }
        fn copy(&self, text: Option<&str>) {
            self.put(text.map(|t| Clip::Text(t.into())));
        }
        fn clip(&self) -> Option<Clip> {
            self.0.lock().unwrap().1.clone()
        }
        fn text(&self) -> Option<String> {
            match self.clip() {
                Some(Clip::Text(text)) => Some(text),
                _ => None,
            }
        }
    }

    impl Clipboard for Fake {
        fn change_count(&self) -> u64 {
            self.0.lock().unwrap().0
        }
        fn read_text(&mut self) -> Result<Option<String>> {
            Ok(self.text())
        }
        fn write_text(&mut self, text: &str) -> Result<()> {
            self.copy(Some(text));
            Ok(())
        }
        fn read_png(&mut self) -> Result<Option<Vec<u8>>> {
            Ok(match self.clip() {
                Some(Clip::Png(png)) => Some(png),
                _ => None,
            })
        }
        fn write_png(&mut self, png: &[u8]) -> Result<()> {
            self.put(Some(Clip::Png(png.to_vec())));
            Ok(())
        }
    }

    fn sync() -> (Fake, Sync) {
        let fake = Fake::default();
        let sync = Sync {
            clipboard: Box::new(fake.clone()),
            synced: 0,
            started: 0,
            limit: 10,
            activity: Arc::default(),
        };
        (fake, sync)
    }

    /// What is sent when control leaves now.
    fn leave(sync: &mut Sync) -> Option<String> {
        match leave_clip(sync) {
            Some(Clip::Text(text)) => Some(text),
            other => other.map(|clip| panic!("not text: {clip:?}")),
        }
    }

    fn leave_clip(sync: &mut Sync) -> Option<Clip> {
        let mut sent = None;
        sync.send(|clip| {
            sent = Some(clip);
            true
        })
        .unwrap();
        sent
    }

    #[test]
    fn a_copy_is_sent_once() {
        let (fake, mut sync) = sync();
        assert_eq!(leave(&mut sync), None);
        fake.copy(Some("one"));
        assert_eq!(leave(&mut sync).as_deref(), Some("one"));
        assert_eq!(leave(&mut sync), None);
    }

    #[test]
    fn secrets_and_large_texts_stay_here() {
        let (fake, mut sync) = sync();
        fake.copy(None);
        assert_eq!(leave(&mut sync), None);
        fake.copy(Some("0123456789+"));
        assert_eq!(leave(&mut sync), None);
        fake.copy(Some("0123456789"));
        assert!(leave(&mut sync).is_some());
    }

    #[test]
    fn what_did_not_arrive_is_sent_again() {
        let (fake, mut sync) = sync();
        fake.copy(Some("one"));
        sync.send(|_| false).unwrap();
        assert!(leave(&mut sync).is_some());
        sync.event(ClipEvent::Failed).unwrap();
        assert!(leave(&mut sync).is_some());
        assert!(leave(&mut sync).is_none());
    }

    #[test]
    fn a_received_text_is_not_sent_back() {
        let (fake, mut sync) = sync();
        sync.event(ClipEvent::Started).unwrap();
        sync.event(ClipEvent::Received(Clip::Text("theirs".into())))
            .unwrap();
        assert_eq!(fake.text().as_deref(), Some("theirs"));
        assert_eq!(leave(&mut sync), None);
    }

    #[test]
    fn a_newer_copy_is_not_overwritten() {
        let (fake, mut sync) = sync();
        sync.event(ClipEvent::Started).unwrap();
        fake.copy(Some("mine"));
        sync.event(ClipEvent::Received(Clip::Text("theirs".into())))
            .unwrap();
        assert_eq!(fake.text().as_deref(), Some("mine"));
        assert_eq!(leave(&mut sync).as_deref(), Some("mine"));
    }

    #[test]
    fn a_pause_holds_everything_and_the_newest_goes_after() {
        let (fake, mut sync) = sync();
        sync.activity.set_paused(true);
        fake.copy(Some("one"));
        assert_eq!(leave(&mut sync), None);
        sync.event(ClipEvent::Started).unwrap();
        sync.event(ClipEvent::Received(Clip::Text("theirs".into())))
            .unwrap();
        assert_eq!(
            fake.text().as_deref(),
            Some("one"),
            "not taken while paused"
        );
        fake.copy(Some("two"));
        sync.activity.set_paused(false);
        assert_eq!(leave(&mut sync).as_deref(), Some("two"));
        assert_eq!(sync.activity.count(), 1);
    }

    #[test]
    fn what_crossed_is_remembered_without_content() {
        let (fake, mut sync) = sync();
        fake.copy(Some("abc"));
        leave(&mut sync);
        sync.event(ClipEvent::Started).unwrap();
        sync.event(ClipEvent::Received(Clip::Png(b"png".to_vec())))
            .unwrap();
        let recent = sync.activity.recent();
        assert_eq!(
            (recent[0].sent, recent[0].kind, recent[0].bytes),
            (false, "image", 3)
        );
        assert_eq!(
            (recent[1].sent, recent[1].kind, recent[1].bytes),
            (true, "text", 3)
        );
        assert_eq!(sync.activity.since(1).len(), 1);
        assert!(!sync.activity.since(1)[0].sent);
        for _ in 0..RECENT {
            fake.copy(Some("x"));
            leave(&mut sync);
        }
        assert_eq!(sync.activity.recent().len(), RECENT);
    }

    #[test]
    fn images_go_both_ways_within_the_limit() {
        let (fake, mut sync) = sync();
        fake.put(Some(Clip::Png(b"small".to_vec())));
        assert_eq!(leave_clip(&mut sync), Some(Clip::Png(b"small".to_vec())));
        fake.put(Some(Clip::Png(b"far too large".to_vec())));
        assert_eq!(leave_clip(&mut sync), None);

        sync.event(ClipEvent::Started).unwrap();
        sync.event(ClipEvent::Received(Clip::Png(b"theirs".to_vec())))
            .unwrap();
        assert_eq!(fake.clip(), Some(Clip::Png(b"theirs".to_vec())));
        assert_eq!(leave_clip(&mut sync), None, "not sent back");
    }
}
