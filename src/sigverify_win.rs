//! Verification of a CMS signature with the Windows CryptoAPI (#109): `crypt32` declared by hand
//! (as the rest of the project does with Win32), every handle held by a guard that releases it.
//!
//! How a signature is checked:
//! 1. `CryptMsgOpenToDecode` / `CryptMsgUpdate` read the blob. For a detached signature
//!    (`adbe.pkcs7.detached`, `ETSI.CAdES.detached`) the message is opened with
//!    `CMSG_DETACHED_FLAG` and the two signed ranges are fed to it as the content; `adbe.pkcs7.sha1`
//!    is an attached message whose content must be the SHA-1 of the ranges.
//! 2. Exactly one signer is accepted. Its certificate is found in the message's own store by the
//!    certificate id (issuer and serial number, or key identifier), so a signer identified by
//!    its key identifier works as well; `CryptVerifyDetachedMessageSignature` was not used because
//!    it knows only issuer and serial number.
//! 3. `CMSG_CTRL_VERIFY_SIGNATURE_EX` checks the signature (and the digest of the content).
//! 4. `CertGetCertificateChain` builds the chain from the message's store. **The network is not
//!    used:** the revocation check is the cache-only one, URL retrieval is cache-only, and the
//!    automatic update of the root list is off, so opening a document never contacts a server.
//!
//! Failures map to the state in the safe direction: what cannot be read is *invalid*, what the
//! system cannot decide is *cannot verify*, and what cannot be trusted is never *valid*.

use std::ffi::{CStr, c_void};
use std::ptr::{null, null_mut};

use crate::sigverify::{
    CertInfo as ShownCert, Crypto, CryptoInput, Integrity, Note, Trust, digest_is_broken,
    digest_name, judge_chain, signs_documents,
};

pub(crate) const ENCODING: u32 = 0x0001_0001; // X509_ASN_ENCODING | PKCS_7_ASN_ENCODING
pub(crate) const CMSG_DETACHED_FLAG: u32 = 0x4;
pub(crate) const CMSG_SIGNED: u32 = 2;
const CMSG_TYPE_PARAM: u32 = 1;
pub(crate) const CMSG_CONTENT_PARAM: u32 = 2;
const CMSG_SIGNER_COUNT_PARAM: u32 = 5;
const CMSG_SIGNER_INFO_PARAM: u32 = 6;
const CMSG_SIGNER_CERT_ID_PARAM: u32 = 38;
const CMSG_CTRL_VERIFY_SIGNATURE_EX: u32 = 19;
const CMSG_VERIFY_SIGNER_CERT: u32 = 2;
const CERT_STORE_PROV_MSG: usize = 1;
const CERT_FIND_CERT_ID: u32 = 16 << 16;
const CERT_NAME_SIMPLE_DISPLAY_TYPE: u32 = 4;
const CERT_NAME_ISSUER_FLAG: u32 = 1;
const X509_CHOICE_OF_TIME: usize = 30;
/// `CERT_CHAIN_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT | CERT_CHAIN_REVOCATION_CHECK_CACHE_ONLY |
/// CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL | CERT_CHAIN_DISABLE_AUTH_ROOT_AUTO_UPDATE`.
const CHAIN_FLAGS: u32 = 0x4000_0000 | 0x8000_0000 | 0x4 | 0x100;
const SIGNING_TIME_OID: &[u8] = b"1.2.840.113549.1.9.5";
const PROV_RSA_AES: u32 = 24;
const CRYPT_VERIFYCONTEXT: u32 = 0xF000_0000;
const CALG_SHA1: u32 = 0x8004;
const HP_HASHVAL: u32 = 2;
/// Content goes to the message in pieces of this size.
pub(crate) const PIECE: usize = 16 << 20;

// System error codes that mean something here.
const CRYPT_E_HASH_VALUE: u32 = 0x8009_1007;
const NTE_BAD_SIGNATURE: u32 = 0x8009_0006;
const NTE_BAD_ALGID: u32 = 0x8009_0008;
const NTE_NOT_SUPPORTED: u32 = 0x8009_0029;
const CRYPT_E_UNKNOWN_ALGO: u32 = 0x8009_1002;
const NTE_PROV_TYPE_NOT_DEF: u32 = 0x8009_0017;
const CRYPT_E_NOT_FOUND: u32 = 0x8009_2004;
const CERT_FIND_EXT_ONLY_ENHKEY_USAGE_FLAG: u32 = 0x2;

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
struct Attributes {
    count: u32,
    items: *mut Attribute,
}

