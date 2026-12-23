//! The signed attributes (#173) through the whole verification: CMS messages put together byte by
//! byte here, so that they can be wrong in ways no library makes, and signed with keys that exist
//! only in memory.

use sha2::{Digest, Sha256, Sha384, Sha512};

use super::tests::{TrustedRoot, engine};
use super::*;
use crate::der::tests::{oid, tlv};
use crate::der::{INTEGER, OCTET_STRING, Reader, SEQUENCE, SET, single};
use crate::pdf::signature::{Covered, Located};
use crate::sigattrs::tests::{ess, issuer_serial, signing};
use crate::sign_win::tests::{Kind, test_signer};
use crate::sign_win::{WinSigner, signing_certificate_v2};
use crate::sigverify::{Facts, Later, Shape, State, derive};

const DATA: &str = "1.2.840.113549.1.7.1";
const TOKEN: &str = "1.2.840.113549.1.9.16.1.4";
const CONTENT_TYPE: &str = "1.2.840.113549.1.9.3";
const DIGEST: &str = "1.2.840.113549.1.9.4";
const V1: &str = "1.2.840.113549.1.9.16.2.12";
const V2: &str = "1.2.840.113549.1.9.16.2.47";
const SHA256: &str = "2.16.840.1.101.3.4.2.1";
const ETSI: &str = "ETSI.CAdES.detached";
const ADBE: &str = "adbe.pkcs7.detached";
const ADBE_SHA1: &str = "adbe.pkcs7.sha1";

/// The "file": two signed parts around the gap.
const FILE: &[u8] = b"the first part<gap>the second part";
const GAP: std::ops::Range<usize> = 14..19;

fn content() -> Vec<u8> {
    [&FILE[..GAP.start], &FILE[GAP.end..]].concat()
}

fn name(text: &str) -> Vec<u8> {
    let part = tlv(SEQUENCE, &[&oid("2.5.4.3"), &tlv(0x13, &[text.as_bytes()])]);
    tlv(SEQUENCE, &[&tlv(SET, &[&part])])
}

struct Signer {
    key: WinSigner,
    kind: Kind,
}

impl Signer {
    fn new(kind: Kind) -> Self {
        Self {
            key: test_signer("Key", kind),
            kind,
        }
    }

    fn algorithm(&self) -> Vec<u8> {
        match self.kind {
            Kind::Rsa => tlv(SEQUENCE, &[&oid("1.2.840.113549.1.1.11"), &[5, 0]]),
            Kind::Ecdsa => tlv(SEQUENCE, &[&oid("1.2.840.10045.4.3.2")]),
        }
    }

    fn sign(&self, data: &[u8]) -> Vec<u8> {
        let raw = self
            .key
            .sign_digest(&Sha256::digest(data).into(), self.kind);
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
    fn certificate(&self, who: &str, serial: u8, year: &str) -> Vec<u8> {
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
        let extension = tlv(
            SEQUENCE,
            &[
                &oid("2.5.29.14"),
                &tlv(OCTET_STRING, &[&tlv(OCTET_STRING, &[KEY_ID])]),
            ],
        );
        let tbs = tlv(
            SEQUENCE,
            &[
                &tlv(0xA0, &[&tlv(INTEGER, &[&[2]])]),
                &tlv(INTEGER, &[&[serial]]),
                &self.algorithm(),
                &name(who),
                &tlv(
                    SEQUENCE,
                    &[&time("250101000000Z"), &time(&format!("{year}1231000000Z"))],
                ),
                &name(who),
                &public_key,
                &tlv(0xA3, &[&tlv(SEQUENCE, &[&extension])]),
            ],
        );
        let signature = self.sign(&tbs);
        tlv(
            SEQUENCE,
            &[&tbs, &self.algorithm(), &tlv(0x03, &[&[0], &signature])],
        )
    }
}

const KEY_ID: &[u8] = b"key identifier 1";

fn attribute(kind: &str, values: &[&[u8]]) -> Vec<u8> {
    tlv(SEQUENCE, &[&oid(kind), &tlv(SET, values)])
}

/// What of the message differs from an ordinary one.
struct Cms<'a> {
    signer: &'a Signer,
    certs: Vec<Vec<u8>>,
    /// `None`: no signed attributes.
    attrs: Option<Vec<Vec<u8>>>,
    content_type: &'a str,
    /// Content inside the message, with its tag.
    inside: Option<Vec<u8>>,
    sid: Vec<u8>,
    /// How many times the message lists its digest algorithm.
    algorithms: usize,
    /// Attributes that are not signed.
    unsigned: Vec<Vec<u8>>,
    /// What is signed instead of the attributes or the content.
    signed: Option<Vec<u8>>,
}

