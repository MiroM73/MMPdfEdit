//! CMS messages and certificates put together byte by byte (#173), so that they can be wrong in ways no
//! library makes, and signed with keys that exist only in memory.

use sha2::{Digest, Sha256};

use crate::crypt32::sha1;
use crate::der::tests::{oid, tlv};
use crate::der::{INTEGER, OCTET_STRING, Reader, SEQUENCE, SET, single};
use crate::pdf::signature::{Covered, Located};
use crate::sigattrs::tests::{ess, signing};
use crate::sign_win::WinSigner;
use crate::sign_win::tests::{Kind, test_signer};
use crate::sigverify::{Crypto, CryptoInput, Facts, Later, Shape, State, derive};

pub(crate) const DATA: &str = "1.2.840.113549.1.7.1";
pub(crate) const CONTENT_TYPE: &str = "1.2.840.113549.1.9.3";
pub(crate) const DIGEST: &str = "1.2.840.113549.1.9.4";
pub(crate) const V2: &str = "1.2.840.113549.1.9.16.2.47";
pub(crate) const SHA1: &str = "1.3.14.3.2.26";
pub(crate) const ETSI: &str = "ETSI.CAdES.detached";
pub(crate) const ADBE: &str = "adbe.pkcs7.detached";
pub(crate) const ADBE_SHA1: &str = "adbe.pkcs7.sha1";
pub(crate) const SHA256: &str = "2.16.840.1.101.3.4.2.1";

/// The "file": two signed parts around the gap.
pub(crate) const FILE: &[u8] = b"the first part<gap>the second part";
pub(crate) const GAP: std::ops::Range<usize> = 14..19;

pub(crate) fn content() -> Vec<u8> {
    [&FILE[..GAP.start], &FILE[GAP.end..]].concat()
}

/// The whole check of a message about [`FILE`], as that of a signature with this `/SubFilter`.
pub(crate) fn answer(der: Vec<u8>, sub_filter: &str, claimed_time: Option<i64>) -> (State, Crypto) {
    let located = Located {
        covered: Covered {
            gap_start: GAP.start,
            gap_end: GAP.end,
            end: FILE.len(),
        },
        der,
        covers_whole_file: true,
        bytes_after: 0,
    };
    let input = CryptoInput {
        bytes: FILE,
        located: &located,
        sha1_message: sub_filter == ADBE_SHA1,
        sub_filter,
        claimed_time,
    };
    let answer = crate::sigverify::crypto(&input);
    let state = derive(Facts {
        signed: true,
        shape: Shape::Fine,
        integrity: answer.integrity,
        trust: answer.trust,
        later: Later::Nothing,
    });
    (state, answer)
}

pub(crate) fn v2(value: Vec<u8>) -> Vec<Vec<u8>> {
    vec![attribute(V2, &[&value])]
}

/// A hash of `cert` in an attribute of version 2.
pub(crate) fn naming(cert: &[u8]) -> Vec<Vec<u8>> {
    v2(signing(&[&ess(None, &Sha256::digest(cert), &[])]))
}

pub(crate) fn name(text: &str) -> Vec<u8> {
    let part = tlv(SEQUENCE, &[&oid("2.5.4.3"), &tlv(0x13, &[text.as_bytes()])]);
    tlv(SEQUENCE, &[&tlv(SET, &[&part])])
}

pub(crate) struct Signer {
    pub key: WinSigner,
    pub kind: Kind,
}

impl Signer {
    pub(crate) fn new(kind: Kind) -> Self {
        Self {
            key: test_signer("Key", kind),
            kind,
        }
    }

    pub(crate) fn algorithm(&self) -> Vec<u8> {
        match self.kind {
            Kind::Rsa => tlv(SEQUENCE, &[&oid("1.2.840.113549.1.1.11"), &[5, 0]]),
            Kind::Ecdsa => tlv(SEQUENCE, &[&oid("1.2.840.10045.4.3.2")]),
        }
    }

    pub(crate) fn sign(&self, data: &[u8]) -> Vec<u8> {
        let raw = self.key.sign_digest(&Sha256::digest(data), self.kind);
        if matches!(self.kind, Kind::Rsa) {
            return raw;
        }
        let number = |half: &[u8]| {
            let skip = half.iter().take_while(|&&b| b == 0).count();
            let half = &half[skip..];
            let sign: &[u8] = if half[0] >= 0x80 { &[0] } else { &[] };
            tlv(INTEGER, &[sign, half])
        };
        let (r, s) = raw.split_at(raw.len() / 2);
        tlv(SEQUENCE, &[&number(r), &number(s)])
    }

