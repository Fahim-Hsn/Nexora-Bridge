//! Platform traits. Each OS implements them in its own crate
//! (`nb-platform-win`, `nb-platform-mac`). See docs/ARCHITECTURE.md, "Platform layer".

mod keyset;
mod outbox;

use crossbeam_channel::Sender;
pub use keyset::KeySet;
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
    /// [`ScreenInfo::cursor_pos`] this includes the event injected last. `None` before the
    /// first mouse event, or if the injector does not track it.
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
