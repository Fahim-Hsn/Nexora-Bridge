//! Key events: which keys are held, and the flags that follow from them.

use core_graphics::event::{CGEvent, CGEventFlags, EventField};
use core_graphics::event_source::CGEventSource;
use foreign_types::ForeignType;
use nb_platform::{PlatformError, Result};
use nb_protocol::keymap::mac_from_hid;

pub const HID_CAPS_LOCK: u16 = 0x39;

/// Modifier keys: HID code, and the flags macOS sets while the key is held. The low bits
/// tell left from right (`NX_DEVICE*KEYMASK` in IOLLEvent.h).
const MODIFIERS: [(u16, u64); 8] = [
    (0xE0, CONTROL | 0x0001),
    (0xE1, SHIFT | 0x0002),
    (0xE2, OPTION | 0x0020),
    (0xE3, COMMAND | 0x0008),
    (0xE4, CONTROL | 0x2000),
    (0xE5, SHIFT | 0x0004),
    (0xE6, OPTION | 0x0040),
    (0xE7, COMMAND | 0x0010),
];
const SHIFT: u64 = CGEventFlags::CGEventFlagShift.bits();
const CONTROL: u64 = CGEventFlags::CGEventFlagControl.bits();
const OPTION: u64 = CGEventFlags::CGEventFlagAlternate.bits();
const COMMAND: u64 = CGEventFlags::CGEventFlagCommand.bits();
/// The bits that tell left from right.
const DEVICE_MODIFIERS: u64 = 0x207F;
/// Every flag that comes from a modifier key.
const ALL_MODIFIERS: u64 = SHIFT | CONTROL | OPTION | COMMAND | DEVICE_MODIFIERS;

/// Volume and mute, which are no ordinary keys: HID code and `NX_KEYTYPE_*`.
const MEDIA: [(u16, i64); 3] = [(0x7F, 7), (0x80, 0), (0x81, 1)];
/// `NSEventTypeSystemDefined`, the event type of media keys.
const SYSTEM_DEFINED: u32 = 14;
/// `NX_SUBTYPE_AUX_CONTROL_BUTTONS`.
const MEDIA_SUBTYPE: i64 = 8;
// Undocumented fields that hold `subtype`, `data1` and `data2` of an NSEvent. Found by
// comparing with an event made by `+[NSEvent otherEventWithType:...]`.
const FIELD_SUBTYPE: u32 = 99;
const FIELD_DATA1: u32 = 149;
const FIELD_DATA2: u32 = 150;

extern "C" {
    // The enum of the core-graphics crate has no value for SYSTEM_DEFINED.
    fn CGEventSetType(event: core_graphics::sys::CGEventRef, kind: u32);
}

/// Is this modifier key down, according to the raw flags of a flagsChanged event? `None`
/// if it is no modifier key.
pub fn modifier_is_down(hid: u16, flags: u64) -> Option<bool> {
    let (_, bits) = MODIFIERS.iter().find(|(h, _)| *h == hid)?;
    Some(flags & bits & DEVICE_MODIFIERS != 0)
}

/// Held keys, one bit per HID code.
#[derive(Debug, Default)]
pub struct Keyboard {
    held: [u128; 2],
}

impl Keyboard {
    /// Record a press or release. Returns whether the key was held before.
    pub fn set(&mut self, hid: u16, down: bool) -> bool {
        let Some(word) = self.held.get_mut(usize::from(hid / 128)) else {
            return false;
        };
        let bit = 1 << (hid % 128);
        let was_held = *word & bit != 0;
        if down {
            *word |= bit;
        } else {
            *word &= !bit;
        }
        was_held
    }

    fn is_held(&self, hid: u16) -> bool {
        self.held
            .get(usize::from(hid / 128))
            .is_some_and(|w| w & (1 << (hid % 128)) != 0)
    }

    /// Flags of all held modifier keys.
    fn modifiers(&self) -> u64 {
        MODIFIERS
            .iter()
            .filter(|(hid, _)| self.is_held(*hid))
            .fold(0, |all, (_, flags)| all | flags)
    }

    /// Makes Cmd+click, Shift+scroll and so on work. Without a held modifier the event
    /// keeps its flags, so the Mac's own keyboard still combines with this mouse.
    pub fn add_modifiers(&self, event: &CGEvent) {
        if self.modifiers() != 0 {
            self.replace_modifiers(event);
        }
    }

    /// Everything else in the flags stays: Caps Lock, and the bits that mark arrow,
    /// function and keypad keys.
    fn replace_modifiers(&self, event: &CGEvent) {
        let other = event.get_flags().bits() & !ALL_MODIFIERS;
        event.set_flags(CGEventFlags::from_bits_retain(other | self.modifiers()));
    }

    /// The event for a key that has just been recorded with [`Self::set`]. `None` when
    /// there is nothing to post.
    pub fn event(
        &self,
        source: &CGEventSource,
        hid: u16,
        down: bool,
        repeat: bool,
    ) -> Result<Option<CGEvent>> {
        if let Some((_, key)) = MEDIA.iter().find(|(h, _)| *h == hid) {
            return media_event(source, *key, down, repeat).map(Some);
        }
        let is_modifier = MODIFIERS.iter().any(|(h, _)| *h == hid);
        let Some(code) = mac_from_hid(hid) else {
            return Ok(None);
        };
        if is_modifier && repeat {
            return Ok(None); // Modifiers do not repeat on a Mac.
        }
        // For modifier keys macOS makes this a flagsChanged event.
        let event = CGEvent::new_keyboard_event(source.clone(), code, down)
            .map_err(|()| PlatformError::Os("CGEventCreateKeyboardEvent".into()))?;
        self.replace_modifiers(&event);
        event.set_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT, repeat.into());
        Ok(Some(event))
    }
}

