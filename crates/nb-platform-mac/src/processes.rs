//! The names of the running processes, to find other KVM programs. Uses libproc, which is
//! part of libSystem, so no dependency is needed.

use std::ffi::{c_int, c_void};

/// `proc_name` writes at most `2 * MAXCOMLEN` bytes.
const NAME_LEN: usize = 2 * 16;

extern "C" {
    fn proc_listallpids(buffer: *mut c_void, size: c_int) -> c_int;
    fn proc_name(pid: c_int, buffer: *mut c_void, size: u32) -> c_int;
}

/// The names of the processes this user can see, as `proc_name` gives them (the executable
/// name, cut at 32 bytes). Not for the hot path: allocates and asks the kernel.
pub fn process_names() -> Vec<String> {
    let mut pids: Vec<c_int> = Vec::new();
    // The list can grow between the two calls, so leave room and try again if it is full.
    for _ in 0..3 {
        // SAFETY: a null buffer asks only for the number of processes.
        let count = unsafe { proc_listallpids(std::ptr::null_mut(), 0) };
        if count <= 0 {
            return Vec::new();
        }
        pids = vec![0; count as usize + 64];
        let bytes = (pids.len() * size_of::<c_int>()) as c_int;
        // SAFETY: `pids` has room for `bytes` bytes and lives until the call returns.
        let got = unsafe { proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        if got <= 0 {
            return Vec::new();
        }
        let got = got as usize;
        if got < pids.len() {
            pids.truncate(got);
            break;
        }
    }
    pids.iter()
        .filter(|&&pid| pid > 0)
        .filter_map(|&pid| name_of(pid))
        .collect()
}

fn name_of(pid: c_int) -> Option<String> {
    let mut buffer = [0u8; NAME_LEN + 1];
    // SAFETY: `buffer` has room for the size passed and lives until the call returns.
    let len = unsafe { proc_name(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    // 0 means the process is gone or belongs to another user.
    let len = usize::try_from(len).ok().filter(|&l| l > 0)?;
    Some(String::from_utf8_lossy(&buffer[..len.min(NAME_LEN)]).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_test_process_is_listed() {
        let me = name_of(std::process::id() as c_int).expect("own name");
        assert!(process_names().contains(&me), "{me} not in the list");
    }
}
