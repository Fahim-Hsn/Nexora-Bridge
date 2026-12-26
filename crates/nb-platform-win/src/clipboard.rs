//! Text and images on the Windows clipboard.

use std::ptr::null_mut;
use std::time::Duration;

use nb_platform::{to_crlf, to_lf, Clipboard, PlatformError, Result};
use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};

use crate::dib;

const TEXT: u32 = CF_UNICODETEXT as u32;
const BITMAP: u32 = CF_DIB as u32;
/// Files copied in Explorer.
const FILES: u32 = CF_HDROP as u32;
/// Only one program can have the clipboard open, usually for a moment.
const TRIES: u32 = 10;
const TRY_AGAIN: Duration = Duration::from_millis(20);

pub struct WinClipboard {
    /// Formats whose presence means "do not touch this".
    secret: [u32; 2],
    /// A DWORD; 0 keeps the content out of the clipboard history, and off the network too.
    history: u32,
    /// The registered "PNG" format that browsers and Office use; it keeps transparency.
    png: u32,
}

impl WinClipboard {
    pub fn new() -> Self {
        Self {
            secret: [
                format("ExcludeClipboardContentFromMonitorProcessing"),
                format("Clipboard Viewer Ignore"),
            ],
            history: format("CanIncludeInClipboardHistory"),
            png: format("PNG"),
        }
    }

    fn is_secret(&self, open: &Open) -> bool {
        // SAFETY: no preconditions.
        self.secret
            .iter()
            .any(|f| unsafe { IsClipboardFormatAvailable(*f) } != 0)
            || open
                .bytes(self.history)
                .is_some_and(|b| b.len() >= 4 && b[..4] == [0; 4])
    }
}

impl Default for WinClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Clipboard for WinClipboard {
    fn change_count(&self) -> u64 {
        // SAFETY: no preconditions.
        unsafe { GetClipboardSequenceNumber() }.into()
    }

    fn read_text(&mut self) -> Result<Option<String>> {
        // SAFETY: no preconditions.
        if unsafe { IsClipboardFormatAvailable(TEXT) } == 0 {
            return Ok(None);
        }
        let open = Open::new()?;
        if self.is_secret(&open) {
            return Ok(None);
        }
        Ok(open.bytes(TEXT).map(|bytes| {
            // The memory may be larger than the text, which ends with a zero.
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_ne_bytes(*c))
                .take_while(|u| *u != 0)
                .collect();
            to_lf(&String::from_utf16_lossy(&units))
        }))
    }

    fn write_text(&mut self, text: &str) -> Result<()> {
        let bytes: Vec<u8> = to_crlf(text)
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_ne_bytes)
            .collect();
        let open = Open::new()?;
        open.empty()?;
        open.set(TEXT, &bytes)
    }

    fn read_png(&mut self) -> Result<Option<Vec<u8>>> {
        let available = |format| {
            // SAFETY: no preconditions.
            (unsafe { IsClipboardFormatAvailable(format) }) != 0
        };
        // A copied file brings its icon along; that is not what was copied.
        if available(FILES) || !(available(self.png) || available(BITMAP)) {
            return Ok(None);
        }
        let open = Open::new()?;
        if self.is_secret(&open) {
            return Ok(None);
        }
        if let Some(png) = open.bytes(self.png) {
            // The memory may be larger than the file; PNG ends with its IEND chunk.
            if let Some(end) = png.windows(8).rposition(|w| w == b"IEND\xaeB`\x82") {
                return Ok(Some(png[..end + 8].to_vec()));
            }
        }
        let Some(bitmap) = open.bytes(BITMAP) else {
            return Ok(None);
        };
        drop(open);
        let png = dib::to_png(&bitmap);
        if png.is_none() {
            tracing::info!("the copied image is in a bitmap format we do not read");
        }
        Ok(png)
    }

    fn write_png(&mut self, png: &[u8]) -> Result<()> {
        let bitmap = dib::from_png(png).map_err(|e| PlatformError::Os(format!("PNG: {e}")))?;
        let open = Open::new()?;
        open.empty()?;
        open.set(self.png, png)?;
        open.set(BITMAP, &bitmap)
    }
}

/// The clipboard, open until dropped.
struct Open;

impl Open {
    fn new() -> Result<Self> {
        for n in 1.. {
            // SAFETY: no window is needed to read, or to write without delayed rendering.
            if unsafe { OpenClipboard(null_mut()) } != 0 {
                break;
            }
            if n == TRIES {
                return Err(last_error("OpenClipboard"));
            }
            std::thread::sleep(TRY_AGAIN);
        }
        Ok(Self)
    }

    /// A copy of the content in one format.
    fn bytes(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open, so the handle stays valid; the memory is read only
        // while locked and within its size.
        unsafe {
            let block: HANDLE = GetClipboardData(format);
            if block.is_null() {
                return None;
            }
            let from = GlobalLock(block).cast::<u8>();
            if from.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(from, GlobalSize(block)).to_vec();
            GlobalUnlock(block);
            Some(bytes)
        }
    }
}

impl Open {
    fn empty(&self) -> Result<()> {
        // SAFETY: the clipboard is open.
        if unsafe { EmptyClipboard() } == 0 {
            return Err(last_error("EmptyClipboard"));
        }
        Ok(())
    }

    /// Adds `bytes` in this format to what is on the clipboard.
    fn set(&self, format: u32, bytes: &[u8]) -> Result<()> {
        // SAFETY: the clipboard is open. The block has room for `bytes`, and is only written
        // while locked. The clipboard owns it after a successful SetClipboardData; otherwise
        // it is freed.
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if block.is_null() {
                return Err(last_error("GlobalAlloc"));
            }
            let to = GlobalLock(block).cast::<u8>();
            if to.is_null() {
                let error = last_error("GlobalLock");
                GlobalFree(block);
                return Err(error);
            }
            to.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
            GlobalUnlock(block);
            if SetClipboardData(format, block).is_null() {
                let error = last_error("SetClipboardData");
                GlobalFree(block);
                return Err(error);
            }
        }
        Ok(())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: opened in `new`, on this thread.
        unsafe { CloseClipboard() };
    }
}

fn format(name: &str) -> u32 {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: `name` ends with a zero.
    unsafe { RegisterClipboardFormatW(name.as_ptr()) }
}

fn last_error(what: &str) -> PlatformError {
    PlatformError::Os(format!("{what}: {}", std::io::Error::last_os_error()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "writes the real clipboard; copy an image first, then run by hand"]
    fn the_copied_image_round_trips() {
        let mut clipboard = WinClipboard::new();
        let png = clipboard.read_png().unwrap().expect("copy an image first");
        let before = clipboard.change_count();
        clipboard.write_png(&png).unwrap();
        assert_ne!(clipboard.change_count(), before);
        // SAFETY: no preconditions.
        assert_ne!(unsafe { IsClipboardFormatAvailable(BITMAP) }, 0);
        assert_eq!(clipboard.read_png().unwrap(), Some(png));
    }
}