    /// A self-signed certificate of this key; the last year of its time tells two apart.
    pub(crate) fn certificate(&self, who: &str, serial: u8, year: &str) -> Vec<u8> {
        let time = ("250101000000Z", &*format!("{year}1231000000Z"));
        self.certificate_with(who, serial, time, &[], None)
    }

    /// A certificate with more extensions, issued by the key and name of `issuer` (`None`: itself).
    pub(crate) fn certificate_with(
        &self,
        who: &str,
        serial: u8,
        (from, to): (&str, &str),
        extensions: &[Vec<u8>],
        issuer: Option<(&Signer, &str)>,
    ) -> Vec<u8> {
        let (by, issuer) = issuer.unwrap_or((self, who));
        let own = self.key.certificate();
        let mut tbs = Reader::new(
            Reader::new(single(&own, SEQUENCE).unwrap())
                .take(SEQUENCE)
                .unwrap(),
        );
        // version, serial, algorithm, issuer, validity, subject
        for _ in 0..6 {
            tbs.element().unwrap();
        }
        let public_key = tlv(SEQUENCE, &[tbs.take(SEQUENCE).unwrap()]);
        let time = |t: &str| tlv(0x17, &[t.as_bytes()]);
        let key_id = extension("2.5.29.14", &tlv(OCTET_STRING, &[KEY_ID]));
        let tbs = tlv(
            SEQUENCE,
            &[
                &tlv(0xA0, &[&tlv(INTEGER, &[&[2]])]),
                &tlv(INTEGER, &[&[serial]]),
                &by.algorithm(),
                &name(issuer),
                &tlv(SEQUENCE, &[&time(from), &time(to)]),
                &name(who),
                &public_key,
                &tlv(0xA3, &[&tlv(SEQUENCE, &[&key_id, &extensions.concat()])]),
            ],
        );
        by.sealed(&tbs)
    }

    /// Something signed the way certificates and revocation lists are.
    pub(crate) fn sealed(&self, tbs: &[u8]) -> Vec<u8> {
        let signature = self.sign(tbs);
        tlv(
            SEQUENCE,
            &[tbs, &self.algorithm(), &tlv(0x03, &[&[0], &signature])],
        )
    }
}

/// An extension of a certificate.
pub(crate) fn extension(kind: &str, value: &[u8]) -> Vec<u8> {
    tlv(SEQUENCE, &[&oid(kind), &tlv(OCTET_STRING, &[value])])
}

/// The extended key usages of a certificate.
pub(crate) fn usages(list: &[&str]) -> Vec<u8> {
    let list: Vec<u8> = list.iter().flat_map(|u| oid(u)).collect();
    extension("2.5.29.37", &tlv(SEQUENCE, &[&list]))
}

pub(crate) const KEY_ID: &[u8] = b"key identifier 1";

pub(crate) fn attribute(kind: &str, values: &[&[u8]]) -> Vec<u8> {
    tlv(SEQUENCE, &[&oid(kind), &tlv(SET, values)])
}

/// Makes attributes from the value of a signature.
pub(crate) type Stamper<'a> = Box<dyn Fn(&[u8]) -> Vec<Vec<u8>> + 'a>;

/// What of the message differs from an ordinary one.
pub(crate) struct Cms<'a> {
    pub signer: &'a Signer,
    pub certs: Vec<Vec<u8>>,
    pub crls: Vec<Vec<u8>>,
    /// What the message is about.
    pub content: Vec<u8>,
    /// `None`: no signed attributes.
    pub attrs: Option<Vec<Vec<u8>>>,
    pub content_type: &'a str,
    /// Content inside the message, with its tag.
    pub inside: Option<Vec<u8>>,
    pub sid: Vec<u8>,
    /// How many times the message lists its digest algorithm.
    pub algorithms: usize,
    /// How many times the signer is in the message.
    pub signers: usize,
    /// Attributes that are not signed.
    pub unsigned: Vec<Vec<u8>>,
    /// More of them, made from the signature value.
    pub stamp: Option<Stamper<'a>>,
    /// The signer uses SHA-1 (RSA only).
    pub sha1: bool,
    /// What is signed instead of the attributes or the content.
    pub signed: Option<Vec<u8>>,
}

