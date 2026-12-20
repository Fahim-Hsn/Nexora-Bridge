//! Edge and coordinate math. v0.1 knows one arrangement: the other machine is on the left.

use nb_platform::Display;

/// Normalized coordinates run from 0 to this across a display.
pub const NORM_MAX: i32 = 65535;

/// The left edge of this machine's desktop, where control leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeftEdge {
    x: i32,
    top: i32,
    height: i32,
}

impl LeftEdge {
    /// `None` without displays.
    pub fn of(displays: &[Display]) -> Option<Self> {
        let d = displays.iter().min_by_key(|d| d.x)?;
        Some(Self {
            x: d.x,
            top: d.y,
            height: d.h as i32,
        })
    }

    /// Is the cursor touching (or past) the edge?
    pub fn touches(&self, (x, y): (i32, i32)) -> bool {
        x <= self.x && y >= self.top && y < self.top + self.height
    }

    /// Height along the edge, normalized, so that screens of different sizes line up.
    pub fn normalize_y(&self, y: i32) -> i32 {
        let span = i64::from((self.height - 1).max(1));
        let offset = i64::from(y - self.top).clamp(0, span);
        (offset * i64::from(NORM_MAX) / span) as i32
    }
}

/// Where control enters this machine: a normalized point on its rightmost display.
pub fn entry_point(displays: &[Display], nx: i32, ny: i32) -> Option<(i32, i32)> {
    let d = displays
        .iter()
        .max_by_key(|d| i64::from(d.x) + i64::from(d.w))?;
    let at = |start: i32, size: u32, n: i32| {
        let span = i64::from(size.max(1) - 1);
        start + (i64::from(n.clamp(0, NORM_MAX)) * span / i64::from(NORM_MAX)) as i32
    };
    Some((at(d.x, d.w, nx), at(d.y, d.h, ny)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn display(x: i32, y: i32, w: u32, h: u32) -> Display {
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
    fn edge_is_on_the_leftmost_display_only() {
        let e = LeftEdge::of(&[display(0, 0, 1920, 1080), display(-1280, 200, 1280, 720)]).unwrap();
        assert!(e.touches((-1280, 300)));
        assert!(e.touches((-1283, 300)));
        assert!(!e.touches((0, 300)));
        // Above the leftmost display there is nothing to leave from.
        assert!(!e.touches((-1280, 100)));
        assert_eq!(LeftEdge::of(&[]), None);
    }

    #[test]
    fn height_scales_between_screens() {
        let e = LeftEdge::of(&[display(0, 0, 1920, 1080)]).unwrap();
        let mac = [display(0, 0, 1440, 900)];
        let enter = |y| entry_point(&mac, NORM_MAX, e.normalize_y(y)).unwrap();
        assert_eq!(enter(0), (1439, 0));
        assert_eq!(enter(1079), (1439, 899));
        let (_, middle) = enter(540);
        assert!((449..=450).contains(&middle), "{middle}");
    }

    #[test]
    fn entry_uses_the_rightmost_display() {
        let d = [display(0, 0, 1440, 900), display(1440, -100, 1920, 1080)];
        assert_eq!(entry_point(&d, NORM_MAX, 0), Some((3359, -100)));
        assert_eq!(entry_point(&[], 0, 0), None);
    }
}
