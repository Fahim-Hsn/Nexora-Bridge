//! Mouse and keyboard capture with low-level hooks.
//!
//! Everything runs on one thread with a message loop. Windows runs the hook callbacks on
//! that thread too, while it waits for messages.
//!
//! Relative motion is the proposed position minus the current one. Raw Input would be the
//! obvious source, but it reaches background processes many milliseconds late (see
//! docs/DECISIONS.md).

use std::cell::{Cell, RefCell};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use crossbeam_channel::{bounded, Sender};
use nb_platform::{
    Button, InputCapture, KeySet, Outbox, PlatformError, RawEvent, Result, ScreenInfo, Sent,
};
use nb_protocol::keymap::hid_from_win;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, GetSystemMetrics, KillTimer, PeekMessageW,
    PostThreadMessageW, SetCursorPos, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx,
    EVENT_SYSTEM_DESKTOPSWITCH, HC_ACTION, HHOOK, HOOKPROC, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
    LLKHF_INJECTED, LLKHF_UP, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, SM_CXSCREEN,
    SM_CYSCREEN, WH_KEYBOARD_LL, WH_MOUSE_LL, WINDOWS_HOOK_ID, WINEVENT_OUTOFCONTEXT, WM_APP,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_TIMER, WM_XBUTTONDOWN, WM_XBUTTONUP,
    XBUTTON1,
};

use crate::screens::{use_physical_pixels, WinScreens};

/// Thread message: a grab has started.
const WM_GRABBED: u32 = WM_APP;
const RETRY_MS: u32 = 10;

/// Swallow local mouse input? Static because hook callbacks get no user data. A crash ends
/// the grab too: Windows removes the hooks of a dead process.
static GRAB: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);

