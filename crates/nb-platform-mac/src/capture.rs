//! Input capture with an event tap, which sees and can swallow the input of the whole
//! system. macOS runs the callback on the capture thread, inside its run loop.

use std::cell::{Cell, RefCell};
use std::ffi::c_int;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use core_foundation::base::TCFType;
use core_foundation::runloop::{kCFRunLoopCommonModes, kCFRunLoopDefaultMode, CFRunLoop};
use core_foundation_sys::mach_port::CFMachPortInvalidate;
use core_graphics::display::CGDisplay;
use core_graphics::event::{
    CGEvent, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventType,
    CallbackResult, EventField,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;
use crossbeam_channel::{bounded, Sender};
use foreign_types::ForeignType;
use nb_platform::{Button, InputCapture, Outbox, PlatformError, RawEvent, Result, Sent};
use nb_protocol::keymap::hid_from_mac;

use crate::cursor;
use crate::keyboard::{modifier_is_down, HID_CAPS_LOCK};
use crate::scroll::{NOTCH, PIXELS_PER_NOTCH};

/// How often to retry when the channel to the router is full.
const RETRY: Duration = Duration::from_millis(10);
/// Longest sleep of the run loop. It is woken for events and for `stop`.
const IDLE: Duration = Duration::from_secs(1);

extern "C" {
    // The core-graphics crate drops the bits that tell left from right.
    fn CGEventGetFlags(event: core_graphics::sys::CGEventRef) -> u64;
    fn CGSetLocalEventsSuppressionInterval(seconds: f64) -> i32;
    fn CGEventTapIsEnabled(tap: core_foundation::mach_port::CFMachPortRef) -> bool;
    fn CGEventTapEnable(tap: core_foundation::mach_port::CFMachPortRef, enable: bool);
    fn pthread_set_qos_class_self_np(class: u32, relative_priority: c_int) -> c_int;
}

/// Captures mouse, wheel and keyboard. Needs the Accessibility permission.
///
/// Not captured: the volume keys, and keys typed while an app uses secure input (password
/// fields), which macOS hides from every tap.
#[derive(Default)]
pub struct MacCapture {
    shared: Arc<Shared>,
    thread: Option<(CFRunLoop, JoinHandle<()>)>,
}

#[derive(Default)]
struct Shared {
    /// Swallow local input?
    grab: AtomicBool,
    /// Where the cursor stays during a grab, see [`pack`].
    park: AtomicU64,
    /// The next local movement may contain the length of a jump.
    jumped: AtomicBool,
    /// The cursor is hidden; balances hide and show between threads.
    hidden: AtomicBool,
    stop: AtomicBool,
}

impl Shared {
    fn set_grab(&self, grab: bool) {
        if grab && !self.grab.load(Ordering::SeqCst) {
            if let Some((x, y)) = cursor_pos() {
                self.park.store(pack(x, y), Ordering::SeqCst);
            }
        }
        self.grab.store(grab, Ordering::SeqCst);
        if self.hidden.swap(grab, Ordering::SeqCst) != grab {
            if grab {
                cursor::hide();
            } else {
                let (x, y) = unpack(self.park.load(Ordering::SeqCst));
                cursor::show_at(x, y);
            }
        }
    }

    fn move_cursor(&self, x: i32, y: i32) {
        // In this order, or `hold_cursor` could undo the move.
        self.park.store(pack(x, y), Ordering::SeqCst);
        self.jumped.store(true, Ordering::SeqCst);
        warp(x, y);
    }

    /// Keep the position that the APIs report at the parking place during a grab, so the
    /// edge logic and the injector see where the cursor will come back. The cursor on
    /// screen moves anyway and is hidden instead, see [`cursor`].
    fn hold_cursor(&self) {
        let mut park = self.park.load(Ordering::SeqCst);
        loop {
            let (x, y) = unpack(park);
            warp(x, y);
            // `move_cursor` may have run on the router thread in the meantime.
            let now = self.park.load(Ordering::SeqCst);
            if now == park {
                return;
            }
            park = now;
        }
    }
}

fn cursor_pos() -> Option<(i32, i32)> {
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState).ok()?;
    let at = CGEvent::new(source).ok()?.location();
    Some((at.x.floor() as i32, at.y.floor() as i32))
}

/// Posts no event.
fn warp(x: i32, y: i32) {
    let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(x.into(), y.into()));
}