/// `CMSG_SIGNER_INFO`.
#[repr(C)]
struct SignerInfo {
    version: u32,
    issuer: Blob,
    serial: Blob,
    hash_algorithm: AlgId,
    hash_encryption_algorithm: AlgId,
    encrypted_hash: Blob,
    auth_attrs: Attributes,
    unauth_attrs: Attributes,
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
    size: u32,
    trust: TrustStatus,
    pub(crate) count: u32,
    pub(crate) chains: *const *const SimpleChain,
}

/// The start of `CERT_SIMPLE_CHAIN`.
#[repr(C)]
pub(crate) struct SimpleChain {
    size: u32,
    trust: TrustStatus,
    pub(crate) count: u32,
    pub(crate) elements: *const *const ChainElement,
}

/// The start of `CERT_CHAIN_ELEMENT`.
#[repr(C)]
pub(crate) struct ChainElement {
    size: u32,
    pub(crate) cert: *const CertContext,
    pub(crate) trust: TrustStatus,
}

#[repr(C)]
struct VerifyPara {
    size: u32,
    prov: usize,
    signer_index: u32,
    signer_type: u32,
    signer: *const c_void,
}

/// `CTL_USAGE` / `CERT_ENHKEY_USAGE`.
#[repr(C)]
struct EnhKeyUsage {
    count: u32,
    oids: *mut *mut u8,
}

/// `CERT_USAGE_MATCH`.
#[repr(C)]
struct UsageMatch {
    kind: u32,
    usage: EnhKeyUsage,
}

/// `CERT_CHAIN_PARA` without the optional fields; `RequestedUsage` stays empty (any use: the
/// extended key usage of the signer's certificate is checked by [`enhanced_usages`]).
#[repr(C)]
struct ChainPara {
    size: u32,
    requested: UsageMatch,
}

// The nested structures have their own alignment: a flat one would be too short.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<ChainPara>() == 32);

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CryptMsgOpenToDecode(
        encoding: u32,
        flags: u32,
        msg_type: u32,
        prov: usize,
        recipient: *mut c_void,
        stream: *mut c_void,
    ) -> *mut c_void;
    fn CryptMsgUpdate(msg: *mut c_void, data: *const u8, len: u32, is_final: i32) -> i32;
    fn CryptMsgGetParam(
        msg: *mut c_void,
        param: u32,
        index: u32,
        data: *mut c_void,
        len: *mut u32,
    ) -> i32;
    fn CryptMsgControl(msg: *mut c_void, flags: u32, control: u32, para: *const c_void) -> i32;
    fn CryptMsgClose(msg: *mut c_void) -> i32;
    fn CertOpenStore(
        provider: *const c_void,
        encoding: u32,
        prov: usize,
        flags: u32,
        para: *const c_void,
    ) -> *mut c_void;
    fn CertCloseStore(store: *mut c_void, flags: u32) -> i32;
    fn CertFindCertificateInStore(
        store: *mut c_void,
        encoding: u32,
        flags: u32,
        find_type: u32,
        para: *const c_void,
        previous: *const CertContext,
    ) -> *const CertContext;
    fn CertFreeCertificateContext(cert: *const CertContext) -> i32;
    fn CertGetNameStringW(
        cert: *const CertContext,
        kind: u32,
        flags: u32,
        para: *const c_void,
        name: *mut u16,
        len: u32,
    ) -> u32;
    fn CertGetCertificateChain(
        engine: *mut c_void,
        cert: *const CertContext,
        time: *const Filetime,
        additional: *mut c_void,
        para: *const ChainPara,
        flags: u32,
        reserved: *const c_void,
        chain: *mut *const ChainContext,
    ) -> i32;
    fn CertFreeCertificateChain(chain: *const ChainContext);
    fn CryptDecodeObject(
        encoding: u32,
        kind: *const c_void,
        encoded: *const u8,
        len: u32,
        flags: u32,
        out: *mut c_void,
        out_len: *mut u32,
    ) -> i32;
    fn CertGetEnhancedKeyUsage(
        cert: *const CertContext,
        flags: u32,
        usage: *mut c_void,
        len: *mut u32,
    ) -> i32;
    fn CertGetIntendedKeyUsage(
        encoding: u32,
        info: *const CertInfo,
        usage: *mut u8,
        len: u32,
    ) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn CryptAcquireContextW(
        prov: *mut usize,
        container: *const u16,
        provider: *const u16,
        prov_type: u32,
        flags: u32,
    ) -> i32;
    fn CryptCreateHash(prov: usize, alg: u32, key: usize, flags: u32, hash: *mut usize) -> i32;
    fn CryptHashData(hash: usize, data: *const u8, len: u32, flags: u32) -> i32;
    fn CryptGetHashParam(hash: usize, param: u32, data: *mut u8, len: *mut u32, flags: u32) -> i32;
    fn CryptDestroyHash(hash: usize) -> i32;
    fn CryptReleaseContext(prov: usize, flags: u32) -> i32;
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
}