fn attributes(content: &[u8], more: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut list = vec![
        attribute(CONTENT_TYPE, &[&oid(DATA)]),
        attribute(DIGEST, &[&tlv(OCTET_STRING, &[&Sha256::digest(content)])]),
    ];
    list.extend_from_slice(more);
    list
}

fn issuer_and_serial(who: &str, serial: u8) -> Vec<u8> {
    tlv(SEQUENCE, &[&name(who), &tlv(INTEGER, &[&[serial]])])
}

impl<'a> Cms<'a> {
    /// Signed by `Person`, serial number 7.
    fn new(signer: &'a Signer, cert: &[u8], more: &[Vec<u8>]) -> Self {
        Self {
            signer,
            certs: vec![cert.to_vec()],
            attrs: Some(attributes(&content(), more)),
            content_type: DATA,
            inside: None,
            sid: issuer_and_serial("Person", 7),
            algorithms: 1,
            unsigned: Vec::new(),
            signed: None,
        }
    }

    fn build(&self) -> Vec<u8> {
        let hash = tlv(SEQUENCE, &[&oid(SHA256)]);
        let mut attrs = self.attrs.clone().unwrap_or_default();
        attrs.sort();
        let attrs = attrs.concat();
        let signed = match (&self.signed, &self.attrs) {
            (Some(other), _) => other.clone(),
            (_, Some(_)) => tlv(SET, &[&attrs]),
            (_, None) => content(),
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
        let unsigned = if self.unsigned.is_empty() {
            Vec::new()
        } else {
            let mut list = self.unsigned.clone();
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
                &tlv(OCTET_STRING, &[&self.signer.sign(&signed)]),
                &unsigned,
            ],
        );
        let inside = match &self.inside {
            Some(bytes) => tlv(0xA0, &[bytes]),
            None => Vec::new(),
        };
        let signed_data = tlv(
            SEQUENCE,
            &[
                &version,
                &tlv(SET, &[&hash.repeat(self.algorithms)]),
                &tlv(SEQUENCE, &[&oid(self.content_type), &inside]),
                &tlv(0xA0, &[&self.certs.concat()]),
                &tlv(SET, &[&signer_info]),
            ],
        );
        tlv(
            SEQUENCE,
            &[&oid("1.2.840.113549.1.7.2"), &tlv(0xA0, &[&signed_data])],
        )
    }

    /// The answer when exactly the certificates of the message are trusted roots, one by one.
    fn check(&self, sub_filter: &str) -> (State, Vec<Note>) {
        let _root = TrustedRoot::new(&self.certs[0]);
        let (state, notes, _) = verify_der(self.build(), sub_filter);
        (state, notes)
    }
}

fn verify_der(der: Vec<u8>, sub_filter: &str) -> (State, Vec<Note>, Option<String>) {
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
    let answer = verify_with(
        &CryptoInput {
            bytes: FILE,
            located: &located,
            sha1_message: sub_filter == ADBE_SHA1,
            sub_filter,
            claimed_time: None,
        },
        engine(),
    );
    let state = derive(Facts {
        signed: true,
        shape: Shape::Fine,
        integrity: answer.integrity,
        trust: answer.trust,
        later: Later::Nothing,
    });
    let mut notes = answer.notes;
    notes.retain(|n| *n != Note::RevocationNotChecked);
    (state, notes, answer.signer.map(|s| s.subject))
}

fn v2(value: Vec<u8>) -> Vec<Vec<u8>> {
    vec![attribute(V2, &[&value])]
}

/// A hash of `cert` in an attribute of version 2.
fn named(cert: &[u8]) -> Vec<Vec<u8>> {
    v2(signing(&[&ess(None, &Sha256::digest(cert), &[])]))
}

fn named_v1(cert: &[u8]) -> Vec<Vec<u8>> {
    let hash = sha1(&[cert]).unwrap();
    vec![attribute(V1, &[&signing(&[&ess(None, &hash, &[])])])]
}

