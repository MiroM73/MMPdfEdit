//! `crypt32` (and the hashing of `advapi32`) declared by hand, as the rest of the project does with
//! Win32: what the verifier (`cms_win`, `sigverify_win`, `timestamp_win`) and the signer (`sign_win`,
//! `stamping_win`) share. Every handle is
//! held by a guard that releases it.

use std::ffi::{CStr, c_void};
use std::ptr::{null, null_mut};

pub(crate) const ENCODING: u32 = 0x0001_0001; // X509_ASN_ENCODING | PKCS_7_ASN_ENCODING
pub(crate) const CMSG_DETACHED_FLAG: u32 = 0x4;
pub(crate) const CMSG_SIGNED: u32 = 2;
pub(crate) const CMSG_TYPE_PARAM: u32 = 1;
pub(crate) const CMSG_CONTENT_PARAM: u32 = 2;
pub(crate) const CMSG_INNER_CONTENT_TYPE_PARAM: u32 = 4;
pub(crate) const CMSG_SIGNER_COUNT_PARAM: u32 = 5;
pub(crate) const CMSG_CERT_COUNT_PARAM: u32 = 11;
pub(crate) const CMSG_CRL_COUNT_PARAM: u32 = 13;
pub(crate) const CMSG_SIGNER_INFO_PARAM: u32 = 6;
pub(crate) const CMSG_SIGNER_CERT_ID_PARAM: u32 = 38;
pub(crate) const CMSG_ENCODED_MESSAGE: u32 = 29;
pub(crate) const CMSG_CTRL_ADD_SIGNER_UNAUTH_ATTR: u32 = 8;
pub(crate) const CMSG_CTRL_VERIFY_SIGNATURE_EX: u32 = 19;
pub(crate) const CMSG_VERIFY_SIGNER_CERT: u32 = 2;
pub(crate) const CERT_STORE_PROV_MSG: usize = 1;
pub(crate) const CERT_FIND_CERT_ID: u32 = 16 << 16;
pub(crate) const CERT_NAME_SIMPLE_DISPLAY_TYPE: u32 = 4;
pub(crate) const CERT_NAME_ISSUER_FLAG: u32 = 1;
pub(crate) const X509_CHOICE_OF_TIME: usize = 30;
/// `CERT_CHAIN_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT | CERT_CHAIN_REVOCATION_CHECK_CACHE_ONLY |
/// CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL | CERT_CHAIN_DISABLE_AUTH_ROOT_AUTO_UPDATE`.
pub(crate) const CHAIN_FLAGS: u32 = 0x4000_0000 | 0x8000_0000 | 0x4 | 0x100;
pub(crate) const SIGNING_TIME_OID: &[u8] = b"1.2.840.113549.1.9.5";
pub(crate) const PROV_RSA_AES: u32 = 24;
pub(crate) const CRYPT_VERIFYCONTEXT: u32 = 0xF000_0000;
pub(crate) const CALG_SHA1: u32 = 0x8004;
pub(crate) const HP_HASHVAL: u32 = 2;
/// Content goes to the message in pieces of this size.
pub(crate) const PIECE: usize = 16 << 20;

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Blob {
    pub(crate) cb: u32,
    pub(crate) pb: *mut u8,
}

#[repr(C)]
pub(crate) struct AlgId {
    pub(crate) oid: *mut u8,
    pub(crate) parameters: Blob,
}

#[repr(C)]
pub(crate) struct Attribute {
    pub(crate) oid: *mut u8,
    pub(crate) count: u32,
    pub(crate) values: *mut Blob,
}

#[repr(C)]
pub(crate) struct Attributes {
    pub(crate) count: u32,
    pub(crate) items: *mut Attribute,
}