/// A position in one atomic value.
fn pack(x: i32, y: i32) -> u64 {
    u64::from(x as u32) << 32 | u64::from(y as u32)
}

fn unpack(at: u64) -> (i32, i32) {
    ((at >> 32) as i32, at as i32)
}

impl MacCapture {
    pub fn new() -> Self {
        Self::default()
    }
}

impl InputCapture for MacCapture {
    fn start(&mut self, tx: Sender<RawEvent>) -> Result<()> {
        if self.thread.is_some() {
            return Err(PlatformError::Os("capture is already running".into()));
        }
        if !crate::accessibility_granted() {
            return Err(PlatformError::PermissionMissing("Accessibility"));
        }
        self.shared.stop.store(false, Ordering::SeqCst);
        let shared = self.shared.clone();
        let (ready_tx, ready) = bounded(1);
        let thread = std::thread::Builder::new()
            .name("capture".into())
            .spawn(move || run(tx, shared, &ready_tx))
            .map_err(|e| PlatformError::Os(format!("capture thread: {e}")))?;
        let run_loop = ready
            .recv()
            .map_err(|_| PlatformError::Os("capture thread stopped".into()))??;
        self.thread = Some((run_loop, thread));
        Ok(())
    }

    fn set_grab(&self, grab: bool) {
        self.shared.set_grab(grab);
    }

    fn move_cursor(&self, x: i32, y: i32) {
        self.shared.move_cursor(x, y);
    }

    fn stop(&mut self) {
        self.shared.set_grab(false);
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some((run_loop, thread)) = self.thread.take() {
            run_loop.stop();
            let _ = thread.join();
        }
    }
}

impl Drop for MacCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(tx: Sender<RawEvent>, shared: Arc<Shared>, ready: &Sender<Result<CFRunLoop>>) {
    const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;
    // Every input event of the whole system waits for this thread.
    // SAFETY: only changes the calling thread; the class is a constant of the API.
    unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0) };

    // By default macOS ignores the mouse for 0.25 s after each warp. Deprecated, but the
    // replacement applies to one event source, and a warp has none.
    // SAFETY: only changes a setting of this process.
    unsafe { CGSetLocalEventsSuppressionInterval(0.0) };

    let state = State::new(tx, shared);
    // SAFETY: the tap borrows `state`, which is declared before it and so outlives it. The
    // callback runs only on this thread, because the tap is added only to its run loop.
    let tap = unsafe {
        CGEventTap::new_unchecked(
            CGEventTapLocation::HID,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            WANTED.to_vec(),
            |_, kind, event| state.callback(kind, event),
        )
    };
    let Some((tap, source)) = tap.ok().and_then(|tap| {
        let source = tap.mach_port().create_runloop_source(0).ok()?;
        Some((tap, source))
    }) else {
        let _ = ready.send(Err(PlatformError::Os("CGEventTapCreate".into())));
        return;
    };
    let run_loop = CFRunLoop::get_current();
    // SAFETY: reads a constant of CoreFoundation.
    run_loop.add_source(&source, unsafe { kCFRunLoopCommonModes });
    tap.enable();
    let _ = ready.send(Ok(run_loop));

    let mut wait = IDLE;
    let mut trust = TrustLook::new();
    while !state.shared.stop.load(Ordering::SeqCst) {
        // SAFETY: reads a constant of CoreFoundation.
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, wait, false);
        let said_off = state.disabled.take();
        // macOS does not always say so, for example around sleep. Checked at least once
        // a second (`IDLE`); a cheap call that only reads the tap's state.
        // SAFETY: the port belongs to `tap`, which lives until the end of this function.
        let off = !unsafe { CGEventTapIsEnabled(tap.mach_port().as_concrete_TypeRef()) };
        let tap_off = said_off || off;
        match next_step(tap_off, trust.trusted(tap_off)) {
            Step::Go => {}
            Step::Enable => {
                tap.enable();
                if said_off {
                    tracing::warn!("macOS had disabled the event tap; enabled it again");
                } else {
                    tracing::warn!("the event tap was off without notice; enabled it again");
                }
            }
            Step::Leave => {
                // An active tap of a process that macOS no longer trusts can hold up the
                // input of the whole system. Let go of everything and leave; the daemon
                // notices the lost permission and waits for it.
                tracing::warn!("the Accessibility permission is gone; the event tap is removed");
                let port = tap.mach_port().as_concrete_TypeRef();
                // SAFETY: the port belongs to `tap`, which is still alive.
                unsafe { CGEventTapEnable(port, false) };
                // SAFETY: reads a constant of CoreFoundation.
                CFRunLoop::get_current().remove_source(&source, unsafe { kCFRunLoopCommonModes });
                // SAFETY: as above; an invalid port only stops delivering, and `tap` is
                // dropped right after.
                unsafe { CFMachPortInvalidate(port) };
                // Last: showing the cursor posts an event, which must not wait on the tap.
                state.shared.set_grab(false);
                return;
            }
        }
        wait = if state.outbox.borrow_mut().flush() == Sent::Waiting {
            RETRY
        } else {
            IDLE
        };
    }
    state.shared.set_grab(false);
}

