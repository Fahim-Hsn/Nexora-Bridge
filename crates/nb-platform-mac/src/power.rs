//! Sleep and wake-up notifications from IOKit (`IORegisterForSystemPower`). A plain C API:
//! no AppKit and no window. The notifications arrive on a thread of our own, inside its
//! run loop.
//!
//! The lock screen is looked at once a second on the same thread. macOS announces it only in
//! the distributed notification center, which delivers on the main thread's run loop; the
//! daemon's main thread does not run one.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::runloop::{kCFRunLoopDefaultMode, CFRunLoop, CFRunLoopSource};
use core_foundation::string::CFString;
use core_foundation_sys::dictionary::CFDictionaryRef;
use core_foundation_sys::runloop::CFRunLoopSourceRef;
use crossbeam_channel::bounded;
use nb_platform::{PlatformError, PowerEvent, Result};

type Callback = Box<dyn Fn(PowerEvent) + Send + Sync>;
type IoConnect = u32;
type IoObject = u32;
type NotificationPort = *mut c_void;

// IOKit/IOMessage.h: iokit_common_msg(n) = 0xE0000000 | n.
const CAN_SYSTEM_SLEEP: u32 = 0xE000_0270;
const SYSTEM_WILL_SLEEP: u32 = 0xE000_0280;
const SYSTEM_HAS_POWERED_ON: u32 = 0xE000_0300;

/// Longest sleep of the run loop, and so how late a locked screen is seen; `drop` also stops
/// it at once.
const IDLE: Duration = Duration::from_secs(1);

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IORegisterForSystemPower(
        refcon: *mut c_void,
        port: *mut NotificationPort,
        callback: extern "C" fn(*mut c_void, IoObject, u32, *mut c_void),
        notifier: *mut IoObject,
    ) -> IoConnect;
    fn IODeregisterForSystemPower(notifier: *mut IoObject) -> i32;
    fn IOAllowPowerChange(root_port: IoConnect, notification_id: isize) -> i32;
    fn IOServiceClose(connect: IoConnect) -> i32;
    fn IONotificationPortGetRunLoopSource(port: NotificationPort) -> CFRunLoopSourceRef;
    fn IONotificationPortDestroy(port: NotificationPort);
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
}

/// What the IOKit callback needs. Lives on the watch thread's stack for as long as the
/// registration does.
struct Context {
    callback: Callback,
    /// Needed to allow sleep; set right after the registration returns it.
    root_port: AtomicU32,
}

/// Calls back until it is dropped.
pub struct MacPowerWatch {
    stop: Arc<AtomicBool>,
    run_loop: CFRunLoop,
    thread: Option<JoinHandle<()>>,
}

impl MacPowerWatch {
    /// `callback` runs on the watch thread and must return quickly: macOS waits for the
    /// answer before it goes to sleep. If the screen is locked already, it gets
    /// `ScreenLocked` at once.
    pub fn start(callback: Callback) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready) = bounded(1);
        let s = stop.clone();
        let thread = std::thread::Builder::new()
            .name("power-watch".into())
            .spawn(move || run(callback, &s, &ready_tx))
            .map_err(|e| PlatformError::Os(format!("power watch thread: {e}")))?;
        match ready.recv() {
            Ok(Ok(run_loop)) => Ok(Self {
                stop,
                run_loop,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err(PlatformError::Os("power watch thread ended".into())),
        }
    }
}

impl Drop for MacPowerWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Safe from any thread. If the loop is not running yet, `IDLE` ends it.
        self.run_loop.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    callback: Callback,
    stop: &AtomicBool,
    ready: &crossbeam_channel::Sender<Result<CFRunLoop>>,
) {
    let context = Context {
        callback,
        root_port: AtomicU32::new(0),
    };
    let mut port: NotificationPort = std::ptr::null_mut();
    let mut notifier: IoObject = 0;
    // SAFETY: the out pointers are valid locals. `context` outlives the registration: it is
    // removed below, before `context` goes out of scope, and the callback only runs on this
    // thread, inside the run loop.
    let root_port = unsafe {
        IORegisterForSystemPower(
            (&raw const context).cast_mut().cast(),
            &mut port,
            notified,
            &mut notifier,
        )
    };
    if root_port == 0 {
        let _ = ready.send(Err(PlatformError::Os("IORegisterForSystemPower".into())));
        return;
    }
    context.root_port.store(root_port, Ordering::SeqCst);

    // SAFETY: `port` came from the registration above; the source belongs to the port
    // (get rule), and the wrapper retains it while it is used.
    let source =
        unsafe { CFRunLoopSource::wrap_under_get_rule(IONotificationPortGetRunLoopSource(port)) };
    let run_loop = CFRunLoop::get_current();
    // SAFETY: reads a constant of CoreFoundation.
    let mode = unsafe { kCFRunLoopDefaultMode };
    run_loop.add_source(&source, mode);
    let _ = ready.send(Ok(run_loop.clone()));

    let mut screen = Screen::default();
    while !stop.load(Ordering::SeqCst) {
        if let Some(event) = screen.look(screen_is_locked()) {
            (context.callback)(event);
        }
        CFRunLoop::run_in_mode(mode, IDLE, false);
    }

    run_loop.remove_source(&source, mode);
    drop(source);
    // SAFETY: undoes the registration once, in the order of Apple's sample code. Afterwards
    // the callback can no longer run, so `context` may be dropped.
    unsafe {
        IODeregisterForSystemPower(&mut notifier);
        IOServiceClose(root_port);
        IONotificationPortDestroy(port);
    }
}

