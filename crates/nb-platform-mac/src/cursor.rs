//! Hiding the cursor while the peer is controlled.
//!
//! A warp cannot hold the cursor still on macOS 26: it changes the position that the APIs
//! report, but the cursor on screen follows the position the HID system adds the
//! trackpad's movements to, and a warp does not reset that one. So the cursor is hidden
//! instead, as Barrier and Synergy do. A background process may only do that after
//! setting the private connection property `SetsCursorInBackground`.
//!
//! macOS shows the cursor again when the process ends, even after `kill -9`, because the
//! hiding belongs to the process's connection to the window server.

use std::ffi::{c_char, c_void, CStr};
use std::sync::OnceLock;

use core_foundation::base::{CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::string::{CFString, CFStringRef};
use core_graphics::event::{CGEvent, CGEventTapLocation, CGEventType, CGMouseButton};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;

type Connection = i32;
type DefaultConnection = unsafe extern "C" fn() -> Connection;
type SetProperty = unsafe extern "C" fn(Connection, Connection, CFStringRef, CFTypeRef) -> i32;

/// `RTLD_DEFAULT`: search every image loaded in the process.
const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
/// `kCGNullDirectDisplay`: all displays.
const ALL_DISPLAYS: u32 = 0;

extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn CGDisplayHideCursor(display: u32) -> i32;
    fn CGDisplayShowCursor(display: u32) -> i32;
}

/// Look a function up at run time, so that a macOS without it still runs the daemon,
/// only with a visible cursor.
fn symbol(name: &CStr) -> *mut c_void {
    // SAFETY: `name` is a valid C string; `dlsym` only reads it.
    unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) }
}

/// Allow this process to hide the cursor although it has no window in front. Done once.
fn allowed() -> bool {
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    *ALLOWED.get_or_init(|| {
        let default = symbol(c"_CGSDefaultConnection");
        let set = symbol(c"CGSSetConnectionProperty");
        if default.is_null() || set.is_null() {
            tracing::warn!("this macOS cannot hide the cursor of a background process");
            return false;
        }
        // SAFETY: both symbols come from CoreGraphics/SkyLight and have these signatures,
        // used unchanged by Barrier and Synergy for over ten years.
        let (default, set) = unsafe {
            (
                std::mem::transmute::<*mut c_void, DefaultConnection>(default),
                std::mem::transmute::<*mut c_void, SetProperty>(set),
            )
        };
        let key = CFString::from_static_string("SetsCursorInBackground");
        // SAFETY: takes no arguments; returns this process's connection.
        let me = unsafe { default() };
        // SAFETY: valid connection, and the key and value live until the call returns.
        let err = unsafe {
            set(
                me,
                me,
                key.as_concrete_TypeRef(),
                CFBoolean::true_value().as_CFTypeRef(),
            )
        };
        if err != 0 {
            tracing::warn!(
                err,
                "SetsCursorInBackground failed; the cursor stays visible"
            );
        }
        err == 0
    })
}

/// Called once per grab. macOS counts hides, so every `hide` needs one `show`.
pub fn hide() {
    if allowed() {
        // SAFETY: no pointers; the display constant means all displays.
        unsafe { CGDisplayHideCursor(ALL_DISPLAYS) };
    }
}

/// Show the cursor at `(x, y)`. A warp alone would leave it where the trackpad pushed the
/// hidden cursor, but a posted movement moves the cursor that is drawn too.
pub fn show_at(x: i32, y: i32) {
    if let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) {
        let at = CGPoint::new(x.into(), y.into());
        let kind = CGEventType::MouseMoved;
        if let Ok(event) = CGEvent::new_mouse_event(source, kind, at, CGMouseButton::Left) {
            event.post(CGEventTapLocation::HID);
        }
    }
    if allowed() {
        // SAFETY: no pointers; the display constant means all displays.
        unsafe { CGDisplayShowCursor(ALL_DISPLAYS) };
    }
}
