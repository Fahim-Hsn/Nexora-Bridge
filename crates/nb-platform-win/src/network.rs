//! How Windows sees the network this computer is on.

use std::ffi::c_void;
use std::io;
use std::ptr::null_mut;

use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};

/// `NetFwPolicy2` and `INetFwPolicy2` from netfw.h; windows-sys has no COM interfaces.
const CLSID_POLICY: GUID = GUID::from_u128(0xe2b3c97f_6ae1_41ac_817a_f6f92166d7dd);
const IID_POLICY: GUID = GUID::from_u128(0x98325047_c671_4174_8d81_defcd3f03186);
/// `NET_FW_PROFILE2_PUBLIC`.
const PUBLIC: i32 = 4;

/// The start of the function table of `INetFwPolicy2`.
#[repr(C)]
struct PolicyVtbl {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    dispatch: [usize; 4],
    current_profile_types: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
}

/// Whether a network that is connected now counts as public. The firewall then ignores rules
/// that are for private networks only. Not for the input path.
pub fn on_public_network() -> io::Result<bool> {
    // SAFETY: allowed on every thread; a successful call is paired with CoUninitialize below.
    let com = unsafe { CoInitializeEx(null_mut(), COINIT_MULTITHREADED as u32) };
    // COM was started in the other mode on this thread already, which works too.
    if com != RPC_E_CHANGED_MODE {
        check(com)?;
    }
    let profiles = current_profiles();
    if com != RPC_E_CHANGED_MODE {
        // SAFETY: pairs the successful CoInitializeEx; the object is released by now.
        unsafe { CoUninitialize() };
    }
    Ok(profiles? & PUBLIC != 0)
}

fn current_profiles() -> io::Result<i32> {
    let mut policy: *mut c_void = null_mut();
    // SAFETY: COM is initialized on this thread, the IDs are valid for the call and `policy` is
    // a place for one pointer.
    check(unsafe {
        CoCreateInstance(
            &CLSID_POLICY,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_POLICY,
            &mut policy,
        )
    })?;
    let mut profiles = 0;
    // SAFETY: on success `policy` is an INetFwPolicy2, so it starts with a pointer to its function
    // table, whose first entries are those of `PolicyVtbl`. It is released once and not used
    // afterwards.
    let result = unsafe {
        let vtbl = *policy.cast::<*const PolicyVtbl>();
        let result = ((*vtbl).current_profile_types)(policy, &mut profiles);
        ((*vtbl).release)(policy);
        result
    };
    check(result)?;
    Ok(profiles)
}

fn check(result: HRESULT) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::from_raw_os_error(result))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_tells_the_kind_of_network() {
        // Either answer is right; it depends on the computer.
        println!("public: {}", super::on_public_network().unwrap());
    }
}