/// What the capture thread does after a turn of its run loop.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// Carry on.
    Go,
    /// The tap is off: switch it on again.
    Enable,
    /// macOS no longer trusts this process: remove the tap and stop capturing.
    Leave,
}

fn next_step(tap_off: bool, trusted: bool) -> Step {
    match (trusted, tap_off) {
        (false, _) => Step::Leave,
        (true, true) => Step::Enable,
        (true, false) => Step::Go,
    }
}

/// How often the trust is asked for while nothing seems wrong.
const TRUST_LOOK: Duration = Duration::from_secs(1);

/// Asks [`crate::accessibility_granted`] at most once per [`TRUST_LOOK`], and always when
/// the tap was switched off, so that a tap is never switched on again for a process that
/// macOS no longer trusts.
struct TrustLook {
    last: Option<Instant>,
    trusted: bool,
}

impl TrustLook {
    fn new() -> Self {
        Self {
            last: None,
            trusted: true,
        }
    }

    fn trusted(&mut self, now_please: bool) -> bool {
        let due = self.last.is_none_or(|at| at.elapsed() >= TRUST_LOOK);
        if now_please || due {
            self.trusted = crate::accessibility_granted();
            self.last = Some(Instant::now());
        }
        self.trusted
    }
}

const WANTED: [CGEventType; 14] = [
    CGEventType::MouseMoved,
    CGEventType::LeftMouseDragged,
    CGEventType::RightMouseDragged,
    CGEventType::OtherMouseDragged,
    CGEventType::LeftMouseDown,
    CGEventType::LeftMouseUp,
    CGEventType::RightMouseDown,
    CGEventType::RightMouseUp,
    CGEventType::OtherMouseDown,
    CGEventType::OtherMouseUp,
    CGEventType::ScrollWheel,
    CGEventType::KeyDown,
    CGEventType::KeyUp,
    CGEventType::FlagsChanged,
];

/// What the callback works with. Only used on the capture thread.
struct State {
    shared: Arc<Shared>,
    outbox: RefCell<Outbox>,
    pid: i64,
    /// macOS has switched the tap off.
    disabled: Cell<bool>,
    // The release of a button or key must go the same way as its press, even if control
    // moved in between, or it is stuck on one side.
    swallowed_buttons: Cell<u128>,
    /// By virtual key code.
    swallowed_keys: Cell<u128>,
    /// Trackpad movement left over from the conversion to wheel units.
    scroll_rest: Cell<(i64, i64)>,
}

impl State {
    fn new(tx: Sender<RawEvent>, shared: Arc<Shared>) -> Self {
        Self {
            shared,
            outbox: RefCell::new(Outbox::new(tx)),
            pid: std::process::id().into(),
            disabled: Cell::new(false),
            swallowed_buttons: Cell::new(0),
            swallowed_keys: Cell::new(0),
            scroll_rest: Cell::new((0, 0)),
        }
    }

    fn callback(&self, kind: CGEventType, event: &CGEvent) -> CallbackResult {
        if matches!(
            kind,
            CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
        ) {
            // `event` is not valid here. Leave the run loop, which enables the tap again.
            self.disabled.set(true);
            CFRunLoop::get_current().stop();
            return CallbackResult::Keep;
        }
        // Skip what our own injector posts, or input would go round in circles.
        if event.get_integer_value_field(EventField::EVENT_SOURCE_UNIX_PROCESS_ID) == self.pid {
            return CallbackResult::Keep;
        }
        if self.on_event(kind, event) {
            if is_motion(kind) {
                self.shared.hold_cursor();
            }
            CallbackResult::Drop
        } else {
            CallbackResult::Keep
        }
    }

