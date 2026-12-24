//! The signed attributes of a CMS signature (#173): what RFC 5652 and the PDF standards ask of the
//! content type and the message digest, and whether the *signing certificate* attribute (RFC 2634
//! and RFC 5035) names the certificate the signature was verified with. Pure; the cryptography must
//! have found the signature right before, otherwise the attributes prove nothing.
//!
//! The identifier of the signer in a message is **not** signed. With the same key in two certificates
//! (one of them revoked, expired or with another name), the certificate can be exchanged and the
//! signature is still right. Only the signing certificate attribute gives that away.

// Used by the Windows cryptography; the other systems only test it.
#![cfg_attr(not(windows), allow(dead_code))]

use sha2::{Digest, Sha224, Sha256, Sha384, Sha512};

use crate::der::{self, INTEGER, OCTET_STRING, OID, Reader, SEQUENCE, SET, oid_text, single};
use crate::sigverify::{Note, digest_name};

pub const ID_DATA: &str = "1.2.840.113549.1.7.1";
const CONTENT_TYPE: &str = "1.2.840.113549.1.9.3";
const MESSAGE_DIGEST: &str = "1.2.840.113549.1.9.4";
const SIGNING_CERTIFICATE: &str = "1.2.840.113549.1.9.16.2.12";
const SHA1: &str = "1.3.14.3.2.26";
const SHA256: &str = "2.16.840.1.101.3.4.2.1";
const SIGNING_CERTIFICATE_V2: &str = "1.2.840.113549.1.9.16.2.47";

/// One signed attribute; the values are the DER as it is in the message.
pub struct Attr<'a> {
    pub oid: String,
    pub values: Vec<&'a [u8]>,
}

/// The certificate a signature was verified with.
pub struct Certificate<'a> {
    pub der: &'a [u8],
    /// SHA-1 of `der` (no crate of the program has it); `None`: the system could not make it.
    pub sha1: Option<[u8; 20]>,
}

/// What the attributes say of the certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Binding {
    /// They name this certificate by its hash.
    Named(Faults),
    /// They name another one, or cannot be read.
    Another,
    /// The certificate is named by a hash this program does not know (the name of the algorithm).
    UnknownHash(String),
    /// There is no such attribute.
    Missing,
}

/// What is wrong in an attribute that names the certificate by its right hash. The hash alone fixes
/// the certificate, and RFC 5035 makes a signature invalid for a wrong hash only; for the rest ETSI
/// EN 319 102-1, 5.2.3.4 asks for a warning.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Faults {
    /// The issuer or the serial number is another one or oddly written.
    pub issuer_serial: bool,
    /// What follows the first certificate (more of them, policies) cannot be read.
    pub rest: bool,
}

impl Faults {
    pub fn notes(&self) -> Vec<Note> {
        let both = [
            (self.issuer_serial, Note::IssuerSerial),
            (self.rest, Note::SigningCertificateRest),
        ];
        both.into_iter().filter(|f| f.0).map(|f| f.1).collect()
    }
}

/// The attribute `oid`: `None` when there is none, `Some(None)` when it is there more than once or
/// does not have exactly one value. RFC 5652 (11.1, 11.2) and RFC 5035 (3, 5) forbid both.
fn only_value<'a>(attrs: &[Attr<'a>], oid: &str) -> Option<Option<&'a [u8]>> {
    let mut found = attrs.iter().filter(|a| a.oid == oid);
    let first = found.next()?;
    Some(match (found.next(), first.values.as_slice()) {
        (None, [value]) => Some(*value),
        _ => None,
    })
}

/// What makes the message itself wrong, whoever signed it. `content_type` is the type of the signed
/// content in the message (`eContentType`), `expected` the one this kind of message must have.
///
/// For a time stamp that is its own type (RFC 3161, 2.4.2), for every kind of signature checked here
/// id-data: ISO 32000-2, 12.8.3.3.1 (the SHA-1 of `adbe.pkcs7.sha1` is put into content "of type Data")
/// and ETSI EN 319 142-1, 6.3 c) (the attribute "shall have value id-data"). Something else was signed
/// for another purpose. Without any signed attribute (allowed by RFC 5652 for id-data only) there is
/// nothing more to ask.
pub fn message_fault(attrs: &[Attr], content_type: &str, expected: &str) -> Option<Note> {
    if content_type != expected {
        return Some(Note::ContentType);
    }
    if attrs.is_empty() {
        return (expected != ID_DATA).then_some(Note::ContentType);
    }
    let named = only_value(attrs, CONTENT_TYPE)
        .flatten()
        .and_then(|v| oid_text(single(v, OID)?));
    if named.as_deref() != Some(content_type) {
        return Some(Note::ContentType);
    }
    // The system compares the value; which one of two it takes is not for a file to choose.
    if message_digest(attrs).is_none_or(<[u8]>::is_empty) {
        return Some(Note::DigestAttribute);
    }
    None
}

