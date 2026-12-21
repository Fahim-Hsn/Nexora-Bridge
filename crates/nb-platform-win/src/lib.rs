//! Windows platform layer. Compiles to an empty crate on other OSes.
#![cfg(windows)]

mod capture;
mod outbox;
mod screens;

pub use capture::WinCapture;
pub use screens::WinScreens;
