//! Time stamps (RFC 3161, #173), the pure part: what a time stamp token says (`TSTInfo`), the request to
//! a time stamp server and its answer. The cryptography is `timestamp_win` (checking) and
//! `stamping_win` (adding one to a signature).
//!
//! Everything is read as strict DER: what is not exactly as the standard says is `None`, and a time
//! stamp that is `None` proves nothing.

// Used by the Windows cryptography; the other systems only test it.
#![cfg_attr(not(windows), allow(dead_code))]

use sha2::{Digest, Sha256, Sha384, Sha512};

use crate::der::{
    BIT_STRING, BOOLEAN, GENERALIZED_TIME, INTEGER, OCTET_STRING, OID, Reader, SEQUENCE, SET,
    UTF8_STRING, integer, oid_text, single, small, tlv,
};
use crate::sigverify::{CertInfo, Note};

/// The content type of a time stamp token (`id-ct-TSTInfo`).
pub const TST_INFO: &str = "1.2.840.113549.1.9.16.1.4";
/// The attribute that holds the time stamp of a signature (`id-aa-timeStampToken`).
pub const TOKEN_ATTRIBUTE: &str = "1.2.840.113549.1.9.16.2.14";
/// [`TOKEN_ATTRIBUTE`] in DER.
const TOKEN_ATTRIBUTE_DER: [u8; 13] = [
    0x06, 0x0B, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x10, 0x02, 0x0E,
];
/// The extended key usage of a time stamp server (`id-kp-timeStamping`).
pub const TIME_STAMPING: &str = "1.3.6.1.5.5.7.3.8";
/// `/SubFilter` of a document time stamp.
pub const SUB_FILTER: &str = "ETSI.RFC3161";
/// `AlgorithmIdentifier` of SHA-256, with NULL as the parameters (old servers ask for it).
const SHA256_DER: [u8; 15] = [
    0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05, 0x00,
];
pub const SHA256: &str = "2.16.840.1.101.3.4.2.1";
const SHA384: &str = "2.16.840.1.101.3.4.2.2";
const SHA512: &str = "2.16.840.1.101.3.4.2.3";
/// The most characters of a text of a file or a server that are shown.
const MAX_TEXT: usize = 200;

/// What a time stamp token states.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TstInfo {
    /// The digest algorithm of the imprint in dotted form.
    pub algorithm: String,
    /// The digest of what was stamped.
    pub imprint: Vec<u8>,
    /// Seconds since 1970 (UTC), a fraction cut off.
    pub time: i64,
    /// The stamped data existed at the latest this many seconds after `time`: the accuracy the server
    /// states, rounded up, and the fraction.
    pub margin: i64,
    /// The content of the integer, when there is one.
    pub nonce: Option<Vec<u8>>,
}

impl TstInfo {
    /// Reads the content of a token.
    pub fn read(data: &[u8]) -> Option<Self> {
        let mut info = Reader::new(single(data, SEQUENCE)?);
        if small(info.take(INTEGER)?)? != 1 {
            return None;
        }
        oid_text(info.take(OID)?)?;
        let (algorithm, imprint) = message_imprint(info.take(SEQUENCE)?)?;
        integer(info.take(INTEGER)?)?;
        let (time, fraction) = generalized_time(info.take(GENERALIZED_TIME)?)?;
        let accuracy = match info.optional(SEQUENCE)? {
            Some(body) => accuracy(body)?,
            None => 0,
        };
        // The default (FALSE) should be left out; written, it is not ambiguous.
        if let Some(ordering) = info.optional(BOOLEAN)? {
            boolean(ordering)?;
        }
        let nonce = match info.optional(INTEGER)? {
            Some(body) => Some(integer(body)?.to_vec()),
            None => None,
        };
        // `tsa [0] GeneralName`: only a claim, the name shown is that of the certificate.
        if let Some(name) = info.optional(0xA0)? {
            let mut name = Reader::new(name);
            name.element()?;
            if !name.is_empty() {
                return None;
            }
        }
        if let Some(list) = info.optional(0xA1)? {
            extensions(list)?;
        }
        info.is_empty().then_some(Self {
            algorithm,
            imprint,
            time,
            margin: accuracy + i64::from(fraction),
            nonce,
        })
    }

    /// Whether the imprint is the digest of `parts`; `None`: its algorithm is not accepted.
    pub fn stamps(&self, parts: &[&[u8]]) -> Option<bool> {
        Some(digest(&self.algorithm, parts)? == self.imprint)
    }

