//! Caps Lock. A posted key event does not switch it, so its state is set in the HID system.

use std::ffi::{c_char, c_int, c_void};

const HID_SYSTEM_CLASS: &std::ffi::CStr = c"IOHIDSystem";
const PARAM_CONNECT_TYPE: u32 = 1; // kIOHIDParamConnectType
const CAPS_LOCK: c_int = 1; // kIOHIDCapsLockState

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    static mach_task_self_: u32;
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
    fn IOServiceOpen(service: u32, task: u32, kind: u32, connect: *mut u32) -> c_int;
    fn IOServiceClose(connect: u32) -> c_int;
    fn IOObjectRelease(object: u32) -> c_int;
    fn IOHIDGetModifierLockState(handle: u32, selector: c_int, state: *mut bool) -> c_int;
    fn IOHIDSetModifierLockState(handle: u32, selector: c_int, state: bool) -> c_int;
}

/// Switch Caps Lock on or off, whichever it is not. Returns `false` if macOS refuses.
pub fn toggle_caps_lock() -> bool {
    // SAFETY: the calls follow the IOKit rules. IOServiceMatching gets a C string, and its
    // result is consumed by IOServiceGetMatchingService. `service` and `connect` are used
    // only when they were obtained, and released once. The out-pointers are valid locals.
    unsafe {
        let service = IOServiceGetMatchingService(0, IOServiceMatching(HID_SYSTEM_CLASS.as_ptr()));
        if service == 0 {
            return false;
        }
        let mut connect = 0;
        let opened = IOServiceOpen(service, mach_task_self_, PARAM_CONNECT_TYPE, &mut connect);
        IOObjectRelease(service);
        if opened != 0 {
            return false;
        }
        let mut on = false;
        let done = IOHIDGetModifierLockState(connect, CAPS_LOCK, &mut on) == 0
            && IOHIDSetModifierLockState(connect, CAPS_LOCK, !on) == 0;
        IOServiceClose(connect);
        done
    }
}