/// The digest the signer signed: the only value of the only message digest attribute.
pub fn message_digest<'a>(attrs: &[Attr<'a>]) -> Option<&'a [u8]> {
    single(only_value(attrs, MESSAGE_DIGEST)??, OCTET_STRING)
}

/// Whether the signing certificate attributes name `cert`. When both versions are there, both must.
///
/// The first certificate of the list is the one of the signer (RFC 5035, 3). The others limit the
/// path to the root; the path is not compared with them.
pub fn signing_certificate(attrs: &[Attr], cert: &Certificate) -> Binding {
    let v2 = only_value(attrs, SIGNING_CERTIFICATE_V2).map(|v| (v, true));
    let v1 = only_value(attrs, SIGNING_CERTIFICATE).map(|v| (v, false));
    let mut result = Binding::Missing;
    for (value, second_version) in [v2, v1].into_iter().flatten() {
        let named = value.and_then(|v| named_by(v, second_version, cert));
        result = match (result, named) {
            (_, None | Some(Binding::Another)) => return Binding::Another,
            // An answer that was not checked is not made good by the other attribute.
            (unknown @ Binding::UnknownHash(_), _) => unknown,
            (Binding::Named(a), Some(Binding::Named(b))) => Binding::Named(Faults {
                issuer_serial: a.issuer_serial || b.issuer_serial,
                rest: a.rest || b.rest,
            }),
            (_, Some(answer)) => answer,
        };
    }
    result
}

/// `ESSCertID` or `ESSCertIDv2`.
struct CertId<'a> {
    /// The algorithm of the hash in dotted form.
    algorithm: String,
    hash: &'a [u8],
    /// What follows the hash: nothing or an `IssuerSerial`.
    tail: Reader<'a>,
}

/// What one `SigningCertificate` / `SigningCertificateV2` says of `cert`; `None`: the hash of the first
/// certificate cannot be read.
fn named_by(value: &[u8], second_version: bool, cert: &Certificate) -> Option<Binding> {
    let mut outer = Reader::new(single(value, SEQUENCE)?);
    let mut certs = Reader::new(outer.take(SEQUENCE)?);
    let first = cert_id(certs.take(SEQUENCE)?, second_version)?;
    let own: Vec<u8> = match first.algorithm.as_str() {
        SHA1 => match cert.sha1 {
            Some(hash) => hash.to_vec(),
            None => return Some(Binding::UnknownHash("SHA-1".into())),
        },
        SHA256 => Sha256::digest(cert.der).to_vec(),
        "2.16.840.1.101.3.4.2.4" => Sha224::digest(cert.der).to_vec(),
        "2.16.840.1.101.3.4.2.2" => Sha384::digest(cert.der).to_vec(),
        "2.16.840.1.101.3.4.2.3" => Sha512::digest(cert.der).to_vec(),
        other => return Some(Binding::UnknownHash(digest_name(other).0)),
    };
    if own != first.hash {
        return Some(Binding::Another);
    }
    Some(Binding::Named(Faults {
        issuer_serial: !first.tail.is_empty() && !names_issuer(first.tail, cert.der),
        rest: !rest_is_readable(certs, outer, second_version),
    }))
}

fn cert_id(body: &[u8], second_version: bool) -> Option<CertId<'_>> {
    let mut reader = Reader::new(body);
    let algorithm = if !second_version {
        SHA1.to_owned()
    } else if reader.peek() == Some(SEQUENCE) {
        // DER leaves the default (SHA-256) out. Many programs write it all the same, with or
        // without NULL as the parameters, and nothing is ambiguous about it.
        let mut id = Reader::new(reader.take(SEQUENCE)?);
        let algorithm = oid_text(id.take(OID)?)?;
        if !id.is_empty() {
            id.element()?;
        }
        if !id.is_empty() {
            return None;
        }
        algorithm
    } else {
        SHA256.to_owned()
    };
    let hash = reader.take(OCTET_STRING)?;
    Some(CertId {
        algorithm,
        hash,
        tail: reader,
    })
}

