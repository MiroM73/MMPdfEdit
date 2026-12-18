//! The two system facts of the report: the Windows version and the version of a DLL.

use std::path::Path;

/// "Windows 11 (10.0.26200)"; on other systems the name of the system.
#[cfg(windows)]
pub fn windows_version() -> String {
    #[repr(C)]
    struct OsVersionInfo {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        service_pack: [u16; 128],
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfo) -> i32;
    }
    let mut info = OsVersionInfo {
        size: std::mem::size_of::<OsVersionInfo>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        service_pack: [0; 128],
    };
    // SAFETY: `info` is a valid, writable OSVERSIONINFOW with its size set; the function only
    // fills it in.
    let status = unsafe { RtlGetVersion(&mut info) };
    if status != 0 {
        return "Windows (version unknown)".into();
    }
    let name = if info.major == 10 && info.build >= 22000 {
        "Windows 11"
    } else {
        "Windows"
    };
    format!("{name} ({}.{}.{})", info.major, info.minor, info.build)
}

#[cfg(not(windows))]
pub fn windows_version() -> String {
    std::env::consts::OS.to_owned()
}

/// The file version of a DLL / exe ("144.0.7520.0"), from its version resource.
#[cfg(windows)]
pub fn file_version(path: &Path) -> Option<String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "version")]
    unsafe extern "system" {
        fn GetFileVersionInfoSizeW(file: *const u16, handle: *mut u32) -> u32;
        fn GetFileVersionInfoW(file: *const u16, handle: u32, len: u32, data: *mut c_void) -> i32;
        fn VerQueryValueW(
            block: *const c_void,
            sub_block: *const u16,
            buffer: *mut *mut c_void,
            len: *mut u32,
        ) -> i32;
    }
    #[repr(C)]
    struct FixedFileInfo {
        signature: u32,
        struct_version: u32,
        file_version_ms: u32,
        file_version_ls: u32,
        rest: [u32; 9],
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let root: Vec<u16> = "\\".encode_utf16().chain([0]).collect();
    // SAFETY: `wide` and `root` are NUL-terminated and outlive the calls. `data` has the size the
    // system asked for, so it holds the whole resource; `VerQueryValueW` returns a pointer into
    // `data` (valid while `data` lives) and its length, which is checked before reading.
    unsafe {
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(wide.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut buffer: *mut c_void = std::ptr::null_mut();
        let mut len = 0u32;
        if VerQueryValueW(data.as_ptr().cast(), root.as_ptr(), &mut buffer, &mut len) == 0
            || buffer.is_null()
            || (len as usize) < std::mem::size_of::<FixedFileInfo>()
        {
            return None;
        }
        let info = std::ptr::read_unaligned(buffer.cast::<FixedFileInfo>());
        if info.signature != 0xFEEF_04BD {
            return None;
        }
        Some(format!(
            "{}.{}.{}.{}",
            info.file_version_ms >> 16,
            info.file_version_ms & 0xFFFF,
            info.file_version_ls >> 16,
            info.file_version_ls & 0xFFFF
        ))
    }
}

#[cfg(not(windows))]
pub fn file_version(_path: &Path) -> Option<String> {
    None
}
