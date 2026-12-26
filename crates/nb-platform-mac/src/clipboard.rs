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
/// `NSPasteboardTypePNG` and `NSPasteboardTypeTIFF`: screenshots and most apps put one of
/// them, often both.
const PNG: &str = "public.png";
const TIFF: &str = "public.tiff";
/// A copied file in Finder: its icon comes along as an image, which is not what was copied.
const FILE: &str = "public.file-url";
/// `NSBitmapImageFileTypePNG`.
const PNG_FILE_TYPE: usize = 4;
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
            if types(&board).is_none_or(|t| leave_alone(&t)) {
                return Ok(None);
            }
            let kind = ns_string(TEXT)?;
            // SAFETY: `kind` is a valid NSString; the result is an NSString or nil.
            let text: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*board, stringForType: &*kind] };
            Ok(text.map(|t| rust_string(&t)))
        })
    }

    fn read_png(&mut self) -> Result<Option<Vec<u8>>> {
        autoreleasepool(|_| {
            let board = self.pasteboard()?;
            let Some(types) = types(&board) else {
                return Ok(None);
            };
            if leave_alone(&types) || types.iter().any(|t| t == FILE) {
                return Ok(None);
            }
            if let Some(png) = data(&board, PNG)? {
                return Ok(Some(bytes(&png)));
            }
            let Some(tiff) = data(&board, TIFF)? else {
                return Ok(None);
            };
            let rep = bitmap(&tiff)?;
            let empty: Retained<AnyObject> = {
                // SAFETY: a class method without arguments that returns an empty NSDictionary.
                let d: Option<Retained<AnyObject>> =
                    unsafe { msg_send![class!(NSDictionary), dictionary] };
                d.ok_or_else(|| PlatformError::Os("no NSDictionary".into()))?
            };
            // SAFETY: `rep` is a valid NSBitmapImageRep; the file type is the PNG constant and
            // the properties an empty dictionary. The result is NSData or nil.
            let png: Option<Retained<AnyObject>> = unsafe {
                msg_send![&*rep, representationUsingType: PNG_FILE_TYPE, properties: &*empty]
            };
            png.map(|p| Some(bytes(&p)))
                .ok_or_else(|| PlatformError::Os("could not turn the TIFF into a PNG".into()))
        })
    }

    fn write_png(&mut self, png: &[u8]) -> Result<()> {
        autoreleasepool(|_| {
            let board = self.pasteboard()?;
            let png = ns_data(png)?;
            let rep = bitmap(&png)?;
            // SAFETY: `rep` is a valid NSBitmapImageRep; the result is NSData or nil.
            let tiff: Option<Retained<AnyObject>> = unsafe { msg_send![&*rep, TIFFRepresentation] };
            let tiff = tiff.ok_or_else(|| PlatformError::Os("could not make a TIFF".into()))?;
            let (png_kind, tiff_kind) = (ns_string(PNG)?, ns_string(TIFF)?);
            // SAFETY: `board` is a valid NSPasteboard; both data objects and both type
            // strings are valid. `clearContents` returns the new change count, not needed.
            let written: bool = unsafe {
                let _: isize = msg_send![&*board, clearContents];
                let a: bool = msg_send![&*board, setData: &*png, forType: &*png_kind];
                let b: bool = msg_send![&*board, setData: &*tiff, forType: &*tiff_kind];
                a && b
            };
            if written {
                Ok(())
            } else {
                Err(PlatformError::Os("the pasteboard refused the image".into()))
            }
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

/// The types on the pasteboard, or `None` when it is empty.
fn types(board: &AnyObject) -> Option<Vec<String>> {
    // SAFETY: `board` is a valid NSPasteboard; `types` returns an NSArray of NSString, or nil
    // when the pasteboard is empty.
    let types: Option<Retained<AnyObject>> = unsafe { msg_send![board, types] };
    types.map(|t| strings(&t))
}

/// Marked by a password manager or similar program as not to be synced.
fn leave_alone(types: &[String]) -> bool {
    types.iter().any(|t| LEAVE_ALONE.contains(&t.as_str()))
}

/// The NSData of one type, if the pasteboard has it.
fn data(board: &AnyObject, kind: &str) -> Result<Option<Retained<AnyObject>>> {
    let kind = ns_string(kind)?;
    // SAFETY: `board` is a valid NSPasteboard and `kind` a valid NSString; the result is
    // NSData or nil.
    Ok(unsafe { msg_send![board, dataForType: &*kind] })
}

/// An NSBitmapImageRep read from PNG or TIFF data.
fn bitmap(data: &AnyObject) -> Result<Retained<AnyObject>> {
    // SAFETY: `data` is a valid NSData; the class method returns a bitmap or nil when the
    // data is not an image it reads.
    let rep: Option<Retained<AnyObject>> =
        unsafe { msg_send![class!(NSBitmapImageRep), imageRepWithData: data] };
    rep.ok_or_else(|| PlatformError::Os("not an image".into()))
}

/// An NSData with a copy of `bytes`.
fn ns_data(bytes: &[u8]) -> Result<Retained<AnyObject>> {
    // SAFETY: the pointer and length describe `bytes`, which outlives the call; NSData copies
    // them.
    let data: Option<Retained<AnyObject>> = unsafe {
        msg_send![class!(NSData), dataWithBytes: bytes.as_ptr().cast::<c_void>(), length: bytes.len()]
    };
    data.ok_or_else(|| PlatformError::Os("could not make an NSData".into()))
}

/// A copy of the bytes of an NSData.
fn bytes(data: &AnyObject) -> Vec<u8> {
    // SAFETY: `data` is a valid NSData; `length` returns its size.
    let len: usize = unsafe { msg_send![data, length] };
    if len == 0 {
        return Vec::new();
    }
    // SAFETY: as above; `bytes` points to `len` readable bytes while `data` lives, and they
    // are copied before it can go away.
    let ptr: *const c_void = unsafe { msg_send![data, bytes] };
    // SAFETY: `ptr` is non-null for a non-empty NSData and valid for `len` bytes.
    unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) }.to_vec()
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

    /// A 3×2 RGBA PNG: a red, a green and a half-transparent blue column.
    const SMALL_PNG: [u8; 77] = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00, 0x00, 0x9d,
        0x74, 0x66, 0x1a, 0x00, 0x00, 0x00, 0x14, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0xf0, 0x1f, 0x0c, 0x19, 0xfe, 0x37, 0x30, 0x20, 0x73, 0x00, 0x8e, 0x13, 0x0a,
        0xf7, 0xb6, 0xd3, 0xd4, 0x50, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42,
        0x60, 0x82,
    ];

    fn size(png: &[u8]) -> (isize, isize) {
        autoreleasepool(|_| {
            let rep = bitmap(&ns_data(png).unwrap()).unwrap();
            // SAFETY: `rep` is a valid NSBitmapImageRep; both return an NSInteger.
            unsafe { (msg_send![&*rep, pixelsWide], msg_send![&*rep, pixelsHigh]) }
        })
    }

    /// Put one item of the given types, each with the same data.
    fn put(b: &MacClipboard, kinds: &[&str], data: &[u8]) {
        autoreleasepool(|_| {
            let pb = b.pasteboard().unwrap();
            let kinds: Vec<_> = kinds.iter().map(|k| ns_string(k).unwrap()).collect();
            let ptrs: Vec<*const AnyObject> = kinds.iter().map(Retained::as_ptr).collect();
            let data = ns_data(data).unwrap();
            // SAFETY: `ptrs` holds valid NSStrings for the array; `pb` is a valid NSPasteboard
            // and `data` a valid NSData.
            unsafe {
                let array: Option<Retained<AnyObject>> =
                    msg_send![class!(NSArray), arrayWithObjects: ptrs.as_ptr(), count: ptrs.len()];
                let _: isize = msg_send![&*pb, declareTypes: &*array.unwrap(), owner: std::ptr::null::<AnyObject>()];
                for kind in &kinds {
                    let ok: bool = msg_send![&*pb, setData: &*data, forType: &**kind];
                    assert!(ok);
                }
            }
        });
    }

    #[test]
    fn a_png_round_trips_with_a_tiff_beside_it() {
        let mut b = board();
        let before = b.change_count();
        b.write_png(&SMALL_PNG).unwrap();
        assert_ne!(b.change_count(), before);
        let types = autoreleasepool(|_| types(&b.pasteboard().unwrap())).unwrap();
        assert!(types.iter().any(|t| t == PNG) && types.iter().any(|t| t == TIFF));
        assert_eq!(b.read_png().unwrap().as_deref(), Some(&SMALL_PNG[..]));
        // Text written later replaces the image.
        b.write_text("after").unwrap();
        assert_eq!(b.read_png().unwrap(), None);
        b.release();
    }

    #[test]
    fn a_tiff_alone_becomes_a_png() {
        let mut b = board();
        let tiff = autoreleasepool(|_| {
            let rep = bitmap(&ns_data(&SMALL_PNG).unwrap()).unwrap();
            // SAFETY: `rep` is a valid NSBitmapImageRep; the result is NSData.
            let tiff: Option<Retained<AnyObject>> = unsafe { msg_send![&*rep, TIFFRepresentation] };
            bytes(&tiff.unwrap())
        });
        put(&b, &[TIFF], &tiff);
        let png = b.read_png().unwrap().unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(size(&png), (3, 2));
        b.release();
    }

    #[test]
    fn concealed_images_and_file_icons_are_left_alone() {
        let mut b = board();
        put(&b, &[PNG, LEAVE_ALONE[0]], &SMALL_PNG);
        assert_eq!(b.read_png().unwrap(), None);
        put(&b, &[PNG, FILE], &SMALL_PNG);
        assert_eq!(b.read_png().unwrap(), None);
        assert!(b.write_png(b"not a png").is_err());
        b.release();
    }
}
