//! The signer of Windows (#110) against the verifier of #109, with keys that exist only in memory
//! (an unnamed CNG key and a self-signed certificate): no store of the system is read or written.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::time::SystemTime;

use super::*;
use crate::pdf::edit::sign::{SignSpec, Target, prepare, seal};
use crate::pdf::edit::tests::{document, saved};
use crate::sigverify::{Report, State, verify_bytes};
use crate::sigverify_win::tests::TrustedRoot;

#[link(name = "ncrypt")]
unsafe extern "system" {
    fn NCryptOpenStorageProvider(provider: *mut usize, name: *const u16, flags: u32) -> i32;
    fn NCryptCreatePersistedKey(
        provider: usize,
        key: *mut usize,
        algorithm: *const u16,
        name: *const u16,
        spec: u32,
        flags: u32,
    ) -> i32;
    fn NCryptFinalizeKey(key: usize, flags: u32) -> i32;
    fn NCryptSignHash(
        key: usize,
        padding: *const c_void,
        hash: *const u8,
        hash_len: u32,
        signature: *mut u8,
        signature_len: u32,
        written: *mut u32,
        flags: u32,
    ) -> i32;
}

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CertStrToNameW(
        encoding: u32,
        text: *const u16,
        kind: u32,
        reserved: *const c_void,
        out: *mut u8,
        len: *mut u32,
        error: *mut *const u16,
    ) -> i32;
    fn CertCreateSelfSignCertificate(
        key: usize,
        subject: *const Blob,
        flags: u32,
        key_info: *const c_void,
        algorithm: *const AlgId,
        start: *const c_void,
        end: *const c_void,
        extensions: *const c_void,
    ) -> *const CertContext;
}

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Rsa,
    Ecdsa,
}

/// A signer with a fresh key and a self-signed certificate for `CN=<name>`.
pub(crate) fn test_signer(name: &str, kind: Kind) -> WinSigner {
    let (mut provider, mut key) = (0usize, 0usize);
    let (algorithm, oid): (&str, &[u8]) = match kind {
        Kind::Rsa => ("RSA", b"1.2.840.113549.1.1.11\0"),
        Kind::Ecdsa => ("ECDSA_P256", b"1.2.840.10045.4.3.2\0"),
    };
    let provider_name = wide("Microsoft Software Key Storage Provider");
    let algorithm = wide(algorithm);
    // SAFETY: valid out pointers and NUL-terminated names; no key name, so nothing is stored.
    unsafe {
        assert_eq!(
            NCryptOpenStorageProvider(&mut provider, provider_name.as_ptr(), 0),
            0
        );
        assert_eq!(
            NCryptCreatePersistedKey(provider, &mut key, algorithm.as_ptr(), null(), 0, 0),
            0
        );
        assert_eq!(NCryptFinalizeKey(key, 0), 0);
        NCryptFreeObject(provider);
    }
    let subject = wide(&format!("CN={name}"));
    let mut len = 0u32;
    // SAFETY: the first call asks for the length, the second fills the buffer.
    let encoded = unsafe {
        assert_ne!(
            CertStrToNameW(
                ENCODING,
                subject.as_ptr(),
                3,
                null(),
                null_mut(),
                &mut len,
                null_mut()
            ),
            0
        );
        let mut buf = vec![0u8; len as usize];
        assert_ne!(
            CertStrToNameW(
                ENCODING,
                subject.as_ptr(),
                3,
                null(),
                buf.as_mut_ptr(),
                &mut len,
                null_mut()
            ),
            0
        );
        buf
    };
    let mut name_blob = encoded;
    let blob = Blob {
        cb: name_blob.len() as u32,
        pb: name_blob.as_mut_ptr(),
    };
    let signature = AlgId {
        oid: oid.as_ptr().cast_mut(),
        parameters: Blob {
            cb: 0,
            pb: null_mut(),
        },
    };
    // SAFETY: the key is finalized, the blobs live for the call.
    let cert = unsafe {
        CertCreateSelfSignCertificate(key, &blob, 2, null(), &signature, null(), null(), null())
    };
    assert!(!cert.is_null(), "no certificate: 0x{:08X}", last_error());
    let cert = Cert(cert);
    let certs = vec![der_of(cert.0)];
    WinSigner {
        cert,
        key: Key {
            handle: key,
            spec: CERT_NCRYPT_KEY_SPEC,
            free: true,
        },
        certs,
    }
}

impl WinSigner {
    /// The DER of the certificate.
    pub(crate) fn certificate(&self) -> Vec<u8> {
        der_of(self.cert.0)
    }

    /// Signs a SHA-256 (or SHA-1) digest: PKCS #1 for RSA, `r` and `s` one after the other for ECDSA.
    pub(crate) fn sign_digest(&self, digest: &[u8], kind: Kind) -> Vec<u8> {
        #[repr(C)]
        struct Pkcs1 {
            algorithm: *const u16,
        }
        let algorithm = wide(if digest.len() == 20 { "SHA1" } else { "SHA256" });
        let pkcs1 = Pkcs1 {
            algorithm: algorithm.as_ptr(),
        };
        let (padding, flags) = match kind {
            Kind::Rsa => ((&pkcs1 as *const Pkcs1).cast(), 2),
            Kind::Ecdsa => (null(), 0),
        };
        let mut out = vec![0u8; 1024];
        let mut len = 0u32;
        // SAFETY: the key lives as long as `self`, all buffers are valid for the call.
        let status = unsafe {
            NCryptSignHash(
                self.key.handle,
                padding,
                digest.as_ptr(),
                digest.len() as u32,
                out.as_mut_ptr(),
                out.len() as u32,
                &mut len,
                flags,
            )
        };
        assert_eq!(status, 0, "0x{status:08X}");
        out.truncate(len as usize);
        out
    }
}

