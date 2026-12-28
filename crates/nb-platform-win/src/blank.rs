//! Hiding the cursor while the peer is controlled. Windows lets a program hide the cursor only
//! over its own windows, and the cursor stands still during a grab. So a tiny, practically
//! transparent window is put under it that shows no cursor.
//!
//! Replacing the system cursors with empty ones would work too, but would outlive a killed
//! daemon. A window goes away with its process.

use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use crossbeam_channel::bounded;
use nb_platform::{PlatformError, Result, ScreenInfo};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
    PostThreadMessageW, RegisterClassW, SetCursor, SetLayeredWindowAttributes, SetTimer,
    SetWindowPos, ShowWindow, HWND_TOPMOST, LWA_ALPHA, MSG, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SW_HIDE, WM_APP, WM_QUIT, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::screens::{use_physical_pixels, WinScreens};

/// The grab has changed.
const WM_LOOK: u32 = WM_APP;
/// How often the window follows a cursor that a program has moved, or comes back above a
/// window that was opened over it.
const FOLLOW_MS: u32 = 100;
/// Width and height; the cursor points at the middle.
const SIZE: i32 = 3;

/// Hides the cursor while a flag is set.
pub struct Blank {
    thread: Option<(u32, JoinHandle<()>)>,
}

impl Blank {
    pub fn start(hidden: &'static AtomicBool) -> Result<Self> {
        let (ready_tx, ready) = bounded(1);
        let thread = std::thread::Builder::new()
            .name("cursor".into())
            .spawn(move || match Window::open() {
                Ok(window) => {
                    // SAFETY: no preconditions.
                    let _ = ready_tx.send(Ok(unsafe { GetCurrentThreadId() }));
                    window.run(hidden);
                }
                Err(e) => drop(ready_tx.send(Err(e))),
            })
            .map_err(|e| PlatformError::Os(format!("cursor thread: {e}")))?;
        let id = ready
            .recv()
            .map_err(|_| PlatformError::Os("cursor thread stopped".into()))??;
        Ok(Self {
            thread: Some((id, thread)),
        })
    }

    /// Call after a change of the flag. Does not wait.
    pub fn look(&self) {
        if let Some((id, _)) = &self.thread {
            // SAFETY: posting to a thread needs no pointers.
            unsafe { PostThreadMessageW(*id, WM_LOOK, 0, 0) };
        }
    }
}

impl Drop for Blank {
    fn drop(&mut self) {
        if let Some((id, thread)) = self.thread.take() {
            // SAFETY: as in `look`.
            unsafe { PostThreadMessageW(id, WM_QUIT, 0, 0) };
            let _ = thread.join();
        }
    }
}

struct Window(HWND);

impl Window {
    fn open() -> Result<Self> {
        use_physical_pixels();
        let class: Vec<u16> = "NexoraBridgeCursor\0".encode_utf16().collect();
        let info = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        // SAFETY: `class` and `info` outlive the calls, which copy them. Registering again
        // after a restart of the capture fails, and the first class is used.
        let window = unsafe {
            RegisterClassW(&info);
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                null(),
                WS_POPUP,
                0,
                0,
                SIZE,
                SIZE,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        if window.is_null() {
            let e = std::io::Error::last_os_error();
            return Err(PlatformError::Os(format!("cursor window: {e}")));
        }
        // Not 0: the mouse goes through a window that is fully transparent.
        // SAFETY: `window` was created above on this thread.
        unsafe { SetLayeredWindowAttributes(window, 0, 1, LWA_ALPHA) };
        Ok(Self(window))
    }

    fn run(self, hidden: &AtomicBool) {
        let mut msg = MSG::default();
        let mut timer = 0;
        // SAFETY: `msg` is valid to write to. 0 is WM_QUIT, -1 an error.
        while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
            if msg.message == WM_LOOK || msg.message == WM_TIMER {
                let hide = hidden.load(Ordering::SeqCst);
                if hide {
                    self.cover();
                }
                // SAFETY: the window and the timer belong to this thread.
                unsafe {
                    if hide && timer == 0 {
                        timer = SetTimer(null_mut(), 0, FOLLOW_MS, None);
                    } else if !hide && timer != 0 {
                        KillTimer(null_mut(), timer);
                        timer = 0;
                        ShowWindow(self.0, SW_HIDE);
                    }
                }
            }
            // SAFETY: `msg` was filled in by GetMessageW.
            unsafe { DispatchMessageW(&msg) };
        }
    }

    /// Put the window under the cursor and above the others. Windows then asks it for its
    /// cursor, without any movement.
    fn cover(&self) {
        let (x, y) = WinScreens.cursor_pos();
        // SAFETY: the window belongs to this thread.
        unsafe {
            SetWindowPos(
                self.0,
                HWND_TOPMOST,
                x - SIZE / 2,
                y - SIZE / 2,
                SIZE,
                SIZE,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: created on this thread and destroyed once.
        unsafe { DestroyWindow(self.0) };
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_SETCURSOR {
        // SAFETY: no cursor is a valid argument.
        unsafe { SetCursor(null_mut()) };
        return 1;
    }
    // SAFETY: passes on the arguments of this callback.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}
