//! Picks the platform crate for this OS.

use nb_platform::{
    Clipboard, Display, InputCapture, InputInjector, Result, ScreenInfo, SecretStore,
};

pub const INJECT_HELP: &str = "cannot control this computer. On macOS, allow the app that \
    runs the daemon (Terminal, VS Code...) in System Settings > Privacy & Security > \
    Accessibility, then start it again";

pub const CAPTURE_HELP: &str = "cannot capture input on this computer. On macOS it needs the \
    Accessibility permission, see --listen";

#[cfg(target_os = "macos")]
pub fn injector() -> Result<Box<dyn InputInjector>> {
    Ok(Box::new(nb_platform_mac::MacInjector::new()?))
}

#[cfg(windows)]
pub fn injector() -> Result<Box<dyn InputInjector>> {
    Ok(Box::new(nb_platform_win::WinInjector::new()))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn injector() -> Result<Box<dyn InputInjector>> {
    Err(nb_platform::PlatformError::Unsupported)
}

#[cfg(windows)]
pub fn capture() -> Result<Box<dyn InputCapture>> {
    Ok(Box::new(nb_platform_win::WinCapture::new()))
}

#[cfg(target_os = "macos")]
pub fn capture() -> Result<Box<dyn InputCapture>> {
    Ok(Box::new(nb_platform_mac::MacCapture::new()))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn capture() -> Result<Box<dyn InputCapture>> {
    Err(nb_platform::PlatformError::Unsupported)
}

/// Where the device key is kept: the Keychain on macOS, DPAPI files on Windows.
#[cfg(target_os = "macos")]
pub fn secret_store() -> Result<Box<dyn SecretStore>> {
    Ok(Box::new(nb_platform_mac::MacSecretStore::new()))
}

#[cfg(windows)]
pub fn secret_store() -> Result<Box<dyn SecretStore>> {
    Ok(Box::new(nb_platform_win::WinSecretStore::in_app_data()?))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn secret_store() -> Result<Box<dyn SecretStore>> {
    Err(nb_platform::PlatformError::Unsupported)
}

/// Tell `callback` about sleep and wake-up until the returned guard is dropped.
#[cfg(windows)]
pub fn watch_power(
    callback: Box<dyn Fn(nb_platform::PowerEvent) + Send + Sync>,
) -> Result<Box<dyn std::any::Any>> {
    Ok(Box::new(nb_platform_win::WinPowerWatch::start(callback)?))
}

#[cfg(target_os = "macos")]
pub fn watch_power(
    callback: Box<dyn Fn(nb_platform::PowerEvent) + Send + Sync>,
) -> Result<Box<dyn std::any::Any>> {
    Ok(Box::new(nb_platform_mac::MacPowerWatch::start(callback)?))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn watch_power(
    _callback: Box<dyn Fn(nb_platform::PowerEvent) + Send + Sync>,
) -> Result<Box<dyn std::any::Any>> {
    Err(nb_platform::PlatformError::Unsupported)
}

#[cfg(windows)]
pub fn clipboard() -> Result<Box<dyn Clipboard>> {
    Ok(Box::new(nb_platform_win::WinClipboard::new()))
}

#[cfg(target_os = "macos")]
pub fn clipboard() -> Result<Box<dyn Clipboard>> {
    Ok(Box::new(nb_platform_mac::MacClipboard::new()))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn clipboard() -> Result<Box<dyn Clipboard>> {
    Err(nb_platform::PlatformError::Unsupported)
}

/// Other mouse and keyboard sharing programs that run now. `None`: this computer cannot tell.
pub fn other_kvm() -> Option<Vec<&'static str>> {
    running_programs().ok().map(nb_platform::other_kvm)
}

/// Whether the firewall treats a connected network as public. Only Windows tells networks apart.
pub fn public_network() -> bool {
    #[cfg(windows)]
    return nb_platform_win::on_public_network()
        .inspect_err(|e| tracing::warn!("the kind of network is not known: {e}"))
        .unwrap_or(false);
    #[cfg(not(windows))]
    false
}

#[cfg(windows)]
fn running_programs() -> Result<Vec<String>> {
    nb_platform_win::running_programs()
}

#[cfg(target_os = "macos")]
fn running_programs() -> Result<Vec<String>> {
    Ok(nb_platform_mac::process_names())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn running_programs() -> Result<Vec<String>> {
    Err(nb_platform::PlatformError::Unsupported)
}

/// Screens of this machine.
pub struct Screens;

impl ScreenInfo for Screens {
    #[cfg(target_os = "macos")]
    fn displays(&self) -> Vec<Display> {
        nb_platform_mac::MacScreens.displays()
    }
    #[cfg(target_os = "macos")]
    fn cursor_pos(&self) -> (i32, i32) {
        nb_platform_mac::MacScreens.cursor_pos()
    }

    #[cfg(windows)]
    fn displays(&self) -> Vec<Display> {
        nb_platform_win::WinScreens.displays()
    }
    #[cfg(windows)]
    fn cursor_pos(&self) -> (i32, i32) {
        nb_platform_win::WinScreens.cursor_pos()
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    fn displays(&self) -> Vec<Display> {
        Vec::new()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    fn cursor_pos(&self) -> (i32, i32) {
        (0, 0)
    }
}

/// For `--dry-run`: accepts everything, does nothing.
pub struct NullInjector;

impl InputInjector for NullInjector {
    fn key(&mut self, _hid: u16, _down: bool) -> Result<()> {
        Ok(())
    }
    fn mouse_move_rel(&mut self, _dx: i32, _dy: i32) -> Result<()> {
        Ok(())
    }
    fn mouse_move_abs(&mut self, _x: i32, _y: i32) -> Result<()> {
        Ok(())
    }
    fn button(&mut self, _btn: nb_platform::Button, _down: bool) -> Result<()> {
        Ok(())
    }
    fn scroll(&mut self, _dx: i32, _dy: i32) -> Result<()> {
        Ok(())
    }
}

/// On macOS the daemon asks whether it still has the Accessibility permission by starting
/// itself as a child, which only answers and exits; this is that child's way out. Must be
/// the first thing in `main`.
#[cfg(target_os = "macos")]
pub fn answer_if_asked() {
    nb_platform_mac::answer_if_asked();
}

#[cfg(not(target_os = "macos"))]
pub fn answer_if_asked() {}

/// Whether this process may still capture and inject. Only macOS can take that away
/// while the daemon runs (Accessibility in System Settings).
#[cfg(target_os = "macos")]
pub fn input_allowed() -> bool {
    nb_platform_mac::accessibility_granted()
}

#[cfg(not(target_os = "macos"))]
pub fn input_allowed() -> bool {
    true
}

/// Like [`input_allowed`], but on macOS a missing permission also brings up macOS's own
/// dialog (once per program) and puts this program into the Accessibility list.
#[cfg(target_os = "macos")]
pub fn request_input() -> bool {
    nb_platform_mac::request_accessibility()
}

#[cfg(not(target_os = "macos"))]
pub fn request_input() -> bool {
    true
}
