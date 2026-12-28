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
    fn AXIsProcessTrustedWithOptions(
        options: core_foundation_sys::dictionary::CFDictionaryRef,
    ) -> u8;
    static kAXTrustedCheckOptionPrompt: core_foundation_sys::string::CFStringRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightPostEventAccess() -> bool;
}

/// Has the user allowed this process (or the terminal that runs it) to control the
/// computer? Without it macOS silently ignores injected events.
///
/// Asks macOS every time. `AXIsProcessTrusted` asks only once per process and then keeps
/// the answer until a distributed notification arrives, which macOS delivers only to the
/// main thread's run loop; the daemon runs none, so it would never see a change (checked in
/// the unified log: one TCC request for many calls). `CGPreflightPostEventAccess` sends
/// its request on each call and is answered by the same Accessibility switch.
pub fn accessibility_granted() -> bool {
    // SAFETY: takes no arguments, has no preconditions and only asks macOS.
    unsafe { CGPreflightPostEventAccess() }
}

/// Like [`accessibility_granted`], but if it is not granted, macOS shows its own dialog that
/// leads to System Settings and adds this program to the Accessibility list, switched off.
/// macOS shows that dialog only once per program; later calls just answer.
pub fn request_accessibility() -> bool {
    use core_foundation::base::TCFType;
    use core_foundation::boolean::CFBoolean;
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::string::CFString;

    // SAFETY: a constant of ApplicationServices, valid for the life of the process; it is
    // only wrapped, not released (`wrap_under_get_rule` retains it).
    let key = unsafe { CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt) };
    let options = CFDictionary::from_CFType_pairs(&[(key, CFBoolean::true_value())]);
    // SAFETY: `options` is a valid dictionary that lives until the call returns.
    unsafe { AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) != 0 }
}
