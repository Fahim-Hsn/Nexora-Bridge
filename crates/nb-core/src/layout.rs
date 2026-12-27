//! Edge and coordinate math. The peer touches one side of this machine's desktop, possibly
//! shifted along it, and this machine touches the opposite side of the peer's.
//!
//! Positions along an edge are normalized, and the two edges count as equally long, so that
//! screens of different sizes line up.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use nb_platform::Display;
use nb_protocol::Msg;
pub use nb_protocol::Side;
use serde::{Deserialize, Serialize};

/// Normalized coordinates run from 0 to this across a display.
pub const NORM_MAX: i32 = 65535;

/// The largest [`Layout::shift`]: a tenth of the edges still touches.
pub const MAX_SHIFT: i16 = 900;

/// Without a `layout.toml`: the Mac is on the left of the Windows PC.
pub const PEER_SIDE: Side = if cfg!(target_os = "macos") {
    Side::Right
} else {
    Side::Left
};

/// Name of the layout file, next to config.toml.
pub const LAYOUT_FILE: &str = "layout.toml";

/// `layout.toml`: where the peer is, seen from this machine. Each computer has its own, and
/// the daemons keep the two mirrored (see [`Layout::settle`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub peer_side: Side,
    /// How far the peer is shifted along the edge, down or to the right, in thousandths of
    /// the edge.
    #[serde(default)]
    pub shift: i16,
    /// Goes up with every change by the user; the newer layout of the two computers counts.
    #[serde(default)]
    pub rev: u32,
}

impl Default for Layout {
    fn default() -> Self {
        PEER_SIDE.into()
    }
}

impl From<Side> for Layout {
    fn from(peer_side: Side) -> Self {
        Self {
            peer_side,
            shift: 0,
            rev: 0,
        }
    }
}

impl Layout {
    /// The file in `dir`, or the default without one.
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        let path = dir.join(LAYOUT_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str::<Self>(&text)
                .map(Self::checked)
                .map_err(|e| anyhow::anyhow!("mistake in {}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(anyhow::anyhow!("could not read {}: {e}", path.display())),
        }
    }

    pub fn save(&self, dir: &Path) -> anyhow::Result<()> {
        crate::config::write_file(&dir.join(LAYOUT_FILE), &toml::to_string(self)?)
    }

    fn checked(self) -> Self {
        Self {
            shift: self.shift.clamp(-MAX_SHIFT, MAX_SHIFT),
            ..self
        }
    }

    /// What the user chose, as the next change after this layout.
    pub fn changed_to(self, peer_side: Side, shift: i16) -> Self {
        Self {
            peer_side,
            shift,
            rev: self.rev.saturating_add(1),
        }
        .checked()
    }

    /// The same arrangement seen from the other computer.
    fn mirrored(self) -> Self {
        Self {
            peer_side: self.peer_side.opposite(),
            shift: -self.shift,
            ..self
        }
    }

    /// The layout for this computer once the peer has told its own. The newer one counts. If
    /// both were changed apart from each other, both computers pick the same one of the two.
    fn settle(self, peer: Self) -> Self {
        let peer = peer.checked();
        let rank = |l: Self| (l.rev, l.peer_side, l.shift);
        if rank(peer) > rank(self) && peer.mirrored() != self {
            peer.mirrored()
        } else {
            self
        }
    }

    pub fn msg(self) -> Msg {
        Msg::Layout {
            side: self.peer_side,
            shift: self.shift,
            rev: self.rev,
        }
    }
}

/// The layout in use, shared by the router, the receiver and the UI server without locks.
#[derive(Debug)]
pub struct SharedLayout(AtomicU64);

impl Default for SharedLayout {
    fn default() -> Self {
        Self::new(Layout::default())
    }
}

impl SharedLayout {
    pub fn new(layout: Layout) -> Self {
        Self(AtomicU64::new(Self::pack(layout)))
    }

    pub fn get(&self) -> Layout {
        Self::unpack(self.0.load(Ordering::SeqCst))
    }

    pub fn set(&self, layout: Layout) {
        self.0.store(Self::pack(layout), Ordering::SeqCst);
    }

