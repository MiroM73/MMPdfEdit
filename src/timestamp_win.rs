//! Checking time stamps (RFC 3161, #173) with the Windows CryptoAPI: the time stamp of a signature and the
//! document time stamp of a PDF file (`/SubFilter /ETSI.RFC3161`).
//!
//! A token is a signed message with its content inside (`cms_win` reads it, with the same limits as
//! for a signature). It proves a time only when all of this holds:
//! 1. the signature of its only signer is right, the signed attributes name the type of a time stamp and
//!    the digest of the content (compared here once more), and the signing certificate attribute names
//!    the certificate (RFC 3161, 2.4.1);
//! 2. the content is a `TSTInfo` in strict DER whose imprint is the SHA-2 digest of what was stamped;
//! 3. the certificate is made for time stamps and nothing else, was in its time at the stated time (which
//!    is not one to come), and the system trusts its chain **now**, for this use, without a
//!    reservation. The network is not used.
//!
//! The time stamp of a signature is in an attribute that is **not signed**: anybody can add, exchange
//! or remove it without the key. So it can only help. A bad one is a remark and the signature is judged
//! as if there were none.

use std::ffi::CStr;

use crate::cms_win::{Fault, Message, attributes, signature_error, system_note};
use crate::crypt32::*;
use crate::sigattrs::{Binding, message_digest, message_fault, usage_is_critical};
use crate::sigchain::{judge_chain, trust_bits};
use crate::sigverify::{
    Crypto, CryptoInput, Integrity, Note, Trust, digest_is_broken, digest_name,
};
use crate::sigverify_win::{build_chain, chain_engine, enhanced_usages, key_signs, shown};
use crate::timestamp::{
    TIME_STAMPING, TOKEN_ATTRIBUTE, TST_INFO, TimeStamp, TstInfo, digest, in_future, now,
};

const TIME_STAMPING_OID: &CStr = c"1.3.6.1.5.5.7.3.8";
const SHA1: &str = "1.3.14.3.2.26";

/// What a token says of the data it is asked about.
pub(crate) struct Token {
    /// `signer` is the server and `signing_time` the time it states. That is `None` unless the token
    /// itself is right. (`DigestMismatch`: it is, but for other data.)
    pub crypto: Crypto,
    /// What it states, when the token itself is right.
    pub info: Option<TstInfo>,
}

/// Checks a token about `parts`.
pub(crate) fn check(der: &[u8], parts: &[&[u8]]) -> Token {
    look(der, parts).unwrap_or_else(|fault| Token {
        crypto: fault.into(),
        info: None,
    })
}

fn look(der: &[u8], parts: &[&[u8]]) -> Result<Token, Fault> {
    let message = Message::open(der, None)?;
    let signer = message.info();
    let attrs = attributes(&signer.auth_attrs);
    let (cert, answer) = message.verify(&attrs)?;
    let mut crypto = Crypto {
        integrity: Integrity::Intact,
        trust: Trust::Cannot,
        signer: Some(shown(&cert)),
        signing_time: None,
        stamp: None,
        notes: Vec::new(),
    };
    let digest_oid = cstr(signer.hash_algorithm.oid);
    let content = message.content();
    let checked = answer
        .map_err(|code| match signature_error(code, false) {
            // The content is not the signed one: that is the time stamp itself, not the document.
            (Integrity::DigestMismatch, _) => {
                (Integrity::Broken, system_note("CryptMsgControl", code))
            }
            other => other,
        })
        .and_then(|binding| {
            if let Some(note) = message_fault(&attrs, &message.content_type(), TST_INFO) {
                let note = match note {
                    Note::ContentType => Note::NotATimeStamp,
                    note => note,
                };
                return Err((Integrity::Broken, note));
            }
            let content = content.as_ref().map(Buf::bytes).unwrap_or_default();
            signed_content(&digest_oid, content, message_digest(&attrs))?;
            let faults = named(binding)?;
            let info = TstInfo::read(content).ok_or((Integrity::Broken, Note::NotATimeStamp))?;
            Ok((info, faults))
        });
    let (info, faults) = match checked {
        Ok(found) => found,
        Err((integrity, note)) => {
            crypto.integrity = integrity;
            crypto.notes.push(note);
            return Ok(Token { crypto, info: None });
        }
    };
    crypto.signing_time = Some(info.time);
    match info.stamps(parts) {
        Some(true) => {}
        Some(false) => {
            crypto.integrity = Integrity::DigestMismatch;
            crypto.notes.push(Note::DigestMismatch);
        }
        None => {
            crypto.integrity = Integrity::Cannot;
            let name = digest_name(&info.algorithm).0;
            crypto.notes.push(Note::StampDigest(name));
        }
    }
    if crypto.integrity == Integrity::Intact {
        let (name, weak) = digest_name(&digest_oid);
        let mut reservations = faults;
        if weak {
            reservations.insert(0, Note::WeakDigest(name));
        }
        judge(&mut crypto, &cert, &message.store, info.time, reservations);
    }
    Ok(Token {
        crypto,
        info: Some(info),
    })
}

