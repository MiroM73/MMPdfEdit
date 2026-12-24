use super::*;
use crate::der::tests::{oid, tlv};

const NAMED: Binding = Binding::Named(Faults {
    issuer_serial: false,
    rest: false,
});
const ODD_ISSUER: Binding = Binding::Named(Faults {
    issuer_serial: true,
    rest: false,
});
const ODD_REST: Binding = Binding::Named(Faults {
    issuer_serial: false,
    rest: true,
});

/// `Name` with one common name of this kind of string.
fn name(tag: u8, text: &[u8]) -> Vec<u8> {
    let part = tlv(SEQUENCE, &[&oid("2.5.4.3"), &tlv(tag, &[text])]);
    tlv(SEQUENCE, &[&tlv(SET, &[&part])])
}

/// The start of a certificate, as far as it is read here.
fn cert(serial: &[u8], issuer: &[u8]) -> Vec<u8> {
    let tbs = tlv(
        SEQUENCE,
        &[
            &tlv(0xA0, &[&tlv(INTEGER, &[&[2]])]),
            &tlv(INTEGER, &[serial]),
            &tlv(SEQUENCE, &[&oid("1.2.840.113549.1.1.11")]),
            issuer,
        ],
    );
    tlv(SEQUENCE, &[&tbs, &tlv(0x03, &[&[0; 200]])])
}

/// `IssuerSerial`.
pub(crate) fn issuer_serial(issuer: &[u8], serial: &[u8]) -> Vec<u8> {
    tlv(
        SEQUENCE,
        &[
            &tlv(SEQUENCE, &[&tlv(0xA4, &[issuer])]),
            &tlv(INTEGER, &[serial]),
        ],
    )
}

/// `ESSCertIDv2`; without `algorithm` it is an `ESSCertID` or has the default.
pub(crate) fn ess(algorithm: Option<&str>, hash: &[u8], issuer_serial: &[u8]) -> Vec<u8> {
    let algorithm = algorithm.map_or(Vec::new(), |a| tlv(SEQUENCE, &[&oid(a)]));
    tlv(
        SEQUENCE,
        &[&algorithm, &tlv(OCTET_STRING, &[hash]), issuer_serial],
    )
}

/// `SigningCertificate` / `SigningCertificateV2` of these certificates.
pub(crate) fn signing(ids: &[&[u8]]) -> Vec<u8> {
    tlv(SEQUENCE, &[&tlv(SEQUENCE, ids)])
}

fn attr<'a>(oid: &str, values: &[&'a [u8]]) -> Attr<'a> {
    Attr {
        oid: oid.into(),
        values: values.to_vec(),
    }
}

const OWN_SHA1: [u8; 20] = [0x51; 20];

fn bound(der: &[u8], list: &[(&str, &[u8])]) -> Binding {
    let attrs: Vec<Attr> = list.iter().map(|(o, v)| attr(o, &[v])).collect();
    let sha1 = Some(OWN_SHA1);
    signing_certificate(&attrs, &Certificate { der, sha1 })
}

fn v2(der: &[u8], value: &[u8]) -> Binding {
    bound(der, &[(SIGNING_CERTIFICATE_V2, value)])
}

fn sample() -> Vec<u8> {
    cert(&[0x12, 0x34], &name(0x13, b"Test CA"))
}

