//! Sleep and wake-up notifications. They come through a callback, so no window is needed.

use std::ffi::c_void;
use std::ptr::null_mut;

use nb_platform::{PlatformError, PowerEvent, Result};
use windows_sys::Win32::System::Power::{
    PowerRegisterSuspendResumeNotification, PowerUnregisterSuspendResumeNotification,
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND,
};

type Callback = Box<dyn Fn(PowerEvent) + Send + Sync>;

/// Calls back until it is dropped.
pub struct WinPowerWatch {
    handle: HPOWERNOTIFY,
    // Windows holds a pointer to the inner box. Dropped after `drop` has unregistered.
    _callback: Box<Callback>,
}

impl WinPowerWatch {
    /// `callback` runs on a thread of Windows and must return quickly: the computer waits
    /// for it before it goes to sleep.
    pub fn start(callback: Callback) -> Result<Self> {
        let callback = Box::new(callback);
        let params = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(notified),
            Context: (&raw const *callback).cast_mut().cast(),
        };
        let mut handle = null_mut();
        // SAFETY: with DEVICE_NOTIFY_CALLBACK the recipient is a pointer to `params`, which
        // is read during the call. The context stays valid until `drop` unregisters.
        let error = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                (&raw const params).cast_mut().cast(),
                &mut handle,
            )
        };
        if error != 0 {
            let error = std::io::Error::from_raw_os_error(error as i32);
            return Err(PlatformError::Os(format!("sleep notifications: {error}")));
        }
        Ok(Self {
            handle: handle as HPOWERNOTIFY,
            _callback: callback,
        })
    }
}

impl Drop for WinPowerWatch {
    fn drop(&mut self) {
        // SAFETY: the handle came from the registration and is released once.
        unsafe { PowerUnregisterSuspendResumeNotification(self.handle) };
    }
}

unsafe extern "system" fn notified(context: *const c_void, kind: u32, _: *const c_void) -> u32 {
    // SAFETY: `context` is the callback box of a `WinPowerWatch` that is still registered.
    let callback = unsafe { &*context.cast::<Callback>() };
    match kind {
        PBT_APMSUSPEND => callback(PowerEvent::Suspend),
        // Sent at every wake-up. PBT_APMRESUMESUSPEND follows only if a user is there.
        PBT_APMRESUMEAUTOMATIC => callback(PowerEvent::Resume),
        _ => {}
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn registers_and_passes_events_on() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let watch = WinPowerWatch::start(Box::new(move |e| s.lock().unwrap().push(e))).unwrap();
        let context: *const Callback = &*watch._callback;
        for kind in [PBT_APMSUSPEND, PBT_APMRESUMEAUTOMATIC, 9999] {
            // SAFETY: the context is what `start` registered, and `watch` is alive.
            unsafe { notified(context.cast(), kind, null_mut()) };
        }
        assert_eq!(
            *seen.lock().unwrap(),
            [PowerEvent::Suspend, PowerEvent::Resume]
        );
    }
}
