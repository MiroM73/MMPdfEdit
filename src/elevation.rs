//! Whether the program runs elevated (as administrator).
//!
//! Windows does not deliver a drag and drop from a normal Explorer window to an elevated program
//! (UIPI), so the user is warned. Other systems: never reported.

#[cfg(windows)]
pub fn is_elevated() -> bool {
    use std::ffi::c_void;

    #[repr(C)]
    struct TokenElevation {
        token_is_elevated: u32,
    }
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_ELEVATION_CLASS: u32 = 20;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
        fn GetTokenInformation(
            token: *mut c_void,
            class: u32,
            info: *mut c_void,
            len: u32,
            returned: *mut u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    // SAFETY: plain Win32 calls; the token handle is closed, the output buffer matches the
    // TOKEN_ELEVATION structure and its size is passed.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut info = TokenElevation {
            token_is_elevated: 0,
        };
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TOKEN_ELEVATION_CLASS,
            (&mut info as *mut TokenElevation).cast(),
            size_of::<TokenElevation>() as u32,
            &mut returned,
        );
        CloseHandle(token);
        ok != 0 && info.token_is_elevated != 0
    }
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
}

#[cfg(test)]
mod tests {
    /// The call works and agrees with itself (the answer depends on how the tests are started).
    #[test]
    fn answer_is_stable() {
        assert_eq!(super::is_elevated(), super::is_elevated());
    }
}
