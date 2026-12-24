//! Windows platform layer. Compiles to an empty crate on other OSes.
#![cfg(windows)]

mod capture;
mod injector;
mod screens;
mod secrets;

pub use capture::WinCapture;
pub use injector::WinInjector;
pub use screens::WinScreens;
pub use secrets::WinSecretStore;
