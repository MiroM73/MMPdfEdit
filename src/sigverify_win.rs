//! Verification of a CMS signature with the Windows CryptoAPI (#109, declared in `crypt32`).
//!
//! How a signature is checked (1. to 3. are in `cms_win`, shared with time stamps):
//! 1. `CryptMsgOpenToDecode` / `CryptMsgUpdate` read the blob. For a detached signature
//!    (`adbe.pkcs7.detached`, `ETSI.CAdES.detached`) the message is opened with
//!    `CMSG_DETACHED_FLAG` and the two signed ranges are fed to it as the content; `adbe.pkcs7.sha1`
//!    is an attached message whose content must be the SHA-1 of the ranges.
//! 2. Exactly one signer is accepted. Its certificate is found in the message's own store by the
//!    certificate id (issuer and serial number, or key identifier), so a signer identified by
//!    its key identifier works as well; `CryptVerifyDetachedMessageSignature` was not used because
//!    it knows only issuer and serial number.
//! 3. `CMSG_CTRL_VERIFY_SIGNATURE_EX` checks the signature (and the digest of the content).
//! 4. The signed attributes, now known to be the signer's, are read (`sigattrs`, #173): the content
//!    type and the digest must be there once, and the signing certificate attribute must name
//!    the certificate of step 3. (The identifier of the signer is not signed, so without
//!    this check the certificate could be exchanged for another one with the same key.)
//! 5. A time stamp of the signature (an attribute that is not signed) is checked by `timestamp_win`. It
//!    can prove when the signature existed, which counts when the certificate has expired since (the
//!    result is "with reservations" all the same, see `sigchain`).
//! 6. `CertGetCertificateChain` builds the chain from the message's store. **The network is not
//!    used:** the revocation check is the cache-only one, URL retrieval is cache-only, and the
//!    automatic update of the root list is off, so opening a document never contacts a server.
//!
//! Failures map to the state in the safe direction: what cannot be read is *invalid*, what the
//! system cannot decide is *cannot verify*, and what cannot be trusted is never *valid*.

use std::ffi::{CStr, c_void};
use std::ptr::{null, null_mut};

use crate::cms_win::{Fault, Message, attributes, signature_error, signing_time, system_note};
use crate::crypt32::*;
use crate::sigattrs::{Binding, ID_DATA, message_fault};
use crate::sigchain::judge_chain;
use crate::sigverify::{
    CertInfo as ShownCert, Crypto, CryptoInput, Integrity, Note, Trust, digest_is_broken,
    digest_name, signs_documents,
};
use crate::timestamp::{TimeStamp, brief, claimed_too_late};
use crate::timestamp_win;

// A system error code that means something here.
const CRYPT_E_NOT_FOUND: u32 = 0x8009_2004;
const CERT_FIND_EXT_ONLY_ENHKEY_USAGE_FLAG: u32 = 0x2;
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

pub(crate) fn shown(cert: &Cert) -> ShownCert {
    let info = cert.info();
    let serial: String = if info.serial.pb.is_null() {
        String::new()
    } else {
        // SAFETY: the blob points into the certificate, `cb` bytes long.
        let bytes = unsafe { std::slice::from_raw_parts(info.serial.pb, info.serial.cb as usize) };
        bytes
            .iter()
            .rev()
            .take(256)
            .map(|b| format!("{b:02X}"))
            .collect()
    };
    ShownCert {
        subject: brief(&name_of(cert, 0)),
        issuer: brief(&name_of(cert, CERT_NAME_ISSUER_FLAG)),
        serial: brief(&serial),
        not_before: Some(filetime_unix(info.not_before)),
        not_after: Some(filetime_unix(info.not_after)),
    }
}

