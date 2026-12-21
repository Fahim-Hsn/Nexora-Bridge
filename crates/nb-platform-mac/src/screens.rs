//! Display geometry in logical points, the unit macOS uses for cursor positions.

use core_graphics::display::CGDisplay;
use core_graphics::event::CGEvent;
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use nb_platform::{Display, ScreenInfo};

pub struct MacScreens;

impl ScreenInfo for MacScreens {
    fn displays(&self) -> Vec<Display> {
        CGDisplay::active_displays()
            .unwrap_or_default()
            .into_iter()
            .map(|id| {
                let display = CGDisplay::new(id);
                let b = display.bounds();
                let scale = display.display_mode().map_or(1.0, |m| {
                    m.pixel_width() as f64 / (m.width() as f64).max(1.0)
                });
                Display {
                    id,
                    x: b.origin.x as i32,
                    y: b.origin.y as i32,
                    w: b.size.width as u32,
                    h: b.size.height as u32,
                    scale_milli: (scale * 1000.0) as u32,
                }
            })
            .collect()
    }

    fn cursor_pos(&self) -> (i32, i32) {
        let (x, y) = cursor().unwrap_or_default();
        (x as i32, y as i32)
    }
}

/// Current cursor position, with the fraction macOS keeps.
pub(crate) fn cursor() -> Option<(f64, f64)> {
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState).ok()?;
    let p = CGEvent::new(source).ok()?.location();
    Some((p.x, p.y))
}

/// Move `(x, y)` to the nearest point that is on some display.
pub(crate) fn clamp(displays: &[Display], (x, y): (f64, f64)) -> (f64, f64) {
    let mut best = (x, y);
    let mut best_distance = f64::INFINITY;
    for d in displays {
        let (left, top) = (f64::from(d.x), f64::from(d.y));
        // The last addressable point is one less than the far edge.
        let cx = x.clamp(left, left + f64::from(d.w.max(1) - 1));
        let cy = y.clamp(top, top + f64::from(d.h.max(1) - 1));
        let distance = (cx - x).powi(2) + (cy - y).powi(2);
        if distance < best_distance {
            (best, best_distance) = ((cx, cy), distance);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(x: i32, y: i32, w: u32, h: u32) -> Display {
        Display {
            id: 0,
            x,
            y,
            w,
            h,
            scale_milli: 1000,
        }
    }

    #[test]
    fn clamps_to_the_nearest_display() {
        let d = [display(0, 0, 1440, 900), display(1440, 0, 1920, 1080)];
        assert_eq!(clamp(&d, (700.0, 500.0)), (700.0, 500.0));
        assert_eq!(clamp(&d, (-50.0, 950.0)), (0.0, 899.0));
        // Crossing between displays is allowed.
        assert_eq!(clamp(&d, (1500.0, 1000.0)), (1500.0, 1000.0));
        assert_eq!(clamp(&d, (9999.0, -5.0)), (3359.0, 0.0));
    }

    #[test]
    fn no_displays_leaves_the_point_alone() {
        assert_eq!(clamp(&[], (5.0, 6.0)), (5.0, 6.0));
    }
}
