//! A set of keys that needs no allocation.

/// Holds HID codes of the keyboard page (0 to 255). Larger codes are never in the set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeySet([u32; 8]);

impl KeySet {
    fn place(hid: u16) -> Option<(usize, u32)> {
        (hid < 256).then(|| (usize::from(hid / 32), 1 << (hid % 32)))
    }

    /// Returns `true` if the key was not in the set yet.
    pub fn insert(&mut self, hid: u16) -> bool {
        let Some((i, bit)) = Self::place(hid) else {
            return false;
        };
        let new = self.0[i] & bit == 0;
        self.0[i] |= bit;
        new
    }

    /// Returns `true` if the key was in the set.
    pub fn remove(&mut self, hid: u16) -> bool {
        let had = self.contains(hid);
        if let Some((i, bit)) = Self::place(hid) {
            self.0[i] &= !bit;
        }
        had
    }

    pub fn contains(&self, hid: u16) -> bool {
        Self::place(hid).is_some_and(|(i, bit)| self.0[i] & bit != 0)
    }

    /// Ascending, so modifiers (0xE0 and up) come last.
    pub fn iter(self) -> impl Iterator<Item = u16> {
        (0..256).filter(move |&hid| self.contains(hid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_and_remove_report_changes() {
        let mut s = KeySet::default();
        assert!(s.insert(0xE0) && s.insert(0x04) && s.insert(0xFF));
        assert!(!s.insert(0x04));
        assert!(s.iter().eq([0x04, 0xE0, 0xFF]));
        assert!(s.remove(0x04) && !s.remove(0x04));
        assert!(!s.insert(256) && !s.contains(256) && !s.remove(256));
    }
}
