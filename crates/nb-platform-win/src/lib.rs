//! Windows platform layer. Compiles to an empty crate on other OSes.
#![cfg(windows)]

mod capture;
mod injector;
mod screens;

pub use capture::WinCapture;
pub use injector::WinInjector;
pub use screens::WinScreens;