    /// When the stamped data existed at the latest.
    pub fn latest(&self) -> i64 {
        self.time.saturating_add(self.margin)
    }
}

/// The digest of `parts` with an algorithm that proves something: SHA-256, SHA-384 or SHA-512.
pub fn digest(algorithm: &str, parts: &[&[u8]]) -> Option<Vec<u8>> {
    fn with<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
        let mut hash = D::new();
        for part in parts {
            hash.update(part);
        }
        hash.finalize().to_vec()
    }
    match algorithm {
        SHA256 => Some(with::<Sha256>(parts)),
        SHA384 => Some(with::<Sha384>(parts)),
        SHA512 => Some(with::<Sha512>(parts)),
        _ => None,
    }
}

/// `MessageImprint`: the algorithm and the hash, which must have its length.
fn message_imprint(body: &[u8]) -> Option<(String, Vec<u8>)> {
    let mut reader = Reader::new(body);
    let mut id = Reader::new(reader.take(SEQUENCE)?);
    let algorithm = oid_text(id.take(OID)?)?;
    let length = match algorithm.as_str() {
        SHA256 => Some(32),
        SHA384 => Some(48),
        SHA512 => Some(64),
        "1.3.14.3.2.26" => Some(20),
        "2.16.840.1.101.3.4.2.4" => Some(28),
        _ => None,
    };
    // Parameters of these algorithms: none or NULL. (Another algorithm is not used anyway.)
    if !id.is_empty() {
        let parameters = id.element()?;
        let null = parameters.tag == 0x05 && parameters.body.is_empty();
        if !id.is_empty() || (length.is_some() && !null) {
            return None;
        }
    }
    let hash = reader.take(OCTET_STRING)?;
    let fits = length.is_none_or(|n| n == hash.len()) && !hash.is_empty();
    (fits && reader.is_empty()).then(|| (algorithm, hash.to_vec()))
}

fn boolean(body: &[u8]) -> Option<bool> {
    match body {
        [0] => Some(false),
        [0xFF] => Some(true),
        _ => None,
    }
}

/// `Accuracy` in seconds, rounded up.
fn accuracy(body: &[u8]) -> Option<i64> {
    let mut reader = Reader::new(body);
    let seconds = match reader.optional(INTEGER)? {
        Some(n) => small(n)?,
        None => 0,
    };
    let mut part = 0;
    for tag in [0x80, 0x81] {
        if let Some(n) = reader.optional(tag)? {
            let n = small(n)?;
            if !(1..=999).contains(&n) {
                return None;
            }
            part = 1;
        }
    }
    reader.is_empty().then_some(i64::from(seconds) + part)
}

/// `Extensions`: readable, and none that is critical, because none is known here.
fn extensions(body: &[u8]) -> Option<()> {
    let mut list = Reader::new(body);
    if list.is_empty() {
        return None;
    }
    while !list.is_empty() {
        let mut one = Reader::new(list.take(SEQUENCE)?);
        oid_text(one.take(OID)?)?;
        if let Some(critical) = one.optional(BOOLEAN)?
            && boolean(critical)?
        {
            return None;
        }
        one.take(OCTET_STRING)?;
        if !one.is_empty() {
            return None;
        }
    }
    Some(())
}

/// A `GeneralizedTime` as RFC 3161 (2.4.2) wants it: `YYYYMMDDhhmmss[.f…]Z`, UTC, seconds always
/// there, a fraction without zeros at its end. Seconds since 1970, and whether there is a fraction.
fn generalized_time(body: &[u8]) -> Option<(i64, bool)> {
    let text = body.strip_suffix(b"Z")?;
    let (digits, fraction) = text.split_at_checked(14)?;
    let number = |range: std::ops::Range<usize>| {
        digits[range].iter().try_fold(0u32, |n, b| {
            b.is_ascii_digit().then(|| n * 10 + u32::from(b - b'0'))
        })
    };
    let date = chrono::NaiveDate::from_ymd_opt(
        i32::try_from(number(0..4)?).ok()?,
        number(4..6)?,
        number(6..8)?,
    )?;
    let time = date.and_hms_opt(number(8..10)?, number(10..12)?, number(12..14)?)?;
    let part = match fraction {
        [] => false,
        [b'.', digits @ ..] => {
            if !digits.iter().all(u8::is_ascii_digit) || matches!(digits.last(), None | Some(b'0'))
            {
                return None;
            }
            true
        }
        _ => return None,
    };
    Some((time.and_utc().timestamp(), part))
}

