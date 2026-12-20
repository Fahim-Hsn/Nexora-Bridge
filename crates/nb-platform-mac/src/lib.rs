//! macOS platform layer. Compiles to an empty crate on other OSes.
//! TODO(v0.1): CGEventPost injection (mouse move, buttons, click state for double-click).
#![cfg(target_os = "macos")]
