//! Mouse, wheel and keyboard injection with `CGEventPost`.

use std::time::{Duration, Instant};

use core_graphics::event::{
    CGEvent, CGEventTapLocation, CGEventType, CGMouseButton, EventField, ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;
use nb_platform::{Button, Display, InputInjector, PlatformError, Result, ScreenInfo};

use crate::clicks::ClickCounter;
use crate::keyboard::{Keyboard, HID_CAPS_LOCK};
use crate::lock::toggle_caps_lock;
use crate::screens::{clamp, cursor, MacScreens};
use crate::scroll::Wheel;

/// After this long without injected events, read the real cursor position again: the
/// Mac's own trackpad may have moved it, or the displays may have changed.
const RESYNC_AFTER: Duration = Duration::from_millis(100);

pub struct MacInjector {
    source: CGEventSource,
    displays: Vec<Display>,
    /// Tracked here because the position macOS reports lags behind posted events.
    pos: (f64, f64),
    last_event: Option<Instant>,
    /// Held buttons, oldest first.
    held: [Option<Button>; 5],
    clicks: ClickCounter,
    wheel: Wheel,
    keyboard: Keyboard,
}

// SAFETY: `CGEventSource` is a reference-counted CoreFoundation object whose reference
// counting is thread-safe. It is private and only used through `&mut self`, so it can
// move to another thread but is never used by two at once.
unsafe impl Send for MacInjector {}

impl MacInjector {
    /// Fails with `PermissionMissing` when Accessibility has not been granted.
    pub fn new() -> Result<Self> {
        if !crate::accessibility_granted() {
            return Err(PlatformError::PermissionMissing("Accessibility"));
        }
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .map_err(|()| PlatformError::Os("CGEventSourceCreate".into()))?;
        Ok(Self {
            source,
            displays: Vec::new(),
            pos: (0.0, 0.0),
            last_event: None,
            held: [None; 5],
            clicks: ClickCounter::default(),
            wheel: Wheel::default(),
            keyboard: Keyboard::default(),
        })
    }

    fn is_idle(&self, now: Instant) -> bool {
        self.last_event
            .is_none_or(|t| now.duration_since(t) > RESYNC_AFTER)
    }

    /// Allocates, but only on the first event after a pause.
    fn resync_if_idle(&mut self, now: Instant) {
        if self.is_idle(now) {
            self.displays = MacScreens.displays();
            self.pos = cursor().unwrap_or(self.pos);
        }
        self.last_event = Some(now);
    }

    fn move_to(&mut self, target: (f64, f64)) -> Result<()> {
        let old = self.pos;
        self.pos = clamp(&self.displays, target);
        // A move while a button is held must be a drag event, or dragging breaks.
        let held = self.held.iter().flatten().next().copied();
        let event = self.event(move_type(held), held.unwrap_or(Button::Left))?;
        if let Some(btn) = held {
            let count = self.clicks.current(btn);
            event.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, count);
        }
        // Some apps (games, 3D tools) read the deltas instead of the position.
        event.set_integer_value_field(
            EventField::MOUSE_EVENT_DELTA_X,
            (self.pos.0 - old.0).round() as i64,
        );
        event.set_integer_value_field(
            EventField::MOUSE_EVENT_DELTA_Y,
            (self.pos.1 - old.1).round() as i64,
        );
        event.post(CGEventTapLocation::HID);
        Ok(())
    }

    /// A mouse event at the current position.
    fn event(&self, kind: CGEventType, btn: Button) -> Result<CGEvent> {
        let (cg_button, number) = cg_button(btn);
        let at = CGPoint::new(self.pos.0, self.pos.1);
        let event = CGEvent::new_mouse_event(self.source.clone(), kind, at, cg_button)
            .map_err(|()| PlatformError::Os("CGEventCreateMouseEvent".into()))?;
        event.set_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER, number);
        self.keyboard.add_modifiers(&event);
        Ok(event)
    }

    fn set_held(&mut self, btn: Button, down: bool) {
        if let Some(i) = self.held.iter().position(|b| *b == Some(btn)) {
            if !down {
                self.held[i] = None;
                self.held[i..].rotate_left(1);
            }
        } else if down {
            if let Some(free) = self.held.iter_mut().find(|b| b.is_none()) {
                *free = Some(btn);
            }
        }
    }
}

impl InputInjector for MacInjector {
    fn key(&mut self, hid: u16, down: bool) -> Result<()> {
        let was_held = self.keyboard.set(hid, down);
        if hid == HID_CAPS_LOCK {
            if down && !was_held && !toggle_caps_lock() {
                return Err(PlatformError::Os("IOHIDSetModifierLockState".into()));
            }
            return Ok(());
        }
        let repeat = down && was_held;
        if let Some(event) = self.keyboard.event(&self.source, hid, down, repeat)? {
            event.post(CGEventTapLocation::HID);
        }
        Ok(())
    }

