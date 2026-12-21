//! Display geometry in physical pixels, the unit of the mouse hook and `SetCursorPos`.

use std::ptr::{null, null_mut};
use std::sync::Once;

use nb_platform::{Display, ScreenInfo};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// DPI of a display at 100 % scaling.
const BASE_DPI: u32 = 96;

/// Make Windows report real pixels on every monitor. Must run before any coordinate is read.
pub(crate) fn use_physical_pixels() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: takes a predefined constant and no pointers. It only fails if the
        // awareness was already set, for example by a manifest.
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    });
}

pub struct WinScreens;

impl ScreenInfo for WinScreens {
    fn displays(&self) -> Vec<Display> {
        use_physical_pixels();
        let mut displays: Vec<Display> = Vec::new();
        // SAFETY: `add_display` matches MONITORENUMPROC and is only called before this
        // returns, while `displays` is alive and not used by anyone else.
        unsafe {
            EnumDisplayMonitors(
                null_mut(),
                null(),
                Some(add_display),
                &raw mut displays as LPARAM,
            );
        }
        displays
    }

    fn cursor_pos(&self) -> (i32, i32) {
        use_physical_pixels();
        let mut p = POINT::default();
        // SAFETY: `p` is a valid POINT to write to. On failure it stays (0, 0).
        unsafe { GetCursorPos(&mut p) };
        (p.x, p.y)
    }
}

unsafe extern "system" fn add_display(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    displays: LPARAM,
) -> BOOL {
    // SAFETY: `displays()` passes a pointer to its own vector, see there.
    let displays = unsafe { &mut *(displays as *mut Vec<Display>) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `monitor` comes from the enumeration and `info` has its size set.
    if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return 1; // Unplugged just now; go on with the next one.
    }
    let (mut dpi, mut dpi_y) = (BASE_DPI, BASE_DPI);
    // SAFETY: both pointers are valid to write to; on failure they keep the default.
    unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) };
    let r = info.rcMonitor;
    displays.push(Display {
        id: displays.len() as u32,
        x: r.left,
        y: r.top,
        w: r.right.abs_diff(r.left),
        h: r.bottom.abs_diff(r.top),
        scale_milli: dpi * 1000 / BASE_DPI,
    });
    1
}