#[test]
fn a_signature_that_names_its_certificate_is_valid() {
    for kind in [Kind::Rsa, Kind::Ecdsa] {
        let signer = Signer::new(kind);
        let cert = signer.certificate("Person", 7, "49");
        let own = issuer_serial(&name("Person"), &[7]);
        let with = |algorithm: &str, hash: &[u8]| v2(signing(&[&ess(Some(algorithm), hash, &own)]));
        for more in [
            named(&cert),
            named_v1(&cert),
            [named(&cert), named_v1(&cert)].concat(),
            with(SHA256, &Sha256::digest(&cert)),
            with("2.16.840.1.101.3.4.2.2", &Sha384::digest(&cert)),
            with("2.16.840.1.101.3.4.2.3", &Sha512::digest(&cert)),
            // What this program writes itself.
            v2(signing_certificate_v2(&cert)),
        ] {
            for sub_filter in [ETSI, ADBE] {
                assert_eq!(
                    Cms::new(&signer, &cert, &more).check(sub_filter),
                    (State::Valid, vec![])
                );
            }
        }
    }
}

#[test]
fn an_exchanged_certificate_is_never_valid() {
    let signer = Signer::new(Kind::Rsa);
    let cert = signer.certificate("Person", 7, "49");
    // The same key and even the same identifier; another name; another number.
    let twin = signer.certificate("Person", 7, "48");
    let other = signer.certificate("Somebody Else", 7, "49");
    let own = issuer_serial(&name("Person"), &[7]);
    let full = v2(signing(&[&ess(None, &Sha256::digest(&cert), &own)]));
    let mismatched = |more: &[Vec<u8>], sub_filter: &str| {
        for (wrong, who) in [(&twin, "Person"), (&other, "Somebody Else")] {
            let mut cms = Cms::new(&signer, wrong, more);
            cms.sid = issuer_and_serial(who, 7);
            assert_eq!(
                cms.check(sub_filter),
                (State::Invalid, vec![Note::AnotherCertificate]),
                "{who}"
            );
        }
    };
    for sub_filter in [ETSI, ADBE] {
        mismatched(&named(&cert), sub_filter);
        mismatched(&named_v1(&cert), sub_filter);
        mismatched(&full, sub_filter);
    }
    // One of the two versions names another certificate.
    for more in [
        [named(&cert), named_v1(&twin)].concat(),
        [named(&twin), named_v1(&cert)].concat(),
        // Twice, twice in one, no value, not to be read.
        [named(&cert), named(&cert)].concat(),
        vec![attribute(
            V2,
            &[
                &signing(&[&ess(None, &Sha256::digest(&cert), &[])]),
                &signing(&[&ess(None, &Sha256::digest(&twin), &[])]),
            ],
        )],
        vec![attribute(V2, &[])],
        v2(vec![5, 0]),
        v2(signing(&[])),
        // The wrong issuer beside a wrong hash.
        v2(signing(&[&ess(
            None,
            &Sha256::digest(&twin),
            &issuer_serial(&name("Nobody"), &[7]),
        )])),
    ] {
        let (state, notes) = Cms::new(&signer, &cert, &more).check(ADBE);
        assert_eq!(state, State::Invalid, "{notes:?}");
    }
}

#[test]
fn the_named_certificate_is_found_among_several() {
    let signer = Signer::new(Kind::Rsa);
    let cert = signer.certificate("Person", 7, "49");
    let twin = signer.certificate("Person", 7, "48");
    let other = signer.certificate("Somebody Else", 9, "49");
    let by_key = tlv(0x80, &[KEY_ID]);
    // The same identifier, or a signer named by its key.
    for (second, sid) in [
        (&twin, issuer_and_serial("Person", 7)),
        (&other, by_key.clone()),
        (&twin, by_key),
    ] {
        for certs in [[&cert, second], [second, &cert]] {
            let mut cms = Cms::new(&signer, &cert, &named(&cert));
            cms.certs = certs.map(Clone::clone).to_vec();
            cms.sid = sid.clone();
            {
                let _root = TrustedRoot::new(&cert);
                let (state, notes, who) = verify_der(cms.build(), ETSI);
                assert_eq!((state, notes), (State::Valid, vec![]));
                assert_eq!(who.as_deref(), Some("Person"));
            }
            // Only the other one is trusted: it is not the one that counts.
            let _root = TrustedRoot::new(second);
            let (state, ..) = verify_der(cms.build(), ETSI);
            assert_eq!(state, State::UnknownSigner);
        }
    }
    // Another key under the same identifier does not get in the way.
    let stranger = Signer::new(Kind::Rsa).certificate("Person", 7, "49");
    for certs in [[&cert, &stranger], [&stranger, &cert]] {
        let mut cms = Cms::new(&signer, &cert, &named(&cert));
        cms.certs = certs.map(Clone::clone).to_vec();
        let _root = TrustedRoot::new(&cert);
        assert_eq!(verify_der(cms.build(), ETSI).0, State::Valid);
        cms.certs = vec![stranger.clone()];
        assert_eq!(verify_der(cms.build(), ETSI).0, State::Invalid);
    }
}

