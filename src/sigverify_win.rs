//! Verification of a CMS signature with the Windows CryptoAPI (#109, declared in `crypt32`).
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
//! 4. The signed attributes, now known to be the signer's, are read (`sigattrs`, #173): the content
//!    type and the digest must be there once, and the signing certificate attribute must name
//!    the certificate of step 3. (The identifier of the signer is not signed, so without
//!    this check the certificate could be exchanged for another one with the same key.)
//! 5. `CertGetCertificateChain` builds the chain from the message's store. **The network is not
//!    used:** the revocation check is the cache-only one, URL retrieval is cache-only, and the
//!    automatic update of the root list is off, so opening a document never contacts a server.
//!
//! Failures map to the state in the safe direction: what cannot be read is *invalid*, what the
//! system cannot decide is *cannot verify*, and what cannot be trusted is never *valid*.

use std::ffi::{CStr, c_void};
use std::ptr::{null, null_mut};

use crate::crypt32::*;
use crate::sigattrs::{self, Attr, Binding, Certificate};
use crate::sigverify::{
    CertInfo as ShownCert, Crypto, CryptoInput, Integrity, Note, Trust, digest_is_broken,
    digest_name, judge_chain, signs_documents,
};

// System error codes that mean something here.
const CRYPT_E_HASH_VALUE: u32 = 0x8009_1007;
const NTE_BAD_SIGNATURE: u32 = 0x8009_0006;
const NTE_BAD_ALGID: u32 = 0x8009_0008;
const NTE_NOT_SUPPORTED: u32 = 0x8009_0029;
const CRYPT_E_UNKNOWN_ALGO: u32 = 0x8009_1002;
const NTE_PROV_TYPE_NOT_DEF: u32 = 0x8009_0017;
const CRYPT_E_NOT_FOUND: u32 = 0x8009_2004;
const CERT_FIND_EXT_ONLY_ENHKEY_USAGE_FLAG: u32 = 0x2;
/// More attributes (or values of them) than this are not looked at: real signatures have about ten,
/// and the time the system takes grows with their square (100,000 of them: a minute and a half).
const MAX_ATTRIBUTES: usize = 256;
/// More digest algorithms than this are not looked at (one signer has one): the whole file is hashed
/// for each.
const MAX_ALGORITHMS: usize = 8;
/// More certificates than this with the identifier of the signer are not tried.
const MAX_SIGNER_CERTS: usize = 8;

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

/// Whether the signer has more attributes, signed or not, or more values in them than
/// [`MAX_ATTRIBUTES`].
fn too_many_attributes(info: &SignerInfo) -> bool {
    let mut total = 0usize;
    for attrs in [&info.auth_attrs, &info.unauth_attrs] {
        total = total.saturating_add(attrs.count as usize);
        if total > MAX_ATTRIBUTES {
            return true;
        }
        if attrs.count == 0 || attrs.items.is_null() {
            continue;
        }
        // SAFETY: the system gives `count` attributes, which live as long as the signer info.
        let items = unsafe { std::slice::from_raw_parts(attrs.items, attrs.count as usize) };
        for item in items {
            total = total.saturating_add((item.count as usize).saturating_sub(1));
        }
    }
    total > MAX_ATTRIBUTES
}

/// The signed attributes of the signer.
fn signed_attributes(info: &SignerInfo) -> Vec<Attr<'_>> {
    let attrs = &info.auth_attrs;
    if attrs.count == 0 || attrs.items.is_null() {
        return Vec::new();
    }
    // SAFETY: the system gives `count` attributes, which live as long as the signer info.
    let items = unsafe { std::slice::from_raw_parts(attrs.items, attrs.count as usize) };
    items
        .iter()
        .map(|item| Attr {
            oid: cstr(item.oid),
            values: if item.count == 0 || item.values.is_null() {
                Vec::new()
            } else {
                // SAFETY: `count` blobs beside the attribute.
                unsafe { std::slice::from_raw_parts(item.values, item.count as usize) }
                    .iter()
                    .map(|blob| {
                        if blob.pb.is_null() {
                            return &[][..];
                        }
                        // SAFETY: the blob points to `cb` bytes beside the attribute.
                        unsafe { std::slice::from_raw_parts(blob.pb, blob.cb as usize) }
                    })
                    .collect()
            },
        })
        .collect()
}

/// The certificates of the message with the identifier of the signer (`id` holds a `CERT_ID`).
/// There can be several: the same issuer and serial number, or one key in two certificates.
fn signer_certificates(store: &Store, id: &Buf) -> Vec<Cert> {
    let mut out = Vec::new();
    let mut previous: *const CertContext = null();
    loop {
        // SAFETY: `id` holds a CERT_ID, which is what this find type takes; the system frees
        // `previous` and hands out the next context or null.
        previous = unsafe {
            CertFindCertificateInStore(store.0, ENCODING, 0, CERT_FIND_CERT_ID, id.ptr(), previous)
        };
        if previous.is_null() {
            return out;
        }
        if out.len() == MAX_SIGNER_CERTS {
            drop(Cert(previous));
            return out;
        }
        // SAFETY: a valid context; the reference of our own is released by its guard.
        out.push(Cert(unsafe { CertDuplicateCertificateContext(previous) }));
    }
}

fn open_message(flags: u32) -> Result<Msg, u32> {
    // SAFETY: opens a message for decoding; no stream, no provider.
    let handle = unsafe { CryptMsgOpenToDecode(ENCODING, flags, 0, 0, null_mut(), null_mut()) };
    if handle.is_null() {
        Err(last_error())
    } else {
        Ok(Msg(handle))
    }
}