/// The time stamp of a signature, as it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeStamp {
    /// The time it states; `None` when the token is not right or not one of this signature.
    pub time: Option<i64>,
    /// When the signature existed at the latest (`time` with the accuracy).
    pub latest: i64,
    /// The certificate of the server.
    pub server: Option<CertInfo>,
    /// It is right and this computer trusts the server without a reservation: the signature existed at
    /// `time`.
    pub proven: bool,
    pub notes: Vec<Note>,
}

impl TimeStamp {
    /// One that says nothing.
    pub fn unusable(note: Note) -> Self {
        Self {
            time: None,
            latest: 0,
            server: None,
            proven: false,
            notes: vec![note],
        }
    }

    /// The time it proves, and the latest one it leaves open.
    pub fn proof(&self) -> Option<(i64, i64)> {
        self.time.filter(|_| self.proven).map(|t| (t, self.latest))
    }
}

/// A claimed time of signing may be this much later than the time stamp, and a time stamp later than
/// now: clocks differ.
const CLOCKS_DIFFER: i64 = 5 * 60;

/// The time of this computer in seconds since 1970.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Whether a server states a time that is still to come: its clock (or ours) is wrong.
pub fn in_future(time: i64, now: i64) -> bool {
    time > now.saturating_add(CLOCKS_DIFFER)
}

/// Whether the signer claims a time at which the signature was stamped already.
pub fn claimed_too_late(claimed: i64, latest: i64) -> bool {
    claimed > latest.saturating_add(CLOCKS_DIFFER)
}

// ---------------------------------------------------------------------------------------------
// The request and the answer.

/// Why no time stamp was added to a signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StampError {
    /// The address is not one of a server (http or https).
    Address,
    /// The server did not answer, or with an error.
    Server(String),
    /// The answer is not one of a time stamp server.
    Unreadable,
    /// The server refused, with its reason.
    Refused(String),
    /// The time stamp is not for this request.
    Another,
    /// The time stamp is not right.
    Bad(Vec<Note>),
    /// The signature with the time stamp does not fit.
    TooLarge,
    /// The time stamp could not be put into the signature.
    Write(String),
}

/// A nonce from random bytes: a positive integer in its shortest form.
pub fn nonce(mut random: [u8; 8]) -> [u8; 8] {
    random[0] = random[0] & 0x7F | 0x40;
    random
}

/// The request for a time stamp over a SHA-256 digest; the server is asked for its certificate.
pub fn request(digest: &[u8; 32], nonce: &[u8; 8]) -> Vec<u8> {
    let imprint = tlv(SEQUENCE, &[&SHA256_DER, &tlv(OCTET_STRING, &[digest])]);
    tlv(
        SEQUENCE,
        &[
            &tlv(INTEGER, &[&[1]]),
            &imprint,
            &tlv(INTEGER, &[nonce]),
            &tlv(BOOLEAN, &[&[0xFF]]),
        ],
    )
}

/// The token of an answer, byte for byte.
pub fn response(data: &[u8]) -> Result<&[u8], StampError> {
    /// The token, or the text of the refusal.
    fn read(data: &[u8]) -> Option<Result<&[u8], String>> {
        let mut answer = Reader::new(single(data, SEQUENCE)?);
        let mut info = Reader::new(answer.take(SEQUENCE)?);
        let status = small(info.take(INTEGER)?)?;
        let texts = info.optional(SEQUENCE)?;
        let failure = info.optional(BIT_STRING)?;
        if !info.is_empty() {
            return None;
        }
        // 0: granted, 1: granted with changes (which the caller finds, when they matter).
        if status > 1 {
            return Some(Err(refusal(status, texts, failure)));
        }
        if let Some(texts) = texts {
            status_texts(texts)?;
        }
        if failure.is_some() {
            return None;
        }
        let token = answer.raw(SEQUENCE)?;
        answer.is_empty().then_some(Ok(token))
    }
    read(data)
        .ok_or(StampError::Unreadable)?
        .map_err(StampError::Refused)
}

/// `PKIFreeText`.
fn status_texts(body: &[u8]) -> Option<Vec<&str>> {
    let mut reader = Reader::new(body);
    let mut out = Vec::new();
    while !reader.is_empty() {
        out.push(std::str::from_utf8(reader.take(UTF8_STRING)?).ok()?);
    }
    Some(out)
}