extern "C" fn notified(
    refcon: *mut c_void,
    _service: IoObject,
    message: u32,
    argument: *mut c_void,
) {
    // SAFETY: `refcon` is the `Context` registered in `run`, alive while it is registered.
    let context = unsafe { &*refcon.cast::<Context>() };
    let event = match message {
        SYSTEM_WILL_SLEEP => Some(PowerEvent::Suspend),
        SYSTEM_HAS_POWERED_ON => Some(PowerEvent::Resume),
        _ => None,
    };
    if let Some(event) = event {
        (context.callback)(event);
    }
    // Both must be answered, or macOS waits 30 s before it sleeps. A daemon has no reason
    // to keep the computer awake.
    if matches!(message, CAN_SYSTEM_SLEEP | SYSTEM_WILL_SLEEP) {
        let root_port = context.root_port.load(Ordering::SeqCst);
        // SAFETY: the port is the one from the registration; the argument is the
        // notification ID that IOKit passed for this message.
        unsafe { IOAllowPowerChange(root_port, argument as isize) };
    }
}

/// Turns the state of the lock screen into events. Starts unlocked, so a daemon that starts
/// behind the lock screen, for example when launchd restarts it, reports it too.
#[derive(Default)]
struct Screen {
    locked: bool,
}

impl Screen {
    fn look(&mut self, locked: bool) -> Option<PowerEvent> {
        if locked == self.locked {
            return None;
        }
        self.locked = locked;
        Some(if locked {
            PowerEvent::ScreenLocked
        } else {
            PowerEvent::ScreenUnlocked
        })
    }
}

/// Whether the lock screen covers the user's session now.
fn screen_is_locked() -> bool {
    // SAFETY: no arguments; returns a new dictionary, or null outside a window server
    // session.
    let session = unsafe { CGSessionCopyCurrentDictionary() };
    if session.is_null() {
        return false;
    }
    // SAFETY: `session` is a valid dictionary that we own (create rule); the wrapper
    // releases it.
    let session: CFDictionary = unsafe { CFDictionary::wrap_under_create_rule(session) };
    let key = CFString::from_static_string("CGSSessionScreenIsLocked");
    // The key is there only while the screen is locked.
    session.find(key.as_CFTypeRef()).is_some_and(|value| {
        // SAFETY: the value of this key is a CFBoolean, kept alive by the dictionary.
        bool::from(unsafe { CFBoolean::wrap_under_get_rule((*value).cast()) })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_and_stops() {
        // Real sleep is part of the gate; this checks the registration and a clean stop.
        let watch = MacPowerWatch::start(Box::new(|_| {})).unwrap();
        let started = std::time::Instant::now();
        drop(watch);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn only_changes_of_the_lock_screen_are_reported() {
        let mut screen = Screen::default();
        assert_eq!(screen.look(false), None);
        assert_eq!(screen.look(true), Some(PowerEvent::ScreenLocked));
        assert_eq!(screen.look(true), None);
        assert_eq!(screen.look(false), Some(PowerEvent::ScreenUnlocked));
        assert_eq!(screen.look(false), None);
    }

    #[test]
    fn a_daemon_started_behind_the_lock_screen_reports_it() {
        assert_eq!(Screen::default().look(true), Some(PowerEvent::ScreenLocked));
    }

    #[test]
    fn the_lock_screen_can_be_read() {
        // The tests run in an unlocked session; this checks the call and the key.
        assert!(!screen_is_locked());
    }
}