/// An `IssuerSerial` and nothing after it: the issuer (`GeneralNames`) and the serial number.
fn issuer_serial(mut tail: Reader<'_>) -> Option<(&[u8], &[u8])> {
    let mut both = Reader::new(tail.take(SEQUENCE)?);
    let issuer = both.take(SEQUENCE)?;
    let serial = both.take(INTEGER)?;
    (both.is_empty() && tail.is_empty() && !serial.is_empty()).then_some((issuer, serial))
}

/// Whether the `IssuerSerial` is that of the certificate.
fn names_issuer(tail: Reader, cert: &[u8]) -> bool {
    let same = || {
        let (names, serial) = issuer_serial(tail)?;
        let (issuer, own_serial) = issuer_and_serial(cert)?;
        // The issuer of a certificate is one directory name (RFC 5035, 4): `[4] EXPLICIT Name`.
        let name = single(single(names, 0xA4)?, SEQUENCE)?;
        Some(minimal(serial) == minimal(own_serial) && same_name(name, issuer))
    };
    same().unwrap_or(false)
}

/// Whether the further certificates and the policies can be read.
fn rest_is_readable(mut certs: Reader, mut outer: Reader, second_version: bool) -> bool {
    let mut read = || {
        while !certs.is_empty() {
            let id = cert_id(certs.take(SEQUENCE)?, second_version)?;
            if !id.tail.is_empty() {
                issuer_serial(id.tail)?;
            }
        }
        if !outer.is_empty() {
            let mut policies = Reader::new(outer.take(SEQUENCE)?);
            while !policies.is_empty() {
                policies.take(SEQUENCE)?;
            }
        }
        outer.is_empty().then_some(())
    };
    read().is_some()
}

/// The number of digest algorithms a message lists (`digestAlgorithms` of `SignedData`), counted up to
/// one more than `limit`; `None`: it cannot be found. The system hashes the whole content once for
/// each of them, also when they are all the same. A message may be BER, so its lengths may be
/// indefinite or long.
pub fn digest_algorithms(message: &[u8], limit: usize) -> Option<usize> {
    let (_, content_info) = ber(message, SEQUENCE)?;
    let rest = ber(content_info, OID)?.0?;
    let (_, explicit) = ber(rest, 0xA0)?;
    let (_, signed_data) = ber(explicit, SEQUENCE)?;
    let rest = ber(signed_data, INTEGER)?.0?;
    let (after, mut list) = ber(rest, SET)?;
    let mut count = 0;
    while !list.is_empty() && count <= limit {
        if after.is_none() && list.starts_with(&[0, 0]) {
            break;
        }
        // One of an indefinite length has no end known here: nobody writes that.
        list = ber(list, SEQUENCE)?.0?;
        count += 1;
    }
    Some(count)
}

/// The element of BER at the start of `data`, which must have this tag: what follows it (`None` when
/// its length is indefinite) and its content (then all the rest of `data`).
fn ber(data: &[u8], tag: u8) -> Option<(Option<&[u8]>, &[u8])> {
    let (&found, rest) = data.split_first()?;
    let (&first, rest) = rest.split_first()?;
    if found != tag {
        return None;
    }
    if first == 0x80 {
        return Some((None, rest));
    }
    let (length, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let (bytes, rest) = rest.split_at_checked(usize::from(first & 0x7F))?;
        let length = bytes.iter().try_fold(0usize, |n, &b| {
            n.checked_mul(256)?.checked_add(usize::from(b))
        })?;
        (length, rest)
    };
    let (body, rest) = rest.split_at_checked(length)?;
    Some((Some(rest), body))
}

