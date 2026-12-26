//! Edge and coordinate math. Two machines side by side: the peer is on one side of this
//! machine's desktop, and this machine is on the opposite side of the peer's.

use std::path::Path;

use nb_platform::Display;
use serde::{Deserialize, Serialize};

/// Normalized coordinates run from 0 to this across a display.
pub const NORM_MAX: i32 = 65535;

/// Where the peer is, seen from this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
}

impl Side {
    /// The name in `layout.toml` and docs/IPC.md.
    pub fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// Without a `layout.toml`: the Mac is on the left of the Windows PC.
pub const PEER_SIDE: Side = if cfg!(target_os = "macos") {
    Side::Right
} else {
    Side::Left
};

/// Name of the layout file, next to config.toml.
pub const LAYOUT_FILE: &str = "layout.toml";

/// `layout.toml`. Each computer has its own; the UI writes it (docs/IPC.md, `layout.set`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub peer_side: Side,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            peer_side: PEER_SIDE,
        }
    }
}

impl Layout {
    /// The file in `dir`, or the default without one.
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        let path = dir.join(LAYOUT_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text)
                .map_err(|e| anyhow::anyhow!("mistake in {}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(anyhow::anyhow!("could not read {}: {e}", path.display())),
        }
    }

    pub fn save(&self, dir: &Path) -> anyhow::Result<()> {
        crate::config::write_file(&dir.join(LAYOUT_FILE), &toml::to_string(self)?)
    }
}

/// The edge of this machine's desktop that touches the peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    side: Side,
    /// The outermost column of pixels.
    x: i32,
    top: i32,
    height: i32,
}

impl Edge {
    /// The outer edge of the outermost display. `None` without displays.
    pub fn of(displays: &[Display], side: Side) -> Option<Self> {
        let right = |d: &Display| d.x + d.w as i32 - 1;
        let (d, x) = match side {
            Side::Left => displays.iter().min_by_key(|d| d.x).map(|d| (d, d.x)),
            Side::Right => displays
                .iter()
                .max_by_key(|d| right(d))
                .map(|d| (d, right(d))),
        }?;
        Some(Self {
            side,
            x,
            top: d.y,
            height: d.h as i32,
        })
    }

    /// Is the cursor touching (or past) the edge?
    pub fn touches(&self, (x, y): (i32, i32)) -> bool {
        let reached = match self.side {
            Side::Left => x <= self.x,
            Side::Right => x >= self.x,
        };
        reached && y >= self.top && y < self.top + self.height
    }

    /// How far a movement goes towards the peer. Negative means away from it.
    pub fn outward(&self, dx: i32) -> i32 {
        match self.side {
            Side::Left => -dx,
            Side::Right => dx,
        }
    }

    /// Height along the edge, normalized, so that screens of different sizes line up.
    pub fn normalize_y(&self, y: i32) -> i32 {
        let span = i64::from((self.height - 1).max(1));
        let offset = i64::from(y - self.top).clamp(0, span);
        (offset * i64::from(NORM_MAX) / span) as i32
    }

    /// The point `inset` pixels inside the edge at a normalized height.
    pub fn point(&self, norm_y: i32, inset: i32) -> (i32, i32) {
        let span = i64::from((self.height - 1).max(0));
        let max = i64::from(NORM_MAX);
        // Rounded, so that a height survives the trip there and back.
        let y = (i64::from(norm_y.clamp(0, NORM_MAX)) * span + max / 2) / max;
        (self.x - self.outward(inset), self.top + y as i32)
    }

    /// Normalized x of the peer's edge that touches this one.
    pub fn peer_x(&self) -> i32 {
        match self.side {
            Side::Left => NORM_MAX,
            Side::Right => 0,
        }
    }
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
    fn only_the_outermost_display_has_the_edge() {
        let d = [display(0, 0, 1920, 1080), display(-1280, 200, 1280, 720)];
        let left = Edge::of(&d, Side::Left).unwrap();
        assert!(left.touches((-1280, 300)));
        assert!(left.touches((-1283, 300)));
        assert!(!left.touches((0, 300)));
        // Above the leftmost display there is nothing to leave from.
        assert!(!left.touches((-1280, 100)));

        let right = Edge::of(&d, Side::Right).unwrap();
        assert!(right.touches((1919, 0)));
        assert!(!right.touches((1918, 0)));
        assert_eq!(Edge::of(&[], Side::Left), None);
    }

    #[test]
    fn height_scales_between_screens_and_back() {
        let pc = Edge::of(&[display(0, 0, 1920, 1080)], Side::Left).unwrap();
        let mac = Edge::of(&[display(0, 0, 1440, 900)], Side::Right).unwrap();
        let enter = |y| mac.point(pc.normalize_y(y), 0);
        assert_eq!(enter(0), (1439, 0));
        assert_eq!(enter(1079), (1439, 899));
        let (_, middle) = enter(540);
        assert!((449..=450).contains(&middle), "{middle}");
        assert_eq!(pc.point(mac.normalize_y(899), 10), (10, 1079));
        for y in 0..1080 {
            assert_eq!(pc.point(pc.normalize_y(y), 0), (0, y));
        }
        assert_eq!(mac.point(0, 10), (1429, 0));
    }

    #[test]
    fn outward_is_towards_the_peer() {
        let d = [display(0, 0, 100, 100)];
        assert_eq!(Edge::of(&d, Side::Left).unwrap().outward(-3), 3);
        assert_eq!(Edge::of(&d, Side::Right).unwrap().outward(-3), -3);
    }
}
