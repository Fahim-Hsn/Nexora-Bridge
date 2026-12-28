//! Platform traits. Each OS implements them in its own crate
//! (`nb-platform-win`, `nb-platform-mac`). See docs/ARCHITECTURE.md, "Platform layer".

mod keyset;
mod kvm;
mod outbox;

use crossbeam_channel::Sender;
pub use keyset::KeySet;
pub use kvm::other_kvm;
pub use nb_protocol::Button;
pub use outbox::{Outbox, Sent};

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("permission missing: {0}")]
    PermissionMissing(&'static str),
    #[error("OS call failed: {0}")]
    Os(String),
    #[error("not supported on this platform")]
    Unsupported,
}

pub type Result<T> = std::result::Result<T, PlatformError>;

/// A raw input event from the capture thread.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RawEvent {
    /// Relative mouse delta.
    MouseDelta {
        dx: i32,
        dy: i32,
    },
    /// Absolute cursor position in virtual-desktop coordinates.
    MousePos {
        x: i32,
        y: i32,
    },
    Button {
        btn: Button,
        down: bool,
    },
    /// In 1/120 of a wheel notch. Positive `dy` turns the wheel away from the user (up),
    /// positive `dx` scrolls to the right.
    Scroll {
        dx: i32,
        dy: i32,
    },
    /// USB HID usage code.
    Key {
        hid: u16,
        down: bool,
    },
}

/// The computer goes to sleep or has woken up, or its lock screen comes or goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerEvent {
    Suspend,
    Resume,
    /// Only where a capture would keep the user from unlocking the screen. On Windows the lock
    /// screen has input of its own.
    ScreenLocked,
    ScreenUnlocked,
}

pub trait InputCapture: Send {
    /// Start the capture thread; events go to `tx`. The hook callback must never block.
    fn start(&mut self, tx: Sender<RawEvent>) -> Result<()>;
    /// `true` = swallow local events (remote mode).
    fn set_grab(&self, grab: bool);
    /// Put the local cursor somewhere, just before a grab ends.
    fn move_cursor(&self, _x: i32, _y: i32) {}
    fn stop(&mut self);
}

pub trait InputInjector: Send {
    fn key(&mut self, hid: u16, down: bool) -> Result<()>;
    fn mouse_move_rel(&mut self, dx: i32, dy: i32) -> Result<()>;
    fn mouse_move_abs(&mut self, x: i32, y: i32) -> Result<()>;
    fn button(&mut self, btn: Button, down: bool) -> Result<()>;
    /// Units and signs as in [`RawEvent::Scroll`].
    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()>;
    /// Where the injected cursor is now, always on a display. Unlike
    /// [`ScreenInfo::cursor_pos`] this includes the event injected last. `None` if the
    /// injector does not know it.
    fn cursor_pos(&self) -> Option<(i32, i32)> {
        None
    }
}

impl<T: InputInjector + ?Sized> InputInjector for Box<T> {
    fn key(&mut self, hid: u16, down: bool) -> Result<()> {
        (**self).key(hid, down)
    }
    fn mouse_move_rel(&mut self, dx: i32, dy: i32) -> Result<()> {
        (**self).mouse_move_rel(dx, dy)
    }
    fn mouse_move_abs(&mut self, x: i32, y: i32) -> Result<()> {
        (**self).mouse_move_abs(x, y)
    }
    fn button(&mut self, btn: Button, down: bool) -> Result<()> {
        (**self).button(btn, down)
    }
    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        (**self).scroll(dx, dy)
    }
    fn cursor_pos(&self) -> Option<(i32, i32)> {
        (**self).cursor_pos()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Display {
    pub id: u32,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// Physical pixels per logical point (2.0 on Retina).
    pub scale_milli: u32,
}

pub trait ScreenInfo {
    fn displays(&self) -> Vec<Display>;
    fn cursor_pos(&self) -> (i32, i32);
}

/// The clipboard. Text uses LF line ends on this side of the trait.
pub trait Clipboard: Send {
    /// Changes whenever the content does, also after our own writes. Cheap.
    fn change_count(&self) -> u64;
    /// `None` if there is no text, or if the program that copied it asks for it to be left
    /// alone, as password managers do.
    fn read_text(&mut self) -> Result<Option<String>>;
    fn write_text(&mut self, text: &str) -> Result<()>;
    /// The copied image as PNG bytes, whatever format the OS keeps it in. `None` as for
    /// [`Clipboard::read_text`], and also when there is no image. Callers ask for text first.
    fn read_png(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
    /// Replaces the content with the image, in the OS's own image formats.
    fn write_png(&mut self, png: &[u8]) -> Result<()> {
        let _ = png;
        Err(PlatformError::Unsupported)
    }
}

/// Windows line ends to LF.
pub fn to_lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// LF to Windows line ends. Those that are already there stay.
pub fn to_crlf(text: &str) -> String {
    to_lf(text).replace('\n', "\r\n")
}

/// Keeps small secrets, such as the device's private key, where only this user can read them.
pub trait SecretStore: Send {
    /// `None` if nothing is stored under `name`.
    fn load(&self, name: &str) -> Result<Option<Vec<u8>>>;
    /// Replaces what was stored under `name`.
    fn save(&self, name: &str, secret: &[u8]) -> Result<()>;
    /// Nothing stored is not an error.
    fn delete(&self, name: &str) -> Result<()>;
}

/// Can `name` be used with a [`SecretStore`]? 1 to 64 ASCII letters, digits, `-` or `_`, so
/// that it is safe as a file name and as a Keychain account.
pub fn is_secret_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_ends_survive_the_round_trip() {
        assert_eq!(to_lf("a\r\nআমি\r\n\r\nb"), "a\nআমি\n\nb");
        assert_eq!(to_crlf("a\nআমি\n\nb"), "a\r\nআমি\r\n\r\nb");
        assert_eq!(to_crlf("a\r\nb\n"), "a\r\nb\r\n");
        assert_eq!(to_lf(&to_crlf("\n\n")), "\n\n");
    }

    #[test]
    fn secret_names_are_safe_file_names() {
        for good in ["device-key", "a", "peer_01", &"x".repeat(64)] {
            assert!(is_secret_name(good), "{good:?}");
        }
        for bad in [
            "",
            "../key",
            "a/b",
            "a\\b",
            "key.dpapi",
            "schlüssel",
            "a b",
            &"x".repeat(65),
        ] {
            assert!(!is_secret_name(bad), "{bad:?}");
        }
    }
}
