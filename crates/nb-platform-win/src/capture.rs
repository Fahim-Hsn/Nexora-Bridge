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
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread::JoinHandle;

use crossbeam_channel::{bounded, Sender};
use nb_platform::{
    Button, InputCapture, KeySet, Outbox, PlatformError, RawEvent, Result, ScreenInfo, Sent,
};
use nb_protocol::keymap::hid_from_win;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, OpenInputDesktop, DESKTOP_SWITCHDESKTOP,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, GetSystemMetrics, KillTimer, PeekMessageW,
    PostThreadMessageW, SetCursorPos, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx,
    EVENT_SYSTEM_DESKTOPSWITCH, HC_ACTION, HHOOK, HOOKPROC, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
    LLKHF_INJECTED, LLKHF_UP, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, SM_CXSCREEN,
    SM_CYSCREEN, WH_KEYBOARD_LL, WH_MOUSE_LL, WINDOWS_HOOK_ID, WINEVENT_OUTOFCONTEXT,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_TIMER, WM_XBUTTONDOWN, WM_XBUTTONUP,
    XBUTTON1,
};

use crate::blank::Blank;
use crate::screens::{use_physical_pixels, WinScreens};

const RETRY_MS: u32 = 10;
/// How often the hooks are checked, see [`Session::check_hooks`].
const WATCHDOG_MS: u32 = 1000;
/// Input this much newer than the last hook call means the hooks are gone.
const DEAD_AFTER_MS: u32 = 1000;
/// Test only: remove the hooks behind the watchdog's back, as Windows does.
#[cfg(test)]
const WM_TEST_LOSE_HOOKS: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP;

/// Swallow local mouse input? Static because hook callbacks get no user data. A crash ends
/// the grab too: Windows removes the hooks of a dead process.
static GRAB: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Where the cursor stood at the first movement of this grab, see [`pack`].
static GRABBED_AT: AtomicU64 = AtomicU64::new(NOWHERE);
const NOWHERE: u64 = u64::MAX;
/// How often the watchdog has put the hooks back, for diagnostics.
pub static HOOK_REINSTALLS: AtomicU32 = AtomicU32::new(0);

thread_local! {
    // Hook callbacks get no user data, so what they need lives here, on their thread.
    // Do not hold the borrow across a Windows call: it could run a hook.
    static OUTBOX: RefCell<Option<Outbox>> = const { RefCell::new(None) };
    /// Id of the timer that retries a full channel, 0 before its first use.
    static RETRY_TIMER: Cell<usize> = const { Cell::new(0) };
    static BUTTONS: Cell<Routed> = Cell::default();
    static KEYS: Cell<Routed> = Cell::default();
    /// Time stamp of the last event any hook saw, injected ones included.
    static LAST_HOOK: Cell<u32> = const { Cell::new(0) };
    static MOTION: Cell<MotionStats> = Cell::default();
}

/// What the mouse hook saw during a grab since the last report. Plain counters, so the hook
/// only adds; the message loop logs them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct MotionStats {
    n: u32,
    sum: (i64, i64),
    min: (i32, i32),
    max: (i32, i32),
    /// Movements that a program made. They pass the hook and move the real cursor.
    injected: u32,
    /// The cursor before the last movement, and the position Windows proposed for it.
    cursor: (i32, i32),
    proposed: (i32, i32),
}

impl MotionStats {
    fn add(&mut self, cursor: (i32, i32), proposed: (i32, i32)) {
        let (dx, dy) = (proposed.0 - cursor.0, proposed.1 - cursor.1);
        if self.n == 0 {
            (self.min, self.max) = ((dx, dy), (dx, dy));
        }
        self.n += 1;
        self.sum = (self.sum.0 + i64::from(dx), self.sum.1 + i64::from(dy));
        self.min = (self.min.0.min(dx), self.min.1.min(dy));
        self.max = (self.max.0.max(dx), self.max.1.max(dy));
        (self.cursor, self.proposed) = (cursor, proposed);
    }
}

fn count_motion(change: impl FnOnce(&mut MotionStats)) {
    let mut stats = MOTION.get();
    change(&mut stats);
    MOTION.set(stats);
}

/// Log the motion of the last second at debug level. Called from the message loop, never
/// from a hook.
fn report_motion() {
    let m = MOTION.take();
    if m == MotionStats::default() {
        return;
    }
    tracing::debug!(
        n = m.n,
        sum = ?m.sum,
        min = ?m.min,
        max = ?m.max,
        injected = m.injected,
        last_cursor = ?m.cursor,
        last_proposed = ?m.proposed,
        cursor_now = ?WinScreens.cursor_pos(),
        "motion while grabbed"
    );
}