#[test]
fn every_known_hash_names_the_certificate() {
    let der = sample();
    let hashes: [(Option<&str>, Vec<u8>); 6] = [
        (None, Sha256::digest(&der).to_vec()),
        (Some(SHA256), Sha256::digest(&der).to_vec()),
        (
            Some("2.16.840.1.101.3.4.2.4"),
            Sha224::digest(&der).to_vec(),
        ),
        (
            Some("2.16.840.1.101.3.4.2.2"),
            Sha384::digest(&der).to_vec(),
        ),
        (
            Some("2.16.840.1.101.3.4.2.3"),
            Sha512::digest(&der).to_vec(),
        ),
        (Some("1.3.14.3.2.26"), OWN_SHA1.to_vec()),
    ];
    for (algorithm, hash) in &hashes {
        assert_eq!(
            v2(&der, &signing(&[&ess(*algorithm, hash, &[])])),
            NAMED,
            "{algorithm:?}"
        );
        // Another hash, one cut short, an empty one and one with a byte more.
        let mut other = hash.clone();
        other[3] ^= 1;
        let longer = [hash.as_slice(), &[0]].concat();
        for wrong in [&other[..], &hash[..hash.len() - 1], &[], &longer] {
            assert_eq!(
                v2(&der, &signing(&[&ess(*algorithm, wrong, &[])])),
                Binding::Another,
                "{algorithm:?}"
            );
        }
    }
    // The hash of one algorithm under the name of another.
    let wrong = ess(Some("2.16.840.1.101.3.4.2.2"), &hashes[0].1, &[]);
    assert_eq!(v2(&der, &signing(&[&wrong])), Binding::Another);
    // NULL as the parameters.
    let algorithm = tlv(SEQUENCE, &[&oid(SHA256), &[0x05, 0x00]]);
    let id = tlv(SEQUENCE, &[&algorithm, &tlv(OCTET_STRING, &[&hashes[0].1])]);
    assert_eq!(v2(&der, &signing(&[&id])), NAMED);
}

#[test]
fn a_hash_nobody_knows_is_not_checked() {
    let der = sample();
    let sha3 = signing(&[&ess(Some("2.16.840.1.101.3.4.2.8"), &[1; 32], &[])]);
    let unknown = Binding::UnknownHash("2.16.840.1.101.3.4.2.8".into());
    assert_eq!(v2(&der, &sha3), unknown);
    // Version 1 beside it is right: still not checked. It is wrong: another certificate.
    let right = signing(&[&ess(None, &OWN_SHA1, &[])]);
    let wrong = signing(&[&ess(None, &[0; 20], &[])]);
    let both = |v1: &[u8]| {
        bound(
            &der,
            &[(SIGNING_CERTIFICATE_V2, &sha3), (SIGNING_CERTIFICATE, v1)],
        )
    };
    assert_eq!(both(&right), unknown);
    assert_eq!(both(&wrong), Binding::Another);
    // A wrong serial number beside it changes nothing: the hash decides.
    let id = ess(
        Some("2.16.840.1.101.3.4.2.8"),
        &[1; 32],
        &issuer_serial(&name(0x13, b"Test CA"), &[0x12, 0x35]),
    );
    assert_eq!(v2(&der, &signing(&[&id])), unknown);
}

#[test]
fn both_versions_must_name_the_certificate() {
    let der = sample();
    let good1 = signing(&[&ess(None, &OWN_SHA1, &[])]);
    let good2 = signing(&[&ess(None, &Sha256::digest(&der), &[])]);
    let bad = signing(&[&ess(None, &[9; 32], &[])]);
    let both = |a: &[u8], b: &[u8]| {
        bound(
            &der,
            &[(SIGNING_CERTIFICATE, a), (SIGNING_CERTIFICATE_V2, b)],
        )
    };
    assert_eq!(both(&good1, &good2), NAMED);
    assert_eq!(both(&bad, &good2), Binding::Another);
    assert_eq!(both(&good1, &bad), Binding::Another);
    assert_eq!(bound(&der, &[(SIGNING_CERTIFICATE, &good1)]), NAMED);
    assert_eq!(bound(&der, &[]), Binding::Missing);
    // A fault in either of them stays.
    let odd = signing(&[&ess(None, &OWN_SHA1, &[5, 0])]);
    assert_eq!(both(&odd, &good2), ODD_ISSUER);
    // Without SHA-1 of the system version 1 is not checked.
    let attrs = [attr(SIGNING_CERTIFICATE, &[&good1])];
    let no_sha1 = Certificate {
        der: &der,
        sha1: None,
    };
    assert_eq!(
        signing_certificate(&attrs, &no_sha1),
        Binding::UnknownHash("SHA-1".into())
    );
}