fn spec(name: &str) -> SignSpec {
    SignSpec {
        target: Target::New {
            page: 0,
            rect: None,
        },
        name: name.into(),
        reason: "Test".into(),
        location: String::new(),
        contact: String::new(),
        time: SystemTime::now(),
        certify: None,
        look: None,
    }
}

fn signed(bytes: &[u8], signer: &WinSigner) -> Vec<u8> {
    let prepared = prepare(bytes, None, &spec("Ján Test"), signer.reserve()).unwrap();
    seal(prepared, signer).unwrap()
}

fn states(report: &Report) -> Vec<State> {
    report.signatures.iter().map(|s| s.state).collect()
}

fn check(bytes: &[u8]) -> Vec<State> {
    states(&verify_bytes(bytes, None).unwrap())
}

#[test]
fn a_signature_of_a_self_signed_key_is_intact_and_unknown() {
    for kind in [Kind::Rsa, Kind::Ecdsa] {
        let signer = test_signer("Unknown Person", kind);
        let out = signed(&saved(document(1, 0)), &signer);
        let report = verify_bytes(&out, None).unwrap();
        assert_eq!(states(&report), [State::UnknownSigner]);
        let found = &report.signatures[0];
        assert!(found.covers_whole_file);
        assert_eq!(
            found.signer.as_ref().map(|c| c.subject.as_str()),
            Some("Unknown Person")
        );
        if let Some(dir) = std::env::var_os("MMPDFEDIT_SIGN_DUMP") {
            let name = match kind {
                Kind::Rsa => "rsa.pdf",
                Kind::Ecdsa => "ecdsa.pdf",
            };
            std::fs::write(std::path::Path::new(&dir).join(name), &out).unwrap();
        }
    }
}

#[test]
fn a_trusted_signature_is_valid_and_a_changed_byte_is_noticed() {
    for kind in [Kind::Rsa, Kind::Ecdsa] {
        let signer = test_signer("Trusted Person", kind);
        let _root = TrustedRoot::new(&der_of(signer.cert.0));
        let base = saved(document(2, 0));
        let out = signed(&base, &signer);
        assert_eq!(check(&out), [State::Valid]);

        // One byte of the signed part: the version number in the header.
        let mut changed = out.clone();
        changed[7] = if changed[7] == b'7' { b'6' } else { b'7' };
        assert_eq!(check(&changed), [State::Modified]);

        let mut extended = out.clone();
        extended.extend_from_slice(b"% appended\n");
        assert_eq!(check(&extended), [State::Extended]);
    }
}

#[test]
fn a_second_signature_leaves_the_first_intact() {
    let first = test_signer("First", Kind::Rsa);
    let second = test_signer("Second", Kind::Ecdsa);
    let out = signed(&signed(&saved(document(1, 0)), &first), &second);
    let report = verify_bytes(&out, None).unwrap();
    assert_eq!(report.signatures.len(), 2);
    assert!(!report.signatures[0].covers_whole_file);
    assert!(report.signatures[1].covers_whole_file);
    // Both are intact (their roots are not trusted); neither is modified or invalid.
    for s in &report.signatures {
        assert_eq!(s.state, State::UnknownSigner, "{:?}", s.notes);
    }
}

#[test]
fn a_trusted_first_signature_becomes_extended_by_the_second() {
    let first = test_signer("First", Kind::Rsa);
    let _root = TrustedRoot::new(&der_of(first.cert.0));
    let once = signed(&saved(document(1, 0)), &first);
    let second = test_signer("Second", Kind::Rsa);
    let report = verify_bytes(&signed(&once, &second), None).unwrap();
    assert_eq!(report.signatures[0].state, State::Extended);
    assert_eq!(report.signatures[1].state, State::UnknownSigner);
}

#[test]
fn the_ess_attribute_names_the_certificate_by_its_sha256() {
    let der = signing_certificate_v2(b"certificate");
    assert_eq!(der.len(), 40);
    assert_eq!(&der[..8], [0x30, 0x26, 0x30, 0x24, 0x30, 0x22, 0x04, 0x20]);
    assert_eq!(&der[8..], &Sha256::digest(b"certificate")[..]);
}

#[test]
fn the_message_carries_the_chain_without_the_root() {
    let link = |der: &'static [u8], self_signed| Link { der, self_signed };
    let chain = [
        link(b"leaf", false),
        link(b"ca", false),
        link(b"root", true),
    ];
    assert_eq!(embedded(&chain), [&b"leaf"[..], b"ca"]);
    // A self-signed signer is its own root and must be there.
    assert_eq!(embedded(&[link(b"self", true)]), [&b"self"[..]]);
}
