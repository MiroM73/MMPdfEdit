//! What a time stamp token and the answer of a server may look like (#173), and what is refused.

use super::*;
use crate::der::tests::oid;

/// The fields of a `TSTInfo`, each in DER; every test changes one.
pub(crate) struct Fields {
    pub version: Vec<u8>,
    pub policy: Vec<u8>,
    pub imprint: Vec<u8>,
    pub serial: Vec<u8>,
    pub time: Vec<u8>,
    /// What follows the time: accuracy, ordering, nonce, tsa, extensions.
    pub rest: Vec<Vec<u8>>,
}

pub(crate) fn imprint(algorithm: &str, hash: &[u8]) -> Vec<u8> {
    let id = tlv(SEQUENCE, &[&oid(algorithm), &[5, 0]]);
    tlv(SEQUENCE, &[&id, &tlv(OCTET_STRING, &[hash])])
}

fn time(text: &str) -> Vec<u8> {
    tlv(GENERALIZED_TIME, &[text.as_bytes()])
}

impl Fields {
    pub(crate) fn new(imprint: Vec<u8>, when: &str) -> Self {
        Self {
            version: tlv(INTEGER, &[&[1]]),
            policy: oid("1.2.3.4.1"),
            imprint,
            serial: tlv(INTEGER, &[&[0x12, 0x34]]),
            time: time(when),
            rest: Vec::new(),
        }
    }

    pub(crate) fn der(&self) -> Vec<u8> {
        let rest = self.rest.concat();
        tlv(
            SEQUENCE,
            &[
                &self.version,
                &self.policy,
                &self.imprint,
                &self.serial,
                &self.time,
                &rest,
            ],
        )
    }
}

fn fields() -> Fields {
    Fields::new(imprint(SHA256, &Sha256::digest(b"data")), "20261224101112Z")
}

fn read(change: impl FnOnce(&mut Fields)) -> Option<TstInfo> {
    let mut fields = fields();
    change(&mut fields);
    TstInfo::read(&fields.der())
}

const WHEN: i64 = 1_798_107_072;

#[test]
fn an_ordinary_token_content_is_read() {
    let info = read(|_| {}).unwrap();
    assert_eq!(
        (info.time, info.margin, info.nonce.clone()),
        (WHEN, 0, None)
    );
    assert_eq!(info.stamps(&[b"da", b"ta"]), Some(true));
    assert_eq!(info.stamps(&[b"data "]), Some(false));
    let info = read(|f| {
        f.rest = vec![
            tlv(
                SEQUENCE,
                &[
                    &tlv(INTEGER, &[&[2]]),
                    &tlv(0x80, &[&[100]]),
                    &tlv(0x81, &[&[1]]),
                ],
            ),
            tlv(BOOLEAN, &[&[0xFF]]),
            tlv(INTEGER, &[&[0, 0x80]]),
            tlv(0xA0, &[&tlv(0xA4, &[&tlv(SEQUENCE, &[])])]),
            tlv(
                0xA1,
                &[&tlv(
                    SEQUENCE,
                    &[&oid("1.2.3"), &tlv(OCTET_STRING, &[b"x"])],
                )],
            ),
        ];
        f.time = time("20261224101112.25Z");
    })
    .unwrap();
    assert_eq!((info.time, info.latest()), (WHEN, WHEN + 4));
    assert_eq!(info.nonce.as_deref(), Some(&[0, 0x80][..]));
}

#[test]
fn only_sha2_digests_prove_something() {
    for (algorithm, hash) in [
        (SHA256, Sha256::digest(b"data").to_vec()),
        (SHA384, Sha384::digest(b"data").to_vec()),
        (SHA512, Sha512::digest(b"data").to_vec()),
    ] {
        let info = read(|f| f.imprint = imprint(algorithm, &hash)).unwrap();
        assert_eq!(info.stamps(&[b"data"]), Some(true));
        assert_eq!(info.stamps(&[b"Data"]), Some(false));
    }
    for (algorithm, length) in [
        ("1.3.14.3.2.26", 20),
        ("2.16.840.1.101.3.4.2.4", 28),
        ("1.2.840.113549.2.5", 16),
        ("2.16.840.1.101.3.4.2.8", 32),
    ] {
        let info = read(|f| f.imprint = imprint(algorithm, &vec![7; length])).unwrap();
        assert_eq!(info.stamps(&[b"data"]), None, "{algorithm}");
    }
}