    /// The peer told its layout. Returns the new one if it replaces ours.
    pub fn hear(&self, peer: Layout) -> Option<Layout> {
        let mut old = self.0.load(Ordering::SeqCst);
        loop {
            let ours = Self::unpack(old);
            let new = ours.settle(peer);
            if new == ours {
                return None;
            }
            // Fails only if the UI has just changed it.
            let swap =
                self.0
                    .compare_exchange(old, Self::pack(new), Ordering::SeqCst, Ordering::SeqCst);
            match swap {
                Ok(_) => return Some(new),
                Err(now) => old = now,
            }
        }
    }

    fn pack(l: Layout) -> u64 {
        let side = match l.peer_side {
            Side::Left => 0,
            Side::Right => 1,
            Side::Top => 2,
            Side::Bottom => 3,
        };
        u64::from(l.rev) << 32 | u64::from(l.shift as u16) << 16 | side
    }

    fn unpack(v: u64) -> Layout {
        Layout {
            peer_side: match v & 0xFFFF {
                0 => Side::Left,
                1 => Side::Right,
                2 => Side::Top,
                _ => Side::Bottom,
            },
            shift: (v >> 16) as u16 as i16,
            rev: (v >> 32) as u32,
        }
    }
}

/// Enough for eight displays in any arrangement. A fixed number, so that an [`Edge`] can be
/// copied without allocating.
const MAX_PARTS: usize = 16;

/// A stretch of the edge that belongs to one display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Part {
    /// Along the edge, `to` not included.
    from: i32,
    to: i32,
    /// The outermost column (left, right) or row (top, bottom) of pixels.
    line: i32,
}

/// The edge of this machine's desktop that touches the peer: its outline on that side. With
/// displays of different sizes or heights it has steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    side: Side,
    /// In order; only the first `count` are used.
    parts: [Part; MAX_PARTS],
    count: usize,
    /// Where the edge starts and how long it is, along itself.
    start: i32,
    len: i32,
    /// Where the peer's edge starts on this one, normalized.
    shift: i32,
}