/// `CMSG_SIGNER_INFO`.
#[repr(C)]
pub(crate) struct SignerInfo {
    pub(crate) version: u32,
    pub(crate) issuer: Blob,
    pub(crate) serial: Blob,
    pub(crate) hash_algorithm: AlgId,
    pub(crate) hash_encryption_algorithm: AlgId,
    pub(crate) encrypted_hash: Blob,
    pub(crate) auth_attrs: Attributes,
    pub(crate) unauth_attrs: Attributes,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Filetime {
    pub(crate) low: u32,
    pub(crate) high: u32,
}

/// The start of `CERT_INFO`, as far as it is read.
#[repr(C)]
pub(crate) struct CertInfo {
    pub(crate) version: u32,
    pub(crate) serial: Blob,
    pub(crate) signature_algorithm: AlgId,
    pub(crate) issuer: Blob,
    pub(crate) not_before: Filetime,
    pub(crate) not_after: Filetime,
    pub(crate) subject: Blob,
    pub(crate) public_key_algorithm: AlgId,
}

#[repr(C)]
pub(crate) struct CertContext {
    pub(crate) encoding: u32,
    pub(crate) encoded: *mut u8,
    pub(crate) encoded_len: u32,
    pub(crate) info: *mut CertInfo,
    pub(crate) store: *mut c_void,
}

#[repr(C)]
pub(crate) struct TrustStatus {
    pub(crate) error: u32,
    pub(crate) info: u32,
}

/// The start of `CERT_CHAIN_CONTEXT`.
#[repr(C)]
pub(crate) struct ChainContext {
    pub(crate) size: u32,
    pub(crate) trust: TrustStatus,
    pub(crate) count: u32,
    pub(crate) chains: *const *const SimpleChain,
}

/// The start of `CERT_SIMPLE_CHAIN`.
#[repr(C)]
pub(crate) struct SimpleChain {
    pub(crate) size: u32,
    pub(crate) trust: TrustStatus,
    pub(crate) count: u32,
    pub(crate) elements: *const *const ChainElement,
}

/// The start of `CERT_CHAIN_ELEMENT`.
#[repr(C)]
pub(crate) struct ChainElement {
    pub(crate) size: u32,
    pub(crate) cert: *const CertContext,
    pub(crate) trust: TrustStatus,
}

#[repr(C)]
pub(crate) struct VerifyPara {
    pub(crate) size: u32,
    pub(crate) prov: usize,
    pub(crate) signer_index: u32,
    pub(crate) signer_type: u32,
    pub(crate) signer: *const c_void,
}

/// `CMSG_CTRL_ADD_SIGNER_UNAUTH_ATTR_PARA`.
#[repr(C)]
pub(crate) struct AddAttributePara {
    pub(crate) size: u32,
    pub(crate) signer_index: u32,
    /// The attribute in DER.
    pub(crate) attribute: Blob,
}

/// `CTL_USAGE` / `CERT_ENHKEY_USAGE`.
#[repr(C)]
pub(crate) struct EnhKeyUsage {
    pub(crate) count: u32,
    pub(crate) oids: *mut *mut u8,
}

/// `CERT_USAGE_MATCH`.
#[repr(C)]
pub(crate) struct UsageMatch {
    pub(crate) kind: u32,
    pub(crate) usage: EnhKeyUsage,
}

/// `CERT_CHAIN_PARA` without the optional fields; `RequestedUsage` stays empty (any use: the
/// extended key usage of the signer's certificate is checked by [`enhanced_usages`]).
#[repr(C)]
pub(crate) struct ChainPara {
    pub(crate) size: u32,
    pub(crate) requested: UsageMatch,
}

// The nested structures have their own alignment: a flat one would be too short.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<ChainPara>() == 32);

#[link(name = "crypt32")]
unsafe extern "system" {
    pub(crate) fn CryptMsgOpenToDecode(
        encoding: u32,
        flags: u32,
        msg_type: u32,
        prov: usize,
        recipient: *mut c_void,
        stream: *mut c_void,
    ) -> *mut c_void;
    pub(crate) fn CryptMsgUpdate(msg: *mut c_void, data: *const u8, len: u32, is_final: i32)
    -> i32;
    pub(crate) fn CryptMsgGetParam(
        msg: *mut c_void,
        param: u32,
        index: u32,
        data: *mut c_void,
        len: *mut u32,
    ) -> i32;
    pub(crate) fn CryptMsgControl(
        msg: *mut c_void,
        flags: u32,
        control: u32,
        para: *const c_void,
    ) -> i32;
    pub(crate) fn CryptMsgClose(msg: *mut c_void) -> i32;
    pub(crate) fn CertOpenStore(
        provider: *const c_void,
        encoding: u32,
        prov: usize,
        flags: u32,
        para: *const c_void,
    ) -> *mut c_void;
    pub(crate) fn CertCloseStore(store: *mut c_void, flags: u32) -> i32;
    pub(crate) fn CertFindCertificateInStore(
        store: *mut c_void,
        encoding: u32,
        flags: u32,
        find_type: u32,
        para: *const c_void,
        previous: *const CertContext,
    ) -> *const CertContext;
    pub(crate) fn CertDuplicateCertificateContext(cert: *const CertContext) -> *const CertContext;
    pub(crate) fn CertFreeCertificateContext(cert: *const CertContext) -> i32;
    pub(crate) fn CertGetNameStringW(
        cert: *const CertContext,
        kind: u32,
        flags: u32,
        para: *const c_void,
        name: *mut u16,
        len: u32,
    ) -> u32;
    pub(crate) fn CertGetCertificateChain(
        engine: *mut c_void,
        cert: *const CertContext,
        time: *const Filetime,
        additional: *mut c_void,
        para: *const ChainPara,
        flags: u32,
        reserved: *const c_void,
        chain: *mut *const ChainContext,
    ) -> i32;
    pub(crate) fn CertFreeCertificateChain(chain: *const ChainContext);
    pub(crate) fn CryptDecodeObject(
        encoding: u32,
        kind: *const c_void,
        encoded: *const u8,
        len: u32,
        flags: u32,
        out: *mut c_void,
        out_len: *mut u32,
    ) -> i32;
    pub(crate) fn CertGetEnhancedKeyUsage(
        cert: *const CertContext,
        flags: u32,
        usage: *mut c_void,
        len: *mut u32,
    ) -> i32;
    pub(crate) fn CertGetIntendedKeyUsage(
        encoding: u32,
        info: *const CertInfo,
        usage: *mut u8,
        len: u32,
    ) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    pub(crate) fn CryptAcquireContextW(
        prov: *mut usize,
        container: *const u16,
        provider: *const u16,
        prov_type: u32,
        flags: u32,
    ) -> i32;
    pub(crate) fn CryptCreateHash(
        prov: usize,
        alg: u32,
        key: usize,
        flags: u32,
        hash: *mut usize,
    ) -> i32;
    pub(crate) fn CryptHashData(hash: usize, data: *const u8, len: u32, flags: u32) -> i32;
    pub(crate) fn CryptGetHashParam(
        hash: usize,
        param: u32,
        data: *mut u8,
        len: *mut u32,
        flags: u32,
    ) -> i32;
    pub(crate) fn CryptDestroyHash(hash: usize) -> i32;
    pub(crate) fn CryptReleaseContext(prov: usize, flags: u32) -> i32;
}

/// The last error of this thread, right after a failed call.
pub(crate) fn last_error() -> u32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32
}

