//! Which keys and mouse buttons are held down on the controlled machine, so they can
//! always be released (disconnect, shutdown, panic).

use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;

use nb_platform::{Button, InputInjector};

const ALL: [Button; 5] = [
    Button::Left,
    Button::Right,
    Button::Middle,
    Button::Back,
    Button::Forward,
];

/// HID codes from here on are not keys of the keyboard page.
pub const KEY_LIMIT: u16 = 256;

/// Cheap to clone; clones share state, so a panic hook can release everything too.
#[derive(Debug, Clone, Default)]
pub struct Held(Arc<State>);

#[derive(Debug, Default)]
struct State {
    buttons: AtomicU8,
    /// One bit per HID code.
    keys: [AtomicU32; 8],
}

impl Held {
    /// Record a press or release. Returns `false` if nothing changed.
    pub fn set_button(&self, btn: Button, down: bool) -> bool {
        let bit = 1 << btn as u8;
        let before = if down {
            self.0.buttons.fetch_or(bit, Ordering::SeqCst)
        } else {
            self.0.buttons.fetch_and(!bit, Ordering::SeqCst)
        };
        (before & bit != 0) != down
    }

    /// Like [`Self::set_button`]. Codes from [`KEY_LIMIT`] on are ignored.
    pub fn set_key(&self, hid: u16, down: bool) -> bool {
        let Some(word) = self.0.keys.get(usize::from(hid / 32)) else {
            return false;
        };
        let bit = 1 << (hid % 32);
        let before = if down {
            word.fetch_or(bit, Ordering::SeqCst)
        } else {
            word.fetch_and(!bit, Ordering::SeqCst)
        };
        (before & bit != 0) != down
    }

    pub fn any_button(&self) -> bool {
        self.0.buttons.load(Ordering::SeqCst) != 0
    }

    pub fn any(&self) -> bool {
        self.any_button() || self.0.keys.iter().any(|w| w.load(Ordering::SeqCst) != 0)
    }

    /// Release everything. Returns how many keys and buttons were held. Keeps going on
    /// errors: releasing the rest matters more.
    pub fn release_all(&self, injector: &mut dyn InputInjector) -> u32 {
        let buttons = self.0.buttons.swap(0, Ordering::SeqCst);
        let mut count = buttons.count_ones();
        for btn in ALL {
            if buttons & (1 << btn as u8) != 0 {
                let _ = injector.button(btn, false);
            }
        }
        // Ascending, so modifiers are released last.
        for (first, word) in (0..KEY_LIMIT).step_by(32).zip(&self.0.keys) {
            let keys = word.swap(0, Ordering::SeqCst);
            count += keys.count_ones();
            for i in (0..32).filter(|i| keys & (1 << i) != 0) {
                let _ = injector.key(first + i, false);
            }
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_changes_only() {
        let h = Held::default();
        assert!(h.set_button(Button::Left, true));
        assert!(!h.set_button(Button::Left, true));
        assert!(h.set_button(Button::Left, false));
        assert!(!h.any());
        assert!(h.set_key(0xE7, true));
        assert!(!h.set_key(0xE7, true));
        assert!(h.any());
        assert!(h.set_key(0xE7, false));
        assert!(!h.set_key(0xE7, false));
        assert!(!h.set_key(KEY_LIMIT, true));
        assert!(!h.any());
    }
}