#[test]
fn the_issuer_and_the_serial_number_must_be_those_of_the_certificate() {
    let der = cert(&[0x12, 0x34], &name(0x13, b"Test  CA"));
    let hash = Sha256::digest(&der);
    let with = |tail: &[u8]| v2(&der, &signing(&[&ess(None, &hash, tail)]));
    let serial = [0x12, 0x34];
    assert_eq!(
        with(&issuer_serial(&name(0x13, b"Test  CA"), &serial)),
        NAMED
    );
    // The same name written anew.
    for (tag, text) in [
        (0x0C, &b"test ca"[..]),
        (0x14, b"Test CA"),
        (0x1E, b"\0T\0e\0s\0t\0 \0C\0A"),
        (0x1C, b"\0\0\0T\0\0\0e\0\0\0s\0\0\0t\0\0\0 \0\0\0C\0\0\0A"),
    ] {
        assert_eq!(
            with(&issuer_serial(&name(tag, text), &serial)),
            NAMED,
            "{tag}"
        );
    }
    assert_eq!(
        with(&issuer_serial(&name(0x13, b"Test  CA"), &[0, 0x12, 0x34])),
        NAMED
    );
    let own = name(0x13, b"Test  CA");
    let direct = tlv(0xA4, &[&own]);
    let number = tlv(INTEGER, &[&serial]);
    for wrong in [
        issuer_serial(&own, &[0x12, 0x35]),
        issuer_serial(&own, &[0x34]),
        issuer_serial(&own, &[]),
        issuer_serial(&name(0x13, b"Other CA"), &serial),
        issuer_serial(&tlv(SEQUENCE, &[]), &serial),
        // Two names, another kind of name, no name, one byte more.
        tlv(SEQUENCE, &[&tlv(SEQUENCE, &[&direct, &direct]), &number]),
        tlv(
            SEQUENCE,
            &[&tlv(SEQUENCE, &[&tlv(0x82, &[b"a.example"])]), &number],
        ),
        tlv(SEQUENCE, &[&tlv(SEQUENCE, &[]), &number]),
        tlv(SEQUENCE, &[&tlv(SEQUENCE, &[&direct]), &number, &number]),
        // The name tagged implicitly, an `issuerUID`, something else altogether.
        tlv(
            SEQUENCE,
            &[
                &tlv(SEQUENCE, &[&tlv(0xA4, &[single(&own, SEQUENCE).unwrap()])]),
                &number,
            ],
        ),
        tlv(
            SEQUENCE,
            &[&tlv(SEQUENCE, &[&direct]), &number, &tlv(0x03, &[&[0, 1]])],
        ),
        vec![5, 0],
        vec![0x30],
        [issuer_serial(&own, &serial), vec![5, 0]].concat(),
    ] {
        assert_eq!(with(&wrong), ODD_ISSUER, "{wrong:02X?}");
        // With a wrong hash it is another certificate all the same.
        let id = ess(None, &[1; 32], &wrong);
        assert_eq!(v2(&der, &signing(&[&id])), Binding::Another);
    }
    // A name of two parts is not the same as one part of it, and the order counts.
    let part = |t: &[u8]| tlv(SET, &[&tlv(SEQUENCE, &[&oid("2.5.4.3"), &tlv(0x13, &[t])])]);
    let two = [part(b"A"), part(b"B")].concat();
    assert!(!same_name(&two, &part(b"A")));
    assert!(!same_name(&two, &[part(b"B"), part(b"A")].concat()));
    assert!(same_name(&two, &[part(b"a"), part(b"b")].concat()));
}

#[test]
fn the_public_key_of_a_certificate_is_found() {
    let empty = tlv(SEQUENCE, &[]);
    let key = tlv(SEQUENCE, &[b"\x05\x00"]);
    let number = tlv(INTEGER, &[&[7]]);
    let version = tlv(0xA0, &[&tlv(INTEGER, &[&[2]])]);
    let e = &empty[..];
    for start in [&version[..], &[]] {
        let tbs = tlv(SEQUENCE, &[start, &number, e, e, e, e, &key]);
        let der = tlv(SEQUENCE, &[&tbs]);
        assert_eq!(public_key(&der), Some(&[5u8, 0][..]));
    }
    assert_eq!(
        public_key(&tlv(SEQUENCE, &[&tlv(SEQUENCE, &[&number])])),
        None
    );
    assert_eq!(public_key(&[]), None);
}