#[test]
fn a_content_that_is_not_as_the_standard_says_is_refused() {
    type Change = Box<dyn FnOnce(&mut Fields)>;
    let rest = |parts: Vec<Vec<u8>>| -> Change { Box::new(move |f| f.rest = parts) };
    let int = |n: &[u8]| tlv(INTEGER, &[n]);
    let critical = |value: u8| {
        let one = [
            &oid("1.2.3")[..],
            &tlv(BOOLEAN, &[&[value]]),
            &tlv(OCTET_STRING, &[]),
        ]
        .concat();
        tlv(0xA1, &[&tlv(SEQUENCE, &[&one])])
    };
    let changes: Vec<(&str, Change)> = vec![
        ("version 2", Box::new(|f| f.version = tlv(INTEGER, &[&[2]]))),
        ("version 0", Box::new(|f| f.version = tlv(INTEGER, &[&[0]]))),
        (
            "long version",
            Box::new(|f| f.version = tlv(INTEGER, &[&[0, 1]])),
        ),
        ("no version", Box::new(|f| f.version.clear())),
        ("no policy", Box::new(|f| f.policy.clear())),
        ("empty policy", Box::new(|f| f.policy = tlv(OID, &[]))),
        ("no imprint", Box::new(|f| f.imprint.clear())),
        (
            "short hash",
            Box::new(|f| f.imprint = imprint(SHA256, &[7; 31])),
        ),
        (
            "long hash",
            Box::new(|f| f.imprint = imprint(SHA256, &[7; 33])),
        ),
        (
            "hash of another length",
            Box::new(|f| f.imprint = imprint(SHA512, &[7; 32])),
        ),
        (
            "empty hash",
            Box::new(|f| f.imprint = imprint("1.2.3", &[])),
        ),
        (
            "parameters",
            Box::new(|f| {
                let id = tlv(SEQUENCE, &[&oid(SHA256), &tlv(INTEGER, &[&[1]])]);
                f.imprint = tlv(SEQUENCE, &[&id, &tlv(OCTET_STRING, &[&[7; 32]])]);
            }),
        ),
        (
            "more in the imprint",
            Box::new(|f| {
                let id = tlv(SEQUENCE, &[&oid(SHA256)]);
                f.imprint = tlv(SEQUENCE, &[&id, &tlv(OCTET_STRING, &[&[7; 32]]), &[5, 0]]);
            }),
        ),
        ("no serial", Box::new(|f| f.serial.clear())),
        ("empty serial", Box::new(|f| f.serial = tlv(INTEGER, &[]))),
        (
            "padded serial",
            Box::new(|f| f.serial = tlv(INTEGER, &[&[0, 1]])),
        ),
        ("no time", Box::new(|f| f.time.clear())),
        (
            "utc time",
            Box::new(|f| f.time = tlv(0x17, &[b"261224101112Z"])),
        ),
        ("empty nonce", rest(vec![int(&[])])),
        ("padded nonce", rest(vec![int(&[0, 1])])),
        ("two nonces", rest(vec![int(&[1]), int(&[1])])),
        (
            "nonce before ordering",
            rest(vec![int(&[1]), tlv(BOOLEAN, &[&[0xFF]])]),
        ),
        ("odd boolean", rest(vec![tlv(BOOLEAN, &[&[1]])])),
        ("long boolean", rest(vec![tlv(BOOLEAN, &[&[0xFF, 0xFF]])])),
        (
            "millis 0",
            rest(vec![tlv(SEQUENCE, &[&tlv(0x80, &[&[0]])])]),
        ),
        (
            "millis 1000",
            rest(vec![tlv(SEQUENCE, &[&tlv(0x80, &[&[3, 0xE8]])])]),
        ),
        (
            "negative accuracy",
            rest(vec![tlv(SEQUENCE, &[&int(&[0xFF])])]),
        ),
        (
            "micros before millis",
            rest(vec![tlv(
                SEQUENCE,
                &[&tlv(0x81, &[&[1]]), &tlv(0x80, &[&[1]])],
            )]),
        ),
        ("empty tsa", rest(vec![tlv(0xA0, &[])])),
        ("two names", rest(vec![tlv(0xA0, &[&[5, 0, 5, 0]])])),
        ("no extensions", rest(vec![tlv(0xA1, &[])])),
        ("critical extension", rest(vec![critical(0xFF)])),
        ("odd critical", rest(vec![critical(1)])),
        (
            "extension of something else",
            rest(vec![tlv(0xA1, &[&[5, 0]])]),
        ),
        ("something unknown", rest(vec![tlv(0xA2, &[&[5, 0]])])),
        ("zeros", rest(vec![vec![0, 0]])),
    ];
    for (what, change) in changes {
        assert_eq!(read(change), None, "{what}");
    }
    assert!(read(|f| f.rest = vec![critical(0)]).is_some());
    let whole = fields().der();
    assert_eq!(TstInfo::read(&[&whole[..], &[0]].concat()), None);
    for end in 0..whole.len() {
        assert_eq!(TstInfo::read(&whole[..end]), None);
    }
    assert_eq!(TstInfo::read(&tlv(OCTET_STRING, &[&whole])), None);
}