pub(crate) fn signed_attributes(content: &[u8], more: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut list = vec![
        attribute(CONTENT_TYPE, &[&oid(DATA)]),
        attribute(DIGEST, &[&tlv(OCTET_STRING, &[&Sha256::digest(content)])]),
    ];
    list.extend_from_slice(more);
    list
}

pub(crate) fn issuer_and_serial(who: &str, serial: u8) -> Vec<u8> {
    tlv(SEQUENCE, &[&name(who), &tlv(INTEGER, &[&[serial]])])
}

impl<'a> Cms<'a> {
    /// Signed by `Person`, serial number 7.
    pub(crate) fn about(content: &[u8], signer: &'a Signer, cert: &[u8], more: &[Vec<u8>]) -> Self {
        Self {
            signer,
            certs: vec![cert.to_vec()],
            crls: Vec::new(),
            content: content.to_vec(),
            attrs: Some(signed_attributes(content, more)),
            content_type: DATA,
            inside: None,
            sid: issuer_and_serial("Person", 7),
            algorithms: 1,
            signers: 1,
            unsigned: Vec::new(),
            stamp: None,
            sha1: false,
            signed: None,
        }
    }

    pub(crate) fn build(&self) -> Vec<u8> {
        let hash = tlv(SEQUENCE, &[&oid(if self.sha1 { SHA1 } else { SHA256 })]);
        let mut attrs = self.attrs.clone().unwrap_or_default();
        attrs.sort();
        let attrs = attrs.concat();
        let signed = match (&self.signed, &self.attrs) {
            (Some(other), _) => other.clone(),
            (_, Some(_)) => tlv(SET, &[&attrs]),
            (_, None) => self.content.clone(),
        };
        let attrs = match self.attrs {
            Some(_) => tlv(0xA0, &[&attrs]),
            None => Vec::new(),
        };
        // The key algorithm for RSA (as most programs write it), the signature one for ECDSA.
        let algorithm = match self.signer.kind {
            Kind::Rsa => tlv(SEQUENCE, &[&oid("1.2.840.113549.1.1.1"), &[5, 0]]),
            Kind::Ecdsa => self.signer.algorithm(),
        };
        let signature = if self.sha1 {
            let digest = sha1(&[&signed]).unwrap();
            self.signer.key.sign_digest(&digest, self.signer.kind)
        } else {
            self.signer.sign(&signed)
        };
        let mut unsigned = self.unsigned.clone();
        if let Some(stamp) = &self.stamp {
            unsigned.extend(stamp(&signature));
        }
        let unsigned = if unsigned.is_empty() {
            Vec::new()
        } else {
            let mut list = unsigned;
            list.sort();
            tlv(0xA1, &[&list.concat()])
        };
        let by_key = self.sid[0] != SEQUENCE;
        let version = tlv(INTEGER, &[&[if by_key { 3 } else { 1 }]]);
        let signer_info = tlv(
            SEQUENCE,
            &[
                &version,
                &self.sid,
                &hash,
                &attrs,
                &algorithm,
                &tlv(OCTET_STRING, &[&signature]),
                &unsigned,
            ],
        );
        let inside = match &self.inside {
            Some(bytes) => tlv(0xA0, &[bytes]),
            None => Vec::new(),
        };
        let crls = if self.crls.is_empty() {
            Vec::new()
        } else {
            tlv(0xA1, &[&self.crls.concat()])
        };
        // (RFC 5652, 5.1: 3 for any content but data.)
        let of_data = self.content_type == DATA && !by_key;
        let message_version = tlv(INTEGER, &[&[if of_data { 1 } else { 3 }]]);
        let signed_data = tlv(
            SEQUENCE,
            &[
                &message_version,
                &tlv(SET, &[&hash.repeat(self.algorithms)]),
                &tlv(SEQUENCE, &[&oid(self.content_type), &inside]),
                &tlv(0xA0, &[&self.certs.concat()]),
                &crls,
                &tlv(SET, &[&signer_info.repeat(self.signers)]),
            ],
        );
        tlv(
            SEQUENCE,
            &[&oid("1.2.840.113549.1.7.2"), &tlv(0xA0, &[&signed_data])],
        )
    }
}