/// Captures mouse, wheel and keyboard.
#[derive(Default)]
pub struct WinCapture {
    thread: Option<(u32, JoinHandle<()>)>,
    /// Hides the cursor during a grab. Without it the cursor only stays visible.
    blank: Option<Blank>,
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
        self.blank = Blank::start(&GRAB)
            .inspect_err(|error| tracing::warn!(%error, "the cursor cannot be hidden"))
            .ok();
        Ok(())
    }

    fn set_grab(&self, grab: bool) {
        if grab {
            GRABBED_AT.store(NOWHERE, Ordering::SeqCst);
        } else if GRAB.load(Ordering::SeqCst) {
            leave_the_edge();
        }
        GRAB.store(grab, Ordering::SeqCst);
        if let Some(blank) = &self.blank {
            blank.look();
        }
    }

    fn move_cursor(&self, x: i32, y: i32) {
        // This is where it has to be when the grab ends, even if it already stands there.
        GRABBED_AT.store(NOWHERE, Ordering::SeqCst);
        // SAFETY: no preconditions.
        unsafe { SetCursorPos(x, y) };
    }

    fn stop(&mut self) {
        GRAB.store(false, Ordering::SeqCst);
        self.blank = None;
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
    /// `None` after the watchdog failed to put them back; it tries again.
    hooks: Option<(Hook, Hook)>,
    _desktop: DesktopWatch,
    _timer: TimerResolution,
    watchdog: usize,
    /// `LAST_HOOK` as the watchdog set it. Unchanged: the new hooks have seen nothing yet.
    reinstalled_at: Option<u32>,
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
        // SAFETY: no preconditions.
        LAST_HOOK.set(unsafe { GetTickCount() });
        // SAFETY: a thread timer without a callback; it posts WM_TIMER to this thread.
        let watchdog = unsafe { SetTimer(null_mut(), 0, WATCHDOG_MS, None) };
        Ok(Self {
            hooks: Some(install_hooks()?),
            _desktop: DesktopWatch::start()?,
            _timer: TimerResolution::one_ms(),
            watchdog,
            reinstalled_at: None,
        })
    }

    fn run(mut self) {
        let mut msg = MSG::default();
        // SAFETY: `msg` is valid to write to. 0 is WM_QUIT, -1 an error.
        while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
            match msg.message {
                WM_TIMER if msg.wParam == self.watchdog => {
                    self.check_hooks();
                    report_motion();
                }
                WM_TIMER => retry(),
                #[cfg(test)]
                WM_TEST_LOSE_HOOKS => {
                    if let Some((mouse, keyboard)) = &self.hooks {
                        mouse.unhook();
                        keyboard.unhook();
                    }
                }
                _ => {}
            }
            // Calls `desktop_switched`.
            // SAFETY: `msg` was filled in by GetMessageW.
            unsafe { DispatchMessageW(&msg) };
        }
    }
}

