//! Mouse capture: low-level hooks for position, buttons and swallowing, Raw Input for
//! relative motion.
//!
//! Everything runs on one thread with a message loop. Windows runs the hook callbacks on
//! that thread too, while it waits for messages. For one movement the hook runs before
//! `WM_INPUT` arrives, and Raw Input keeps arriving when the hook swallows the movement.

use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use crossbeam_channel::{bounded, Sender};
use nb_platform::{Button, InputCapture, PlatformError, RawEvent, Result};
use windows_sys::w;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_HOME, VK_LCONTROL, VK_LMENU, VK_RCONTROL, VK_RMENU,
};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, MOUSE_MOVE_ABSOLUTE, RAWINPUT, RAWINPUTDEVICE,
    RAWINPUTHEADER, RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEMOUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetSystemMetrics, KillTimer, PostThreadMessageW, SetCursorPos, SetTimer, SetWindowsHookExW,
    UnhookWindowsHookEx, HC_ACTION, HHOOK, HOOKPROC, HWND_MESSAGE, KBDLLHOOKSTRUCT, LLKHF_INJECTED,
    LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, SM_CXSCREEN, SM_CYSCREEN, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WINDOWS_HOOK_ID, WM_APP, WM_INPUT, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
    WM_MBUTTONUP, WM_MOUSEMOVE, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_TIMER,
    WM_XBUTTONDOWN, WM_XBUTTONUP, XBUTTON1,
};

use crate::outbox::{Outbox, Sent};
use crate::screens::use_physical_pixels;

/// Thread message: a grab has started.
const WM_GRABBED: u32 = WM_APP;
const RETRY_TIMER: usize = 1;
const RETRY_MS: u32 = 10;

/// Swallow local mouse input? Static because hook callbacks get no user data. A crash ends
/// the grab too: Windows removes the hooks of a dead process.
static GRAB: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);

thread_local! {
    // Hook callbacks get no user data, so what they need lives here, on their thread.
    // Do not hold the borrow across a Windows call: it could run a hook.
    static OUTBOX: RefCell<Option<Outbox>> = const { RefCell::new(None) };
    static WINDOW: Cell<HWND> = const { Cell::new(null_mut()) };
    static SWALLOWED: Cell<Swallowed> = const { Cell::new(Swallowed(0)) };
    static MOVE_INJECTED: Cell<bool> = const { Cell::new(false) };
}

/// Mouse capture, plus the keys of the panic hotkey. The keyboard itself stays local.
#[derive(Default)]
pub struct WinCapture {
    thread: Option<(u32, JoinHandle<()>)>,
}

impl WinCapture {
    pub fn new() -> Self {
        Self::default()
    }
}

impl InputCapture for WinCapture {
    fn start(&mut self, tx: Sender<RawEvent>) -> Result<()> {
        let running = Running::claim()?;
        let (ready_tx, ready) = bounded(1);
        let thread = std::thread::Builder::new()
            .name("capture".into())
            .spawn(move || {
                let _running = running;
                match Session::open(tx) {
                    Ok(session) => {
                        // SAFETY: no preconditions.
                        let _ = ready_tx.send(Ok(unsafe { GetCurrentThreadId() }));
                        session.run();
                    }
                    Err(e) => drop(ready_tx.send(Err(e))),
                }
            })
            .map_err(|e| PlatformError::Os(format!("capture thread: {e}")))?;
        let id = ready
            .recv()
            .map_err(|_| PlatformError::Os("capture thread stopped".into()))??;
        self.thread = Some((id, thread));
        Ok(())
    }

    fn set_grab(&self, grab: bool) {
        GRAB.store(grab, Ordering::SeqCst);
        if let (true, Some((id, _))) = (grab, &self.thread) {
            // SAFETY: posting to a thread needs no pointers; a dead thread is an error.
            unsafe { PostThreadMessageW(*id, WM_GRABBED, 0, 0) };
        }
    }

    fn stop(&mut self) {
        GRAB.store(false, Ordering::SeqCst);
        if let Some((id, thread)) = self.thread.take() {
            // SAFETY: as in `set_grab`.
            unsafe { PostThreadMessageW(id, WM_QUIT, 0, 0) };
            let _ = thread.join();
        }
    }
}

impl Drop for WinCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Only one capture can run, because its state is per process. Ends the grab on drop.
struct Running;

