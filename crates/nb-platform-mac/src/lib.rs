//! macOS platform layer. Compiles to an empty crate on other OSes.
#![cfg(target_os = "macos")]

mod capture;
mod clicks;
mod clipboard;
mod cursor;
mod injector;
mod keyboard;
mod lock;
mod power;
mod processes;
mod screens;
mod scroll;
mod secrets;

pub use capture::MacCapture;
pub use clipboard::MacClipboard;
pub use injector::MacInjector;
pub use power::MacPowerWatch;
pub use processes::process_names;
pub use screens::MacScreens;
pub use secrets::MacSecretStore;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> u8;
}

/// Has the user allowed this process (or the terminal that runs it) to control the
/// computer? Without it macOS silently ignores injected events.
pub fn accessibility_granted() -> bool {
    // SAFETY: takes no arguments, has no preconditions and only reads process state.
    unsafe { AXIsProcessTrusted() != 0 }
}