    /// Returns `true` if this machine must not see the event.
    fn on_event(&self, kind: CGEventType, event: &CGEvent) -> bool {
        let grab = self.shared.grab.load(Ordering::SeqCst);
        let field = |f| event.get_integer_value_field(f);
        match kind {
            _ if is_motion(kind) => {
                if !grab {
                    let at = event.location();
                    let (x, y) = (at.x.floor() as i32, at.y.floor() as i32);
                    self.emit(RawEvent::MousePos { x, y });
                    // It could look like a push against the edge.
                    if self.shared.jumped.swap(false, Ordering::SeqCst) {
                        return false;
                    }
                }
                let dx = field(EventField::MOUSE_EVENT_DELTA_X) as i32;
                let dy = field(EventField::MOUSE_EVENT_DELTA_Y) as i32;
                if (dx, dy) != (0, 0) {
                    self.emit(RawEvent::MouseDelta { dx, dy });
                }
                grab
            }
            CGEventType::ScrollWheel => {
                if grab {
                    self.scroll(event);
                }
                grab
            }
            CGEventType::KeyDown | CGEventType::KeyUp | CGEventType::FlagsChanged => {
                self.key(kind, event, grab)
            }
            _ => {
                let number = field(EventField::MOUSE_EVENT_BUTTON_NUMBER);
                let Some((btn, down)) = button(kind, number) else {
                    return grab;
                };
                self.emit(RawEvent::Button { btn, down });
                same_way(&self.swallowed_buttons, btn as u32, down, false, grab)
            }
        }
    }

    fn key(&self, kind: CGEventType, event: &CGEvent, grab: bool) -> bool {
        let code = event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u16;
        let hid = hid_from_mac(code);
        if hid == Some(HID_CAPS_LOCK) {
            // Reported once per press, without a release.
            for down in [true, false] {
                let hid = HID_CAPS_LOCK;
                self.emit(RawEvent::Key { hid, down });
            }
            return grab;
        }
        let down = match kind {
            CGEventType::KeyDown => true,
            CGEventType::KeyUp => false,
            _ => {
                // SAFETY: `event` is a valid CGEvent for the duration of the callback.
                let flags = unsafe { CGEventGetFlags(event.as_ptr()) };
                match hid.and_then(|hid| modifier_is_down(hid, flags)) {
                    Some(down) => down,
                    None => return grab, // The fn key
                }
            }
        };
        if let Some(hid) = hid {
            self.emit(RawEvent::Key { hid, down });
        }
        let repeat = event.get_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT) != 0;
        same_way(&self.swallowed_keys, code.into(), down, repeat, grab)
    }

    /// The direction already follows the natural scrolling setting, so the content moves
    /// the same way on both machines.
    fn scroll(&self, event: &CGEvent) {
        let field = |f| event.get_integer_value_field(f);
        // For macOS, positive means up and left.
        let (dx, dy) = if field(EventField::SCROLL_WHEEL_EVENT_IS_CONTINUOUS) != 0 {
            let (mut rest_x, mut rest_y) = self.scroll_rest.get();
            let x = -field(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2);
            let y = field(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1);
            let units = (wheel_units(&mut rest_x, x), wheel_units(&mut rest_y, y));
            self.scroll_rest.set((rest_x, rest_y));
            units
        } else {
            (
                -field(EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_2) * NOTCH,
                field(EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_1) * NOTCH,
            )
        };
        if (dx, dy) != (0, 0) {
            let (dx, dy) = (dx as i32, dy as i32);
            self.emit(RawEvent::Scroll { dx, dy });
        }
    }

    /// Hand an event to the router without blocking.
    fn emit(&self, event: RawEvent) {
        match self.outbox.borrow_mut().push(event) {
            Sent::Done => {}
            // Leave the run loop, which then retries.
            Sent::Waiting => CFRunLoop::get_current().stop(),
            // Nobody can end the grab any more, so do not lock the user out.
            Sent::Closed => self.shared.set_grab(false),
        }
    }
}

fn is_motion(kind: CGEventType) -> bool {
    matches!(
        kind,
        CGEventType::MouseMoved
            | CGEventType::LeftMouseDragged
            | CGEventType::RightMouseDragged
            | CGEventType::OtherMouseDragged
    )
}

/// Pixels to 1/120 notch, keeping the remainder.
fn wheel_units(rest: &mut i64, pixels: i64) -> i64 {
    let total = *rest + pixels * NOTCH;
    *rest = total % PIXELS_PER_NOTCH;
    total / PIXELS_PER_NOTCH
}

