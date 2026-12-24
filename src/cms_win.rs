//! A signed CMS message read by the Windows CryptoAPI (#109, #173): what the check of a signature
//! (`sigverify_win`) and of a time stamp (`timestamp_win`) have in common. The limits that keep a hostile
//! message from blocking the check are here, so no kind of message gets around them.

use std::ffi::{CStr, c_void};
use std::ptr::{null, null_mut};

use crate::crypt32::*;
use crate::sigattrs::{self, Attr, Binding, Certificate};
use crate::sigverify::{Crypto, Integrity, Note};

// System error codes that mean something here.
const CRYPT_E_HASH_VALUE: u32 = 0x8009_1007;
const NTE_BAD_SIGNATURE: u32 = 0x8009_0006;
const NTE_BAD_ALGID: u32 = 0x8009_0008;
const NTE_NOT_SUPPORTED: u32 = 0x8009_0029;
const CRYPT_E_UNKNOWN_ALGO: u32 = 0x8009_1002;
const NTE_PROV_TYPE_NOT_DEF: u32 = 0x8009_0017;
/// More attributes (or values of them) than this are not looked at: real signatures have about ten,
/// and the time the system takes grows with their square (100,000 of them: a minute and a half).
pub(crate) const MAX_ATTRIBUTES: usize = 256;
/// More digest algorithms than this are not looked at (one signer has one): the whole file is hashed
/// for each.
pub(crate) const MAX_ALGORITHMS: usize = 8;
/// More certificates (or revocation lists) in a message than this are not looked at: real ones have a
/// handful, and each is read, hashed and compared when the chain is built.
pub(crate) const MAX_CERTIFICATES: u32 = 1000;
/// More certificates than this with the identifier of the signer are not tried.
const MAX_SIGNER_CERTS: usize = 8;

/// Why a message cannot be looked at any further.
pub(crate) struct Fault {
    pub integrity: Integrity,
    pub note: Note,
}

impl Fault {
    fn broken(note: Note) -> Self {
        Self {
            integrity: Integrity::Broken,
            note,
        }
    }

    fn cannot(note: Note) -> Self {
        Self {
            integrity: Integrity::Cannot,
            note,
        }
    }
}

impl From<Fault> for Crypto {
    fn from(fault: Fault) -> Self {
        Self {
            integrity: fault.integrity,
            ..Self::cannot(fault.note)
        }
    }
}

pub(crate) fn system_note(function: &str, code: u32) -> Note {
    Note::System(format!("{function}: 0x{code:08X}"))
}

/// A signed message with exactly one signer.
pub(crate) struct Message {
    // (Closed in this order: the store is a view of the message.)
    pub(crate) store: Store,
    /// Holds a `CMSG_SIGNER_INFO`.
    signer: Buf,
    /// Holds the `CERT_ID` of the signer.
    id: Buf,
    pub(crate) msg: Msg,
}

