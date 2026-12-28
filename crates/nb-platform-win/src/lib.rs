//! Windows platform layer. Compiles to an empty crate on other OSes.
#![cfg(windows)]

mod blank;
mod capture;
mod clipboard;
mod dib;
mod injector;
mod network;
mod power;
mod processes;
mod screens;
mod secrets;
mod user;

pub use capture::WinCapture;
pub use clipboard::WinClipboard;
pub use injector::WinInjector;
pub use network::on_public_network;
pub use power::WinPowerWatch;
pub use processes::running_programs;
pub use screens::WinScreens;
pub use secrets::WinSecretStore;
pub use user::user_sid;