/// Decide whether to swallow a press, and give its repeats and release the same answer.
fn same_way(swallowed: &Cell<u128>, index: u32, down: bool, repeat: bool, grab: bool) -> bool {
    let Some(bit) = 1u128.checked_shl(index) else {
        return grab;
    };
    let before = swallowed.get() & bit != 0;
    let swallow = if down && !repeat { grab } else { before };
    if down && swallow {
        swallowed.set(swallowed.get() | bit);
    } else {
        swallowed.set(swallowed.get() & !bit);
    }
    swallow
}

fn button(kind: CGEventType, number: i64) -> Option<(Button, bool)> {
    let other = || match number {
        2 => Some(Button::Middle),
        3 => Some(Button::Back),
        4 => Some(Button::Forward),
        _ => None,
    };
    Some(match kind {
        CGEventType::LeftMouseDown => (Button::Left, true),
        CGEventType::LeftMouseUp => (Button::Left, false),
        CGEventType::RightMouseDown => (Button::Right, true),
        CGEventType::RightMouseUp => (Button::Right, false),
        CGEventType::OtherMouseDown => (other()?, true),
        CGEventType::OtherMouseUp => (other()?, false),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_graphics::event::{CGMouseButton, ScrollEventUnit};
    use crossbeam_channel::Receiver;

    /// Events are built and handed over directly; no tap and no permission is needed.
    struct Rig {
        state: State,
        rx: Receiver<RawEvent>,
    }

    impl Rig {
        fn new(grab: bool) -> Self {
            let (tx, rx) = bounded(16);
            let shared = Arc::new(Shared::default());
            shared.grab.store(grab, Ordering::SeqCst);
            let state = State::new(tx, shared);
            Self { state, rx }
        }

        fn grab(&self, grab: bool) {
            self.state.shared.grab.store(grab, Ordering::SeqCst);
        }

        /// What the router gets, and whether the event was swallowed.
        fn feed(&self, event: &CGEvent) -> (Vec<RawEvent>, bool) {
            let swallowed = self.state.on_event(event.get_type(), event);
            (self.rx.try_iter().collect(), swallowed)
        }
    }

    fn source() -> CGEventSource {
        CGEventSource::new(CGEventSourceStateID::Private).unwrap()
    }

    fn mouse(kind: CGEventType) -> CGEvent {
        let at = CGPoint::new(100.7, 50.0);
        CGEvent::new_mouse_event(source(), kind, at, CGMouseButton::Center).unwrap()
    }

    fn moved(dx: i64, dy: i64) -> CGEvent {
        let e = mouse(CGEventType::MouseMoved);
        e.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_X, dx);
        e.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_Y, dy);
        e
    }

    fn key(code: u16, down: bool) -> CGEvent {
        CGEvent::new_keyboard_event(source(), code, down).unwrap()
    }

    fn scroll(unit: core_graphics::event::CGScrollEventUnit, y: i32, x: i32) -> CGEvent {
        CGEvent::new_scroll_event(source(), unit, 2, y, x, 0).unwrap()
    }

    #[test]
    fn motion_has_a_position_only_while_local() {
        let r = Rig::new(false);
        let delta = RawEvent::MouseDelta { dx: 3, dy: -4 };
        let pos = RawEvent::MousePos { x: 100, y: 50 };
        assert_eq!(r.feed(&moved(3, -4)), (vec![pos, delta], false));
        r.grab(true);
        assert_eq!(r.feed(&moved(3, -4)), (vec![delta], true));
    }

    #[test]
    fn the_jump_of_a_return_is_not_a_movement() {
        let r = Rig::new(true);
        r.state.shared.jumped.store(true, Ordering::SeqCst);
        let delta = RawEvent::MouseDelta { dx: 900, dy: 0 };
        let pos = RawEvent::MousePos { x: 100, y: 50 };
        // The grab ends a moment after the jump; a movement in between still counts.
        assert_eq!(r.feed(&moved(900, 0)), (vec![delta], true));
        r.grab(false);
        assert_eq!(r.feed(&moved(900, 0)), (vec![pos], false));
        assert_eq!(r.feed(&moved(900, 0)), (vec![pos, delta], false));
    }

    #[test]
    fn positions_left_of_the_main_display_survive_packing() {
        for (x, y) in [(0, 0), (-1920, 1079), (1439, -900), (i32::MIN, i32::MAX)] {
            assert_eq!(unpack(pack(x, y)), (x, y));
        }
    }

    #[test]
    fn a_release_goes_the_same_way_as_its_press() {
        let r = Rig::new(false);
        let press = |down| RawEvent::Button {
            btn: Button::Left,
            down,
        };
        let (down, up) = (CGEventType::LeftMouseDown, CGEventType::LeftMouseUp);
        assert_eq!(r.feed(&mouse(down)), (vec![press(true)], false));
        r.grab(true);
        assert_eq!(r.feed(&mouse(up)), (vec![press(false)], false));
        assert_eq!(r.feed(&mouse(down)), (vec![press(true)], true));
        r.grab(false);
        assert_eq!(r.feed(&mouse(up)), (vec![press(false)], true));
        assert_eq!(r.feed(&mouse(up)), (vec![press(false)], false));
    }

    #[test]
    fn repeats_follow_the_first_press() {
        let r = Rig::new(false);
        let a = |down| RawEvent::Key { hid: 0x04, down };
        assert_eq!(r.feed(&key(0, true)), (vec![a(true)], false));
        r.grab(true);
        let repeat = key(0, true);
        repeat.set_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT, 1);
        assert_eq!(r.feed(&repeat), (vec![a(true)], false));
        assert_eq!(r.feed(&key(0, false)), (vec![a(false)], false));
        assert_eq!(r.feed(&key(0, true)), (vec![a(true)], true));
    }

    #[test]
    fn modifiers_are_told_apart() {
        let r = Rig::new(true);
        let shift = |hid, down| (vec![RawEvent::Key { hid, down }], true);
        assert_eq!(r.feed(&key(0x38, true)), shift(0xE1, true));
        assert_eq!(r.feed(&key(0x38, false)), shift(0xE1, false));
        assert_eq!(r.feed(&key(0x3C, true)), shift(0xE5, true));
    }

    #[test]
    fn caps_lock_is_a_press_and_a_release() {
        let hid = HID_CAPS_LOCK;
        let both = [true, false].map(|down| RawEvent::Key { hid, down });
        assert_eq!(Rig::new(true).feed(&key(0x39, true)), (both.to_vec(), true));
    }

    #[test]
    fn scrolling_is_converted_to_wheel_units() {
        let event = |dx, dy| vec![RawEvent::Scroll { dx, dy }];
        let r = Rig::new(true);
        let lines = scroll(ScrollEventUnit::LINE, 1, 0);
        assert_eq!(r.feed(&lines), (event(0, 120), true));
        let lines = scroll(ScrollEventUnit::LINE, 0, 2);
        assert_eq!(r.feed(&lines), (event(-240, 0), true));
        // Trackpad: 48 pixels in small steps are one notch.
        let mut sum = 0;
        for _ in 0..48 {
            for e in r.feed(&scroll(ScrollEventUnit::PIXEL, 1, 0)).0 {
                if let RawEvent::Scroll { dy, .. } = e {
                    sum += dy;
                }
            }
        }
        assert_eq!(sum, 120);
        r.grab(false);
        assert_eq!(r.feed(&lines), (vec![], false));
    }

    #[test]
    fn a_missing_router_ends_the_grab() {
        let mut r = Rig::new(true);
        r.rx = crossbeam_channel::never();
        r.feed(&moved(1, 0));
        assert!(!r.state.shared.grab.load(Ordering::SeqCst));
    }

    #[test]
    fn a_tap_is_never_switched_on_without_trust() {
        assert_eq!(next_step(true, false), Step::Leave);
        assert_eq!(next_step(false, false), Step::Leave);
        assert_eq!(next_step(true, true), Step::Enable);
        assert_eq!(next_step(false, true), Step::Go);
    }

    #[test]
    fn the_trust_is_cheap_to_ask() {
        let start = Instant::now();
        for _ in 0..100 {
            let _ = crate::accessibility_granted();
        }
        let each = start.elapsed() / 100;
        eprintln!("AXIsProcessTrusted takes {each:?}");
        assert!(each < Duration::from_millis(5));
    }

    #[test]
    fn extra_buttons() {
        let down = CGEventType::OtherMouseDown;
        assert_eq!(button(down, 3), Some((Button::Back, true)));
        assert_eq!(button(down, 9), None);
    }
}