pub(crate) struct Msg(pub(crate) *mut c_void);

impl Drop for Msg {
    fn drop(&mut self) {
        // SAFETY: the handle came from CryptMsgOpenToDecode and is closed once.
        unsafe { CryptMsgClose(self.0) };
    }
}

pub(crate) struct Store(pub(crate) *mut c_void);

impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: the handle came from CertOpenStore and is closed once.
        unsafe { CertCloseStore(self.0, 0) };
    }
}

pub(crate) struct Cert(pub(crate) *const CertContext);

impl Cert {
    pub(crate) fn info(&self) -> &CertInfo {
        // SAFETY: a certificate context handed out by the system has a CERT_INFO that lives as
        // long as the context, which this guard keeps.
        unsafe { &*(*self.0).info }
    }

    /// The certificate as it was encoded.
    pub(crate) fn der(&self) -> &[u8] {
        // SAFETY: a certificate context holds `encoded_len` bytes of DER as long as it lives.
        unsafe { std::slice::from_raw_parts((*self.0).encoded, (*self.0).encoded_len as usize) }
    }
}

impl Drop for Cert {
    fn drop(&mut self) {
        // SAFETY: the context came from CertFindCertificateInStore and is freed once.
        unsafe { CertFreeCertificateContext(self.0) };
    }
}

pub(crate) struct Chain(pub(crate) *const ChainContext);

impl Chain {
    /// The error bits of its trust status.
    pub(crate) fn error(&self) -> u32 {
        // SAFETY: a chain context starts with `size` and the trust status; the guard keeps it.
        unsafe { (*self.0).trust.error }
    }
}