#[test]
fn the_digest_algorithms_of_a_message_are_counted() {
    let algorithm = tlv(SEQUENCE, &[&oid(SHA256)]);
    let indefinite = |tag: u8, parts: &[&[u8]]| -> Vec<u8> {
        [&[tag, 0x80][..], &parts.concat(), &[0, 0]].concat()
    };
    let long = |tag: u8, parts: &[&[u8]]| -> Vec<u8> {
        let body = parts.concat();
        let length = (body.len() as u32).to_be_bytes();
        [&[tag, 0x84][..], &length, &body].concat()
    };
    type Write = fn(u8, &[&[u8]]) -> Vec<u8>;
    for write in [tlv as Write, indefinite, long] {
        for (count, expected) in [(0, 0), (1, 1), (8, 8), (9, 9), (500, 9)] {
            let list = write(SET, &[&algorithm.repeat(count)]);
            let data = write(SEQUENCE, &[&tlv(INTEGER, &[&[1]]), &list, &algorithm]);
            let message = write(
                SEQUENCE,
                &[&oid("1.2.840.113549.1.7.2"), &write(0xA0, &[&data])],
            );
            assert_eq!(digest_algorithms(&message, 8), Some(expected));
            // Cut anywhere: no panic.
            for end in 0..message.len().min(200) {
                let _ = digest_algorithms(&message[..end], 8);
            }
        }
    }
    assert_eq!(digest_algorithms(&[0x30, 0xFF, 1], 8), None);
}

#[test]
fn numbers_lose_only_needless_bytes() {
    assert_eq!(minimal(&[0, 0, 1]), [1]);
    assert_eq!(minimal(&[0, 0x80]), [0, 0x80]);
    assert_eq!(minimal(&[0xFF, 0x80]), [0x80]);
    assert_eq!(minimal(&[0xFF, 0x7F]), [0xFF, 0x7F]);
    assert_eq!(minimal(&[0]), [0]);
    assert!(minimal(&[]).is_empty());
}

#[test]
fn an_attribute_that_cannot_be_read_names_nothing() {
    let der = sample();
    let hash = Sha256::digest(&der);
    let id = ess(None, &hash, &[]);
    let good = signing(&[&id]);
    // The first of two counts, the second must be readable.
    let other = ess(None, &[1; 32], &[]);
    assert_eq!(v2(&der, &signing(&[&id, &other])), NAMED);
    assert_eq!(v2(&der, &signing(&[&other, &id])), Binding::Another);
    assert_eq!(v2(&der, &signing(&[&id, &[0x05, 0]])), ODD_REST);
    assert_eq!(v2(&der, &signing(&[&id, &[0x30]])), ODD_REST);
    assert_eq!(v2(&der, &signing(&[&[0x05, 0], &id])), Binding::Another);
    assert_eq!(v2(&der, &signing(&[&other, &[0x05, 0]])), Binding::Another);
    // Policies are allowed, nothing after them.
    let certs = tlv(SEQUENCE, &[&id]);
    let policy = tlv(SEQUENCE, &[&oid("1.2.3")]);
    let policies = tlv(SEQUENCE, &[&policy]);
    let more = |parts: &[&[u8]]| v2(&der, &tlv(SEQUENCE, parts));
    assert_eq!(more(&[&certs, &policies]), NAMED);
    assert_eq!(more(&[&certs, &policies, &policies]), ODD_REST);
    assert_eq!(more(&[&certs, &[0x05, 0]]), ODD_REST);
    assert_eq!(more(&[]), Binding::Another);
    assert_eq!(v2(&der, &signing(&[])), Binding::Another);
    assert_eq!(v2(&der, &[]), Binding::Another);
    assert_eq!(v2(&der, &[&good[..], &[0]].concat()), Binding::Another);
    // Version 1 has no algorithm.
    let named = signing(&[&ess(Some(SHA256), &hash, &[])]);
    assert_eq!(
        bound(&der, &[(SIGNING_CERTIFICATE, &named)]),
        Binding::Another
    );
    // Cut anywhere, or with any byte changed: never a panic, and never another certificate named.
    for end in 0..good.len() {
        assert_eq!(v2(&der, &good[..end]), Binding::Another, "{end}");
    }
    for at in 0..good.len() {
        for bit in 0..8 {
            let mut bad = good.clone();
            bad[at] ^= 1 << bit;
            assert_ne!(v2(&der, &bad), NAMED, "{at} {bit}");
        }
    }
    // Twice, twice in one attribute, and without a value.
    let check = |attrs: &[Attr]| {
        signing_certificate(
            attrs,
            &Certificate {
                der: &der,
                sha1: None,
            },
        )
    };
    let v = SIGNING_CERTIFICATE_V2;
    assert_eq!(check(&[attr(v, &[&good])]), NAMED);
    assert_eq!(
        check(&[attr(v, &[&good]), attr(v, &[&good])]),
        Binding::Another
    );
    assert_eq!(check(&[attr(v, &[&good, &good])]), Binding::Another);
    assert_eq!(check(&[attr(v, &[])]), Binding::Another);
}

