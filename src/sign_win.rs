//! Signing with the certificates of Windows (#110): the certificate list of the current user's
//! *Personal* store, the private key (a smart card asks for its PIN in the system's own window) and
//! the CMS message, built by `crypt32` (`CryptMsgOpenToEncode`, detached, SHA-256). The only thing
//! added by hand is the signed attribute `signing-certificate-v2` of PAdES (`ETSI.CAdES.detached`);
//! `crypt32` adds the content type and the message digest, and no `signing-time`.
//!
//! The message carries the signer's certificate and its chain without the root (a self-signed
//! signer is its own root and is carried). Nothing of the network is used.
#![allow(dead_code)] // until the sign window uses it (#110, step 4)

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use sha2::{Digest, Sha256};

use crate::pdf::edit::sign::{SignError, Signer};
use crate::sigverify::{Trust, judge_chain};
use crate::sigverify_win::{
    AlgId, Attribute, Blob, CMSG_CONTENT_PARAM, CMSG_DETACHED_FLAG, CMSG_SIGNED, Cert, CertContext,
    CertInfo, ENCODING, Msg, Store, build_chain, chain_status, cstr, filetime_unix, fit_to_sign,
    get_param, last_error, name_of, pieces, update,
};

/// `szOID_NIST_sha256`.
const SHA256_OID: &[u8] = b"2.16.840.1.101.3.4.2.1\0";
/// `ecdsa-with-SHA256` (RFC 5758); without it crypt32 names the key algorithm.
const ECDSA_SHA256_OID: &[u8] = b"1.2.840.10045.4.3.2\0";
const EC_PUBLIC_KEY_OID: &str = "1.2.840.10045.2.1";
/// `id-aa-signingCertificateV2`.
const SIGNING_CERTIFICATE_V2_OID: &[u8] = b"1.2.840.113549.1.9.16.2.47\0";

const CERT_NAME_ISSUER_FLAG: u32 = 1;
const CERT_HASH_PROP_ID: u32 = 3;
const CERT_KEY_PROV_INFO_PROP_ID: u32 = 2;
const CERT_TRUST_IS_SELF_SIGNED: u32 = 0x8;
const CRYPT_ACQUIRE_WINDOW_HANDLE_FLAG: u32 = 0x80;
const CRYPT_ACQUIRE_PREFER_NCRYPT_KEY_FLAG: u32 = 0x0002_0000;
const CERT_NCRYPT_KEY_SPEC: u32 = 0xFFFF_FFFF;
/// The room of the CMS apart from the certificates: the signature (RSA 8192 is 1 KB), the
/// attributes and the envelope.
const CMS_ROOM: usize = 1024 + 2048;

/// Error codes that mean "the user said no".
const CANCELLED: [u32; 4] = [
    0x8010_006E, // SCARD_W_CANCELLED_BY_USER
    0x8009_0036, // NTE_USER_CANCELLED
    0x8007_04C7, // HRESULT_FROM_WIN32(ERROR_CANCELLED)
    1223,        // ERROR_CANCELLED
];

#[repr(C)]
struct SignerEncodeInfo {
    size: u32,
    cert_info: *const CertInfo,
    key: usize,
    key_spec: u32,
    hash_algorithm: AlgId,
    hash_aux: *const c_void,
    auth_count: u32,
    auth: *const Attribute,
    unauth_count: u32,
    unauth: *const Attribute,
    // The fields of `CMSG_SIGNER_ENCODE_INFO_HAS_CMS_FIELDS`.
    signer_id: CertId,
    hash_encryption_algorithm: AlgId,
    hash_encryption_aux: *const c_void,
}

/// `CERT_ID`; all zero: the signer is named by issuer and serial number of its certificate.
#[repr(C)]
struct CertId {
    choice: u32,
    value: [usize; 4],
}

#[repr(C)]
struct SignedEncodeInfo {
    size: u32,
    signer_count: u32,
    signers: *const SignerEncodeInfo,
    cert_count: u32,
    certs: *const Blob,
    crl_count: u32,
    crls: *const Blob,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<SignerEncodeInfo>() == 168);
    assert!(size_of::<SignedEncodeInfo>() == 48);
};

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CertOpenSystemStoreW(prov: usize, name: *const u16) -> *mut c_void;
    fn CertEnumCertificatesInStore(
        store: *mut c_void,
        previous: *const CertContext,
    ) -> *const CertContext;
    fn CertDuplicateCertificateContext(cert: *const CertContext) -> *const CertContext;
    fn CertGetCertificateContextProperty(
        cert: *const CertContext,
        id: u32,
        data: *mut c_void,
        len: *mut u32,
    ) -> i32;
    fn CryptAcquireCertificatePrivateKey(
        cert: *const CertContext,
        flags: u32,
        parameters: *const c_void,
        key: *mut usize,
        key_spec: *mut u32,
        free: *mut i32,
    ) -> i32;
    fn CryptMsgOpenToEncode(
        encoding: u32,
        flags: u32,
        msg_type: u32,
        encode_info: *const c_void,
        inner_oid: *const u8,
        stream: *const c_void,
    ) -> *mut c_void;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn CryptReleaseContext(prov: usize, flags: u32) -> i32;
}

