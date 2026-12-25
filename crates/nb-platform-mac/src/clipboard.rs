//! The pasteboard, through NSPasteboard. It has no C API, so this sends Objective-C messages.

use std::ffi::c_void;

use nb_platform::{Clipboard, PlatformError, Result};
use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{class, msg_send};

#[link(name = "AppKit", kind = "framework")]
extern "C" {}

/// `NSPasteboardTypeString`.
const TEXT: &str = "public.utf8-plain-text";
/// Set by password managers and similar programs: do not show or sync this item
/// (<http://nspasteboard.org>).
const LEAVE_ALONE: [&str; 2] = [
    "org.nspasteboard.ConcealedType",
    "org.nspasteboard.TransientType",
];
/// `NSUTF8StringEncoding`.
const UTF8: usize = 4;

/// The pasteboard that Cmd+C and Cmd+V use, or one with its own name for tests.
pub struct MacClipboard {
    /// `None`: the general pasteboard. The object is looked up for every call instead of
    /// being kept, so that this type is `Send` without sharing an Objective-C object.
    name: Option<String>,
}

impl MacClipboard {
    pub fn new() -> Self {
        Self { name: None }
    }

    /// A pasteboard of its own, which nothing else uses.
    pub fn named(name: &str) -> Self {
        Self {
            name: Some(name.into()),
        }
    }

    fn pasteboard(&self) -> Result<Retained<AnyObject>> {
        let class = class!(NSPasteboard);
        let board: Option<Retained<AnyObject>> = match &self.name {
            // SAFETY: a class method without arguments that returns the shared pasteboard.
            None => unsafe { msg_send![class, generalPasteboard] },
            Some(name) => {
                let name = ns_string(name)?;
                // SAFETY: `name` is a valid NSString; the method returns the pasteboard of
                // that name, creating it if needed.
                unsafe { msg_send![class, pasteboardWithName: &*name] }
            }
        };
        board.ok_or_else(|| PlatformError::Os("no pasteboard".into()))
    }

    /// Remove a pasteboard made with [`named`](Self::named).
    pub fn release(&self) {
        if self.name.is_some() {
            if let Ok(board) = self.pasteboard() {
                // SAFETY: `board` is a valid NSPasteboard; the method takes no arguments.
                let () = unsafe { msg_send![&*board, releaseGlobally] };
            }
        }
    }
}

impl Default for MacClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Clipboard for MacClipboard {
    fn change_count(&self) -> u64 {
        autoreleasepool(|_| {
            let Ok(board) = self.pasteboard() else {
                return 0;
            };
            // SAFETY: `board` is a valid NSPasteboard; `changeCount` returns an NSInteger.
            let count: isize = unsafe { msg_send![&*board, changeCount] };
            count as u64
        })
    }

    fn read_text(&mut self) -> Result<Option<String>> {
        autoreleasepool(|_| {
            let board = self.pasteboard()?;
            // SAFETY: `board` is a valid NSPasteboard; `types` returns an NSArray of
            // NSString, or nil when the pasteboard is empty.
            let types: Option<Retained<AnyObject>> = unsafe { msg_send![&*board, types] };
            let Some(types) = types else {
                return Ok(None);
            };
            if strings(&types)
                .iter()
                .any(|t| LEAVE_ALONE.contains(&t.as_str()))
            {
                return Ok(None);
            }
            let kind = ns_string(TEXT)?;
            // SAFETY: `kind` is a valid NSString; the result is an NSString or nil.
            let text: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*board, stringForType: &*kind] };
            Ok(text.map(|t| rust_string(&t)))
        })
    }

    fn write_text(&mut self, text: &str) -> Result<()> {
        autoreleasepool(|_| {
            let board = self.pasteboard()?;
            let (text, kind) = (ns_string(text)?, ns_string(TEXT)?);
            // SAFETY: `board` is a valid NSPasteboard. `clearContents` returns the new change
            // count, which is not needed; `setString:forType:` takes two valid NSStrings.
            let written: bool = unsafe {
                let _: isize = msg_send![&*board, clearContents];
                msg_send![&*board, setString: &*text, forType: &*kind]
            };
            if written {
                Ok(())
            } else {
                Err(PlatformError::Os("the pasteboard refused the text".into()))
            }
        })
    }
}