impl Running {
    fn claim() -> Result<Self> {
        if RUNNING.swap(true, Ordering::SeqCst) {
            return Err(PlatformError::Os("capture is already running".into()));
        }
        Ok(Self)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        GRAB.store(false, Ordering::SeqCst);
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Everything the capture thread has registered with Windows. Fields drop in order.
struct Session {
    _mouse: Hook,
    _keyboard: Hook,
    _window: Window,
    _timer: TimerResolution,
}

impl Session {
    fn open(tx: Sender<RawEvent>) -> Result<Self> {
        use_physical_pixels();
        // Every mouse event of the whole system waits for this thread.
        // SAFETY: the pseudo handle of the current thread is always valid.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
        let window = Window::new()?;
        window.register_raw_mouse()?;
        WINDOW.set(window.0);
        OUTBOX.set(Some(Outbox::new(tx)));
        Ok(Self {
            _mouse: Hook::install(WH_MOUSE_LL, Some(mouse_hook), "mouse hook")?,
            _keyboard: Hook::install(WH_KEYBOARD_LL, Some(keyboard_hook), "keyboard hook")?,
            _window: window,
            _timer: TimerResolution::one_ms(),
        })
    }

    fn run(self) {
        let mut absolute_logged = false;
        let mut msg = MSG::default();
        // SAFETY: `msg` is valid to write to. 0 is WM_QUIT, -1 an error.
        while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
            match msg.message {
                WM_INPUT => match read_motion(msg.lParam) {
                    Some(Motion::Relative(dx, dy)) => emit(RawEvent::MouseDelta { dx, dy }),
                    Some(Motion::Absolute) if !absolute_logged => {
                        absolute_logged = true;
                        tracing::warn!(
                            "ignoring a pointer that reports absolute positions \
                             (tablet, remote desktop or virtual machine)"
                        );
                    }
                    _ => {}
                },
                WM_GRABBED => center_cursor(),
                WM_TIMER => retry(),
                _ => {}
            }
            // Raw Input needs the default handling to free its data.
            // SAFETY: `msg` was filled in by GetMessageW.
            unsafe { DispatchMessageW(&msg) };
        }
    }
}

/// Move the cursor away from the edge, so that it does not switch right back when control
/// returns. Until then it stays there, because the hook swallows every movement.
///
/// No `ClipCursor` here: a clip outlives a killed process and would lock the user out.
fn center_cursor() {
    // SAFETY: these calls have no preconditions.
    unsafe {
        SetCursorPos(
            GetSystemMetrics(SM_CXSCREEN) / 2,
            GetSystemMetrics(SM_CYSCREEN) / 2,
        );
    }
}

/// Hand an event to the router without blocking.
fn emit(event: RawEvent) {
    let sent = OUTBOX.with_borrow_mut(|o| o.as_mut().map_or(Sent::Closed, |o| o.push(event)));
    match sent {
        Sent::Done => {}
        // SAFETY: the window belongs to this thread. Setting the timer again restarts it.
        Sent::Waiting => drop(unsafe { SetTimer(WINDOW.get(), RETRY_TIMER, RETRY_MS, None) }),
        // Nobody can end the grab any more, so do not lock the user out.
        Sent::Closed => GRAB.store(false, Ordering::SeqCst),
    }
}

fn retry() {
    let sent = OUTBOX.with_borrow_mut(|o| o.as_mut().map_or(Sent::Closed, Outbox::flush));
    if sent != Sent::Waiting {
        // SAFETY: the window belongs to this thread.
        unsafe { KillTimer(WINDOW.get(), RETRY_TIMER) };
    }
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, `lparam` points to a MSLLHOOKSTRUCT during this call.
        let info = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        if on_mouse(wparam as u32, info, GRAB.load(Ordering::SeqCst)) {
            return 1;
        }
    }
    // SAFETY: passes on the arguments of this callback; the handle is ignored.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// Returns `true` if this machine must not see the event.
fn on_mouse(message: u32, info: &MSLLHOOKSTRUCT, grab: bool) -> bool {
    let injected = info.flags & LLMHF_INJECTED != 0;
    if message == WM_MOUSEMOVE {
        MOVE_INJECTED.set(injected);
    }
    if injected {
        return false;
    }
    if message == WM_MOUSEMOVE {
        if !grab {
            let (x, y) = (info.pt.x, info.pt.y);
            emit(RawEvent::MousePos { x, y });
        }
        return grab;
    }
    let Some((btn, down)) = button(message, info.mouseData) else {
        return grab; // The wheel: v0.2 sends it.
    };
    let mut swallowed = SWALLOWED.get();
    let swallow = swallowed.update(btn, down, grab);
    SWALLOWED.set(swallowed);
    emit(RawEvent::Button { btn, down });
    swallow
}

fn button(message: u32, data: u32) -> Option<(Button, bool)> {
    let x_button = || {
        if (data >> 16) as u16 == XBUTTON1 {
            Button::Back
        } else {
            Button::Forward
        }
    };
    Some(match message {
        WM_LBUTTONDOWN => (Button::Left, true),
        WM_LBUTTONUP => (Button::Left, false),
        WM_RBUTTONDOWN => (Button::Right, true),
        WM_RBUTTONUP => (Button::Right, false),
        WM_MBUTTONDOWN => (Button::Middle, true),
        WM_MBUTTONUP => (Button::Middle, false),
        WM_XBUTTONDOWN => (x_button(), true),
        WM_XBUTTONUP => (x_button(), false),
        _ => return None,
    })
}

/// Buttons whose press was swallowed. The release must go the same way as the press, even
/// if control moved in between: a lone release can open a menu, a missing one is stuck.
#[derive(Clone, Copy)]
struct Swallowed(u8);

impl Swallowed {
    /// Record a press or release and tell whether to swallow it.
    fn update(&mut self, btn: Button, down: bool, grab: bool) -> bool {
        let bit = 1 << btn as u8;
        if down && grab {
            self.0 |= bit;
            return true;
        }
        let was_swallowed = self.0 & bit != 0;
        self.0 &= !bit;
        !down && was_swallowed
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, `lparam` points to a KBDLLHOOKSTRUCT during this call.
        let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        if info.flags & LLKHF_INJECTED == 0 {
            if let Some(hid) = hotkey_hid(info.vkCode) {
                let down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
                emit(RawEvent::Key { hid, down });
            }
        }
    }
    // SAFETY: passes on the arguments of this callback; the handle is ignored.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// USB HID codes for the keys of Ctrl+Alt+Home. No other key leaves the hook in v0.1.
fn hotkey_hid(vk: u32) -> Option<u16> {
    Some(match u16::try_from(vk).ok()? {
        VK_LCONTROL => 0xE0,
        VK_LMENU => 0xE2,
        VK_RCONTROL => 0xE4,
        VK_RMENU => 0xE6,
        VK_HOME => 0x4A,
        _ => return None,
    })
}

enum Motion {
    Relative(i32, i32),
    Absolute,
}

/// Read the motion of a `WM_INPUT` message.
fn read_motion(handle: LPARAM) -> Option<Motion> {
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: `raw` is writable for `size` bytes and the header size is the real one.
    let read = unsafe {
        GetRawInputData(
            handle as _,
            RID_INPUT,
            (&raw mut raw).cast(),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if read == u32::MAX || raw.header.dwType != RIM_TYPEMOUSE {
        return None;
    }
    // Injected input has no device, but neither has a precision touchpad. The hook has
    // already seen this movement and knows which one it is.
    if raw.header.hDevice.is_null() && MOVE_INJECTED.get() {
        return None;
    }
    // SAFETY: `dwType` says that the union holds a mouse event.
    let mouse = unsafe { raw.data.mouse };
    if mouse.usFlags & MOUSE_MOVE_ABSOLUTE != 0 {
        return Some(Motion::Absolute);
    }
    // Buttons and the wheel come as events without motion.
    ((mouse.lLastX, mouse.lLastY) != (0, 0)).then_some(Motion::Relative(mouse.lLastX, mouse.lLastY))
}

fn last_error(what: &str) -> PlatformError {
    PlatformError::Os(format!("{what}: {}", std::io::Error::last_os_error()))
}

struct Hook(HHOOK);

impl Hook {
    fn install(kind: WINDOWS_HOOK_ID, callback: HOOKPROC, what: &str) -> Result<Self> {
        // SAFETY: `callback` has the signature of this hook kind and lives as long as the
        // process. Low-level hooks run in this process, so no module is needed.
        let hook = unsafe { SetWindowsHookExW(kind, callback, null_mut(), 0) };
        if hook.is_null() {
            return Err(last_error(what));
        }
        Ok(Self(hook))
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: the handle came from SetWindowsHookExW and is released once.
        unsafe { UnhookWindowsHookEx(self.0) };
    }
}

/// Invisible window that receives `WM_INPUT`.
struct Window(HWND);

impl Window {
    fn new() -> Result<Self> {
        // SAFETY: "STATIC" is a built-in class, the strings are constants, and all other
        // pointers may be null for a message-only window.
        let window = unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                w!("nexora-bridge-capture"),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                null_mut(),
                null(),
            )
        };
        if window.is_null() {
            return Err(last_error("capture window"));
        }
        Ok(Self(window))
    }

    fn register_raw_mouse(&self) -> Result<()> {
        let mouse = RAWINPUTDEVICE {
            usUsagePage: 0x01, // Generic desktop
            usUsage: 0x02,     // Mouse
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: self.0,
        };
        // SAFETY: one valid element with its real size.
        let ok = unsafe { RegisterRawInputDevices(&mouse, 1, size_of::<RAWINPUTDEVICE>() as u32) };
        if ok == 0 {
            return Err(last_error("Raw Input"));
        }
        Ok(())
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: created by this thread and destroyed once. Ends Raw Input as well.
        unsafe { DestroyWindow(self.0) };
    }
}

/// Windows timers tick every 15.6 ms by default, which would hold back the last motion
/// packet of a movement.
struct TimerResolution;

impl TimerResolution {
    fn one_ms() -> Self {
        // SAFETY: no preconditions; undone in `drop`.
        unsafe { timeBeginPeriod(1) };
        Self
    }
}

impl Drop for TimerResolution {
    fn drop(&mut self) {
        // SAFETY: matches the call in `one_ms`.
        unsafe { timeEndPeriod(1) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::Receiver;

    fn connect() -> Receiver<RawEvent> {
        let (tx, rx) = bounded(16);
        OUTBOX.set(Some(Outbox::new(tx)));
        rx
    }

    fn at(x: i32, y: i32) -> MSLLHOOKSTRUCT {
        let mut info = MSLLHOOKSTRUCT::default();
        (info.pt.x, info.pt.y) = (x, y);
        info
    }

    #[test]
    fn position_is_reported_only_while_local() {
        let rx = connect();
        assert!(!on_mouse(WM_MOUSEMOVE, &at(-2, 5), false));
        assert_eq!(rx.try_recv(), Ok(RawEvent::MousePos { x: -2, y: 5 }));
        assert!(on_mouse(WM_MOUSEMOVE, &at(1, 1), true));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn injected_events_pass_through_unseen() {
        let rx = connect();
        let mut info = at(1, 1);
        info.flags = LLMHF_INJECTED;
        for message in [WM_MOUSEMOVE, WM_LBUTTONDOWN] {
            assert!(!on_mouse(message, &info, true));
        }
        assert!(MOVE_INJECTED.get());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_release_goes_where_the_press_went() {
        let rx = connect();
        let info = at(0, 0);
        // Pressed while remote, released after control came back, and the other way round.
        assert!(on_mouse(WM_RBUTTONDOWN, &info, true));
        assert!(on_mouse(WM_RBUTTONUP, &info, false));
        assert!(!on_mouse(WM_RBUTTONDOWN, &info, false));
        assert!(!on_mouse(WM_RBUTTONUP, &info, true));
        // The router sees all of them.
        assert_eq!(rx.try_iter().count(), 4);
    }

    #[test]
    fn side_buttons() {
        assert_eq!(button(WM_XBUTTONDOWN, 1 << 16), Some((Button::Back, true)));
        assert_eq!(
            button(WM_XBUTTONUP, 2 << 16),
            Some((Button::Forward, false))
        );
    }

    #[test]
    fn a_missing_router_ends_the_grab() {
        drop(connect());
        GRAB.store(true, Ordering::SeqCst);
        on_mouse(WM_LBUTTONDOWN, &at(0, 0), true);
        assert!(!GRAB.load(Ordering::SeqCst));
    }

    #[test]
    #[ignore = "moves the real cursor; run by hand"]
    fn grab_centers_the_cursor() {
        use crate::WinScreens;
        use nb_platform::ScreenInfo;

        let before = WinScreens.cursor_pos();
        let (tx, _rx) = bounded(16);
        let mut capture = WinCapture::new();
        capture.start(tx).unwrap();
        // SAFETY: no preconditions.
        unsafe { SetCursorPos(0, 0) };
        capture.set_grab(true);
        std::thread::sleep(std::time::Duration::from_millis(100));
        let during = WinScreens.cursor_pos();
        capture.stop();
        // SAFETY: no preconditions.
        let center = unsafe {
            SetCursorPos(before.0, before.1);
            (
                GetSystemMetrics(SM_CXSCREEN) / 2,
                GetSystemMetrics(SM_CYSCREEN) / 2,
            )
        };
        assert_eq!(during, center);
    }

    #[test]
    fn starts_once_and_can_restart() {
        let (tx, _rx) = bounded(16);
        let (mut a, mut b) = (WinCapture::new(), WinCapture::new());
        a.start(tx.clone()).unwrap();
        assert!(b.start(tx.clone()).is_err());
        a.stop();
        b.start(tx).unwrap();
    }
}
