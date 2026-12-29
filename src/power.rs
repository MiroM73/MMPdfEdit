//! Keeps the screen and the computer awake while a presentation runs (#116): the screen saver and
//! the sleep timer do not start while an [`AwakeGuard`] lives. Windows only; elsewhere it does
//! nothing (the API is the same).

/// The system is not put to sleep (`ES_SYSTEM_REQUIRED` of winbase.h).
pub const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
/// The display is not turned off (`ES_DISPLAY_REQUIRED`).
pub const ES_DISPLAY_REQUIRED: u32 = 0x0000_0002;
/// The state holds until it is set again (`ES_CONTINUOUS`).
pub const ES_CONTINUOUS: u32 = 0x8000_0000;

/// The flags that keep the display and the system awake.
pub const fn awake_flags() -> u32 {
    ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED
}

/// The flags that give the control back to the system.
pub const fn release_flags() -> u32 {
    ES_CONTINUOUS
}

#[cfg(windows)]
mod sys {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn SetThreadExecutionState(es_flags: u32) -> u32;
    }

    pub fn set(flags: u32) {
        // SAFETY: plain call with flags and no pointers; it only changes the execution state of
        // the calling thread, which is the UI thread that creates and drops the guard.
        unsafe {
            SetThreadExecutionState(flags);
        }
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn set(_flags: u32) {}
}

thread_local! {
    /// The guards of this thread that live.
    static GUARDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// While it lives, the display and the system are not put to sleep. The state belongs to the
/// thread that created the guard, so it has to be dropped on the same thread (the UI thread,
/// where it lives in the full screen state of the `App`; dropping the `App` drops it too, and
/// Windows forgets the state when the thread ends anyway).
/// Several windows may show a presentation at once (#130): the last guard gives the control back.
pub struct AwakeGuard {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl AwakeGuard {
    pub fn new() -> Self {
        GUARDS.set(GUARDS.get() + 1);
        sys::set(awake_flags());
        Self {
            _not_send: std::marker::PhantomData,
        }
    }
}

impl Drop for AwakeGuard {
    fn drop(&mut self) {
        GUARDS.set(GUARDS.get() - 1);
        if GUARDS.get() == 0 {
            sys::set(release_flags());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_are_those_of_winbase() {
        assert_eq!(ES_SYSTEM_REQUIRED, 1);
        assert_eq!(ES_DISPLAY_REQUIRED, 2);
        assert_eq!(ES_CONTINUOUS, 0x8000_0000);
        assert_eq!(awake_flags(), 0x8000_0003);
        assert_eq!(release_flags(), 0x8000_0000);
    }

    #[test]
    fn guard_can_be_made_and_dropped() {
        let guard = AwakeGuard::new();
        let other = AwakeGuard::new();
        assert_eq!(GUARDS.get(), 2);
        drop(guard);
        assert_eq!(GUARDS.get(), 1, "the other window still presents");
        drop(other);
        assert_eq!(GUARDS.get(), 0);
    }
}
