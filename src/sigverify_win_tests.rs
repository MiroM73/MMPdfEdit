//! A chain engine whose only trusted root is a certificate given in memory: the real chain
//! verdicts "trusted" can be tested without touching any certificate store of the system.

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::{null, null_mut};

#[repr(C)]
struct EngineConfig {
    size: u32,
    restricted_root: *mut c_void,
    restricted_trust: *mut c_void,
    restricted_other: *mut c_void,
    additional_count: u32,
    additional: *mut c_void,
    flags: u32,
    url_timeout: u32,
    max_cached: u32,
    cycle_modulus: u32,
    exclusive_root: *mut c_void,
    exclusive_trusted_people: *mut c_void,
    exclusive_flags: u32,
}

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CertOpenStore(
        provider: *const c_void,
        encoding: u32,
        prov: usize,
        flags: u32,
        para: *const c_void,
    ) -> *mut c_void;
    fn CertCloseStore(store: *mut c_void, flags: u32) -> i32;
    fn CertAddEncodedCertificateToStore(
        store: *mut c_void,
        encoding: u32,
        cert: *const u8,
        len: u32,
        disposition: u32,
        out: *mut *const c_void,
    ) -> i32;
    fn CertCreateCertificateChainEngine(config: *const EngineConfig, out: *mut *mut c_void) -> i32;
    fn CertFreeCertificateChainEngine(engine: *mut c_void);
}

thread_local! {
    static ENGINE: Cell<*mut c_void> = const { Cell::new(null_mut()) };
}

/// The engine this thread verifies with (`null`: the system's).
pub(super) fn engine() -> *mut c_void {
    ENGINE.with(Cell::get)
}

/// While alive, verification on this thread trusts exactly the given root certificates.
pub(crate) struct TrustedRoot {
    store: *mut c_void,
    engine: *mut c_void,
}

impl TrustedRoot {
    pub(crate) fn new(der: &[u8]) -> Self {
        Self::of(&[der])
    }

    pub(crate) fn of(roots: &[&[u8]]) -> Self {
        // SAFETY: a memory store (provider 2) that only this guard owns.
        let store = unsafe { CertOpenStore(2 as *const c_void, 0, 0, 0, null()) };
        assert!(!store.is_null());
        for der in roots {
            // SAFETY: the certificate bytes are valid for the call (4 = always add).
            let ok = unsafe {
                CertAddEncodedCertificateToStore(
                    store,
                    1,
                    der.as_ptr(),
                    der.len() as u32,
                    4,
                    null_mut(),
                )
            };
            assert_ne!(ok, 0, "the certificate was not added");
        }
        let config = EngineConfig {
            size: size_of::<EngineConfig>() as u32,
            restricted_root: null_mut(),
            restricted_trust: null_mut(),
            restricted_other: null_mut(),
            additional_count: 0,
            additional: null_mut(),
            flags: 0,
            url_timeout: 0,
            max_cached: 0,
            cycle_modulus: 0,
            exclusive_root: store,
            exclusive_trusted_people: null_mut(),
            // CERT_CHAIN_EXCLUSIVE_ENABLE_CA_FLAG
            exclusive_flags: 1,
        };
        let mut engine = null_mut();
        // SAFETY: the configuration is valid for the call.
        let ok = unsafe { CertCreateCertificateChainEngine(&config, &mut engine) };
        assert_ne!(ok, 0, "no chain engine");
        ENGINE.with(|e| e.set(engine));
        Self { store, engine }
    }
}

impl Drop for TrustedRoot {
    fn drop(&mut self) {
        ENGINE.with(|e| e.set(null_mut()));
        // SAFETY: both came from the calls above and are released once.
        unsafe {
            CertFreeCertificateChainEngine(self.engine);
            CertCloseStore(self.store, 0);
        }
    }
}
