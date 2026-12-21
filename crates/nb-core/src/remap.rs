//! Modifier keys that trade places between Windows and macOS.

/// The local key for a key pressed on the other machine: Ctrl and Win on Windows trade
/// places with Cmd and Ctrl on a Mac. So Ctrl+C on a Windows keyboard copies on the Mac,
/// and Cmd+C on a Mac keyboard copies on Windows. Alt and Option already match.
///
/// Win and Cmd share one HID code, so the table is the same in both directions.
/// TODO: make it configurable once there is a config file.
pub fn to_local(hid: u16) -> u16 {
    match hid {
        0xE0 => 0xE3, // Left Ctrl
        0xE3 => 0xE0, // Left Win or Cmd
        0xE4 => 0xE7, // Right Ctrl
        0xE7 => 0xE4, // Right Win or Cmd
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back_is_the_same_key() {
        for hid in 0..0x200 {
            assert_eq!(to_local(to_local(hid)), hid);
        }
        assert_eq!(to_local(0xE0), 0xE3);
        assert_eq!(to_local(0x06), 0x06);
    }
}