#[test]
fn a_hash_that_is_not_known_cannot_be_verified() {
    let signer = Signer::new(Kind::Ecdsa);
    let cert = signer.certificate("Person", 7, "49");
    let sha3 = "2.16.840.1.101.3.4.2.8";
    // An exchanged certificate looks the same, so not even version 1 beside it helps.
    let unknown = v2(signing(&[&ess(Some(sha3), &[1; 32], &[])]));
    for more in [unknown.clone(), [unknown, named_v1(&cert)].concat()] {
        for sub_filter in [ETSI, ADBE] {
            assert_eq!(
                Cms::new(&signer, &cert, &more).check(sub_filter),
                (
                    State::CannotVerify,
                    vec![Note::SigningCertificateNotChecked(sha3.into())]
                )
            );
        }
    }
}

/// RFC 5035 makes a wrong hash invalid; what is wrong beside a right one is a reservation.
#[test]
fn a_fault_beside_the_right_hash_is_a_reservation() {
    let signer = Signer::new(Kind::Rsa);
    let cert = signer.certificate("Person", 7, "49");
    let hash = Sha256::digest(&cert);
    let with = |tail: &[u8]| v2(signing(&[&ess(None, &hash, tail)]));
    for (more, note) in [
        (
            with(&issuer_serial(&name("Person"), &[8])),
            Note::IssuerSerial,
        ),
        (
            with(&issuer_serial(&name("Nobody"), &[7])),
            Note::IssuerSerial,
        ),
        (
            v2(signing(&[&ess(None, &hash, &[]), &[5, 0]])),
            Note::SigningCertificateRest,
        ),
    ] {
        for sub_filter in [ETSI, ADBE] {
            assert_eq!(
                Cms::new(&signer, &cert, &more).check(sub_filter),
                (State::Qualified, vec![note.clone()])
            );
        }
    }
}

/// The time the system takes for a signature grows with the square of the number of attributes:
/// this file took minutes. The bound is far from both.
#[test]
fn a_flood_of_attributes_is_not_checked() {
    let signer = Signer::new(Kind::Rsa);
    let certs: Vec<Vec<u8>> = (41..49)
        .map(|year| signer.certificate("Person", 7, &year.to_string()))
        .collect();
    let junk = |count: usize| -> Vec<Vec<u8>> {
        let kind = |n| format!("1.2.3.{}", n + 200);
        (0..count)
            .map(|n| attribute(&kind(n), &[&[5, 0]]))
            .collect()
    };
    let values = |count: usize| attribute("1.2.3.4", &vec![&[5u8, 0][..]; count]);
    let mut cms = Cms::new(&signer, &certs[0], &named(&certs[0]));
    let ordinary = cms.attrs.clone().unwrap();
    let start = std::time::Instant::now();
    for (signed, unsigned) in [
        (junk(100_000), vec![]),
        (vec![values(100_000)], vec![]),
        (vec![], junk(100_000)),
        (vec![], vec![values(100_000)]),
        (junk(MAX_ATTRIBUTES - 2), vec![]),
        (vec![], junk(MAX_ATTRIBUTES - 2)),
    ] {
        cms.certs = certs.clone();
        cms.attrs = Some([ordinary.clone(), signed].concat());
        cms.unsigned = unsigned;
        assert_eq!(cms.check(ETSI), (State::CannotVerify, vec![Note::TooLarge]));
    }
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    // The most that is allowed.
    cms.attrs = Some([ordinary, junk(MAX_ATTRIBUTES - 3)].concat());
    cms.unsigned = Vec::new();
    assert_eq!(cms.check(ETSI), (State::Valid, vec![]));
}