thread_local! {
    // Hook callbacks get no user data, so what they need lives here, on their thread.
    // Do not hold the borrow across a Windows call: it could run a hook.
    static OUTBOX: RefCell<Option<Outbox>> = const { RefCell::new(None) };
    /// Id of the timer that retries a full channel, 0 before its first use.
    static RETRY_TIMER: Cell<usize> = const { Cell::new(0) };
    static BUTTONS: Cell<Routed> = Cell::default();
    static KEYS: Cell<Routed> = Cell::default();
    /// `GetTickCount` when the cursor was last moved to the center.
    static CENTERED_AT: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Captures mouse, wheel and keyboard.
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

    fn move_cursor(&self, x: i32, y: i32) {
        // SAFETY: no preconditions.
        unsafe { SetCursorPos(x, y) };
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
    _desktop: DesktopWatch,
    _timer: TimerResolution,
}

impl Session {
    fn open(tx: Sender<RawEvent>) -> Result<Self> {
        use_physical_pixels();
        // Every mouse event of the whole system waits for this thread.
        // SAFETY: the pseudo handle of the current thread is always valid.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
        // Create the message queue before anyone posts to this thread.
        // SAFETY: the message is valid to write to.
        unsafe { PeekMessageW(&mut MSG::default(), null_mut(), 0, 0, PM_NOREMOVE) };
        OUTBOX.set(Some(Outbox::new(tx)));
        Ok(Self {
            _mouse: Hook::install(WH_MOUSE_LL, Some(mouse_hook), "mouse hook")?,
            _keyboard: Hook::install(WH_KEYBOARD_LL, Some(keyboard_hook), "keyboard hook")?,
            _desktop: DesktopWatch::start()?,
            _timer: TimerResolution::one_ms(),
        })
    }

    fn run(self) {
        let mut msg = MSG::default();
        // SAFETY: `msg` is valid to write to. 0 is WM_QUIT, -1 an error.
        while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
            match msg.message {
                WM_GRABBED => center_cursor(),
                WM_TIMER => retry(),
                _ => {}
            }
            // Calls `desktop_switched`.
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
    let now = unsafe {
        SetCursorPos(
            GetSystemMetrics(SM_CXSCREEN) / 2,
            GetSystemMetrics(SM_CYSCREEN) / 2,
        );
        GetTickCount()
    };
    CENTERED_AT.set(Some(now));
}

/// Hand an event to the router without blocking.
fn emit(event: RawEvent) {
    let sent = OUTBOX.with_borrow_mut(|o| o.as_mut().map_or(Sent::Closed, |o| o.push(event)));
    match sent {
        Sent::Done => {}
        Sent::Waiting => {
            // SAFETY: a thread timer without a callback. An existing one is restarted.
            let id = unsafe { SetTimer(null_mut(), RETRY_TIMER.get(), RETRY_MS, None) };
            RETRY_TIMER.set(id);
        }
        // Nobody can end the grab any more, so do not lock the user out.
        Sent::Closed => GRAB.store(false, Ordering::SeqCst),
    }
}

fn retry() {
    let sent = OUTBOX.with_borrow_mut(|o| o.as_mut().map_or(Sent::Closed, Outbox::flush));
    if sent != Sent::Waiting {
        // SAFETY: only affects a timer of this thread.
        unsafe { KillTimer(null_mut(), RETRY_TIMER.get()) };
    }
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, `lparam` points to a MSLLHOOKSTRUCT during this call.
        let info = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        let grab = GRAB.load(Ordering::SeqCst);
        if on_mouse(wparam as u32, info, grab, WinScreens.cursor_pos()) {
            return 1;
        }
    }
    // SAFETY: passes on the arguments of this callback; the handle is ignored.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// `cursor` is where the cursor is before the event. Returns `true` if this machine must not
/// see the event.
fn on_mouse(message: u32, info: &MSLLHOOKSTRUCT, grab: bool, cursor: (i32, i32)) -> bool {
    if info.flags & LLMHF_INJECTED != 0 {
        return false;
    }
    if message == WM_MOUSEMOVE {
        let (x, y) = (info.pt.x, info.pt.y);
        if !grab {
            emit(RawEvent::MousePos { x, y });
        } else if is_stale(info.time) {
            return true;
        }
        let (dx, dy) = (x - cursor.0, y - cursor.1);
        if (dx, dy) != (0, 0) {
            emit(RawEvent::MouseDelta { dx, dy });
        }
        return grab;
    }
    if let Some(scroll) = wheel(message, info.mouseData) {
        if grab {
            emit(scroll);
        }
        return grab;
    }
    let Some((btn, down)) = button(message, info.mouseData) else {
        return grab;
    };
    let mut buttons = BUTTONS.get();
    let swallow = buttons.update(btn as u16, down, grab);
    BUTTONS.set(buttons);
    emit(RawEvent::Button { btn, down });
    swallow
}

/// Was the movement measured before the cursor went to the center? Then its position does not
/// match the cursor any more and would look like a jump across half the screen.
fn is_stale(time: u32) -> bool {
    // The clock ticks every 16 ms, so equal counts as before. The difference is signed
    // because the clock wraps.
    CENTERED_AT
        .get()
        .is_some_and(|t| time.wrapping_sub(t) as i32 <= 0)
}

/// The amount is a signed number in the upper half of `data`, 120 per notch.
fn wheel(message: u32, data: u32) -> Option<RawEvent> {
    let amount = i32::from((data >> 16) as i16);
    match message {
        WM_MOUSEWHEEL => Some(RawEvent::Scroll { dx: 0, dy: amount }),
        WM_MOUSEHWHEEL => Some(RawEvent::Scroll { dx: amount, dy: 0 }),
        _ => None,
    }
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

/// Keys or buttons that are down. Repeats and the release go the same way as the press, even
/// if control moved in between: a lone release can open a menu, a missing one is stuck.
#[derive(Clone, Copy, Default)]
struct Routed {
    held: KeySet,
    swallowed: KeySet,
}

impl Routed {
    /// Record a press or release and tell whether to swallow it.
    fn update(&mut self, id: u16, down: bool, grab: bool) -> bool {
        if !down {
            self.held.remove(id);
            return self.swallowed.remove(id);
        }
        if self.held.insert(id) && grab {
            self.swallowed.insert(id);
        }
        self.swallowed.contains(id)
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, `lparam` points to a KBDLLHOOKSTRUCT during this call.
        let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        if on_key(info, GRAB.load(Ordering::SeqCst)) {
            return 1;
        }
    }
    // SAFETY: passes on the arguments of this callback; the handle is ignored.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// Returns `true` if this machine must not see the key.
fn on_key(info: &KBDLLHOOKSTRUCT, grab: bool) -> bool {
    if info.flags & LLKHF_INJECTED != 0 {
        return false;
    }
    let extended = info.flags & LLKHF_EXTENDED != 0;
    let scan = info.scanCode as u16 | if extended { 0xE000 } else { 0 };
    let Some(hid) = hid_from_win(scan) else {
        return grab;
    };
    let down = info.flags & LLKHF_UP == 0;
    let mut keys = KEYS.get();
    let swallow = keys.update(hid, down, grab);
    KEYS.set(keys);
    emit(RawEvent::Key { hid, down });
    swallow
}

/// Windows shows the lock screen, Ctrl+Alt+Del and UAC on another desktop, where the hooks
/// see nothing. Whatever is released there would stay down on the peer.
unsafe extern "system" fn desktop_switched(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    release_held();
}

fn release_held() {
    let down = false;
    for btn in [
        Button::Left,
        Button::Right,
        Button::Middle,
        Button::Back,
        Button::Forward,
    ] {
        if BUTTONS.get().held.contains(btn as u16) {
            emit(RawEvent::Button { btn, down });
        }
    }
    for hid in KEYS.get().held.iter() {
        emit(RawEvent::Key { hid, down });
    }
    BUTTONS.set(Routed::default());
    KEYS.set(Routed::default());
}

fn last_error(what: &str) -> PlatformError {
    PlatformError::Os(format!("{what}: {}", std::io::Error::last_os_error()))
}

struct DesktopWatch(HWINEVENTHOOK);

impl DesktopWatch {
    fn start() -> Result<Self> {
        // SAFETY: the callback has the right signature and lives as long as the process. It
        // runs on this thread, from the message loop, so no module is needed.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_DESKTOPSWITCH,
                EVENT_SYSTEM_DESKTOPSWITCH,
                null_mut(),
                Some(desktop_switched),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_null() {
            return Err(last_error("desktop watch"));
        }
        Ok(Self(hook))
    }
}

impl Drop for DesktopWatch {
    fn drop(&mut self) {
        // SAFETY: the handle came from SetWinEventHook and is released once.
        unsafe { UnhookWinEvent(self.0) };
    }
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
    fn local_moves_report_position_then_motion() {
        let rx = connect();
        // Pushing against the left edge: the proposed position is past it.
        assert!(!on_mouse(WM_MOUSEMOVE, &at(-2, 5), false, (0, 4)));
        assert_eq!(rx.try_recv(), Ok(RawEvent::MousePos { x: -2, y: 5 }));
        assert_eq!(rx.try_recv(), Ok(RawEvent::MouseDelta { dx: -2, dy: 1 }));
    }

    #[test]
    fn grabbed_moves_report_motion_unless_they_are_stale() {
        let rx = connect();
        let mut info = at(103, 99);
        assert!(on_mouse(WM_MOUSEMOVE, &info, true, (100, 100)));
        assert_eq!(rx.try_recv(), Ok(RawEvent::MouseDelta { dx: 3, dy: -1 }));

        // Measured before the cursor was moved to the center, also when the clock wraps.
        CENTERED_AT.set(Some(5));
        for time in [5, u32::MAX] {
            info.time = time;
            assert!(on_mouse(WM_MOUSEMOVE, &info, true, (1280, 720)));
            assert!(rx.try_recv().is_err());
        }
        info.time = 6;
        assert!(on_mouse(WM_MOUSEMOVE, &info, true, (100, 100)));
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn injected_events_pass_through_unseen() {
        let rx = connect();
        let mut info = at(1, 1);
        info.flags = LLMHF_INJECTED;
        for message in [WM_MOUSEMOVE, WM_LBUTTONDOWN] {
            assert!(!on_mouse(message, &info, true, (0, 0)));
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_release_goes_where_the_press_went() {
        let rx = connect();
        let info = at(0, 0);
        // Pressed while remote, released after control came back, and the other way round.
        assert!(on_mouse(WM_RBUTTONDOWN, &info, true, (0, 0)));
        assert!(on_mouse(WM_RBUTTONUP, &info, false, (0, 0)));
        assert!(!on_mouse(WM_RBUTTONDOWN, &info, false, (0, 0)));
        assert!(!on_mouse(WM_RBUTTONUP, &info, true, (0, 0)));
        // The router sees all of them.
        assert_eq!(rx.try_iter().count(), 4);
    }

    fn press(scan: u32, flags: u32) -> KBDLLHOOKSTRUCT {
        KBDLLHOOKSTRUCT {
            scanCode: scan,
            flags,
            ..Default::default()
        }
    }

    #[test]
    fn keys_go_where_their_press_went() {
        let rx = connect();
        let (down, up) = (press(0x1E, 0), press(0x1E, LLKHF_UP));
        // Pressed while local: repeats and release stay local, even during a grab.
        assert!(!on_key(&down, false));
        assert!(!on_key(&down, true));
        assert!(!on_key(&up, true));
        // Pressed during a grab: swallowed to the end, even after it.
        assert!(on_key(&down, true));
        assert!(on_key(&down, false));
        assert!(on_key(&up, false));
        assert!(!on_key(&down, false));
        assert_eq!(rx.try_iter().count(), 7);
    }

    #[test]
    fn extended_and_unknown_keys() {
        let rx = connect();
        on_key(&press(0x1C, LLKHF_EXTENDED), false);
        let (hid, down) = (0x58, true); // Keypad Enter
        assert_eq!(rx.try_recv(), Ok(RawEvent::Key { hid, down }));
        // Not shared, but the grab holds for every key.
        assert!(on_key(&press(0x7F, 0), true));
        assert!(!on_key(&press(0x1E, LLKHF_INJECTED), true));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_desktop_switch_releases_everything() {
        let rx = connect();
        on_key(&press(0x1D, 0), true);
        on_mouse(WM_LBUTTONDOWN, &at(0, 0), true, (0, 0));
        assert_eq!(rx.try_iter().count(), 2);
        release_held();
        let (btn, hid, down) = (Button::Left, 0xE0, false);
        let released: Vec<_> = rx.try_iter().collect();
        assert_eq!(
            released,
            [RawEvent::Button { btn, down }, RawEvent::Key { hid, down }]
        );
        release_held();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn the_wheel_is_reported_and_swallowed_only_while_grabbed() {
        let rx = connect();
        let mut info = at(0, 0);
        info.mouseData = (-120i16 as u16 as u32) << 16;
        assert!(!on_mouse(WM_MOUSEWHEEL, &info, false, (0, 0)));
        assert!(rx.try_recv().is_err());
        assert!(on_mouse(WM_MOUSEWHEEL, &info, true, (0, 0)));
        assert_eq!(rx.try_recv(), Ok(RawEvent::Scroll { dx: 0, dy: -120 }));
        info.mouseData = 30 << 16;
        assert!(on_mouse(WM_MOUSEHWHEEL, &info, true, (0, 0)));
        assert_eq!(rx.try_recv(), Ok(RawEvent::Scroll { dx: 30, dy: 0 }));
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
        on_mouse(WM_LBUTTONDOWN, &at(0, 0), true, (0, 0));
        assert!(!GRAB.load(Ordering::SeqCst));
    }

    #[test]
    #[ignore = "moves the real cursor; run by hand"]
    fn grab_centers_the_cursor() {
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