#[test]
fn the_content_type_and_the_digest_are_there_once() {
    let data = oid(ID_DATA);
    let stamp = oid("1.2.840.113549.1.9.16.1.4");
    let digest = tlv(OCTET_STRING, &[&[7; 32]]);
    fn t<'a>(values: &[&'a [u8]]) -> Attr<'a> {
        attr(CONTENT_TYPE, values)
    }
    fn d<'a>(values: &[&'a [u8]]) -> Attr<'a> {
        attr(MESSAGE_DIGEST, values)
    }
    let ok = |attrs: &[Attr]| message_fault(attrs, ID_DATA, ID_DATA);
    assert_eq!(ok(&[]), None);
    assert_eq!(ok(&[t(&[&data]), d(&[&digest])]), None);
    let long = [&data[..], &[0]].concat();
    for wrong in [
        vec![d(&[&digest])],
        vec![t(&[&stamp]), d(&[&digest])],
        vec![t(&[&data]), t(&[&data]), d(&[&digest])],
        vec![t(&[&data, &data]), d(&[&digest])],
        vec![t(&[]), d(&[&digest])],
        vec![t(&[&long]), d(&[&digest])],
        vec![t(&[&digest]), d(&[&digest])],
    ] {
        assert_eq!(ok(&wrong), Some(Note::ContentType));
    }
    let empty = tlv(OCTET_STRING, &[]);
    for wrong in [
        vec![t(&[&data])],
        vec![t(&[&data]), d(&[&digest]), d(&[&digest])],
        vec![t(&[&data]), d(&[&digest, &digest])],
        vec![t(&[&data]), d(&[])],
        vec![t(&[&data]), d(&[&data])],
        vec![t(&[&data]), d(&[&empty])],
    ] {
        assert_eq!(ok(&wrong), Some(Note::DigestAttribute));
    }
    // A message of another type, whatever its attributes say.
    let token = "1.2.840.113549.1.9.16.1.4";
    assert_eq!(message_fault(&[], token, ID_DATA), Some(Note::ContentType));
    assert_eq!(
        message_fault(&[t(&[&stamp]), d(&[&digest])], token, ID_DATA),
        Some(Note::ContentType)
    );
    // The other way round: a time stamp is asked for.
    let ok = |attrs: &[Attr], kind: &str| message_fault(attrs, kind, token);
    assert_eq!(ok(&[t(&[&stamp]), d(&[&digest])], token), None);
    assert_eq!(ok(&[t(&[&stamp])], token), Some(Note::DigestAttribute));
    for (attrs, kind) in [
        (vec![], token),
        (vec![t(&[&data]), d(&[&digest])], token),
        (vec![t(&[&stamp]), d(&[&digest])], ID_DATA),
        (vec![t(&[&data]), d(&[&digest])], ID_DATA),
        (vec![t(&[&stamp]), t(&[&stamp]), d(&[&digest])], token),
    ] {
        assert_eq!(ok(&attrs, kind), Some(Note::ContentType));
    }
}
