//! Settings that change while the daemon runs: from the UI, or because the user edited
//! config.toml. Everything but the port takes effect at once.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use crate::config::{Config, FILE};
use crate::Link;

/// How often to look at config.toml.
const LOOK: Duration = Duration::from_secs(1);

/// A new value for a thread on the input path. Looking costs one atomic load; only after a
/// change by the user is there a lock to take, and that thread never waits for it.
#[derive(Debug)]
pub struct Mailbox<T> {
    full: AtomicBool,
    value: Mutex<Option<T>>,
}

impl<T> Default for Mailbox<T> {
    fn default() -> Self {
        Self {
            full: AtomicBool::new(false),
            value: Mutex::new(None),
        }
    }
}

impl<T> Mailbox<T> {
    /// Replaces a value that was not taken yet.
    pub fn put(&self, value: T) {
        let mut slot = self.value.lock().unwrap_or_else(PoisonError::into_inner);
        *slot = Some(value);
        self.full.store(true, Ordering::Release);
    }

    pub fn is_full(&self) -> bool {
        self.full.load(Ordering::Acquire)
    }

    /// `None` if there is nothing new, or if it is being put there right now.
    pub fn take(&self) -> Option<T> {
        if !self.is_full() {
            return None;
        }
        let mut slot = self.value.try_lock().ok()?;
        self.full.store(false, Ordering::Release);
        slot.take()
    }
}

/// Hand what differs between two configurations to the parts that use it.
pub fn apply(link: &Link, old: &Config, new: &Config) {
    if new.return_hotkeys != old.return_hotkeys {
        link.hotkeys.put(new.return_hotkeys.clone());
    }
    if new.remap != old.remap {
        link.remap.put(new.remap.clone());
    }
    if new.clipboard_limit != old.clipboard_limit {
        if let Some(limits) = link.clip_limit.get() {
            let _ = limits.try_send(new.clipboard_limit);
        }
    }
}

/// Watches config.toml for edits by hand.
pub struct Watch {
    /// What the UI sees and changes too.
    config: Arc<Mutex<Config>>,
    /// Time and size of the file at the last look; `None`: no file.
    seen: Option<(SystemTime, u64)>,
    /// The port in the file at the last look. The daemon may run on another one (`--port`).
    file_port: Option<u16>,
}

impl Watch {
    pub fn new(config: Arc<Mutex<Config>>) -> Self {
        Self {
            config,
            seen: None,
            file_port: None,
        }
    }

    /// Look at the file in `dir` once, and apply it if it has changed. A file with a mistake
    /// changes nothing.
    pub fn look(&mut self, dir: &Path, link: &Link) {
        let path = dir.join(FILE);
        let stamp = std::fs::metadata(&path)
            .ok()
            .and_then(|m| Some((m.modified().ok()?, m.len())));
        if stamp == self.seen {
            return;
        }
        self.seen = stamp;
        let mut new = match Config::load_from(&path) {
            Ok(config) => config,
            Err(e) => {
                tracing::error!("the settings stay as they are: {e:#}");
                return;
            }
        };
        let mut config = self.config.lock().unwrap_or_else(PoisonError::into_inner);
        let port = new.port;
        if self.file_port.replace(port).is_none_or(|p| p == port) {
            new.port = config.port;
        } else if port != config.port {
            tracing::warn!(port, "the new port is used after a restart");
        }
        if *config != new {
            apply(link, &config, &new);
            *config = new;
            tracing::info!("config.toml has changed; the new settings are in use");
        }
    }

    /// Look at the file until the daemon ends. On a thread of its own: disk I/O stays off the
    /// input path.
    pub fn start(mut self, dir: std::path::PathBuf, link: Arc<Link>) -> std::io::Result<()> {
        std::thread::Builder::new()
            .name("config-watch".into())
            .spawn(move || loop {
                std::thread::sleep(LOOK);
                self.look(&dir, &link);
            })
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Layout;

    #[test]
    fn a_mailbox_gives_each_value_once_and_only_the_newest() {
        let mailbox = Mailbox::default();
        assert_eq!(mailbox.take(), None);
        mailbox.put(1);
        mailbox.put(2);
        assert_eq!(mailbox.take(), Some(2));
        assert_eq!(mailbox.take(), None);
    }

    #[test]
    fn an_edited_file_takes_effect_and_a_mistake_does_not() {
        let dir = std::env::temp_dir().join(format!("nb-reload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(FILE);
        let link = Link::new(Layout::default());
        // Started with `--port 5000`.
        let config = Arc::new(Mutex::new(Config {
            port: 5000,
            ..Config::default()
        }));
        let mut watch = Watch::new(config.clone());
        let write = |text: &str| std::fs::write(&file, text).unwrap();

        write("");
        watch.look(&dir, &link);
        assert_eq!(config.lock().unwrap().port, 5000);
        assert!(!link.hotkeys.is_full() && !link.remap.is_full());

        write("return_hotkeys = [\"Ctrl+F12\"]\n[remap]\n");
        watch.look(&dir, &link);
        let now = config.lock().unwrap().clone();
        assert_eq!(now.port, 5000);
        assert_eq!(link.hotkeys.take(), Some(now.return_hotkeys.clone()));
        assert_eq!(link.remap.take(), Some(now.remap.clone()));
        assert_eq!(now.settings().return_hotkeys, ["Ctrl+F12"]);

        write("return_hotkeys = []");
        watch.look(&dir, &link);
        assert_eq!(*config.lock().unwrap(), now);

        // Without the file the defaults count again.
        std::fs::remove_dir_all(&dir).unwrap();
        watch.look(&dir, &link);
        assert_eq!(
            link.hotkeys.take(),
            Some(Config::default().return_hotkeys.clone())
        );
    }
}