impl Edge {
    /// The outline of all displays. `None` without displays.
    pub fn of(displays: &[Display], layout: impl Into<Layout>) -> Option<Self> {
        let layout = layout.into();
        let side = layout.peer_side;
        // Each display as (from, to, line).
        let spans: Vec<(i32, i32, i32)> = displays
            .iter()
            .filter(|d| d.w > 0 && d.h > 0)
            .map(|d| {
                let (right, bottom) = (d.x + d.w as i32, d.y + d.h as i32);
                match side {
                    Side::Left => (d.y, bottom, d.x),
                    Side::Right => (d.y, bottom, right - 1),
                    Side::Top => (d.x, right, d.y),
                    Side::Bottom => (d.x, right, bottom - 1),
                }
            })
            .collect();
        // Between two neighboring ends the same display is the outermost one.
        let mut ends: Vec<i32> = spans.iter().flat_map(|s| [s.0, s.1]).collect();
        ends.sort_unstable();
        ends.dedup();
        let mut parts = [Part::default(); MAX_PARTS];
        let mut count = 0;
        for pair in ends.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            let lines = spans
                .iter()
                .filter(|s| s.0 <= from && to <= s.1)
                .map(|s| s.2);
            let line = match side {
                Side::Left | Side::Top => lines.min(),
                Side::Right | Side::Bottom => lines.max(),
            };
            let Some(line) = line else {
                continue; // A gap between displays.
            };
            match parts[..count].last_mut() {
                Some(last) if last.line == line && last.to == from => last.to = to,
                _ if count < MAX_PARTS => {
                    parts[count] = Part { from, to, line };
                    count += 1;
                }
                _ => break,
            }
        }
        let start = parts[..count].first()?.from;
        Some(Self {
            side,
            parts,
            count,
            start,
            len: parts[..count].last()?.to - start,
            // Rounds towards zero, so that both computers get the same distance.
            shift: i32::from(layout.shift) * NORM_MAX / 1000,
        })
    }

    /// The part at a position along the edge, or the nearest one.
    fn part(&self, along: i32) -> Part {
        let distance = |p: &&Part| (p.from - along).max(along - (p.to - 1)).max(0);
        let parts = &self.parts[..self.count];
        parts
            .iter()
            .min_by_key(distance)
            .copied()
            .unwrap_or_default()
    }

    /// Splits a point or a movement into (across the edge, along it).
    fn split(&self, (x, y): (i32, i32)) -> (i32, i32) {
        if self.side.is_vertical() {
            (y, x)
        } else {
            (x, y)
        }
    }

    /// Is the cursor touching (or past) the part of the edge where the peer is?
    pub fn touches(&self, cursor: (i32, i32)) -> bool {
        let (across, along) = self.split(cursor);
        let part = self.part(along);
        let reached = match self.side {
            Side::Left | Side::Top => across <= part.line,
            Side::Right | Side::Bottom => across >= part.line,
        };
        reached
            && (part.from..part.to).contains(&along)
            && (0..=NORM_MAX).contains(&(self.normalize(along) - self.shift))
    }

    /// Where a movement was going: `before` plus the movement across the edge, but `after`
    /// along it.
    pub fn aim(&self, before: (i32, i32), delta: (i32, i32), after: (i32, i32)) -> (i32, i32) {
        if self.side.is_vertical() {
            (after.0, before.1.saturating_add(delta.1))
        } else {
            (before.0.saturating_add(delta.0), after.1)
        }
    }

    /// How far a movement goes towards the peer. Negative means away from it.
    pub fn outward(&self, delta: (i32, i32)) -> i32 {
        let (across, _) = self.split(delta);
        match self.side {
            Side::Left | Side::Top => across.saturating_neg(),
            Side::Right | Side::Bottom => across,
        }
    }

    fn normalize(&self, along: i32) -> i32 {
        let span = i64::from((self.len - 1).max(1));
        let offset = (i64::from(along) - i64::from(self.start)).clamp(0, span);
        (offset * i64::from(NORM_MAX) / span) as i32
    }

    /// The position on the peer's edge next to `cursor`, or the nearest one.
    pub fn to_peer(&self, cursor: (i32, i32)) -> i32 {
        let (_, along) = self.split(cursor);
        (self.normalize(along) - self.shift).clamp(0, NORM_MAX)
    }

    /// The middle of the part where the edges touch, as a position on the peer's edge.
    pub fn middle(&self) -> i32 {
        (NORM_MAX - self.shift) / 2
    }

    /// The point `inset` pixels inside this edge at a position the peer sent.
    pub fn point(&self, pos: i32, inset: i32) -> (i32, i32) {
        let span = i64::from((self.len - 1).max(0));
        let max = i64::from(NORM_MAX);
        // Rounded, so that a position survives the trip there and back.
        let along = (i64::from(pos.clamp(0, NORM_MAX)) * span + max / 2) / max;
        let along = self.start + along as i32;
        let part = self.part(along);
        // In a gap between displays there is nothing to stand on.
        let along = along.clamp(part.from, part.to - 1);
        let across = match self.side {
            Side::Left | Side::Top => part.line + inset,
            Side::Right | Side::Bottom => part.line - inset,
        };
        if self.side.is_vertical() {
            (along, across)
        } else {
            (across, along)
        }
    }

    /// `x` and `y` of the `Enter` at a position on the peer's edge.
    pub fn enter_at(&self, pos: i32) -> (i32, i32) {
        match self.side {
            Side::Left => (NORM_MAX, pos),
            Side::Right => (0, pos),
            Side::Top => (pos, NORM_MAX),
            Side::Bottom => (pos, 0),
        }
    }

    /// The position on this edge in the `x` and `y` of the peer's `Enter`.
    pub fn entered_at(&self, enter: (i32, i32)) -> i32 {
        self.split(enter).1
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Top, Side::Bottom];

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

    fn layout(peer_side: Side, shift: i16, rev: u32) -> Layout {
        Layout {
            peer_side,
            shift,
            rev,
        }
    }

    #[test]
    fn the_edge_is_the_outline_of_all_displays() {
        // A smaller display on the left of the main one, in the middle of its height.
        let d = [display(0, 0, 1920, 1080), display(-1280, 200, 1280, 720)];
        let left = Edge::of(&d, Side::Left).unwrap();
        assert!(left.touches((-1280, 300)));
        assert!(left.touches((-1283, 300)));
        assert!(!left.touches((0, 300)), "the other display is there");
        assert!(left.touches((0, 100)), "nothing is there");
        assert!(!left.touches((1, 100)));
        assert!(left.touches((0, 1079)));

        let right = Edge::of(&d, Side::Right).unwrap();
        assert!(right.touches((1919, 0)));
        assert!(!right.touches((1918, 0)));

        let top = Edge::of(&d, Side::Top).unwrap();
        assert!(top.touches((5, 0)));
        assert!(!top.touches((5, 1)));
        assert!(top.touches((-5, 200)));
        assert!(!top.touches((-5, 201)));
        let bottom = Edge::of(&d, Side::Bottom).unwrap();
        assert!(bottom.touches((1919, 1079)));
        assert!(!bottom.touches((1919, 1078)));
        assert!(bottom.touches((-1280, 919)));
        for side in SIDES {
            assert_eq!(Edge::of(&[], side), None);
        }
    }

    #[test]
    fn a_peer_above_two_displays_is_reached_from_both() {
        let d = [display(0, 0, 1000, 800), display(1000, -100, 1000, 900)];
        let edge = Edge::of(&d, Side::Top).unwrap();
        assert_eq!(edge.to_peer((0, 0)), 0);
        assert!((edge.to_peer((1000, -100)) - NORM_MAX / 2).abs() < 100);
        assert_eq!(edge.to_peer((1999, -100)), NORM_MAX);
        assert_eq!(edge.point(0, 10), (0, 10));
        assert_eq!(edge.point(NORM_MAX, 10), (1999, -90));
        // Displays of the same height make one straight edge.
        let d = [display(0, 0, 1000, 800), display(1000, 0, 1000, 800)];
        assert_eq!(Edge::of(&d, Side::Top).unwrap().count, 1);
    }

    #[test]
    fn a_gap_between_displays_is_never_entered() {
        let d = [display(0, 0, 100, 100), display(200, 0, 100, 100)];
        let edge = Edge::of(&d, Side::Top).unwrap();
        assert!(!edge.touches((150, 0)));
        for pos in (0..=NORM_MAX).step_by(97) {
            let (x, _) = edge.point(pos, 0);
            assert!((0..100).contains(&x) || (200..300).contains(&x), "{x}");
        }
    }

    proptest::proptest! {
        /// Whatever the arrangement, the cursor enters on a display, at the edge, and can
        /// leave again from where it entered.
        #[test]
        fn every_entry_is_on_a_display(
            rects in proptest::collection::vec((-3000i32..3000, -3000i32..3000, 1u32..3000, 1u32..3000), 1..6),
            pos in 0..=NORM_MAX,
            side in 0usize..4,
        ) {
            let d: Vec<_> = rects.iter().map(|r| display(r.0, r.1, r.2, r.3)).collect();
            let edge = Edge::of(&d, SIDES[side]).unwrap();
            let (x, y) = edge.point(pos, 0);
            let on_a_display = d.iter().any(|d| {
                (d.x..d.x + d.w as i32).contains(&x) && (d.y..d.y + d.h as i32).contains(&y)
            });
            proptest::prop_assert!(on_a_display);
            proptest::prop_assert!(edge.touches((x, y)));
        }
    }

    #[test]
    fn positions_scale_between_screens_and_back() {
        let pc = Edge::of(&[display(0, 0, 1920, 1080)], Side::Left).unwrap();
        let mac = Edge::of(&[display(0, 0, 1440, 900)], Side::Right).unwrap();
        let enter = |y| mac.point(pc.to_peer((0, y)), 0);
        assert_eq!(enter(0), (1439, 0));
        assert_eq!(enter(1079), (1439, 899));
        let (_, middle) = enter(540);
        assert!((449..=450).contains(&middle), "{middle}");
        assert_eq!(pc.point(mac.to_peer((1439, 899)), 10), (10, 1079));
        for y in 0..1080 {
            assert_eq!(pc.point(pc.to_peer((0, y)), 0), (0, y));
        }
        assert_eq!(mac.point(0, 10), (1429, 0));
    }

    #[test]
    fn every_side_and_shift_leads_there_and_back() {
        let (pc, mac) = ([display(0, 0, 1920, 1080)], [display(0, 0, 1440, 900)]);
        for side in SIDES {
            for shift in [-900, -333, 0, 1, 250, 900] {
                let ours = layout(side, shift, 1);
                let here = Edge::of(&pc, ours).unwrap();
                let there = Edge::of(&mac, ours.mirrored()).unwrap();
                let mut crossed = 0;
                for n in 0..here.len {
                    let from = here.point(n * NORM_MAX / (here.len - 1), 0);
                    if !here.touches(from) {
                        continue;
                    }
                    crossed += 1;
                    let enter = here.enter_at(here.to_peer(from));
                    let at = there.point(there.entered_at(enter), 0);
                    let back = there.enter_at(there.to_peer(at));
                    let home = here.point(here.entered_at(back), 0);
                    // The other screen has fewer pixels, so two may share one.
                    let off = (home.0 - from.0).abs().max((home.1 - from.1).abs());
                    assert!(off <= 1, "{ours:?}: {from:?} -> {at:?} -> {home:?}");
                }
                let touching = here.len * (1000 - i32::from(shift.abs())) / 1000;
                assert!((crossed - touching).abs() <= 2, "{ours:?}: {crossed}");
            }
        }
    }

    #[test]
    fn a_shifted_peer_is_next_to_part_of_the_edge() {
        // The peer is above, half an edge to the right.
        let edge = Edge::of(&[display(0, 0, 1000, 500)], layout(Side::Top, 500, 0)).unwrap();
        assert!(!edge.touches((400, 0)));
        assert!(edge.touches((600, 0)));
        // Halfway along ours is where the peer's edge starts.
        assert!(edge.to_peer((500, 0)) < 100);
        assert!((edge.to_peer((999, 0)) - NORM_MAX / 2).abs() < 100);
        assert_eq!(edge.to_peer((0, 0)), 0, "the nearest position");
        assert!((edge.middle() - NORM_MAX / 4).abs() < 100);
    }

    #[test]
    fn outward_is_towards_the_peer() {
        let outward = |side, delta| {
            Edge::of(&[display(0, 0, 100, 100)], side)
                .unwrap()
                .outward(delta)
        };
        assert_eq!(outward(Side::Left, (-3, 9)), 3);
        assert_eq!(outward(Side::Right, (-3, 9)), -3);
        assert_eq!(outward(Side::Top, (9, -3)), 3);
        assert_eq!(outward(Side::Bottom, (9, -3)), -3);
    }

    #[test]
    fn the_newer_layout_counts_on_both_computers() {
        let (old, new) = (layout(Side::Left, 0, 3), layout(Side::Top, -200, 4));
        let (a, b) = (SharedLayout::new(new), SharedLayout::new(old));
        assert_eq!(a.hear(old), None);
        assert_eq!(b.hear(new), Some(layout(Side::Bottom, 200, 4)));
        // They agree now, and nothing goes round in circles.
        assert_eq!(b.hear(a.get()), None);
        assert_eq!(a.hear(b.get()), None);
        assert_eq!(a.get(), new);

        // Changed on both while they were apart: both pick the same one.
        for (x, y) in [
            (layout(Side::Left, 0, 5), layout(Side::Top, 10, 5)),
            (layout(Side::Bottom, -7, 5), layout(Side::Bottom, 9, 5)),
        ] {
            let (a, b) = (SharedLayout::new(x), SharedLayout::new(y));
            a.hear(y);
            b.hear(x);
            assert_eq!(a.get(), b.get().mirrored());
        }
    }

    #[test]
    fn a_shared_layout_keeps_every_field() {
        for side in SIDES {
            for shift in [-MAX_SHIFT, 0, MAX_SHIFT] {
                let l = layout(side, shift, u32::MAX);
                assert_eq!(SharedLayout::new(l).get(), l);
            }
        }
        // A shift that leaves nothing touching is not taken over.
        let shared = SharedLayout::new(layout(Side::Left, 0, 0));
        let heard = shared.hear(layout(Side::Left, i16::MIN, 1)).unwrap();
        assert_eq!(heard, layout(Side::Right, MAX_SHIFT, 1));
    }

    #[test]
    fn an_old_file_has_no_shift() {
        let old: Layout = toml::from_str("peer_side = \"right\"").unwrap();
        assert_eq!(old, Side::Right.into());
        let new = layout(Side::Top, -120, 2);
        let text = toml::to_string(&new).unwrap();
        assert_eq!(toml::from_str::<Layout>(&text).unwrap(), new);
    }
}