impl Message {
    /// Reads a message. `detached`: the content it is about; `None`: the content is inside.
    pub(crate) fn open(der: &[u8], detached: Option<&[&[u8]]>) -> Result<Self, Fault> {
        match sigattrs::digest_algorithms(der, MAX_ALGORITHMS) {
            None => return Err(Fault::broken(Note::CmsUnreadable)),
            Some(count) if count > MAX_ALGORITHMS => return Err(Fault::cannot(Note::TooLarge)),
            Some(_) => {}
        }
        let flags = detached.map_or(0, |_| CMSG_DETACHED_FLAG);
        let msg = open_message(flags)
            .map_err(|code| Fault::cannot(system_note("CryptMsgOpenToDecode", code)))?;
        let unreadable = |_| Fault::broken(Note::CmsUnreadable);
        update(&msg, der, true).map_err(unreadable)?;
        for param in [CMSG_CERT_COUNT_PARAM, CMSG_CRL_COUNT_PARAM] {
            if number(&msg, param).map_err(unreadable)? > MAX_CERTIFICATES {
                return Err(Fault::cannot(Note::TooLarge));
            }
        }
        if let Some(content) = detached {
            if !holds_no_content(der) {
                return Err(Fault::broken(Note::ContentInside));
            }
            let parts = pieces(content);
            if parts.is_empty() {
                update(&msg, &[], true).map_err(unreadable)?;
            }
            for (i, part) in parts.iter().enumerate() {
                update(&msg, part, i + 1 == parts.len()).map_err(unreadable)?;
            }
        }
        // Signed data with exactly one signer.
        match get_param(&msg, CMSG_TYPE_PARAM, 0) {
            Ok(b) if b.bytes().len() >= 4 && b.bytes()[..4] == CMSG_SIGNED.to_le_bytes() => {}
            _ => return Err(Fault::broken(Note::CmsUnreadable)),
        }
        match number(&msg, CMSG_SIGNER_COUNT_PARAM).map_err(unreadable)? {
            0 => return Err(Fault::broken(Note::CmsUnreadable)),
            1 => {}
            _ => return Err(Fault::cannot(Note::MoreThanOneSigner)),
        }
        let signer = get_param(&msg, CMSG_SIGNER_INFO_PARAM, 0).map_err(unreadable)?;
        if too_many_attributes(signer_info(&signer)) {
            return Err(Fault::cannot(Note::TooLarge));
        }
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
            return Err(Fault::cannot(system_note("CertOpenStore", last_error())));
        }
        let store = Store(store);
        let id = get_param(&msg, CMSG_SIGNER_CERT_ID_PARAM, 0)
            .map_err(|_| Fault::broken(Note::NoSignerCertificate))?;
        Ok(Self {
            store,
            signer,
            id,
            msg,
        })
    }

    pub(crate) fn info(&self) -> &SignerInfo {
        signer_info(&self.signer)
    }

    /// The certificate the signature is right with, see [`verified_with`].
    pub(crate) fn verify(&self, attrs: &[Attr]) -> Result<(Cert, Result<Binding, u32>), Fault> {
        let certs = signer_certificates(&self.store, &self.id);
        verified_with(certs, attrs, |cert| check_signature(&self.msg, cert))
            .ok_or_else(|| Fault::cannot(Note::NoSignerCertificate))
    }

    /// The content inside the message.
    pub(crate) fn content(&self) -> Result<Buf, u32> {
        get_param(&self.msg, CMSG_CONTENT_PARAM, 0)
    }

    /// The type of the content in dotted form; empty when it cannot be read.
    pub(crate) fn content_type(&self) -> String {
        get_param(&self.msg, CMSG_INNER_CONTENT_TYPE_PARAM, 0)
            .ok()
            .and_then(|b| {
                let text = CStr::from_bytes_until_nul(b.bytes()).ok()?;
                Some(text.to_str().ok()?.to_owned())
            })
            .unwrap_or_default()
    }
}

/// A parameter of the message that is a number (0 when the answer is too short for one).
fn number(msg: &Msg, param: u32) -> Result<u32, u32> {
    let answer = get_param(msg, param, 0)?;
    let bytes = answer.bytes().first_chunk();
    Ok(bytes.map_or(0, |b| u32::from_le_bytes(*b)))
}

/// The signer in a buffer of `CMSG_SIGNER_INFO_PARAM`.
fn signer_info(buf: &Buf) -> &SignerInfo {
    // SAFETY: the system wrote a CMSG_SIGNER_INFO (aligned) into the buffer, whose pointers point
    // into the buffer itself; it lives as long as the reference.
    unsafe { &*buf.ptr::<SignerInfo>() }
}

/// What an error of the check of a signature means. `plain`: the signer has no signed attributes, so
/// the signature is over the content itself.
pub(crate) fn signature_error(code: u32, plain: bool) -> (Integrity, Note) {
    match code {
        CRYPT_E_HASH_VALUE => (Integrity::DigestMismatch, Note::DigestMismatch),
        NTE_BAD_SIGNATURE if plain => (Integrity::DigestMismatch, Note::DigestMismatch),
        NTE_BAD_ALGID | NTE_NOT_SUPPORTED | CRYPT_E_UNKNOWN_ALGO | NTE_PROV_TYPE_NOT_DEF => {
            (Integrity::Cannot, Note::AlgorithmNotSupported)
        }
        _ => (Integrity::Broken, system_note("CryptMsgControl", code)),
    }
}

/// The signing time attribute of the signer (a claim of the signer).
pub(crate) fn signing_time(info: &SignerInfo) -> Option<i64> {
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

/// The attributes of a list of the signer.
pub(crate) fn attributes(attrs: &Attributes) -> Vec<Attr<'_>> {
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

pub(crate) fn open_message(flags: u32) -> Result<Msg, u32> {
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
pub(crate) fn check_signature(msg: &Msg, cert: &Cert) -> Result<(), u32> {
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
pub(crate) fn verified_with(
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

#[cfg(test)]
#[path = "cms_tests.rs"]
pub(crate) mod tests;
