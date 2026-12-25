//! Real clipboard calls, in a window station of their own: each has its own clipboard, so the
//! user's stays as it is. One test only, because the station counts for the whole process.
#![cfg(windows)]

use std::ptr::{null, null_mut};

use nb_platform::Clipboard;
use nb_platform_win::WinClipboard;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, CountClipboardFormats, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE, GMEM_ZEROINIT};
use windows_sys::Win32::System::StationsAndDesktops::{
    CreateWindowStationW, SetProcessWindowStation,
};

const WINSTA_ALL_ACCESS: u32 = 0x37F;

/// Add a format with four zero bytes to what is there.
fn mark(name: &str) {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: `name` ends with a zero; the clipboard takes over the block.
    unsafe {
        assert_ne!(OpenClipboard(null_mut()), 0);
        let block = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, 4);
        assert!(!SetClipboardData(RegisterClipboardFormatW(name.as_ptr()), block).is_null());
        CloseClipboard();
    }
}

#[test]
fn text_round_trip_and_secrets() {
    // SAFETY: a new unnamed station with default security, for this process only.
    unsafe {
        let station = CreateWindowStationW(null(), 0, WINSTA_ALL_ACCESS, null());
        assert!(!station.is_null(), "{}", std::io::Error::last_os_error());
        assert_ne!(SetProcessWindowStation(station), 0);
        // Never go on with the user's clipboard.
        assert_eq!(CountClipboardFormats(), 0, "not a clipboard of our own");
    }
    let mut clipboard = WinClipboard::new();
    assert_eq!(clipboard.read_text().unwrap(), None);

    for text in ["hello", "আমি বাংলায় লিখি\nline two\n", "👍", ""] {
        let before = clipboard.change_count();
        clipboard.write_text(text).unwrap();
        assert_ne!(clipboard.change_count(), before);
        assert_eq!(clipboard.read_text().unwrap().as_deref(), Some(text));
    }

    for secret in [
        "ExcludeClipboardContentFromMonitorProcessing",
        "Clipboard Viewer Ignore",
        "CanIncludeInClipboardHistory",
    ] {
        clipboard.write_text("password").unwrap();
        mark(secret);
        assert_eq!(clipboard.read_text().unwrap(), None, "{secret}");
    }

    // SAFETY: opened and closed on this thread.
    unsafe {
        assert_ne!(OpenClipboard(null_mut()), 0);
        EmptyClipboard();
        CloseClipboard();
    }
    assert_eq!(clipboard.read_text().unwrap(), None);
}