#[link(name = "ncrypt")]
unsafe extern "system" {
    fn NCryptFreeObject(object: usize) -> i32;
    fn NCryptSetProperty(
        object: usize,
        property: *const u16,
        input: *const u8,
        len: u32,
        flags: u32,
    ) -> i32;
}

/// A certificate the user can sign with, as the window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertEntry {
    /// SHA-1 of the certificate: how the choice is remembered.
    pub thumbprint: Vec<u8>,
    pub subject: String,
    pub issuer: String,
    /// Unix seconds.
    pub not_before: i64,
    pub not_after: i64,
    pub smart_card: bool,
    /// Windows trusts the chain (as far as it can see without the network).
    pub trusted: bool,
    /// Its key usage lets it sign documents.
    pub fits: bool,
}

impl CertEntry {
    /// Whether it may be chosen at `now`.
    pub fn usable(&self, now: i64) -> bool {
        self.fits && self.not_before <= now && now <= self.not_after
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn failed(function: &str, code: u32) -> SignError {
    if CANCELLED.contains(&code) {
        SignError::Cancelled
    } else {
        SignError::Signer(format!("{function}: 0x{code:08X}"))
    }
}

fn personal_store() -> Result<Store, SignError> {
    let name = wide("MY");
    // SAFETY: a NUL-terminated store name; the handle is closed by the guard.
    let store = unsafe { CertOpenSystemStoreW(0, name.as_ptr()) };
    if store.is_null() {
        return Err(failed("CertOpenSystemStoreW", last_error()));
    }
    Ok(Store(store))
}

fn property(cert: &Cert, id: u32) -> Option<Vec<u64>> {
    let mut len = 0u32;
    // SAFETY: asks for the size only.
    let ok = unsafe { CertGetCertificateContextProperty(cert.0, id, null_mut(), &mut len) };
    if ok == 0 {
        return None;
    }
    let mut words = vec![0u64; (len as usize).div_ceil(8).max(1)];
    // SAFETY: the buffer holds `len` bytes, aligned to 8.
    let ok = unsafe {
        CertGetCertificateContextProperty(cert.0, id, words.as_mut_ptr().cast(), &mut len)
    };
    (ok != 0).then_some(words)
}

fn thumbprint(cert: &Cert) -> Option<Vec<u8>> {
    let words = property(cert, CERT_HASH_PROP_ID)?;
    Some(
        words
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .take(20)
            .collect(),
    )
}

/// Whether the key lives on a smart card (by the name of its provider).
fn on_smart_card(cert: &Cert) -> bool {
    #[repr(C)]
    struct KeyProvInfo {
        container: *const u16,
        provider: *const u16,
    }
    let Some(words) = property(cert, CERT_KEY_PROV_INFO_PROP_ID) else {
        return false;
    };
    // SAFETY: the property is a CRYPT_KEY_PROV_INFO whose strings point into the buffer.
    let info = unsafe { &*words.as_ptr().cast::<KeyProvInfo>() };
    if info.provider.is_null() {
        return false;
    }
    let mut len = 0;
    // SAFETY: a NUL-terminated string inside the buffer.
    while unsafe { *info.provider.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` characters before the NUL.
    let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(info.provider, len) });
    name.to_lowercase().contains("smart card")
}

fn entry(cert: &Cert, store: &Store) -> Option<CertEntry> {
    let info = cert.info();
    let trusted = chain_status(null_mut(), cert, store, None)
        .is_ok_and(|s| judge_chain(s, || None).trust == Trust::Trusted);
    Some(CertEntry {
        thumbprint: thumbprint(cert)?,
        subject: name_of(cert, 0),
        issuer: name_of(cert, CERT_NAME_ISSUER_FLAG),
        not_before: filetime_unix(info.not_before),
        not_after: filetime_unix(info.not_after),
        smart_card: on_smart_card(cert),
        trusted,
        fits: fit_to_sign(cert),
    })
}

/// Runs `f` for every certificate of the store that has a private key.
fn each_with_key(store: &Store, mut f: impl FnMut(&Cert)) {
    let mut previous: *const CertContext = null();
    loop {
        // SAFETY: the system frees `previous` and hands out the next context or null.
        previous = unsafe { CertEnumCertificatesInStore(store.0, previous) };
        if previous.is_null() {
            break;
        }
        // A reference of our own, released by its guard; the enumeration keeps the other.
        // SAFETY: a valid context.
        let cert = Cert(unsafe { CertDuplicateCertificateContext(previous) });
        if property(&cert, CERT_KEY_PROV_INFO_PROP_ID).is_some() {
            f(&cert);
        }
    }
}

/// The certificates of the current user that have a private key, by subject.
pub fn certificates() -> Result<Vec<CertEntry>, SignError> {
    let store = personal_store()?;
    let mut list = Vec::new();
    each_with_key(&store, |cert| list.extend(entry(cert, &store)));
    list.sort_by_cached_key(|e| (e.subject.to_lowercase(), e.not_after));
    Ok(list)
}

/// What one certificate of a chain is, for [`embedded`].
struct Link<'a> {
    der: &'a [u8],
    self_signed: bool,
}

/// The certificates that go into the message: the signer and its chain without the root.
fn embedded<'a>(chain: &[Link<'a>]) -> Vec<&'a [u8]> {
    chain
        .iter()
        .enumerate()
        .filter(|(i, link)| *i == 0 || !link.self_signed)
        .map(|(_, link)| link.der)
        .collect()
}

fn der_of(cert: *const CertContext) -> Vec<u8> {
    // SAFETY: a certificate context holds `encoded_len` bytes of DER.
    unsafe { std::slice::from_raw_parts((*cert).encoded, (*cert).encoded_len as usize).to_vec() }
}

/// The signer certificate and its chain (without the root) as DER.
fn chain_of(cert: &Cert, store: &Store) -> Vec<Vec<u8>> {
    let only_signer = vec![der_of(cert.0)];
    let Ok(chain) = build_chain(null_mut(), cert, store, None) else {
        return only_signer;
    };
    // SAFETY: the structures of the chain live until its guard frees it; the counts bound the
    // arrays.
    let all: Vec<(Vec<u8>, bool)> = unsafe {
        let context = &*chain.0;
        if context.count == 0 {
            return only_signer;
        }
        let first = &**context.chains;
        std::slice::from_raw_parts(first.elements, first.count as usize)
            .iter()
            .map(|&e| {
                let e = &*e;
                (
                    der_of(e.cert),
                    e.trust.info & CERT_TRUST_IS_SELF_SIGNED != 0,
                )
            })
            .collect()
    };
    let links: Vec<Link> = all
        .iter()
        .map(|(der, self_signed)| Link {
            der,
            self_signed: *self_signed,
        })
        .collect();
    let ders: Vec<Vec<u8>> = embedded(&links).iter().map(|d| d.to_vec()).collect();
    if ders.is_empty() { only_signer } else { ders }
}

/// The DER of `SigningCertificateV2` for one certificate: `SEQUENCE { SEQUENCE { SEQUENCE {
/// OCTET STRING sha256(cert) } } }` (the hash algorithm is SHA-256, the default, and omitted).
fn signing_certificate_v2(cert_der: &[u8]) -> Vec<u8> {
    let mut out = vec![0x30, 0x26, 0x30, 0x24, 0x30, 0x22, 0x04, 0x20];
    out.extend_from_slice(&Sha256::digest(cert_der));
    out
}

/// The key of a certificate, released when the signer goes.
struct Key {
    handle: usize,
    spec: u32,
    free: bool,
}

impl Drop for Key {
    fn drop(&mut self) {
        if !self.free {
            return;
        }
        // SAFETY: the handle came from CryptAcquireCertificatePrivateKey (or the test key) and
        // the flag says it is ours to release.
        unsafe {
            if self.spec == CERT_NCRYPT_KEY_SPEC {
                NCryptFreeObject(self.handle);
            } else {
                CryptReleaseContext(self.handle, 0);
            }
        }
    }
}

/// A certificate with its key, ready to sign.
pub struct WinSigner {
    cert: Cert,
    key: Key,
    certs: Vec<Vec<u8>>,
}

impl WinSigner {
    /// The signer for the certificate of the *Personal* store with this thumbprint. `window` is
    /// the window a PIN prompt belongs to (0: none).
    pub fn from_store(thumb: &[u8], window: isize) -> Result<Self, SignError> {
        let store = personal_store()?;
        let mut found = None;
        each_with_key(&store, |cert| {
            if found.is_none() && thumbprint(cert).as_deref() == Some(thumb) {
                // SAFETY: a valid context.
                found = Some(Cert(unsafe { CertDuplicateCertificateContext(cert.0) }));
            }
        });
        let cert = found.ok_or_else(|| SignError::Signer("no such certificate".into()))?;
        let key = acquire(&cert, window)?;
        let certs = chain_of(&cert, &store);
        Ok(Self { cert, key, certs })
    }
}

fn acquire(cert: &Cert, window: isize) -> Result<Key, SignError> {
    let mut flags = CRYPT_ACQUIRE_PREFER_NCRYPT_KEY_FLAG;
    let mut parameters: *const c_void = null();
    if window != 0 {
        flags |= CRYPT_ACQUIRE_WINDOW_HANDLE_FLAG;
        parameters = (&window as *const isize).cast();
    }
    let (mut handle, mut spec, mut free) = (0usize, 0u32, 0i32);
    // SAFETY: valid out pointers; `parameters` points to the window handle for the call.
    let ok = unsafe {
        CryptAcquireCertificatePrivateKey(
            cert.0,
            flags,
            parameters,
            &mut handle,
            &mut spec,
            &mut free,
        )
    };
    if ok == 0 {
        return Err(failed("CryptAcquireCertificatePrivateKey", last_error()));
    }
    let key = Key {
        handle,
        spec,
        free: free != 0,
    };
    if spec == CERT_NCRYPT_KEY_SPEC && window != 0 {
        let property = wide("HWND Handle");
        let bytes = window.to_ne_bytes();
        // SAFETY: the property takes the bytes of a window handle. A provider that does not know
        // it refuses, which only means its prompt has no owner window.
        unsafe {
            NCryptSetProperty(
                key.handle,
                property.as_ptr(),
                bytes.as_ptr(),
                bytes.len() as u32,
                0,
            );
        }
    }
    Ok(key)
}

impl Signer for WinSigner {
    fn reserve(&self) -> usize {
        let certs: usize = self.certs.iter().map(Vec::len).sum();
        (certs + CMS_ROOM).div_ceil(1024) * 1024
    }

    fn sign(&self, ranges: [&[u8]; 2]) -> Result<Vec<u8>, SignError> {
        let info = self.cert.info();
        let mut ess = signing_certificate_v2(&der_of(self.cert.0));
        let mut value = Blob {
            cb: ess.len() as u32,
            pb: ess.as_mut_ptr(),
        };
        let attribute = Attribute {
            oid: SIGNING_CERTIFICATE_V2_OID.as_ptr().cast_mut(),
            count: 1,
            values: &mut value,
        };
        let no_parameters = || Blob {
            cb: 0,
            pb: null_mut(),
        };
        let ecdsa = cstr(info.public_key_algorithm.oid) == EC_PUBLIC_KEY_OID;
        let signer = SignerEncodeInfo {
            size: size_of::<SignerEncodeInfo>() as u32,
            cert_info: info,
            key: self.key.handle,
            key_spec: self.key.spec,
            hash_algorithm: AlgId {
                oid: SHA256_OID.as_ptr().cast_mut(),
                parameters: no_parameters(),
            },
            hash_aux: null(),
            auth_count: 1,
            auth: &attribute,
            unauth_count: 0,
            unauth: null(),
            signer_id: CertId {
                choice: 0,
                value: [0; 4],
            },
            hash_encryption_algorithm: AlgId {
                oid: if ecdsa {
                    ECDSA_SHA256_OID.as_ptr().cast_mut()
                } else {
                    null_mut()
                },
                parameters: no_parameters(),
            },
            hash_encryption_aux: null(),
        };
        let mut ders = self.certs.clone();
        let certs: Vec<Blob> = ders
            .iter_mut()
            .map(|d| Blob {
                cb: d.len() as u32,
                pb: d.as_mut_ptr(),
            })
            .collect();
        let message = SignedEncodeInfo {
            size: size_of::<SignedEncodeInfo>() as u32,
            signer_count: 1,
            signers: &signer,
            cert_count: certs.len() as u32,
            certs: certs.as_ptr(),
            crl_count: 0,
            crls: null(),
        };
        // SAFETY: every pointer in `message` stays valid until the message is closed (all the
        // owners above outlive `msg`, which is dropped at the end of this function).
        let handle = unsafe {
            CryptMsgOpenToEncode(
                ENCODING,
                CMSG_DETACHED_FLAG,
                CMSG_SIGNED,
                (&message as *const SignedEncodeInfo).cast(),
                null(),
                null(),
            )
        };
        if handle.is_null() {
            return Err(failed("CryptMsgOpenToEncode", last_error()));
        }
        let msg = Msg(handle);
        let parts = pieces(&ranges);
        for (i, part) in parts.iter().enumerate() {
            // The signature is made with the last piece: a PIN prompt comes up here.
            update(&msg, part, i + 1 == parts.len()).map_err(|c| failed("CryptMsgUpdate", c))?;
        }
        if parts.is_empty() {
            update(&msg, &[], true).map_err(|c| failed("CryptMsgUpdate", c))?;
        }
        let out =
            get_param(&msg, CMSG_CONTENT_PARAM, 0).map_err(|c| failed("CryptMsgGetParam", c))?;
        Ok(out.bytes().to_vec())
    }
}

#[cfg(test)]
#[path = "sign_win_tests.rs"]
pub(crate) mod tests;
