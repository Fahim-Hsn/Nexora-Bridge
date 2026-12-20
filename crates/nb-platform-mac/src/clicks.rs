//! Click counting. macOS does not detect double-clicks in injected events; every
//! mouse-down/up must carry its own click count (`kCGMouseEventClickState`).

use std::time::{Duration, Instant};

use nb_platform::Button;

/// macOS default double-click interval.
const INTERVAL: Duration = Duration::from_millis(500);
/// Clicks further apart than this (points) are separate clicks.
const MAX_DISTANCE: f64 = 4.0;

#[derive(Debug, Default)]
pub struct ClickCounter {
    last: Option<Click>,
}

#[derive(Debug)]
struct Click {
    btn: Button,
    at: Instant,
    pos: (f64, f64),
    count: i64,
}

impl ClickCounter {
    /// Register a button press and return its click count (1, 2, 3...).
    pub fn press(&mut self, btn: Button, pos: (f64, f64), now: Instant) -> i64 {
        let count = match &self.last {
            Some(c)
                if c.btn == btn
                    && now.duration_since(c.at) <= INTERVAL
                    && (c.pos.0 - pos.0).abs() <= MAX_DISTANCE
                    && (c.pos.1 - pos.1).abs() <= MAX_DISTANCE =>
            {
                c.count + 1
            }
            _ => 1,
        };
        self.last = Some(Click {
            btn,
            at: now,
            pos,
            count,
        });
        count
    }

    /// Click count for the release (or drag) that belongs to the last press of `btn`.
    pub fn current(&self, btn: Button) -> i64 {
        match &self.last {
            Some(c) if c.btn == btn => c.count,
            _ => 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: (f64, f64) = (100.0, 100.0);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn quick_clicks_count_up() {
        let (mut c, t) = (ClickCounter::default(), Instant::now());
        assert_eq!(c.press(Button::Left, P, t), 1);
        assert_eq!(c.press(Button::Left, P, t + ms(200)), 2);
        assert_eq!(c.current(Button::Left), 2);
        assert_eq!(c.press(Button::Left, P, t + ms(400)), 3);
    }

    #[test]
    fn slow_far_or_other_button_starts_over() {
        let t = Instant::now();
        let after = |btn, pos, at| {
            let mut c = ClickCounter::default();
            c.press(Button::Left, P, t);
            c.press(btn, pos, at)
        };
        assert_eq!(after(Button::Left, P, t + ms(501)), 1);
        assert_eq!(after(Button::Left, (105.0, 100.0), t + ms(50)), 1);
        assert_eq!(after(Button::Right, P, t + ms(50)), 1);
        assert_eq!(after(Button::Left, (103.0, 98.0), t + ms(50)), 2);
    }
}
