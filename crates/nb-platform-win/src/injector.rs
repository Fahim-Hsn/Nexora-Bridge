//! Mouse, wheel and keyboard injection with `SendInput`.
//!
//! The capture ignores these events, because Windows marks them as injected.

use nb_platform::{Button, InputInjector, PlatformError, Result, ScreenInfo};
use nb_protocol::keymap::win_from_hid;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK,
    MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, VK_NUMLOCK, VK_PAUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    XBUTTON1, XBUTTON2,
};

use crate::screens::{use_physical_pixels, WinScreens};

const HID_PAUSE: u16 = 0x48;
const HID_NUM_LOCK: u16 = 0x53;

pub struct WinInjector(());

impl WinInjector {
    pub fn new() -> Self {
        use_physical_pixels();
        Self(())
    }
}

impl Default for WinInjector {
    fn default() -> Self {
        Self::new()
    }
}

impl InputInjector for WinInjector {
    fn key(&mut self, hid: u16, down: bool) -> Result<()> {
        match key_input(hid, down) {
            Some(input) => send(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: input },
            }),
            None => Ok(()), // Windows has no such key.
        }
    }

    /// Moves by exactly this many pixels. A relative `SendInput` would apply the pointer
    /// speed of Windows on top of the one of the other machine.
    fn mouse_move_rel(&mut self, dx: i32, dy: i32) -> Result<()> {
        // Up to date: SendInput returns after the cursor has moved.
        let (x, y) = WinScreens.cursor_pos();
        self.mouse_move_abs(x.saturating_add(dx), y.saturating_add(dy))
    }

    /// Windows keeps the cursor on the displays.
    fn mouse_move_abs(&mut self, x: i32, y: i32) -> Result<()> {
        let metric = |index| {
            // SAFETY: no preconditions.
            unsafe { GetSystemMetrics(index) }
        };
        let nx = absolute(x, metric(SM_XVIRTUALSCREEN), metric(SM_CXVIRTUALSCREEN));
        let ny = absolute(y, metric(SM_YVIRTUALSCREEN), metric(SM_CYVIRTUALSCREEN));
        let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
        mouse(nx, ny, 0, flags)
    }

    fn button(&mut self, btn: Button, down: bool) -> Result<()> {
        let (flags, data) = match (btn, down) {
            (Button::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
            (Button::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
            (Button::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
            (Button::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
            (Button::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
            (Button::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
            (Button::Back, true) => (MOUSEEVENTF_XDOWN, XBUTTON1),
            (Button::Back, false) => (MOUSEEVENTF_XUP, XBUTTON1),
            (Button::Forward, true) => (MOUSEEVENTF_XDOWN, XBUTTON2),
            (Button::Forward, false) => (MOUSEEVENTF_XUP, XBUTTON2),
        };
        mouse(0, 0, i32::from(data), flags)
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        // Same units and signs as Windows.
        if dy != 0 {
            mouse(0, 0, dy, MOUSEEVENTF_WHEEL)?;
        }
        if dx != 0 {
            mouse(0, 0, dx, MOUSEEVENTF_HWHEEL)?;
        }
        Ok(())
    }

    fn cursor_pos(&self) -> Option<(i32, i32)> {
        Some(WinScreens.cursor_pos())
    }
}

/// `SendInput` wants 0..=65535 across all displays. Rounded up, because Windows rounds down
/// when it turns this back into pixels.
fn absolute(pos: i32, start: i32, size: i32) -> i32 {
    let size = i64::from(size.max(1));
    let offset = (i64::from(pos) - i64::from(start)).clamp(0, size - 1);
    ((offset * 65536 + size - 1) / size) as i32
}

fn key_input(hid: u16, down: bool) -> Option<KEYBDINPUT> {
    let scan = win_from_hid(hid)?;
    let up = if down { 0 } else { KEYEVENTF_KEYUP };
    // The scan codes of these two mean something else here than in a hook.
    let by_vk = match hid {
        HID_PAUSE => Some((VK_PAUSE, 0)),
        HID_NUM_LOCK => Some((VK_NUMLOCK, KEYEVENTF_EXTENDEDKEY)),
        _ => None,
    };
    Some(match by_vk {
        Some((vk, extended)) => KEYBDINPUT {
            wVk: vk,
            dwFlags: up | extended,
            ..Default::default()
        },
        None => {
            let extended = if scan > 0xFF {
                KEYEVENTF_EXTENDEDKEY
            } else {
                0
            };
            KEYBDINPUT {
                wScan: scan & 0xFF,
                dwFlags: KEYEVENTF_SCANCODE | up | extended,
                ..Default::default()
            }
        }
    })
}

fn mouse(dx: i32, dy: i32, data: i32, flags: u32) -> Result<()> {
    let mi = MOUSEINPUT {
        dx,
        dy,
        mouseData: data as u32,
        dwFlags: flags,
        ..Default::default()
    };
    send(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi },
    })
}

fn send(input: INPUT) -> Result<()> {
    // SAFETY: one valid element with its real size; `r#type` matches the union field.
    let sent = unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
    if sent == 0 {
        // Happens on the lock screen and the UAC prompt.
        return Err(PlatformError::Os(format!(
            "SendInput: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VSC_TO_VK_EX};

    #[test]
    fn absolute_positions_hit_the_exact_pixel() {
        for (start, size) in [(0, 1), (0, 1366), (0, 2560), (-1920, 5760), (-7, 12289)] {
            for pos in start..start + size {
                let n = i64::from(absolute(pos, start, size));
                assert!(n <= 65535 + 1);
                let back = (n * i64::from(size) / 65536) as i32 + start;
                assert_eq!(back, pos, "start {start} size {size}");
            }
        }
        assert_eq!(absolute(-50, 0, 100), absolute(0, 0, 100));
        assert_eq!(absolute(500, 0, 100), absolute(99, 0, 100));
    }

    #[test]
    fn windows_knows_every_scan_code_we_send() {
        for hid in 0..256 {
            let Some(k) = key_input(hid, true) else {
                continue;
            };
            if k.dwFlags & KEYEVENTF_SCANCODE == 0 {
                continue;
            }
            let prefix = if k.dwFlags & KEYEVENTF_EXTENDEDKEY != 0 {
                0xE000
            } else {
                0
            };
            // SAFETY: no pointers; only reads the keyboard layout.
            let vk = unsafe { MapVirtualKeyW(u32::from(k.wScan) | prefix, MAPVK_VSC_TO_VK_EX) };
            assert_ne!(vk, 0, "hid {hid:#x}");
        }
    }

    #[test]
    #[ignore = "moves the real cursor; run by hand"]
    fn the_cursor_moves_exactly_and_at_once() {
        let mut i = WinInjector::new();
        let before = WinScreens.cursor_pos();
        let mut got = Vec::new();
        for (x, y) in [(500, 400), (501, 401), (777, 333)] {
            i.mouse_move_abs(x, y).unwrap();
            got.push(WinScreens.cursor_pos() == (x, y));
        }
        for _ in 0..100 {
            i.mouse_move_rel(1, -1).unwrap();
        }
        let after = WinScreens.cursor_pos();
        // The way back over the edge needs the position right after each push.
        let left = WinScreens.displays().iter().map(|d| d.x).min().unwrap();
        i.mouse_move_abs(left + 5, 233).unwrap();
        let mut at_edge = Vec::new();
        for _ in 0..20 {
            i.mouse_move_rel(-7, 0).unwrap();
            at_edge.push(WinScreens.cursor_pos());
        }
        i.mouse_move_abs(before.0, before.1).unwrap();
        assert_eq!(got, [true; 3]);
        assert_eq!(after, (877, 233));
        // Barrier and Synergy swallow every movement to the edge.
        assert_eq!(at_edge, [(left, 233); 20], "does another program block it?");
        assert_eq!(WinScreens.cursor_pos(), before);
    }
}
