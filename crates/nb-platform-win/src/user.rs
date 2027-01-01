//! Who this process runs as.

use std::io;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// The SID of the user running this process, as text ("S-1-5-21-..."). The same with and
/// without administrator rights, unlike the default owner of what the process creates.
pub fn user_sid() -> io::Result<String> {
    let mut token: HANDLE = null_mut();
    // SAFETY: the pseudo handle of this process is always valid and `token` is a place for one
    // handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let sid = sid_of(token);
    // SAFETY: opened above and not used afterwards.
    unsafe { CloseHandle(token) };
    sid
}

fn sid_of(token: HANDLE) -> io::Result<String> {
    // A TOKEN_USER and the SID it points to, at most 68 bytes; u64 for the alignment.
    let mut buffer = [0u64; 16];
    let mut len = 0;
    // SAFETY: `buffer` is writable for the size given, and aligned for a TOKEN_USER.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut len,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut text: *mut u16 = null_mut();
    // SAFETY: the call above filled `buffer` with a TOKEN_USER whose SID lies in `buffer`, which
    // outlives this call; `text` is a place for one pointer.
    let ok = unsafe {
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        ConvertSidToStringSidW(user.User.Sid, &mut text)
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: on success `text` is a string that ends with a NUL, allocated with LocalAlloc; it
    // is copied before it is freed, and freed once.
    unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Ok(sid)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_user_has_a_sid() {
        let sid = super::user_sid().unwrap();
        assert!(sid.starts_with("S-1-5-"), "{sid}");
        // Not the Administrators group, which owns what an elevated process creates.
        assert_ne!(sid, "S-1-5-32-544");
    }
}