/// Whether a detached message is one: nothing is inside (ISO 32000-2, 12.8.3.3.1). The system does
/// not mind, it hashes what is inside **and then** the content it is given. A signature over a long
/// text would so be right for a file that is only the end of it, the rest being put inside.
fn holds_no_content(der: &[u8]) -> bool {
    let Ok(msg) = open_message(0) else {
        return false;
    };
    if update(&msg, der, true).is_err() {
        return false;
    }
    let content = get_param(&msg, CMSG_CONTENT_PARAM, 0);
    content.is_ok_and(|c| c.bytes().is_empty())
}

/// Checks the signature of the only signer with the key of `cert`, and the digest of the content.
fn check_signature(msg: &Msg, cert: &Cert) -> Result<(), u32> {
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
    if ok == 0 { Err(last_error()) } else { Ok(()) }
}

/// The certificate the signature is right with, and what the signed attributes say of it. When it
/// is right with several (one key in two certificates), the one the attributes name is taken.
/// None fits: the first one with its error. `check` is asked once per public key: the same key
/// gives the same answer, and it is the slow part.
fn verified_with(
    certs: Vec<Cert>,
    attrs: &[Attr],
    mut check: impl FnMut(&Cert) -> Result<(), u32>,
) -> Option<(Cert, Result<Binding, u32>)> {
    let mut best: Option<(Cert, Result<Binding, u32>)> = None;
    let mut asked: Vec<(Vec<u8>, Result<(), u32>)> = Vec::new();
    for cert in certs {
        // (A certificate that cannot be read here stands for itself.)
        let key = sigattrs::public_key(cert.der()).unwrap_or(cert.der());
        let known = asked.iter().find(|(k, _)| k == key).map(|(_, a)| *a);
        let right = known.unwrap_or_else(|| {
            let answer = check(&cert);
            asked.push((key.to_vec(), answer));
            answer
        });
        let answer = right.map(|()| {
            let der = cert.der();
            let sha1 = sha1(&[der]);
            sigattrs::signing_certificate(attrs, &Certificate { der, sha1 })
        });
        let another = answer == Ok(Binding::Another);
        if answer.is_ok() && !another {
            return Some((cert, answer));
        }
        if best.is_none() || (another && matches!(best, Some((_, Err(_))))) {
            best = Some((cert, answer));
        }
    }
    best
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
    match sigattrs::digest_algorithms(der, MAX_ALGORITHMS) {
        None => return broken(Note::CmsUnreadable),
        Some(count) if count > MAX_ALGORITHMS => return Crypto::cannot(Note::TooLarge),
        Some(_) => {}
    }
    let msg = match open_message(if input.sha1_message {
        0
    } else {
        CMSG_DETACHED_FLAG
    }) {
        Ok(msg) => msg,
        Err(code) => return Crypto::cannot(system_note("CryptMsgOpenToDecode", code)),
    };
    if update(&msg, der, true).is_err() {
        return broken(Note::CmsUnreadable);
    }
    if !input.sha1_message && !holds_no_content(der) {
        return broken(Note::ContentInside);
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
    if too_many_attributes(signer_info) {
        return Crypto::cannot(Note::TooLarge);
    }
    let digest_oid = cstr(signer_info.hash_algorithm.oid);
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
    let claimed = signing_time(signer_info).or(input.claimed_time);
    let attrs = signed_attributes(signer_info);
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
    // 4. The signature (and the digest of the content).
    let certs = signer_certificates(&store, &id);
    let Some((cert, answer)) = verified_with(certs, &attrs, |cert| check_signature(&msg, cert))
    else {
        return Crypto::cannot(Note::NoSignerCertificate);
    };
    let signer_cert = shown(&cert);
    let mut integrity = Integrity::Intact;
    if let Err(code) = answer {
        match code {
            CRYPT_E_HASH_VALUE => {
                integrity = Integrity::DigestMismatch;
                notes.push(Note::DigestMismatch);
            }
            // Without signed attributes the signature is over the content itself.
            NTE_BAD_SIGNATURE if attrs.is_empty() => {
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
    // 5. The signed attributes: from here on they are the signer's.
    if let (Integrity::Intact, Ok(binding)) = (integrity, answer) {
        let content_type = get_param(&msg, CMSG_INNER_CONTENT_TYPE_PARAM, 0)
            .ok()
            .and_then(|b| {
                Some(
                    CStr::from_bytes_until_nul(b.bytes())
                        .ok()?
                        .to_str()
                        .ok()?
                        .to_owned(),
                )
            })
            .unwrap_or_default();
        if let Some(note) = sigattrs::message_fault(&attrs, &content_type) {
            integrity = Integrity::Broken;
            notes.push(note);
        }
        match binding {
            Binding::Named(faults) => {
                if faults.issuer_serial {
                    reserved = true;
                    notes.push(Note::IssuerSerial);
                }
                if faults.rest {
                    reserved = true;
                    notes.push(Note::SigningCertificateRest);
                }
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
    if integrity != Integrity::Intact {
        return Crypto {
            integrity,
            trust: Trust::Cannot,
            signer: Some(signer_cert),
            signing_time: claimed,
            notes,
        };
    }
    // 6. The chain.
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
    if reserved && verdict.trust == Trust::Trusted {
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

#[cfg(test)]
#[path = "sigverify_attr_tests.rs"]
mod attr_tests;