/// Whether the content is the one whose digest was signed, worked out here: the system has checked it
/// too, but what it hashes for content of an odd form is its own affair.
fn signed_content(
    algorithm: &str,
    content: &[u8],
    signed: Option<&[u8]>,
) -> Result<(), (Integrity, Note)> {
    if digest_is_broken(algorithm) {
        let name = digest_name(algorithm).0;
        return Err((Integrity::Cannot, Note::WeakDigest(name)));
    }
    let own = match algorithm {
        SHA1 => sha1(&[content]).map(|h| h.to_vec()),
        other => digest(other, &[content]),
    };
    match own {
        None => Err((Integrity::Cannot, Note::AlgorithmNotSupported)),
        Some(own) if signed == Some(&own[..]) => Ok(()),
        Some(_) => Err((Integrity::Broken, Note::NotATimeStamp)),
    }
}

/// The certificate must be named by the token. Gives the reservations about how it is named.
fn named(binding: Binding) -> Result<Vec<Note>, (Integrity, Note)> {
    match binding {
        Binding::Named(faults) => Ok(faults.notes()),
        Binding::Another => Err((Integrity::Broken, Note::AnotherCertificate)),
        Binding::UnknownHash(name) => {
            Err((Integrity::Cannot, Note::SigningCertificateNotChecked(name)))
        }
        Binding::Missing => Err((Integrity::Cannot, Note::NoSigningCertificate)),
    }
}

/// Whether the certificate of the server is trusted now, for time stamps, and fits the time.
fn judge(crypto: &mut Crypto, cert: &Cert, store: &Store, time: i64, reservations: Vec<Note>) {
    let chain = build_chain(chain_engine(), cert, store, None, Some(TIME_STAMPING_OID));
    let status = match chain {
        Ok(chain) => chain.error(),
        Err(code) => {
            let note = system_note("CertGetCertificateChain", code);
            crypto.notes.push(note);
            return;
        }
    };
    // (An expired certificate gets no second look: nothing proves the time of a time stamp.)
    let verdict = judge_chain(status & !trust_bits::NOT_TIME_VALID, || None, || None);
    let mut trust = verdict.trust;
    let mut notes = reservations;
    if !notes.is_empty() && trust == Trust::Trusted {
        trust = Trust::Qualified;
    }
    let chain_usage = verdict.notes.contains(&Note::KeyUsage);
    notes.extend(verdict.notes.into_iter().filter(|n| *n != Note::KeyUsage));
    let usages = enhanced_usages(cert).unwrap_or_default();
    // This use and no other one (RFC 3161, 2.3): a certificate for signing mail or programs is easy to
    // have, and its owner is not a time stamp server.
    let critical = usage_is_critical(cert.der());
    let made_for_it = usages == [TIME_STAMPING] && critical.is_some() && key_signs(cert);
    if made_for_it && critical == Some(false) {
        notes.push(Note::StampUsageNotCritical);
    }
    let info = cert.info();
    let valid = filetime_unix(info.not_before)..=filetime_unix(info.not_after);
    for (wrong, note) in [
        (chain_usage || !made_for_it, Note::StampUsage),
        (status & trust_bits::NOT_TIME_VALID != 0, Note::StampExpired),
        (!valid.contains(&time), Note::StampOutsideCertificate),
        (in_future(time, now()), Note::StampInFuture),
    ] {
        if wrong {
            notes.push(note);
            if trust != Trust::Revoked {
                trust = Trust::NotTrusted;
            }
        }
    }
    crypto.trust = trust;
    crypto.notes.extend(notes);
}

/// Verifies a document time stamp: the token must be about the two signed parts of the file.
pub fn verify_document(input: &CryptoInput) -> Crypto {
    check(&input.located.der, &input.ranges()).crypto
}

/// The time stamp among the attributes of a signer that are not signed; `None`: there is none.
pub(crate) fn of_signature(signer: &SignerInfo) -> Option<TimeStamp> {
    let attrs = attributes(&signer.unauth_attrs);
    let mut found = attrs.iter().filter(|a| a.oid == TOKEN_ATTRIBUTE);
    let first = found.next()?;
    let (None, [token]) = (found.next(), first.values.as_slice()) else {
        return Some(TimeStamp::unusable(Note::SeveralTimeStamps));
    };
    let value = &signer.encrypted_hash;
    if value.pb.is_null() || value.cb == 0 {
        return Some(TimeStamp::unusable(Note::NotATimeStamp));
    }
    // SAFETY: the blob points to `cb` bytes inside the buffer of the signer info.
    let value = unsafe { std::slice::from_raw_parts(value.pb, value.cb as usize) };
    Some(about(token, value))
}

/// A token about a signature value.
pub(crate) fn about(token: &[u8], signature: &[u8]) -> TimeStamp {
    let Token { crypto, info } = check(token, &[signature]);
    match info {
        Some(info) if crypto.integrity == Integrity::Intact => TimeStamp {
            time: Some(info.time),
            latest: info.latest(),
            server: crypto.signer,
            proven: crypto.trust == Trust::Trusted,
            notes: crypto.notes,
        },
        _ => {
            let mut notes = crypto.notes;
            for note in &mut notes {
                if *note == Note::DigestMismatch {
                    *note = Note::StampOfAnother;
                }
            }
            TimeStamp {
                notes,
                ..TimeStamp::unusable(Note::StampOfAnother)
            }
        }
    }
}

#[cfg(test)]
#[path = "timestamp_win_tests.rs"]
pub(crate) mod tests;