/// The reason of a refusal: the texts of the server and the name of the failure.
fn refusal(status: u32, texts: Option<&[u8]>, failure: Option<&[u8]>) -> String {
    let mut parts: Vec<String> = texts
        .and_then(status_texts)
        .unwrap_or_default()
        .into_iter()
        .map(plain)
        .filter(|t| !t.is_empty())
        .collect();
    parts.extend(failure.map(failures).unwrap_or_default());
    parts.push(format!("PKIStatus {status}"));
    cut(parts.join("; "))
}

/// A text cut to the length that is shown.
fn cut(mut text: String) -> String {
    if let Some((at, _)) = text.char_indices().nth(MAX_TEXT) {
        text.truncate(at);
        text.push('…');
    }
    text
}

/// A name out of a file or of a server for a remark: in one line and not too long.
pub fn brief(text: &str) -> String {
    cut(plain(text))
}

/// A text of somebody else, fit to be shown in one line: no control characters and nothing that
/// changes the direction of the text or cannot be seen.
fn plain(text: &str) -> String {
    let shown = |c: char| {
        !matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
    };
    let text: String = text
        .chars()
        .take(MAX_TEXT * 4)
        .filter(|&c| shown(c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The names of the bits of `PKIFailureInfo` (RFC 3161, 2.4.2).
fn failures(bits: &[u8]) -> Vec<String> {
    const NAMES: [(usize, &str); 8] = [
        (0, "badAlg"),
        (2, "badRequest"),
        (5, "badDataFormat"),
        (14, "timeNotAvailable"),
        (15, "unacceptedPolicy"),
        (16, "unacceptedExtension"),
        (17, "addInfoNotAvailable"),
        (25, "systemFailure"),
    ];
    // The first byte is the number of unused bits at the end.
    let bits = bits.get(1..).unwrap_or_default();
    let set = |bit: usize| {
        bits.get(bit / 8)
            .is_some_and(|b| b >> (7 - bit % 8) & 1 == 1)
    };
    NAMES
        .iter()
        .filter(|(bit, _)| set(*bit))
        .map(|(_, name)| (*name).to_owned())
        .collect()
}

/// The attribute with the time stamp, as it is added to a signature.
pub fn token_attribute(token: &[u8]) -> Vec<u8> {
    tlv(SEQUENCE, &[&TOKEN_ATTRIBUTE_DER, &tlv(SET, &[token])])
}

/// The parts of a signed message with one signer.
#[derive(Debug, PartialEq, Eq)]
pub struct MessageParts<'a> {
    /// Everything of the message before the signers: the algorithms, the content, the certificates.
    pub head: &'a [u8],
    /// The signer up to the signature value: the identifier, the signed attributes, the signature.
    pub signer: &'a [u8],
    /// The signature value.
    pub signature: &'a [u8],
    /// The attributes that are not signed.
    pub unsigned: Vec<&'a [u8]>,
}

/// Takes a signed message in DER apart; `None` when it is anything else.
pub fn message_parts(message: &[u8]) -> Option<MessageParts<'_>> {
    let mut info = Reader::new(single(message, SEQUENCE)?);
    info.take(OID)?;
    let explicit = info.take(0xA0)?;
    if !info.is_empty() {
        return None;
    }
    let body = single(explicit, SEQUENCE)?;
    let mut data = Reader::new(body);
    data.take(INTEGER)?;
    data.take(SET)?;
    data.take(SEQUENCE)?;
    data.optional(0xA0)?;
    data.optional(0xA1)?;
    let signers = data.raw(SET)?;
    if !data.is_empty() {
        return None;
    }
    let head = &body[..body.len() - signers.len()];
    let one = single(single(signers, SET)?, SEQUENCE)?;
    let mut signer = Reader::new(one);
    signer.take(INTEGER)?;
    signer.element()?;
    signer.take(SEQUENCE)?;
    signer.optional(0xA0)?;
    signer.take(SEQUENCE)?;
    let signature = signer.take(OCTET_STRING)?;
    let mut unsigned = Vec::new();
    let mut length = one.len();
    if signer.peek().is_some() {
        let raw = signer.raw(0xA1)?;
        length -= raw.len();
        let mut list = Reader::new(single(raw, 0xA1)?);
        while !list.is_empty() {
            unsigned.push(list.raw(SEQUENCE)?);
        }
    }
    signer.is_empty().then_some(MessageParts {
        head,
        signer: &one[..length],
        signature,
        unsigned,
    })
}

#[cfg(test)]
#[path = "timestamp_tests.rs"]
pub(crate) mod tests;