/// Whether the extended key usage of a certificate is marked critical; `None` when the certificate does
/// not have exactly one such extension.
pub fn usage_is_critical(cert: &[u8]) -> Option<bool> {
    const EXTENDED_KEY_USAGE: &str = "2.5.29.37";
    let mut tbs = Reader::new(Reader::new(single(cert, SEQUENCE)?).take(SEQUENCE)?);
    let mut found = None;
    while !tbs.is_empty() {
        let element = tbs.element()?;
        if element.tag != 0xA3 {
            continue;
        }
        let mut list = Reader::new(single(element.body, SEQUENCE)?);
        while !list.is_empty() {
            let mut one = Reader::new(list.take(SEQUENCE)?);
            let kind = one.take(OID)?;
            let critical = one.optional(der::BOOLEAN)?;
            if oid_text(kind).as_deref() != Some(EXTENDED_KEY_USAGE) {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(critical == Some(&[0xFF]));
        }
    }
    found
}

/// The public key of a certificate (its `SubjectPublicKeyInfo`, the content).
pub fn public_key(cert: &[u8]) -> Option<&[u8]> {
    let mut tbs = Reader::new(Reader::new(single(cert, SEQUENCE)?).take(SEQUENCE)?);
    if tbs.peek() == Some(0xA0) {
        tbs.element()?;
    }
    // The serial number, the algorithm, the issuer, the time and the subject.
    tbs.take(INTEGER)?;
    for _ in 0..4 {
        tbs.take(SEQUENCE)?;
    }
    tbs.take(SEQUENCE)
}

/// The issuer (the content of its `Name`) and the serial number of a certificate.
fn issuer_and_serial(cert: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut tbs = Reader::new(Reader::new(single(cert, SEQUENCE)?).take(SEQUENCE)?);
    if tbs.peek() == Some(0xA0) {
        tbs.element()?;
    }
    let serial = tbs.take(INTEGER)?;
    tbs.take(SEQUENCE)?;
    Some((tbs.take(SEQUENCE)?, serial))
}

/// An integer without needless leading bytes: some certificates have them, and the attribute may
/// repeat the number either way.
fn minimal(mut n: &[u8]) -> &[u8] {
    while let [first, second, ..] = n {
        let needless = (*first == 0 && *second < 0x80) || (*first == 0xFF && *second >= 0x80);
        if !needless {
            break;
        }
        n = &n[1..];
    }
    n
}

/// Whether two names (their content) are the same. RFC 5280, 7.1: the kind of string, upper and
/// lower case and the number of spaces do not count, and programs do write the name anew.
fn same_name(a: &[u8], b: &[u8]) -> bool {
    a == b || name_parts(a).is_some_and(|a| Some(a) == name_parts(b))
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Value {
    Text(String),
    Other(u8, Vec<u8>),
}

/// One set of a name: the types of its attributes with their values.
type NamePart = Vec<(Vec<u8>, Value)>;

/// The sets of a name, each a sorted list of attribute types and values.
fn name_parts(name: &[u8]) -> Option<Vec<NamePart>> {
    let mut sets = Reader::new(name);
    let mut out = Vec::new();
    while !sets.is_empty() {
        let mut set = Reader::new(sets.take(SET)?);
        let mut parts = Vec::new();
        while !set.is_empty() {
            let mut part = Reader::new(set.take(SEQUENCE)?);
            let kind = part.take(OID)?.to_vec();
            let value = part.element()?;
            if !part.is_empty() {
                return None;
            }
            parts.push((kind, name_value(value)));
        }
        parts.sort();
        out.push(parts);
    }
    Some(out)
}

fn name_value(value: der::Element) -> Value {
    let body = value.body;
    let text = match value.tag {
        // UTF8String, NumericString, PrintableString, IA5String, VisibleString
        0x0C | 0x12 | 0x13 | 0x16 | 0x1A => std::str::from_utf8(body).ok().map(str::to_owned),
        // TeletexString: Latin 1 in practice.
        0x14 => Some(body.iter().map(|&b| char::from(b)).collect()),
        // UniversalString
        0x1C if body.len().is_multiple_of(4) => body
            .as_chunks()
            .0
            .iter()
            .map(|&c| char::from_u32(u32::from_be_bytes(c)))
            .collect(),
        // BMPString
        0x1E if body.len().is_multiple_of(2) => {
            let units: Vec<u16> = body
                .as_chunks()
                .0
                .iter()
                .map(|&c| u16::from_be_bytes(c))
                .collect();
            String::from_utf16(&units).ok()
        }
        _ => None,
    };
    match text {
        Some(text) => {
            let words: Vec<&str> = text.split_whitespace().collect();
            Value::Text(words.join(" ").to_lowercase())
        }
        None => Value::Other(value.tag, body.to_vec()),
    }
}

#[cfg(test)]
#[path = "sigattrs_tests.rs"]
pub(crate) mod tests;