#[test]
fn the_time_is_a_real_one_in_utc() {
    let at = |text: &str| read(|f| f.time = time(text)).map(|i| (i.time, i.margin));
    assert_eq!(at("19700101000000Z"), Some((0, 0)));
    assert_eq!(at("20240229235959Z"), Some((1_709_251_199, 0)));
    assert_eq!(at("20261224101112.5Z"), Some((WHEN, 1)));
    assert_eq!(at("20261224101112.0001Z"), Some((WHEN, 1)));
    for bad in [
        "20261224101112",
        "20261224101112+0000",
        "20261224101112+0100",
        "202612241011Z",
        "2026122410Z",
        "20261224101112.Z",
        "20261224101112.0Z",
        "20261224101112.50Z",
        "20261224101112,5Z",
        "20261224101112.5 Z",
        "20261224101112ZZ",
        "20261224101112z",
        "20230229000000Z",
        "20261301000000Z",
        "20260001000000Z",
        "20261200000000Z",
        "20261232000000Z",
        "20261224240000Z",
        "20261224106000Z",
        "20261224101160Z",
        "+2261224101112Z",
        "2026-224101112Z",
        "2026122410111\u{661}Z",
        "",
        "Z",
    ] {
        assert_eq!(at(bad), None, "{bad}");
    }
}

#[test]
fn the_request_is_the_one_of_the_standard() {
    let nonce = nonce([0xFF, 0, 1, 2, 3, 4, 5, 6]);
    assert_eq!(nonce[0], 0x7F);
    assert_eq!(super::nonce([0; 8])[0], 0x40);
    let data = request(&[9; 32], &nonce);
    let mut reader = Reader::new(single(&data, SEQUENCE).unwrap());
    assert_eq!(reader.take(INTEGER), Some(&[1u8][..]));
    let (algorithm, hash) = message_imprint(reader.take(SEQUENCE).unwrap()).unwrap();
    assert_eq!((algorithm.as_str(), hash), (SHA256, vec![9; 32]));
    let own = reader.take(INTEGER).unwrap();
    assert_eq!(integer(own), Some(&nonce[..]));
    assert_eq!(reader.take(BOOLEAN), Some(&[0xFFu8][..]));
    assert!(reader.is_empty());
    assert_eq!(TOKEN_ATTRIBUTE_DER[..], oid(TOKEN_ATTRIBUTE));
}

fn status(parts: &[&[u8]]) -> Vec<u8> {
    tlv(SEQUENCE, parts)
}

fn texts(list: &[&str]) -> Vec<u8> {
    let list: Vec<Vec<u8>> = list
        .iter()
        .map(|t| tlv(UTF8_STRING, &[t.as_bytes()]))
        .collect();
    tlv(SEQUENCE, &[&list.concat()])
}

#[test]
fn a_granted_answer_gives_the_token_as_it_is() {
    let token = tlv(SEQUENCE, &[b"\x02\x01\x05"]);
    for n in [0u8, 1] {
        let info = status(&[&tlv(INTEGER, &[&[n]])]);
        let answer = tlv(SEQUENCE, &[&info, &token]);
        assert_eq!(response(&answer), Ok(&token[..]));
        let info = status(&[&tlv(INTEGER, &[&[n]]), &texts(&["fine"])]);
        assert_eq!(response(&tlv(SEQUENCE, &[&info, &token])), Ok(&token[..]));
    }
    let granted = status(&[&tlv(INTEGER, &[&[0]])]);
    let failure = tlv(BIT_STRING, &[&[7, 0x80]]);
    let whole = tlv(SEQUENCE, &[&granted, &token]);
    let mut bad = vec![
        vec![],
        b"<html>not found</html>".to_vec(),
        tlv(SEQUENCE, &[]),
        tlv(SEQUENCE, &[&granted]),
        tlv(SEQUENCE, &[&granted, &token, &token]),
        tlv(SEQUENCE, &[&granted, &tlv(OCTET_STRING, &[&token])]),
        tlv(
            SEQUENCE,
            &[&status(&[&tlv(INTEGER, &[&[0]]), &failure]), &token],
        ),
        tlv(SEQUENCE, &[&status(&[&tlv(INTEGER, &[&[0xFF]])]), &token]),
        tlv(SEQUENCE, &[&status(&[&tlv(INTEGER, &[&[0, 0]])]), &token]),
        tlv(
            SEQUENCE,
            &[&status(&[&tlv(INTEGER, &[&[0]]), &[5, 0]]), &token],
        ),
        [&whole[..], &[0]].concat(),
    ];
    bad.extend((0..whole.len()).map(|end| whole[..end].to_vec()));
    for answer in bad {
        assert_eq!(
            response(&answer),
            Err(StampError::Unreadable),
            "{answer:02X?}"
        );
    }
}