impl Drop for Cert {
    fn drop(&mut self) {
        // SAFETY: the context came from CertFindCertificateInStore and is freed once.
        unsafe { CertFreeCertificateContext(self.0) };
    }
}

pub(crate) struct Chain(pub(crate) *const ChainContext);

impl Drop for Chain {
    fn drop(&mut self) {
        // SAFETY: the chain came from CertGetCertificateChain and is freed once.
        unsafe { CertFreeCertificateChain(self.0) };
    }
}

/// A buffer the system filled, aligned for the structures it holds.
pub(crate) struct Buf {
    words: Vec<u64>,
    len: usize,
}

impl Buf {
    fn ptr<T>(&self) -> *const T {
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

fn unix_filetime(unix: i64) -> Option<Filetime> {
    let ticks = unix.checked_add(11_644_473_600)?.checked_mul(10_000_000)?;
    let ticks = u64::try_from(ticks).ok()?;
    Some(Filetime {
        low: ticks as u32,
        high: (ticks >> 32) as u32,
    })
}

pub(crate) fn name_of(cert: &Cert, flags: u32) -> String {
    // SAFETY: the first call asks for the length, the second fills a buffer of that size.
    unsafe {
        let n = CertGetNameStringW(
            cert.0,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            flags,
            null(),
            null_mut(),
            0,
        );
        let mut buf = vec![0u16; n.max(1) as usize];
        let n = CertGetNameStringW(
            cert.0,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            flags,
            null(),
            buf.as_mut_ptr(),
            buf.len() as u32,
        );
        String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)])
    }
}

fn shown(cert: &Cert) -> ShownCert {
    let info = cert.info();
    let serial: String = if info.serial.pb.is_null() {
        String::new()
    } else {
        // SAFETY: the blob points into the certificate, `cb` bytes long.
        let bytes = unsafe { std::slice::from_raw_parts(info.serial.pb, info.serial.cb as usize) };
        bytes.iter().rev().map(|b| format!("{b:02X}")).collect()
    };
    ShownCert {
        subject: name_of(cert, 0),
        issuer: name_of(cert, CERT_NAME_ISSUER_FLAG),
        serial,
        not_before: Some(filetime_unix(info.not_before)),
        not_after: Some(filetime_unix(info.not_after)),
    }
}

/// The chain of `cert`, built at `time` (now when `None`) without the network; `store` holds
/// the certificates that came with it.
pub(crate) fn build_chain(
    engine: *mut c_void,
    cert: &Cert,
    store: &Store,
    time: Option<Filetime>,
) -> Result<Chain, u32> {
    let para = ChainPara {
        size: size_of::<ChainPara>() as u32,
        requested: UsageMatch {
            kind: 0,
            usage: EnhKeyUsage {
                count: 0,
                oids: null_mut(),
            },
        },
    };
    let mut chain: *const ChainContext = null();
    let time_ptr = time.as_ref().map_or(null(), |t| t as *const Filetime);
    // SAFETY: all pointers are valid for the call; the chain is released by its guard.
    let ok = unsafe {
        CertGetCertificateChain(
            engine,
            cert.0,
            time_ptr,
            store.0,
            &para,
            CHAIN_FLAGS,
            null(),
            &mut chain,
        )
    };
    if ok == 0 || chain.is_null() {
        return Err(last_error());
    }
    Ok(Chain(chain))
}

