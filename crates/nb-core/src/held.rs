//! Which mouse buttons are held down on the controlled machine, so they can always be
//! released (disconnect, shutdown, panic).

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use nb_platform::{Button, InputInjector};

const ALL: [Button; 5] = [
    Button::Left,
    Button::Right,
    Button::Middle,
    Button::Back,
    Button::Forward,
];

/// Cheap to clone; clones share state, so a panic hook can release the buttons too.
#[derive(Debug, Clone, Default)]
pub struct HeldButtons(Arc<AtomicU8>);

impl HeldButtons {
    fn bit(btn: Button) -> u8 {
        match btn {
            Button::Left => 1,
            Button::Right => 2,
            Button::Middle => 4,
            Button::Back => 8,
            Button::Forward => 16,
        }
    }

    /// Record a press or release. Returns `false` if nothing changed.
    pub fn set(&self, btn: Button, down: bool) -> bool {
        let bit = Self::bit(btn);
        let before = if down {
            self.0.fetch_or(bit, Ordering::SeqCst)
        } else {
            self.0.fetch_and(!bit, Ordering::SeqCst)
        };
        (before & bit != 0) != down
    }

    pub fn any(&self) -> bool {
        self.0.load(Ordering::SeqCst) != 0
    }

    /// Release everything. Returns how many buttons were held. Keeps going on errors:
    /// releasing the rest matters more.
    pub fn release_all(&self, injector: &mut dyn InputInjector) -> u32 {
        let bits = self.0.swap(0, Ordering::SeqCst);
        for btn in ALL {
            if bits & Self::bit(btn) != 0 {
                let _ = injector.button(btn, false);
            }
        }
        bits.count_ones()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_changes_only() {
        let h = HeldButtons::default();
        assert!(h.set(Button::Left, true));
        assert!(!h.set(Button::Left, true));
        assert!(h.set(Button::Back, true));
        assert!(h.set(Button::Left, false));
        assert!(!h.set(Button::Left, false));
        assert!(h.any());
    }
}