#[test]
fn a_refusal_says_why_in_harmless_words() {
    let refuse = |parts: &[&[u8]]| {
        let token = tlv(SEQUENCE, &[&[5, 0]]);
        match response(&tlv(SEQUENCE, &[&status(parts), &token])) {
            Err(StampError::Refused(text)) => text,
            other => panic!("{other:?}"),
        }
    };
    let two = tlv(INTEGER, &[&[2]]);
    assert_eq!(refuse(&[&two]), "PKIStatus 2");
    let bits = tlv(BIT_STRING, &[&[6, 0x80, 0, 0, 0x40]]);
    assert_eq!(
        refuse(&[&two, &texts(&["Come", "again"]), &bits]),
        "Come; again; badAlg; systemFailure; PKIStatus 2"
    );
    let nasty = "a\r\nb\u{0}\u{202E}c\u{200B}d\u{1B}[0m";
    assert_eq!(
        refuse(&[&two, &texts(&[nasty, "\n"])]),
        "a b cd [0m; PKIStatus 2"
    );
    let long = refuse(&[&two, &texts(&[&"ž".repeat(100_000)])]);
    assert_eq!(long.chars().count(), MAX_TEXT + 1);
    // Texts that cannot be read do not hide the refusal.
    let broken = tlv(SEQUENCE, &[&tlv(UTF8_STRING, &[&[0xFF]])]);
    assert_eq!(refuse(&[&two, &broken]), "PKIStatus 2");
}

#[test]
fn the_claimed_time_may_be_a_little_later() {
    assert!(!claimed_too_late(1000, 1000) && !claimed_too_late(1300, 1000));
    assert!(claimed_too_late(1301, 1000));
    assert!(!claimed_too_late(i64::MAX, i64::MAX));
}

#[test]
fn a_message_is_taken_apart() {
    let int = tlv(INTEGER, &[&[1]]);
    let seq = tlv(SEQUENCE, &[&[5, 0]]);
    let signer = [
        &int[..],
        &seq,
        &seq,
        &tlv(0xA0, &[&seq]),
        &seq,
        &tlv(OCTET_STRING, &[b"sig"]),
    ];
    let unsigned = tlv(0xA1, &[&seq, &seq]);
    let build = |signer: &[u8], count: usize| {
        let one = tlv(SEQUENCE, &[signer]);
        let head = [&int[..], &tlv(SET, &[&seq]), &seq, &tlv(0xA0, &[&seq])].concat();
        let data = tlv(SEQUENCE, &[&head, &tlv(SET, &[&one.repeat(count)])]);
        let whole = tlv(
            SEQUENCE,
            &[&oid("1.2.840.113549.1.7.2"), &tlv(0xA0, &[&data])],
        );
        (whole, head)
    };
    let (whole, head) = build(&signer.concat(), 1);
    let parts = message_parts(&whole).unwrap();
    assert_eq!(
        (parts.head, parts.signer),
        (&head[..], &signer.concat()[..])
    );
    assert_eq!((parts.signature, parts.unsigned.len()), (&b"sig"[..], 0));
    let with = [&signer.concat()[..], &unsigned].concat();
    let (whole, _) = build(&with, 1);
    let parts = message_parts(&whole).unwrap();
    assert_eq!(parts.signer, signer.concat());
    assert_eq!(parts.unsigned, [&seq[..], &seq]);
    assert_eq!(message_parts(&build(&with, 2).0), None);
    assert_eq!(message_parts(&build(&with, 0).0), None);
    assert_eq!(message_parts(&whole[..whole.len() - 1]), None);
    assert_eq!(
        message_parts(&build(&[&with[..], &[5, 0]].concat(), 1).0),
        None
    );
}