impl Drop for Chain {
    fn drop(&mut self) {
        // SAFETY: the chain came from CertGetCertificateChain and is freed once.
        unsafe { CertFreeCertificateChain(self.0) };
    }
}

/// A buffer the system filled, aligned for the structures it holds.
pub(crate) struct Buf {
    pub(crate) words: Vec<u64>,
    pub(crate) len: usize,
}

impl Buf {
    pub(crate) fn ptr<T>(&self) -> *const T {
        self.words.as_ptr().cast()
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        // SAFETY: `words` holds at least `len` initialised bytes.
        unsafe { std::slice::from_raw_parts(self.words.as_ptr().cast(), self.len) }
    }
}

pub(crate) fn get_param(msg: &Msg, param: u32, index: u32) -> Result<Buf, u32> {
    let mut len = 0u32;
    // SAFETY: asks for the size only (a null buffer); `len` is a valid out pointer.
    let ok = unsafe { CryptMsgGetParam(msg.0, param, index, null_mut(), &mut len) };
    if ok == 0 {
        return Err(last_error());
    }
    let mut words = vec![0u64; (len as usize).div_ceil(8).max(1)];
    // SAFETY: the buffer holds `len` bytes and is aligned to 8.
    let ok = unsafe { CryptMsgGetParam(msg.0, param, index, words.as_mut_ptr().cast(), &mut len) };
    if ok == 0 {
        return Err(last_error());
    }
    Ok(Buf {
        words,
        len: len as usize,
    })
}

pub(crate) fn update(msg: &Msg, data: &[u8], is_final: bool) -> Result<(), u32> {
    // SAFETY: `data` is valid for `len` bytes (a piece is below 4 GiB).
    let ok = unsafe { CryptMsgUpdate(msg.0, data.as_ptr(), data.len() as u32, is_final as i32) };
    if ok == 0 { Err(last_error()) } else { Ok(()) }
}

/// The content in pieces; the last piece carries the "final" flag.
pub(crate) fn pieces<'a>(ranges: &[&'a [u8]]) -> Vec<&'a [u8]> {
    let mut out: Vec<&[u8]> = Vec::new();
    for range in ranges {
        out.extend(range.chunks(PIECE));
    }
    out
}

pub(crate) fn cstr(ptr: *const u8) -> String {
    if ptr.is_null() {
        return String::new();
    }
    // SAFETY: the system hands out NUL-terminated object identifiers.
    unsafe { CStr::from_ptr(ptr.cast()) }
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn filetime_unix(t: Filetime) -> i64 {
    let ticks = (u64::from(t.high) << 32 | u64::from(t.low)) as i64;
    ticks / 10_000_000 - 11_644_473_600
}

pub(crate) fn unix_filetime(unix: i64) -> Option<Filetime> {
    let ticks = unix.checked_add(11_644_473_600)?.checked_mul(10_000_000)?;
    let ticks = u64::try_from(ticks).ok()?;
    Some(Filetime {
        low: ticks as u32,
        high: (ticks >> 32) as u32,
    })
}

/// SHA-1 of the pieces, with the system's own provider (no crate of the program has SHA-1).
pub(crate) fn sha1(parts: &[&[u8]]) -> Option<[u8; 20]> {
    let mut prov = 0usize;
    // SAFETY: a verify-only context, released by the end of the function.
    let ok = unsafe {
        CryptAcquireContextW(&mut prov, null(), null(), PROV_RSA_AES, CRYPT_VERIFYCONTEXT)
    };
    if ok == 0 {
        return None;
    }
    let mut hash = 0usize;
    let mut result = None;
    // SAFETY: handles are valid between creation and the release below; the digest buffer has the
    // 20 bytes SHA-1 needs.
    unsafe {
        if CryptCreateHash(prov, CALG_SHA1, 0, 0, &mut hash) != 0 {
            let fed = parts
                .iter()
                .flat_map(|p| p.chunks(PIECE))
                .all(|c| CryptHashData(hash, c.as_ptr(), c.len() as u32, 0) != 0);
            let mut out = [0u8; 20];
            let mut len = 20u32;
            if fed && CryptGetHashParam(hash, HP_HASHVAL, out.as_mut_ptr(), &mut len, 0) != 0 {
                result = (len == 20).then_some(out);
            }
            CryptDestroyHash(hash);
        }
        CryptReleaseContext(prov, 0);
    }
    result
}