impl Session {
    /// Windows removes a low-level hook without telling anyone when its callback is slow
    /// (`LowLevelHooksTimeout`), for example while the machine is swapping. Input then
    /// stops reaching the daemon. So: if Windows saw input that the hooks did not, put them
    /// back.
    fn check_hooks(&mut self) {
        if self.hooks.is_some() {
            let Some(last_input) = last_input_tick() else {
                return;
            };
            // The lock screen and UAC have input of their own that no hook sees.
            if !hooks_look_dead(last_input, LAST_HOOK.get()) || !input_desktop_is_ours() {
                return;
            }
            // While a program that runs as administrator has the focus, Windows keeps its
            // input from the hooks, and new ones do not help. Say it once, not every second.
            if self.reinstalled_at != Some(LAST_HOOK.get()) {
                tracing::warn!("the input hooks see no input; installing them again");
            }
        }
        // The old ones go first, or every event would arrive twice.
        self.hooks = None;
        match install_hooks() {
            Ok(hooks) => {
                self.hooks = Some(hooks);
                HOOK_REINSTALLS.fetch_add(1, Ordering::Relaxed);
                // SAFETY: no preconditions.
                let now = unsafe { GetTickCount() };
                LAST_HOOK.set(now);
                self.reinstalled_at = Some(now);
                // Releases happened while nobody listened.
                release_held();
            }
            Err(e) => {
                tracing::error!(error = %e, "could not install the input hooks; trying again")
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: the timer was created on this thread and is removed once.
        unsafe { KillTimer(null_mut(), self.watchdog) };
    }
}

fn install_hooks() -> Result<(Hook, Hook)> {
    Ok((
        Hook::install(WH_MOUSE_LL, Some(mouse_hook), "mouse hook")?,
        Hook::install(WH_KEYBOARD_LL, Some(keyboard_hook), "keyboard hook")?,
    ))
}

/// Was there input clearly after the last event a hook saw? Both are `GetTickCount` values,
/// which wrap after 49 days.
fn hooks_look_dead(last_input: u32, last_hook: u32) -> bool {
    last_input.wrapping_sub(last_hook) as i32 > DEAD_AFTER_MS as i32
}

/// When Windows last saw input in this session, from any device or program.
fn last_input_tick() -> Option<u32> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` is valid to write to and has its size set.
    (unsafe { GetLastInputInfo(&mut info) } != 0).then_some(info.dwTime)
}

/// `false` while the lock screen, Ctrl+Alt+Del or UAC has the input.
fn input_desktop_is_ours() -> bool {
    // SAFETY: no pointers; the handle is closed right away.
    unsafe {
        let desktop = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
        if desktop.is_null() {
            return false;
        }
        CloseDesktop(desktop);
        true
    }
}

/// Before a grab ends: if the cursor still stands where the grab began, move it to the
/// center, so that it does not switch right back. The router or the peer may have put it
/// somewhere else already; then it stays there.
///
/// Never move the cursor while the grab goes on. An event that is on its way to the hook at
/// that moment makes Windows go on from the old position, while `GetCursorPos` reports the
/// new one. Swallowed events never correct that, so every movement would be off by the
/// distance between the two.
///
/// No `ClipCursor` either: a clip outlives a killed process and would lock the user out.
fn leave_the_edge() {
    if GRABBED_AT.load(Ordering::SeqCst) != pack(WinScreens.cursor_pos()) {
        return;
    }
    // SAFETY: these calls have no preconditions.
    unsafe {
        SetCursorPos(
            GetSystemMetrics(SM_CXSCREEN) / 2,
            GetSystemMetrics(SM_CYSCREEN) / 2,
        )
    };
}

/// A position as one atomic value. (-1, -1) looks like [`NOWHERE`]; the cursor then just
/// stays where it is.
fn pack((x, y): (i32, i32)) -> u64 {
    (u64::from(x as u32) << 32) | u64::from(y as u32)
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
        LAST_HOOK.set(info.time);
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
        if grab && message == WM_MOUSEMOVE {
            count_motion(|m| m.injected += 1);
        }
        return false;
    }
    if message == WM_MOUSEMOVE {
        let (x, y) = (info.pt.x, info.pt.y);
        if !grab {
            emit(RawEvent::MousePos { x, y });
        } else {
            // Only the first one of a grab changes it.
            let _ = GRABBED_AT.compare_exchange(
                NOWHERE,
                pack(cursor),
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
            count_motion(|m| m.add(cursor, (x, y)));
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
        LAST_HOOK.set(info.time);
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

impl Hook {
    /// Test only: what Windows does to a slow hook. `drop` then fails quietly.
    #[cfg(test)]
    fn unhook(&self) {
        // SAFETY: the handle came from SetWindowsHookExW; unhooking twice only fails.
        unsafe { UnhookWindowsHookEx(self.0) };
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: the handle came from SetWindowsHookExW and is released once (twice only
        // in a test, where the second call fails).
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
    fn grabbed_moves_report_motion() {
        let rx = connect();
        let info = at(103, 99);
        assert!(on_mouse(WM_MOUSEMOVE, &info, true, (100, 100)));
        assert_eq!(rx.try_recv(), Ok(RawEvent::MouseDelta { dx: 3, dy: -1 }));
    }

    #[test]
    fn motion_is_counted_only_while_grabbed() {
        let _rx = connect();
        MOTION.take();
        on_mouse(WM_MOUSEMOVE, &at(7, 7), false, (0, 0));
        assert_eq!(MOTION.get(), MotionStats::default());

        on_mouse(WM_MOUSEMOVE, &at(103, 99), true, (100, 100));
        on_mouse(WM_MOUSEMOVE, &at(95, 104), true, (100, 100));
        let mut injected = at(0, 0);
        injected.flags = LLMHF_INJECTED;
        on_mouse(WM_MOUSEMOVE, &injected, true, (100, 100));
        let expected = MotionStats {
            n: 2,
            sum: (-2, 3),
            min: (-5, -1),
            max: (3, 4),
            injected: 1,
            cursor: (100, 100),
            proposed: (95, 104),
        };
        assert_eq!(MOTION.get(), expected);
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
    fn the_cursor_moves_only_when_the_grab_ends() {
        let put = |(x, y)| {
            // SAFETY: no preconditions.
            unsafe { SetCursorPos(x, y) };
        };
        // SAFETY: no preconditions.
        let center = unsafe {
            (
                GetSystemMetrics(SM_CXSCREEN) / 2,
                GetSystemMetrics(SM_CYSCREEN) / 2,
            )
        };
        let before = WinScreens.cursor_pos();
        let (tx, _rx) = bounded(16);
        let mut capture = WinCapture::new();
        capture.start(tx).unwrap();

        put((0, 300));
        capture.set_grab(true);
        std::thread::sleep(std::time::Duration::from_millis(100));
        let during = WinScreens.cursor_pos();
        // What the hook does at the first movement.
        GRABBED_AT.store(pack(during), Ordering::SeqCst);
        capture.set_grab(false);
        let after = WinScreens.cursor_pos();

        // The router chose a place itself.
        put((0, 300));
        capture.set_grab(true);
        GRABBED_AT.store(pack((0, 300)), Ordering::SeqCst);
        capture.move_cursor(10, 200);
        capture.set_grab(false);
        let chosen = WinScreens.cursor_pos();

        capture.stop();
        put(before);
        assert_eq!((during, after, chosen), ((0, 300), center, (10, 200)));
    }

    #[test]
    #[ignore = "hides the real cursor for a moment; run by hand"]
    fn the_cursor_is_hidden_during_a_grab() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetCursorInfo, CURSORINFO, CURSOR_SHOWING,
        };
        let visible = || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let mut info = CURSORINFO {
                cbSize: size_of::<CURSORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: `info` is valid to write to and has its size set.
            assert_ne!(unsafe { GetCursorInfo(&mut info) }, 0);
            info.flags & CURSOR_SHOWING != 0 && !info.hCursor.is_null()
        };
        let (tx, _rx) = bounded(1024);
        let mut capture = WinCapture::new();
        capture.start(tx).unwrap();
        // Programs hide the cursor themselves while the user types; a movement ends that.
        let home = WinScreens.cursor_pos();
        capture.move_cursor(home.0 / 2 + 50, home.1 / 2 + 50);
        let before = visible();
        capture.set_grab(true);
        let during = visible();
        capture.set_grab(false);
        let after = visible();
        // Also when the capture just ends.
        capture.set_grab(true);
        let again = visible();
        capture.stop();
        let stopped = visible();
        // SAFETY: no preconditions.
        unsafe { SetCursorPos(home.0, home.1) };
        assert_eq!(
            (before, during, after, again, stopped),
            (true, false, true, false, true)
        );
    }

    #[test]
    fn dead_hooks_are_noticed_across_the_wrap_of_the_clock() {
        assert!(!hooks_look_dead(5000, 5000));
        assert!(!hooks_look_dead(5000, 4500), "a moment later is normal");
        assert!(
            !hooks_look_dead(4000, 5000),
            "a hook event after the last input"
        );
        assert!(hooks_look_dead(7000, 5000));
        assert!(hooks_look_dead(500, u32::MAX - 1000), "across the wrap");
        assert!(!hooks_look_dead(100, u32::MAX - 100));
    }

    #[test]
    #[ignore = "removes the real hooks and moves the real cursor; run by hand"]
    fn lost_hooks_come_back() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT,
        };
        let nudge = |dx| {
            let mi = MOUSEINPUT {
                dx,
                dwFlags: MOUSEEVENTF_MOVE,
                ..Default::default()
            };
            let input = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 { mi },
            };
            // SAFETY: one valid element with its real size.
            unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
        };
        let (tx, _rx) = bounded(1024);
        let mut capture = WinCapture::new();
        capture.start(tx).unwrap();
        let before = HOOK_REINSTALLS.load(Ordering::SeqCst);
        let (id, _) = capture.thread.as_ref().unwrap();
        // SAFETY: posting to a thread needs no pointers.
        unsafe { PostThreadMessageW(*id, WM_TEST_LOSE_HOOKS, 0, 0) };
        let start = std::time::Instant::now();
        let mut back = false;
        while start.elapsed() < std::time::Duration::from_secs(5) {
            nudge(1);
            nudge(-1);
            std::thread::sleep(std::time::Duration::from_millis(100));
            if HOOK_REINSTALLS.load(Ordering::SeqCst) > before {
                back = true;
                break;
            }
        }
        capture.stop();
        assert!(back, "the watchdog did not put the hooks back");
        assert!(
            start.elapsed() < std::time::Duration::from_secs(3),
            "{:?}",
            start.elapsed()
        );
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