    fn mouse_move_rel(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.resync_if_idle(Instant::now());
        self.move_to((self.pos.0 + f64::from(dx), self.pos.1 + f64::from(dy)))
    }

    fn mouse_move_abs(&mut self, x: i32, y: i32) -> Result<()> {
        self.resync_if_idle(Instant::now());
        self.move_to((f64::from(x), f64::from(y)))
    }

    fn button(&mut self, btn: Button, down: bool) -> Result<()> {
        let now = Instant::now();
        self.resync_if_idle(now);
        let count = if down {
            self.clicks.press(btn, self.pos, now)
        } else {
            self.clicks.current(btn)
        };
        let event = self.event(button_type(btn, down), btn)?;
        event.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, count);
        event.post(CGEventTapLocation::HID);
        self.set_held(btn, down);
        Ok(())
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        let now = Instant::now();
        self.resync_if_idle(now);
        self.wheel.refresh_setting(now);
        let (vertical, horizontal) = self.wheel.pixels(dx, dy);
        if (vertical, horizontal) == (0, 0) {
            return Ok(());
        }
        let event = CGEvent::new_scroll_event(
            self.source.clone(),
            ScrollEventUnit::PIXEL,
            2,
            vertical,
            horizontal,
            0,
        )
        .map_err(|()| PlatformError::Os("CGEventCreateScrollWheelEvent2".into()))?;
        event.set_location(CGPoint::new(self.pos.0, self.pos.1));
        self.keyboard.add_modifiers(&event);
        event.post(CGEventTapLocation::HID);
        Ok(())
    }

    fn cursor_pos(&self) -> Option<(i32, i32)> {
        // After a pause the tracked position is as outdated as in `resync_if_idle`.
        let (x, y) = if self.is_idle(Instant::now()) {
            cursor()?
        } else {
            self.pos
        };
        Some((x.floor() as i32, y.floor() as i32))
    }
}

fn move_type(held: Option<Button>) -> CGEventType {
    match held {
        None => CGEventType::MouseMoved,
        Some(Button::Left) => CGEventType::LeftMouseDragged,
        Some(Button::Right) => CGEventType::RightMouseDragged,
        Some(_) => CGEventType::OtherMouseDragged,
    }
}

fn button_type(btn: Button, down: bool) -> CGEventType {
    match (btn, down) {
        (Button::Left, true) => CGEventType::LeftMouseDown,
        (Button::Left, false) => CGEventType::LeftMouseUp,
        (Button::Right, true) => CGEventType::RightMouseDown,
        (Button::Right, false) => CGEventType::RightMouseUp,
        (_, true) => CGEventType::OtherMouseDown,
        (_, false) => CGEventType::OtherMouseUp,
    }
}

/// The enum has no Back/Forward; those are told apart by the button number field.
fn cg_button(btn: Button) -> (CGMouseButton, i64) {
    match btn {
        Button::Left => (CGMouseButton::Left, 0),
        Button::Right => (CGMouseButton::Right, 1),
        Button::Middle => (CGMouseButton::Center, 2),
        Button::Back => (CGMouseButton::Center, 3),
        Button::Forward => (CGMouseButton::Center, 4),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // These build events without posting them, so no permission is needed.
    fn injector() -> MacInjector {
        MacInjector {
            source: CGEventSource::new(CGEventSourceStateID::HIDSystemState).unwrap(),
            displays: Vec::new(),
            pos: (10.0, 20.0),
            last_event: None,
            held: [None; 5],
            clicks: ClickCounter::default(),
            wheel: Wheel::default(),
            keyboard: Keyboard::default(),
        }
    }

    #[test]
    fn held_buttons_select_the_drag_type() {
        let mut i = injector();
        i.set_held(Button::Right, true);
        i.set_held(Button::Left, true);
        i.set_held(Button::Left, true);
        assert_eq!(i.held[0], Some(Button::Right));
        i.set_held(Button::Right, false);
        assert_eq!(i.held, [Some(Button::Left), None, None, None, None]);
        i.set_held(Button::Left, false);
        assert_eq!(i.held, [None; 5]);
    }

    #[test]
    fn cursor_pos_is_the_tracked_position() {
        let mut i = injector();
        // Far away from any display, so it cannot be the real position by accident.
        i.pos = (-90_000.0, 20.9);
        assert_ne!(
            i.cursor_pos(),
            Some((-90_000, 20)),
            "outdated after a pause"
        );
        i.last_event = Some(Instant::now() + Duration::from_secs(60));
        assert_eq!(i.cursor_pos(), Some((-90_000, 20)));
        let boxed: Box<dyn InputInjector> = Box::new(i);
        assert_eq!(InputInjector::cursor_pos(&boxed), Some((-90_000, 20)));
    }

    #[test]
    fn side_buttons_keep_their_number_and_position() {
        let e = injector()
            .event(CGEventType::OtherMouseDown, Button::Forward)
            .unwrap();
        assert_eq!(
            e.get_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER),
            4
        );
        assert_eq!((e.location().x, e.location().y), (10.0, 20.0));
    }
}
