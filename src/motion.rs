//! Whether animations may run (#86): the program's own setting and the Windows preference
//! "Show animations in Windows" (off = reduce motion).

/// `true` when the system asks for no animations (Windows: Settings → Accessibility → Visual
/// effects → Animation effects off). Other systems: `false`.
#[cfg(windows)]
pub fn system_reduces_motion() -> bool {
    use std::ffi::c_void;
    const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, value: *mut c_void, winini: u32) -> i32;
    }
    let mut on: i32 = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL (a 32-bit integer) through the pointer,
    // which points to a live local of that size.
    let ok =
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    ok != 0 && on == 0
}

#[cfg(not(windows))]
pub fn system_reduces_motion() -> bool {
    false
}
