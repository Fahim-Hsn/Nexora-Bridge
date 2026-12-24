//! Wheel notches to the pixel amounts of a macOS scroll event.

use std::time::{Duration, Instant};

use core_foundation::base::TCFType;
use core_foundation::string::CFString;
use core_foundation_sys::preferences::{
    kCFPreferencesCurrentApplication, CFPreferencesAppSynchronize, CFPreferencesGetAppBooleanValue,
};

/// Wheel units (1/120 notch) per notch.
pub const NOTCH: i64 = 120;
/// Roughly three lines of text, the distance of one notch on Windows.
pub const PIXELS_PER_NOTCH: i64 = 48;
/// After a pause this long, read the natural scrolling setting again.
const REREAD_AFTER: Duration = Duration::from_secs(1);

/// Turns wheel units into pixels and keeps what is left over, so that slow turns of a
/// high-resolution wheel are not lost.
#[derive(Debug, Default)]
pub struct Wheel {
    /// Left over, in 1/`NOTCH` pixel.
    rest_x: i64,
    rest_y: i64,
    natural: bool,
    last: Option<Instant>,
}

impl Wheel {
    /// Read the user's setting if the wheel has been still for a while. macOS applies it
    /// to real mice only, not to posted events (docs/DECISIONS.md).
    pub fn refresh_setting(&mut self, now: Instant) {
        if self
            .last
            .is_none_or(|t| now.duration_since(t) > REREAD_AFTER)
        {
            self.natural = natural_scrolling();
        }
        self.last = Some(now);
    }

    /// Pixels for the vertical and horizontal axis of the event. For macOS, positive
    /// means towards the top and the left of the document.
    pub fn pixels(&mut self, dx: i32, dy: i32) -> (i32, i32) {
        let sign = if self.natural { -1 } else { 1 };
        let vertical = whole_pixels(&mut self.rest_y, sign * i64::from(dy));
        let horizontal = whole_pixels(&mut self.rest_x, -sign * i64::from(dx));
        (vertical, horizontal)
    }
}

fn whole_pixels(rest: &mut i64, units: i64) -> i32 {
    let total = *rest + units * PIXELS_PER_NOTCH;
    *rest = total % NOTCH;
    (total / NOTCH) as i32
}

/// System Settings > Mouse > Natural scrolling. On unless the user turned it off.
fn natural_scrolling() -> bool {
    let key = CFString::from_static_string("com.apple.swipescrolldirection");
    let mut exists = 0;
    // SAFETY: `key` is a valid CFString that outlives both calls, the application id is a
    // constant of CoreFoundation, and `exists` is a valid place for one Boolean.
    let on = unsafe {
        CFPreferencesAppSynchronize(kCFPreferencesCurrentApplication);
        CFPreferencesGetAppBooleanValue(
            key.as_concrete_TypeRef(),
            kCFPreferencesCurrentApplication,
            &mut exists,
        )
    };
    exists == 0 || on != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wheel(natural: bool) -> Wheel {
        Wheel {
            natural,
            ..Wheel::default()
        }
    }

    #[test]
    fn direction_follows_the_setting() {
        // Wheel up shows what is above, wheel right what is on the right.
        assert_eq!(wheel(false).pixels(0, 120), (48, 0));
        assert_eq!(wheel(false).pixels(120, 0), (0, -48));
        assert_eq!(wheel(true).pixels(0, 120), (-48, 0));
        assert_eq!(wheel(true).pixels(120, 0), (0, 48));
    }

    #[test]
    fn small_steps_add_up_to_a_notch() {
        for step in [1, 7, 30, -1, -30] {
            let mut w = wheel(false);
            let (mut x, mut y) = (0, 0);
            for _ in 0..120 {
                let (v, h) = w.pixels(step, step);
                y += v;
                x += h;
            }
            assert_eq!((x, y), (-48 * step, 48 * step), "step {step}");
        }
    }

    #[test]
    fn turning_back_returns_to_the_start() {
        let mut w = wheel(false);
        let there: i32 = (0..5).map(|_| w.pixels(0, 7).0).sum();
        let back: i32 = (0..5).map(|_| w.pixels(0, -7).0).sum();
        assert_eq!(there + back, 0);
    }
}