/// The error status of [`build_chain`].
pub(crate) fn chain_status(
    engine: *mut c_void,
    cert: &Cert,
    store: &Store,
    time: Option<Filetime>,
) -> Result<u32, u32> {
    let chain = build_chain(engine, cert, store, time)?;
    // SAFETY: a chain context starts with `size` and the trust status.
    Ok(unsafe { (*chain.0).trust.error })
}

/// The extended key usages of a certificate (its extension only); `None`: not restricted. An
/// extension that cannot be read is an empty list: fit for nothing.
pub(crate) fn enhanced_usages(cert: &Cert) -> Option<Vec<String>> {
    let mut len = 0u32;
    // SAFETY: asks for the size only (a null buffer); `len` is a valid out pointer.
    let ok = unsafe {
        CertGetEnhancedKeyUsage(
            cert.0,
            CERT_FIND_EXT_ONLY_ENHKEY_USAGE_FLAG,
            null_mut(),
            &mut len,
        )
    };
    if ok == 0 {
        return (last_error() != CRYPT_E_NOT_FOUND).then(Vec::new);
    }
    if (len as usize) < size_of::<EnhKeyUsage>() {
        return Some(Vec::new());
    }
    let mut words = vec![0u64; (len as usize).div_ceil(8)];
    // SAFETY: the buffer holds `len` bytes and is aligned to 8.
    let ok = unsafe {
        CertGetEnhancedKeyUsage(
            cert.0,
            CERT_FIND_EXT_ONLY_ENHKEY_USAGE_FLAG,
            words.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if ok == 0 {
        return (last_error() != CRYPT_E_NOT_FOUND).then(Vec::new);
    }
    // SAFETY: the system wrote a CERT_ENHKEY_USAGE at the start of the buffer (checked to be large
    // enough); its pointers point into the buffer, which lives to the end of this function.
    let usage = unsafe { &*words.as_ptr().cast::<EnhKeyUsage>() };
    if usage.count == 0 || usage.oids.is_null() {
        return Some(Vec::new());
    }
    // SAFETY: the system gives `count` pointers to NUL-terminated identifiers.
    let oids = unsafe { std::slice::from_raw_parts(usage.oids, usage.count as usize) };
    Some(oids.iter().map(|&oid| cstr(oid)).collect())
}

/// Whether the certificate may sign documents: its key usage (when it has the extension) allows a
/// signature, and its extended key usages fit (see [`signs_documents`]).
pub(crate) fn fit_to_sign(cert: &Cert) -> bool {
    let mut usage = 0u8;
    // SAFETY: reads at most one byte of the key usage extension of a certificate we hold.
    let has_usage = unsafe { CertGetIntendedKeyUsage(ENCODING, cert.info(), &mut usage, 1) } != 0;
    let unfit = has_usage && usage & (0x80 | 0x40) == 0;
    !unfit && signs_documents(enhanced_usages(cert).as_deref())
}

/// The signing time attribute of the signer (a claim of the signer).
fn signing_time(info: &SignerInfo) -> Option<i64> {
    let attrs = &info.auth_attrs;
    if attrs.count == 0 || attrs.items.is_null() {
        return None;
    }
    // SAFETY: the system gives `count` attributes.
    let items = unsafe { std::slice::from_raw_parts(attrs.items, attrs.count as usize) };
    for item in items {
        if cstr(item.oid).as_bytes() != SIGNING_TIME_OID || item.count == 0 || item.values.is_null()
        {
            continue;
        }
        // SAFETY: at least one value, a blob inside the message.
        let blob = unsafe { *item.values };
        let mut time = Filetime::default();
        let mut len = size_of::<Filetime>() as u32;
        // SAFETY: decodes a time into a FILETIME of `len` bytes.
        let ok = unsafe {
            CryptDecodeObject(
                ENCODING,
                X509_CHOICE_OF_TIME as *const c_void,
                blob.pb,
                blob.cb,
                0,
                (&mut time as *mut Filetime).cast(),
                &mut len,
            )
        };
        if ok != 0 {
            return Some(filetime_unix(time));
        }
    }
    None
}

/// SHA-1 of the pieces, with the system's own provider (no hash crate is a dependency).
fn sha1(parts: &[&[u8]]) -> Option<[u8; 20]> {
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

fn broken(note: Note) -> Crypto {
    Crypto {
        integrity: Integrity::Broken,
        trust: Trust::Cannot,
        signer: None,
        signing_time: None,
        notes: vec![note],
    }
}

fn system_note(function: &str, code: u32) -> Note {
    Note::System(format!("{function}: 0x{code:08X}"))
}

/// Verifies the signature of `input` with the chain engine of the system.
pub fn verify(input: &CryptoInput) -> Crypto {
    #[cfg(test)]
    {
        verify_with(input, tests::engine())
    }
    #[cfg(not(test))]
    {
        verify_with(input, null_mut())
    }
}

/// [`verify`] with a chain engine of its own (tests build one with an exclusive root store;
/// `null` is the engine of the system).
pub(crate) fn verify_with(input: &CryptoInput, engine: *mut c_void) -> Crypto {
    let c = input.located.covered;
    let ranges: [&[u8]; 2] = [&input.bytes[..c.gap_start], &input.bytes[c.gap_end..c.end]];
    let der = &input.located.der;
    // 1. The message.
    // SAFETY: opens a message for decoding; no stream, no provider.
    let handle = unsafe {
        CryptMsgOpenToDecode(
            ENCODING,
            if input.sha1_message {
                0
            } else {
                CMSG_DETACHED_FLAG
            },
            0,
            0,
            null_mut(),
            null_mut(),
        )
    };
    if handle.is_null() {
        return Crypto::cannot(system_note("CryptMsgOpenToDecode", last_error()));
    }
    let msg = Msg(handle);
    if update(&msg, der, true).is_err() {
        return broken(Note::CmsUnreadable);
    }
    let content_hash = if input.sha1_message {
        Some(sha1(&ranges))
    } else {
        let parts = pieces(&ranges);
        if parts.is_empty() && update(&msg, &[], true).is_err() {
            return broken(Note::CmsUnreadable);
        }
        for (i, part) in parts.iter().enumerate() {
            if update(&msg, part, i + 1 == parts.len()).is_err() {
                return broken(Note::CmsUnreadable);
            }
        }
        None
    };
    // 2. Signed data with exactly one signer.
    match get_param(&msg, CMSG_TYPE_PARAM, 0) {
        Ok(b) if b.bytes().len() >= 4 && b.bytes()[..4] == CMSG_SIGNED.to_le_bytes() => {}
        _ => return broken(Note::CmsUnreadable),
    }
    match get_param(&msg, CMSG_SIGNER_COUNT_PARAM, 0) {
        Ok(b) if b.bytes().len() >= 4 => {
            let count = u32::from_le_bytes(b.bytes()[..4].try_into().unwrap_or([0; 4]));
            if count > 1 {
                return Crypto {
                    integrity: Integrity::Cannot,
                    trust: Trust::Cannot,
                    signer: None,
                    signing_time: None,
                    notes: vec![Note::MoreThanOneSigner],
                };
            }
            if count == 0 {
                return broken(Note::CmsUnreadable);
            }
        }
        _ => return broken(Note::CmsUnreadable),
    }
    let Ok(signer) = get_param(&msg, CMSG_SIGNER_INFO_PARAM, 0) else {
        return broken(Note::CmsUnreadable);
    };
    // SAFETY: the buffer holds a CMSG_SIGNER_INFO (aligned), whose pointers point into itself.
    let signer_info = unsafe { &*signer.ptr::<SignerInfo>() };
    let digest_oid = cstr(signer_info.hash_algorithm.oid);
    let (digest, mut weak) = digest_name(&digest_oid);
    let mut notes = Vec::new();
    if weak {
        notes.push(Note::WeakDigest(digest));
    } else if input.sha1_message {
        // Whatever the message itself uses, the file is bound to it by SHA-1 only.
        weak = true;
        notes.push(Note::WeakDigest("SHA-1".into()));
    }
    let claimed = signing_time(signer_info).or(input.claimed_time);
    let has_attrs = signer_info.auth_attrs.count > 0;
    // 3. The signer's certificate, from the message's own store.
    // SAFETY: a store view of the open message; closed by its guard before the message.
    let store = unsafe {
        CertOpenStore(
            CERT_STORE_PROV_MSG as *const c_void,
            ENCODING,
            0,
            0,
            msg.0 as *const c_void,
        )
    };
    if store.is_null() {
        return Crypto::cannot(system_note("CertOpenStore", last_error()));
    }
    let store = Store(store);
    let Ok(id) = get_param(&msg, CMSG_SIGNER_CERT_ID_PARAM, 0) else {
        return broken(Note::NoSignerCertificate);
    };
    // SAFETY: `id` holds a CERT_ID, which is what this find type takes.
    let found = unsafe {
        CertFindCertificateInStore(store.0, ENCODING, 0, CERT_FIND_CERT_ID, id.ptr(), null())
    };
    if found.is_null() {
        return Crypto::cannot(Note::NoSignerCertificate);
    }
    let cert = Cert(found);
    let signer_cert = shown(&cert);
    // 4. The signature (and the digest of the content).
    let para = VerifyPara {
        size: size_of::<VerifyPara>() as u32,
        prov: 0,
        signer_index: 0,
        signer_type: CMSG_VERIFY_SIGNER_CERT,
        signer: cert.0.cast(),
    };
    // SAFETY: `para` is valid for the call and `cert` outlives it.
    let ok = unsafe {
        CryptMsgControl(
            msg.0,
            0,
            CMSG_CTRL_VERIFY_SIGNATURE_EX,
            (&para as *const VerifyPara).cast(),
        )
    };
    let mut integrity = Integrity::Intact;
    if ok == 0 {
        let code = last_error();
        match code {
            CRYPT_E_HASH_VALUE => {
                integrity = Integrity::DigestMismatch;
                notes.push(Note::DigestMismatch);
            }
            // Without signed attributes the signature is over the content itself.
            NTE_BAD_SIGNATURE if !has_attrs => {
                integrity = Integrity::DigestMismatch;
                notes.push(Note::DigestMismatch);
            }
            NTE_BAD_SIGNATURE => {
                integrity = Integrity::Broken;
                notes.push(system_note("CryptMsgControl", code));
            }
            NTE_BAD_ALGID | NTE_NOT_SUPPORTED | CRYPT_E_UNKNOWN_ALGO | NTE_PROV_TYPE_NOT_DEF => {
                integrity = Integrity::Cannot;
                notes.push(Note::AlgorithmNotSupported);
            }
            _ => {
                integrity = Integrity::Broken;
                notes.push(system_note("CryptMsgControl", code));
            }
        }
    } else if let Some(hash) = content_hash {
        // adbe.pkcs7.sha1: the content of the message is the digest of the ranges.
        let message = get_param(&msg, CMSG_CONTENT_PARAM, 0);
        match (hash, message) {
            (Some(hash), Ok(content)) if content.bytes() == hash => {}
            (None, _) => {
                integrity = Integrity::Cannot;
                notes.push(system_note("CryptHashData", last_error()));
            }
            _ => {
                integrity = Integrity::DigestMismatch;
                notes.push(Note::ContentDigestMismatch);
            }
        }
    }
    if integrity == Integrity::Intact && digest_is_broken(&digest_oid) {
        // Anybody can make another file with the same digest.
        integrity = Integrity::Cannot;
    }
    if integrity != Integrity::Intact {
        return Crypto {
            integrity,
            trust: Trust::Cannot,
            signer: Some(signer_cert),
            signing_time: claimed,
            notes,
        };
    }
    // 5. The chain.
    let mut verdict = match chain_status(engine, &cert, &store, None) {
        Err(code) => {
            notes.push(system_note("CertGetCertificateChain", code));
            return Crypto {
                integrity,
                trust: Trust::Cannot,
                signer: Some(signer_cert),
                signing_time: claimed,
                notes,
            };
        }
        Ok(now) => judge_chain(now, || {
            let time = unix_filetime(claimed?)?;
            chain_status(engine, &cert, &store, Some(time)).ok()
        }),
    };
    // The certificate must be one for signing.
    if !fit_to_sign(&cert) {
        if !verdict.notes.contains(&Note::KeyUsage) {
            verdict.notes.push(Note::KeyUsage);
        }
        if matches!(
            verdict.trust,
            Trust::Trusted | Trust::Qualified | Trust::UnknownSigner
        ) {
            verdict.trust = Trust::NotTrusted;
        }
    }
    if weak && verdict.trust == Trust::Trusted {
        verdict.trust = Trust::Qualified;
    }
    notes.extend(verdict.notes);
    Crypto {
        integrity,
        trust: verdict.trust,
        signer: Some(signer_cert),
        signing_time: claimed,
        notes,
    }
}

#[cfg(test)]
#[path = "sigverify_win_tests.rs"]
pub(crate) mod tests;