/// An NSString with the same UTF-8 bytes, NUL characters included.
fn ns_string(text: &str) -> Result<Retained<AnyObject>> {
    let class: &AnyClass = class!(NSString);
    // SAFETY: `alloc` on a class returns an uninitialized instance for the init below.
    let alloc: Allocated<AnyObject> = unsafe { msg_send![class, alloc] };
    // SAFETY: the pointer and length describe `text`, which outlives the call; the bytes are
    // valid UTF-8, so the init does not fail for that reason.
    let string: Option<Retained<AnyObject>> = unsafe {
        msg_send![
            alloc,
            initWithBytes: text.as_ptr().cast::<c_void>(),
            length: text.len(),
            encoding: UTF8
        ]
    };
    string.ok_or_else(|| PlatformError::Os("could not make an NSString".into()))
}

/// The UTF-8 text of an NSString, NUL characters included.
fn rust_string(string: &AnyObject) -> String {
    // SAFETY: `string` is an NSString; both methods take an encoding and return an
    // NSUInteger.
    let len: usize = unsafe { msg_send![string, lengthOfBytesUsingEncoding: UTF8] };
    let mut bytes = vec![0u8; len];
    let mut used = 0usize;
    let all = NSRange {
        location: 0,
        length: string_length(string),
    };
    // SAFETY: `bytes` has room for `len` bytes, the UTF-8 length of the whole string; `used`
    // receives how many were written. `all` covers the whole string, so nothing is left.
    let _: bool = unsafe {
        msg_send![
            string,
            getBytes: bytes.as_mut_ptr().cast::<c_void>(),
            maxLength: len,
            usedLength: &mut used,
            encoding: UTF8,
            options: 0usize,
            range: all,
            remainingRange: std::ptr::null_mut::<NSRange>()
        ]
    };
    bytes.truncate(used);
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

fn string_length(string: &AnyObject) -> usize {
    // SAFETY: `length` takes no arguments and returns the length in UTF-16 units.
    unsafe { msg_send![string, length] }
}

/// The NSStrings of an NSArray.
fn strings(array: &AnyObject) -> Vec<String> {
    // SAFETY: `array` is an NSArray; `count` returns its length.
    let count: usize = unsafe { msg_send![array, count] };
    (0..count)
        .filter_map(|i| {
            // SAFETY: `i` is below `count`; the element is an NSString.
            let item: Option<Retained<AnyObject>> = unsafe { msg_send![array, objectAtIndex: i] };
            item.map(|s| rust_string(&s))
        })
        .collect()
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSRange {
    location: usize,
    length: usize,
}

// SAFETY: the layout matches Foundation's NSRange, two NSUIntegers.
unsafe impl objc2::Encode for NSRange {
    const ENCODING: objc2::Encoding =
        objc2::Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
}

// SAFETY: as above; a pointer to it is passed as `remainingRange`.
unsafe impl objc2::RefEncode for NSRange {
    const ENCODING_REF: objc2::Encoding =
        objc2::Encoding::Pointer(&<Self as objc2::Encode>::ENCODING);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> MacClipboard {
        let name = format!(
            "nexora-bridge-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        );
        MacClipboard::named(&name)
    }

    #[test]
    fn text_round_trips_and_counts_changes() {
        let mut b = board();
        let before = b.change_count();
        let text = "Hello, \u{9ac}\u{9be}\u{982}\u{9b2}\u{9be}!\nline two\u{0}end";
        b.write_text(text).unwrap();
        assert_ne!(b.change_count(), before);
        assert_eq!(b.read_text().unwrap().as_deref(), Some(text));
        b.write_text("").unwrap();
        assert_eq!(b.read_text().unwrap().as_deref(), Some(""));
        b.release();
    }

    #[test]
    fn concealed_items_are_left_alone() {
        let b = board();
        autoreleasepool(|_| {
            let pb = b.pasteboard().unwrap();
            let kinds = [ns_string(TEXT).unwrap(), ns_string(LEAVE_ALONE[0]).unwrap()];
            let ptrs: Vec<*const AnyObject> = kinds.iter().map(Retained::as_ptr).collect();
            let text = ns_string("secret").unwrap();
            // SAFETY: `ptrs` holds two valid NSStrings for the array; `pb` is a valid
            // NSPasteboard and `text` / `kinds[0]` are valid NSStrings.
            unsafe {
                let array: Option<Retained<AnyObject>> =
                    msg_send![class!(NSArray), arrayWithObjects: ptrs.as_ptr(), count: ptrs.len()];
                let array = array.unwrap();
                let _: isize =
                    msg_send![&*pb, declareTypes: &*array, owner: std::ptr::null::<AnyObject>()];
                let ok: bool = msg_send![&*pb, setString: &*text, forType: &*kinds[0]];
                assert!(ok);
            }
        });
        let mut b2 = MacClipboard {
            name: b.name.clone(),
        };
        assert_eq!(b2.read_text().unwrap(), None);
        b.release();
    }
}