fn media_event(source: &CGEventSource, key: i64, down: bool, repeat: bool) -> Result<CGEvent> {
    const DOWN: i64 = 0xA;
    const UP: i64 = 0xB;
    let state = if down { DOWN } else { UP };
    let event =
        CGEvent::new(source.clone()).map_err(|()| PlatformError::Os("CGEventCreate".into()))?;
    // SAFETY: `event` is a valid CGEvent, owned here, and any type number is accepted.
    unsafe { CGEventSetType(event.as_ptr(), SYSTEM_DEFINED) };
    event.set_flags(CGEventFlags::from_bits_retain((state << 8) as u64));
    event.set_integer_value_field(FIELD_SUBTYPE, MEDIA_SUBTYPE);
    event.set_integer_value_field(FIELD_DATA1, key << 16 | state << 8 | i64::from(repeat));
    event.set_integer_value_field(FIELD_DATA2, -1);
    Ok(event)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_graphics::event::CGEventType;
    use core_graphics::event_source::CGEventSourceStateID;

    const A: u16 = 0x04;
    const LEFT_ARROW: u16 = 0x50;
    const LEFT_SHIFT: u16 = 0xE1;
    const RIGHT_SHIFT: u16 = 0xE5;
    const LEFT_CMD: u16 = 0xE3;

    // Private: the state of the real keyboard does not leak into the tests.
    fn source() -> CGEventSource {
        CGEventSource::new(CGEventSourceStateID::Private).unwrap()
    }

    /// Like the injector, but returns the event instead of posting it.
    fn press(k: &mut Keyboard, hid: u16, down: bool) -> Option<CGEvent> {
        let was_held = k.set(hid, down);
        k.event(&source(), hid, down, down && was_held).unwrap()
    }

    fn modifiers(e: &CGEvent) -> u64 {
        e.get_flags().bits() & (SHIFT | CONTROL | OPTION | COMMAND)
    }

    fn is(e: &CGEvent, kind: CGEventType) -> bool {
        e.get_type() as u32 == kind as u32
    }

    #[test]
    fn modifiers_are_flag_changes_and_apply_to_later_keys() {
        let mut k = Keyboard::default();
        let shift = press(&mut k, LEFT_SHIFT, true).unwrap();
        assert!(is(&shift, CGEventType::FlagsChanged));
        assert_eq!(modifiers(&shift), SHIFT);
        press(&mut k, LEFT_CMD, true);
        let a = press(&mut k, A, true).unwrap();
        assert!(is(&a, CGEventType::KeyDown));
        assert_eq!(modifiers(&a), SHIFT | COMMAND);
        let shift = press(&mut k, LEFT_SHIFT, false).unwrap();
        assert!(is(&shift, CGEventType::FlagsChanged));
        assert_eq!(modifiers(&shift), COMMAND);
    }

    #[test]
    fn left_and_right_are_separate_keys() {
        let mut k = Keyboard::default();
        press(&mut k, LEFT_SHIFT, true);
        press(&mut k, RIGHT_SHIFT, true);
        let up = press(&mut k, LEFT_SHIFT, false).unwrap();
        assert_eq!(modifiers(&up), SHIFT);
        let up = press(&mut k, RIGHT_SHIFT, false).unwrap();
        assert_eq!(modifiers(&up), 0);
    }

    #[test]
    fn a_held_key_repeats_but_a_modifier_does_not() {
        let repeat = |e: &CGEvent| e.get_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT);
        let mut k = Keyboard::default();
        assert_eq!(repeat(&press(&mut k, A, true).unwrap()), 0);
        assert_eq!(repeat(&press(&mut k, A, true).unwrap()), 1);
        assert!(is(&press(&mut k, A, false).unwrap(), CGEventType::KeyUp));
        assert_eq!(repeat(&press(&mut k, A, true).unwrap()), 0);
        assert!(press(&mut k, LEFT_CMD, true).is_some());
        assert!(press(&mut k, LEFT_CMD, true).is_none());
    }

    #[test]
    fn a_release_is_posted_even_if_the_press_is_unknown() {
        // The panic hook releases keys with a new injector.
        assert!(press(&mut Keyboard::default(), LEFT_SHIFT, false).is_some());
    }

    #[test]
    fn arrow_keys_keep_their_own_flags() {
        let mut k = Keyboard::default();
        press(&mut k, LEFT_SHIFT, true);
        let flags = press(&mut k, LEFT_ARROW, true).unwrap().get_flags();
        assert!(flags.contains(
            CGEventFlags::CGEventFlagShift
                | CGEventFlags::CGEventFlagSecondaryFn
                | CGEventFlags::CGEventFlagNumericPad
        ));
    }

    #[test]
    fn mouse_events_get_the_held_modifiers() {
        let mut k = Keyboard::default();
        let event = CGEvent::new(source()).unwrap();
        event.set_flags(CGEventFlags::CGEventFlagAlternate);
        k.add_modifiers(&event);
        assert_eq!(modifiers(&event), OPTION);
        press(&mut k, LEFT_CMD, true);
        k.add_modifiers(&event);
        assert_eq!(modifiers(&event), COMMAND);
    }

    #[test]
    fn volume_is_a_media_event() {
        let e = press(&mut Keyboard::default(), 0x81, true).unwrap();
        assert_eq!(e.get_integer_value_field(FIELD_SUBTYPE), 8);
        assert_eq!(e.get_integer_value_field(FIELD_DATA1), 0x1_0A00);
    }

    #[test]
    fn keys_a_mac_does_not_have_are_ignored() {
        for hid in [0x46, 0, 0x1FF, u16::MAX] {
            assert!(press(&mut Keyboard::default(), hid, true).is_none());
        }
    }
}