/// The chain of `cert`, built at `time` (now when `None`) without the network; `store` holds
/// the certificates that came with it. `usage`: the extended key usage the whole chain must allow.
pub(crate) fn build_chain(
    engine: *mut c_void,
    cert: &Cert,
    store: &Store,
    time: Option<Filetime>,
    usage: Option<&CStr>,
) -> Result<Chain, u32> {
    let mut oid = usage.map_or(null_mut(), |u| u.as_ptr().cast::<u8>().cast_mut());
    let para = ChainPara {
        size: size_of::<ChainPara>() as u32,
        requested: UsageMatch {
            kind: 0,
            usage: EnhKeyUsage {
                count: u32::from(usage.is_some()),
                oids: if usage.is_some() {
                    &mut oid
                } else {
                    null_mut()
                },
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
    build_chain(engine, cert, store, time, None).map(|c| c.error())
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
    key_signs(cert) && signs_documents(enhanced_usages(cert).as_deref())
}

/// Whether the key usage, when the certificate has the extension, allows a signature.
pub(crate) fn key_signs(cert: &Cert) -> bool {
    let mut usage = 0u8;
    // SAFETY: reads at most one byte of the key usage extension of a certificate we hold.
    let has_usage = unsafe { CertGetIntendedKeyUsage(ENCODING, cert.info(), &mut usage, 1) } != 0;
    !has_usage || usage & (0x80 | 0x40) != 0
}

/// The chain engine: that of the system (null). Tests build one with an exclusive root store.
pub(crate) fn chain_engine() -> *mut c_void {
    #[cfg(test)]
    {
        tests::engine()
    }
    #[cfg(not(test))]
    {
        null_mut()
    }
}

/// Verifies the signature of `input`.
pub fn verify(input: &CryptoInput) -> Crypto {
    check(input, chain_engine()).unwrap_or_else(Crypto::from)
}

fn check(input: &CryptoInput, engine: *mut c_void) -> Result<Crypto, Fault> {
    let ranges = input.ranges();
    // 1. and 2. The message and its only signer.
    let content_hash = input.sha1_message.then(|| sha1(&ranges));
    let message = Message::open(
        &input.located.der,
        (!input.sha1_message).then_some(&ranges[..]),
    )?;
    let info = message.info();
    let digest_oid = cstr(info.hash_algorithm.oid);
    let (digest, weak) = digest_name(&digest_oid);
    let mut notes = Vec::new();
    // At best "intact, with reservations".
    let mut reserved = weak || input.sha1_message;
    if weak {
        notes.push(Note::WeakDigest(digest));
    } else if input.sha1_message {
        // Whatever the message itself uses, the file is bound to it by SHA-1 only.
        notes.push(Note::WeakDigest("SHA-1".into()));
    }
    let claimed = signing_time(info).or(input.claimed_time);
    let attrs = attributes(&info.auth_attrs);
    // 3. The certificate, the signature and the digest of the content.
    let (cert, answer) = message.verify(&attrs)?;
    let mut integrity = Integrity::Intact;
    if let Err(code) = answer {
        let (found, note) = signature_error(code, attrs.is_empty());
        integrity = found;
        notes.push(note);
    } else if let Some(hash) = content_hash {
        // adbe.pkcs7.sha1: the content of the message is the digest of the ranges.
        match (hash, message.content()) {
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
    // 4. The signed attributes: from here on they are the signer's.
    if let (Integrity::Intact, Ok(binding)) = (integrity, answer) {
        if let Some(note) = message_fault(&attrs, &message.content_type(), ID_DATA) {
            integrity = Integrity::Broken;
            notes.push(note);
        }
        match binding {
            Binding::Named(faults) => {
                reserved |= faults.issuer_serial || faults.rest;
                notes.extend(faults.notes());
            }
            Binding::Another => {
                integrity = Integrity::Broken;
                notes.push(Note::AnotherCertificate);
            }
            // It could be an exchanged one.
            Binding::UnknownHash(name) => {
                if integrity == Integrity::Intact {
                    integrity = Integrity::Cannot;
                }
                notes.push(Note::SigningCertificateNotChecked(name));
            }
            // PAdES demands the attribute (ETSI EN 319 142-1, 6.3). For `adbe.*` ISO 32000 does
            // not, and many ordinary files are without it: nothing is said there.
            Binding::Missing if input.sub_filter == "ETSI.CAdES.detached" => {
                reserved = true;
                notes.push(Note::NoSigningCertificate);
            }
            Binding::Missing => {}
        }
    }
    if integrity == Integrity::Intact && digest_is_broken(&digest_oid) {
        // Anybody can make another file with the same digest.
        integrity = Integrity::Cannot;
    }
    let mut result = Crypto {
        integrity,
        trust: Trust::Cannot,
        signer: Some(shown(&cert)),
        signing_time: claimed,
        stamp: None,
        notes,
    };
    if integrity != Integrity::Intact {
        return Ok(result);
    }
    // 5. The time stamp of the signature: it can only help.
    result.stamp = timestamp_win::of_signature(info);
    let proof = result.stamp.as_ref().and_then(TimeStamp::proof);
    if let (Some((_, latest)), Some(claimed)) = (proof, claimed)
        && claimed_too_late(claimed, latest)
    {
        result.notes.push(Note::ClaimedAfterStamp);
    }
    // 6. The chain.
    let now = crate::timestamp::now();
    let at = |time: i64| {
        // (A time to come would excuse a certificate that is not valid yet.)
        let time = unix_filetime(time).filter(|_| time <= now)?;
        chain_status(engine, &cert, &message.store, Some(time)).ok()
    };
    let mut verdict = match chain_status(engine, &cert, &message.store, None) {
        Err(code) => {
            let note = system_note("CertGetCertificateChain", code);
            result.notes.push(note);
            return Ok(result);
        }
        Ok(now) => judge_chain(
            now,
            // (The signature is there at the latest then.)
            || proof.and_then(|(time, latest)| Some((time, at(latest)?))),
            || at(claimed?),
        ),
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
    if reserved && verdict.trust == Trust::Trusted {
        verdict.trust = Trust::Qualified;
    }
    result.notes.extend(verdict.notes);
    result.trust = verdict.trust;
    Ok(result)
}

#[cfg(test)]
#[path = "sigverify_win_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "sigverify_attr_tests.rs"]
mod attr_tests;