/// The whole file is hashed once for each digest algorithm the message lists.
#[test]
fn a_flood_of_digest_algorithms_is_not_checked() {
    let signer = Signer::new(Kind::Rsa);
    let cert = signer.certificate("Person", 7, "49");
    let mut cms = Cms::new(&signer, &cert, &named(&cert));
    for (count, state) in [
        (2, State::Valid),
        (MAX_ALGORITHMS, State::Valid),
        (MAX_ALGORITHMS + 1, State::CannotVerify),
        (100_000, State::CannotVerify),
    ] {
        cms.algorithms = count;
        let (found, notes) = cms.check(ETSI);
        assert_eq!(found, state, "{notes:?}");
        assert_eq!(notes.contains(&Note::TooLarge), state != State::Valid);
    }
}

#[test]
fn a_key_is_asked_once() {
    let signer = Signer::new(Kind::Rsa);
    let mut certs: Vec<Vec<u8>> = (41..49)
        .map(|year| signer.certificate("Person", 7, &year.to_string()))
        .collect();
    certs.push(Signer::new(Kind::Ecdsa).certificate("Person", 7, "49"));
    let contexts = || -> Vec<Cert> {
        certs
            .iter()
            .map(|der| {
                // SAFETY: the bytes are valid for the call; the guard frees the context.
                let cert = unsafe {
                    CertCreateCertificateContext(ENCODING, der.as_ptr(), der.len() as u32)
                };
                assert!(!cert.is_null());
                Cert(cert)
            })
            .collect()
    };
    // The attributes name the last twin.
    let value = signing(&[&ess(None, &Sha256::digest(&certs[7]), &[])]);
    let attrs = [Attr {
        oid: V2.into(),
        values: vec![&value],
    }];
    let mut asked = 0;
    let (cert, answer) = verified_with(contexts(), &attrs, |_| {
        asked += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!((asked, cert.der()), (1, &certs[7][..]));
    assert!(matches!(answer, Ok(Binding::Named(_))));
    // Nothing fits: one question for each of the two keys, and the first error.
    let mut asked = 0;
    let (cert, answer) = verified_with(contexts(), &attrs, |_| {
        asked += 1;
        Err(asked)
    })
    .unwrap();
    assert_eq!((asked, cert.der()), (2, &certs[0][..]));
    assert_eq!(answer, Err(1));
}

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CertCreateCertificateContext(encoding: u32, der: *const u8, len: u32) -> *const CertContext;
}

#[test]
fn only_pades_demands_the_signing_certificate() {
    let signer = Signer::new(Kind::Rsa);
    let cert = signer.certificate("Person", 7, "49");
    let mut cms = Cms::new(&signer, &cert, &[]);
    for attrs in [cms.attrs.clone(), None] {
        cms.attrs = attrs;
        assert_eq!(
            cms.check(ETSI),
            (State::Qualified, vec![Note::NoSigningCertificate])
        );
        assert_eq!(cms.check(ADBE), (State::Valid, vec![]));
    }
}

#[test]
fn the_content_type_must_be_that_of_the_message() {
    let signer = Signer::new(Kind::Rsa);
    let cert = signer.certificate("Person", 7, "49");
    let digest = || attribute(DIGEST, &[&tlv(OCTET_STRING, &[&Sha256::digest(content())])]);
    let kind = |values: &[&[u8]]| attribute(CONTENT_TYPE, values);
    let (data, token) = (oid(DATA), oid(TOKEN));
    let mut cms = Cms::new(&signer, &cert, &[]);
    for attrs in [
        vec![digest()],
        vec![kind(&[&token]), digest()],
        vec![kind(&[&data]), kind(&[&data]), digest()],
        vec![kind(&[&data]), kind(&[&token]), digest()],
        vec![kind(&[&data, &token]), digest()],
        vec![kind(&[]), digest()],
    ] {
        cms.attrs = Some([attrs, named(&cert)].concat());
        let (state, notes) = cms.check(ADBE);
        assert_eq!(state, State::Invalid, "{notes:?}");
    }
    // A message about something else, with a right attribute and without any.
    cms.content_type = TOKEN;
    for attrs in [Some(vec![kind(&[&token]), digest()]), None] {
        cms.attrs = attrs;
        let (state, notes) = cms.check(ADBE);
        assert_eq!(state, State::Invalid, "{notes:?}");
    }
}

#[test]
fn the_digest_must_be_there_once() {
    let signer = Signer::new(Kind::Rsa);
    let cert = signer.certificate("Person", 7, "49");
    let right = tlv(OCTET_STRING, &[&Sha256::digest(content())]);
    let wrong = tlv(OCTET_STRING, &[&Sha256::digest(b"something else")]);
    let one = |v: &[u8]| attribute(DIGEST, &[v]);
    let mut cms = Cms::new(&signer, &cert, &[]);
    for digests in [
        vec![],
        vec![one(&right), one(&right)],
        vec![one(&right), one(&wrong)],
        vec![attribute(DIGEST, &[&right, &wrong])],
        vec![attribute(DIGEST, &[&wrong, &right])],
        vec![attribute(DIGEST, &[])],
        vec![one(&tlv(OCTET_STRING, &[]))],
        vec![one(&wrong)],
    ] {
        let mut attrs = vec![attribute(CONTENT_TYPE, &[&oid(DATA)])];
        attrs.extend(digests);
        attrs.extend(named(&cert));
        cms.attrs = Some(attrs);
        let (state, notes) = cms.check(ADBE);
        assert!(
            matches!(state, State::Invalid | State::Modified),
            "{state:?} {notes:?}"
        );
    }
}

#[test]
fn a_set_of_no_attributes_does_not_replace_the_content() {
    let signer = Signer::new(Kind::Rsa);
    let cert = signer.certificate("Person", 7, "49");
    let mut cms = Cms::new(&signer, &cert, &[]);
    // The signature is over the empty set, so it says nothing about the file.
    cms.attrs = Some(Vec::new());
    let (state, notes) = cms.check(ADBE);
    assert!(
        matches!(state, State::Invalid | State::Modified),
        "{notes:?}"
    );
}

/// The system hashes the content inside a message and then the file. A signature over a long text
/// would be right for a file that is only its end.
#[test]
fn content_inside_a_detached_message_is_refused() {
    let signer = Signer::new(Kind::Rsa);
    let cert = signer.certificate("Person", 7, "49");
    let outside = content();
    let other = b"something else that was signed, ".to_vec();
    let both = [&other[..], &outside].concat();
    let mut cms = Cms::new(&signer, &cert, &[]);
    // In one string, and (BER) in two parts of one.
    let whole = tlv(OCTET_STRING, &[&other]);
    let parts = tlv(
        0x24,
        &[
            &tlv(OCTET_STRING, &[&other[..9]]),
            &tlv(OCTET_STRING, &[&other[9..]]),
        ],
    );
    for inside in [whole, parts] {
        cms.inside = Some(inside);
        for hashed in [&both, &outside, &other] {
            for attrs in [Some(attributes(hashed, &named(&cert))), None] {
                cms.signed = attrs.is_none().then(|| hashed.clone());
                cms.attrs = attrs;
                for sub_filter in [ADBE, ETSI] {
                    assert_eq!(
                        cms.check(sub_filter),
                        (State::Invalid, vec![Note::ContentInside])
                    );
                }
            }
        }
    }
}

#[test]
fn the_sha1_message_follows_the_same_rules() {
    let signer = Signer::new(Kind::Rsa);
    let cert = signer.certificate("Person", 7, "49");
    let twin = signer.certificate("Person", 7, "48");
    let inside = sha1(&[&content()]).unwrap().to_vec();
    let mut cms = Cms::new(&signer, &cert, &[]);
    cms.inside = Some(tlv(OCTET_STRING, &[&inside]));
    let weak = Note::WeakDigest("SHA-1".into());
    for attrs in [
        None,
        Some(attributes(&inside, &[])),
        Some(attributes(&inside, &named(&cert))),
    ] {
        cms.signed = attrs.is_none().then(|| inside.clone());
        cms.attrs = attrs;
        assert_eq!(cms.check(ADBE_SHA1), (State::Qualified, vec![weak.clone()]));
    }
    cms.signed = None;
    cms.attrs = Some(attributes(&inside, &named(&twin)));
    assert_eq!(
        cms.check(ADBE_SHA1),
        (State::Invalid, vec![weak, Note::AnotherCertificate])
    );
    cms.attrs = None;
    cms.signed = Some(inside);
    cms.content_type = TOKEN;
    let (state, notes) = cms.check(ADBE_SHA1);
    assert!(
        matches!(state, State::Invalid | State::Modified),
        "{state:?} {notes:?}"
    );
}
