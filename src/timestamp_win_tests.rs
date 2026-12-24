//! Time stamps through the whole check (#173): tokens of a time stamp server that exists only in memory, in
//! the attributes of a signature and as document time stamps, right ones and every way they can be
//! wrong.

use super::*;
use crate::cms_win::tests::*;
use crate::der::tests::{oid, tlv};
use crate::der::{INTEGER, OCTET_STRING, SEQUENCE, SET};
use crate::sign_win::tests::Kind;
use crate::sigverify::State;
use crate::sigverify_win::tests::TrustedRoot;
use crate::timestamp::SUB_FILTER;
use crate::timestamp::tests::{Fields, imprint};

const SHA384: &str = "2.16.840.1.101.3.4.2.2";
pub(crate) const ALWAYS: (&str, &str) = ("150101000000Z", "491231000000Z");
/// The time of the certificate of a signer that has expired since.
const OLD: (&str, &str) = ("150101000000Z", "201231000000Z");
const IN_TIME: &str = "20180615120000Z";
/// [`IN_TIME`] in seconds since 1970.
const THEN: i64 = 1_529_064_000;
const TOO_LATE: &str = "20220615120000Z";

/// A time stamp server.
pub(crate) struct Server {
    signer: Signer,
    pub cert: Vec<u8>,
}

impl Server {
    pub(crate) fn new() -> Self {
        // (Critical, as RFC 3161, 2.3 asks and OpenSSL insists on.)
        let usage = tlv(SEQUENCE, &[&oid(TIME_STAMPING)]);
        let value = tlv(OCTET_STRING, &[&usage]);
        let critical = tlv(1, &[&[0xFF]]);
        let usage = tlv(SEQUENCE, &[&oid("2.5.29.37"), &critical, &value]);
        Self::with(ALWAYS, &[usage])
    }

    pub(crate) fn with(time: (&str, &str), extensions: &[Vec<u8>]) -> Self {
        let signer = Signer::new(Kind::Rsa);
        let cert = signer.certificate_with("Time Server", 3, time, extensions, None);
        Self { signer, cert }
    }

    /// The message with this content, before it is put together.
    fn message(&self, content: &[u8]) -> Cms<'_> {
        let mut cms = Cms::about(content, &self.signer, &self.cert, &naming(&self.cert));
        cms.content_type = TST_INFO;
        cms.inside = Some(tlv(OCTET_STRING, &[content]));
        cms.sid = issuer_and_serial("Time Server", 3);
        cms.attrs.as_mut().unwrap()[0] = attribute(CONTENT_TYPE, &[&oid(TST_INFO)]);
        cms
    }

    pub(crate) fn token(&self, fields: &Fields) -> Vec<u8> {
        self.message(&fields.der()).build()
    }

    /// An ordinary token about `data`.
    fn stamp(&self, data: &[u8], time: &str) -> Vec<u8> {
        self.token(&about_data(data, time))
    }
}

fn about_data(data: &[u8], time: &str) -> Fields {
    Fields::new(imprint(SHA256, &digest(SHA256, &[data]).unwrap()), time)
}

fn in_attribute(token: &[u8]) -> Vec<Vec<u8>> {
    vec![attribute(TOKEN_ATTRIBUTE, &[token])]
}

/// The person who signs, now or with a certificate that has expired since.
struct Person {
    signer: Signer,
    cert: Vec<u8>,
}

impl Person {
    fn new(kind: Kind, time: (&str, &str)) -> Self {
        let signer = Signer::new(kind);
        let cert = signer.certificate_with("Person", 7, time, &[], None);
        Self { signer, cert }
    }

    fn signs(&self) -> Cms<'_> {
        Cms::about(&content(), &self.signer, &self.cert, &naming(&self.cert))
    }
}

/// The makers of attributes that hold no usable time stamp of the signature they are given.
fn bad_stamps(server: &Server) -> Vec<(&'static str, Stamper<'_>)> {
    let changed = |change: fn(&mut Cms, &[u8])| {
        move |sig: &[u8]| {
            let inside = about_data(sig, IN_TIME).der();
            let mut cms = server.message(&inside);
            change(&mut cms, &inside);
            in_attribute(&cms.build())
        }
    };
    let fields = |change: fn(&mut Fields)| {
        move |sig: &[u8]| {
            let mut fields = about_data(sig, IN_TIME);
            change(&mut fields);
            in_attribute(&server.token(&fields))
        }
    };
    let attrs = |at: usize, new: Option<Vec<u8>>| {
        move |sig: &[u8]| {
            let mut cms = server.message(&about_data(sig, IN_TIME).der());
            let list = cms.attrs.as_mut().unwrap();
            list.remove(at);
            list.extend(new.iter().cloned());
            in_attribute(&cms.build())
        }
    };
    let ess = |algorithm: &str, hash: &[u8]| {
        use crate::sigattrs::tests::{ess, signing};
        attribute(V2, &[&signing(&[&ess(Some(algorithm), hash, &[])])])
    };
    vec![
        (
            "of another signature",
            Box::new(|_| in_attribute(&server.stamp(b"another signature", IN_TIME))),
        ),
        (
            "over the document",
            Box::new(|_| in_attribute(&server.stamp(&content(), IN_TIME))),
        ),
        (
            "SHA-1 imprint",
            Box::new(|sig| {
                let hash = sha1(&[sig]).unwrap();
                let fields = Fields::new(imprint(super::SHA1, &hash), IN_TIME);
                in_attribute(&server.token(&fields))
            }),
        ),
        (
            "two attributes",
            Box::new(|sig| {
                [(); 2]
                    .iter()
                    .flat_map(|()| in_attribute(&server.stamp(sig, IN_TIME)))
                    .collect()
            }),
        ),
        (
            "two values",
            Box::new(|sig| {
                let token = server.stamp(sig, IN_TIME);
                vec![attribute(TOKEN_ATTRIBUTE, &[&token, &token])]
            }),
        ),
        (
            "a good and a bad one",
            Box::new(|sig| {
                let mut both = in_attribute(&server.stamp(sig, IN_TIME));
                both.extend(in_attribute(&server.stamp(b"other", IN_TIME)));
                both
            }),
        ),
        (
            "no value",
            Box::new(|_| vec![attribute(TOKEN_ATTRIBUTE, &[])]),
        ),
        (
            "garbage",
            Box::new(|_| in_attribute(&tlv(SEQUENCE, &[b"garbage"]))),
        ),
        ("null", Box::new(|_| in_attribute(&[5, 0]))),
        (
            "content of type data",
            Box::new(changed(|cms, _| cms.content_type = DATA)),
        ),
        (
            "all of type data",
            Box::new(changed(|cms, _| {
                cms.content_type = DATA;
                cms.attrs.as_mut().unwrap()[0] = attribute(CONTENT_TYPE, &[&oid(DATA)]);
            })),
        ),
        (
            "attribute of type data",
            Box::new(attrs(0, Some(attribute(CONTENT_TYPE, &[&oid(DATA)])))),
        ),
        ("no content type", Box::new(attrs(0, None))),
        ("no digest", Box::new(attrs(1, None))),
        ("no signing certificate", Box::new(attrs(2, None))),
        (
            "another certificate named",
            Box::new(attrs(2, Some(ess(SHA256, &[7; 32])))),
        ),
        (
            "certificate named by an unknown hash",
            Box::new(attrs(2, Some(ess("2.16.840.1.101.3.4.2.8", &[7; 32])))),
        ),
        (
            "no signed attributes",
            Box::new(changed(|cms, _| cms.attrs = None)),
        ),
        (
            "content exchanged",
            Box::new(|sig| {
                let mut cms = server.message(&about_data(b"other", IN_TIME).der());
                let inside = about_data(sig, IN_TIME).der();
                cms.inside = Some(tlv(OCTET_STRING, &[&inside]));
                in_attribute(&cms.build())
            }),
        ),
        (
            "nothing inside",
            Box::new(changed(|cms, _| cms.inside = None)),
        ),
        (
            "content not in a string",
            Box::new(changed(|cms, inside| cms.inside = Some(inside.to_vec()))),
        ),
        (
            "signature over something else",
            Box::new(changed(|cms, _| cms.signed = Some(b"other".to_vec()))),
        ),
        (
            "SHA-1 signature",
            Box::new(changed(|cms, _| cms.sha1 = true)),
        ),
        ("two signers", Box::new(changed(|cms, _| cms.signers = 2))),
        ("no signer", Box::new(changed(|cms, _| cms.signers = 0))),
        (
            "no certificate",
            Box::new(changed(|cms, _| cms.certs = vec![Vec::new()])),
        ),
        (
            "a flood of algorithms",
            Box::new(changed(|cms, _| cms.algorithms = 9)),
        ),
        (
            "a flood of attributes",
            Box::new(changed(|cms, _| {
                let one = |n| attribute(&format!("1.2.3.{n}"), &[&[5, 0]]);
                cms.unsigned = (0..300).map(one).collect();
            })),
        ),
        (
            "critical extension",
            Box::new(fields(|f| {
                let critical = tlv(1, &[&[0xFF]]);
                let one = tlv(
                    SEQUENCE,
                    &[&oid("1.2.3"), &critical, &tlv(OCTET_STRING, &[])],
                );
                f.rest = vec![tlv(0xA1, &[&one])];
            })),
        ),
        (
            "version 2",
            Box::new(fields(|f| f.version = tlv(INTEGER, &[&[2]]))),
        ),
        (
            "before its own certificate",
            Box::new(|sig| in_attribute(&server.stamp(sig, "20140615120000Z"))),
        ),
        (
            "after its own certificate",
            Box::new(|sig| in_attribute(&server.stamp(sig, "20510615120000Z"))),
        ),
    ]
}

#[test]
fn a_time_stamp_of_a_trusted_server_proves_the_time() {
    let server = Server::new();
    for kind in [Kind::Rsa, Kind::Ecdsa] {
        for (time, expected) in [(ALWAYS, State::Valid), (OLD, State::Qualified)] {
            let person = Person::new(kind, time);
            let _root = TrustedRoot::of(&[&person.cert, &server.cert]);
            let mut cms = person.signs();
            // Without one, an expired certificate counts at the claimed time only.
            let (state, crypto) = answer(cms.build(), ETSI, Some(THEN));
            assert_eq!(
                (state, crypto.stamp),
                (expected, None),
                "{:?}",
                crypto.notes
            );
            cms.stamp = Some(Box::new(|sig| in_attribute(&server.stamp(sig, IN_TIME))));
            // Whatever is claimed.
            for claimed in [None, Some(THEN)] {
                let (state, crypto) = answer(cms.build(), ETSI, claimed);
                assert_eq!(state, expected, "{crypto:?}");
                let stamp = crypto.stamp.unwrap();
                assert!(stamp.proven, "{:?}", stamp.notes);
                assert_eq!(stamp.time, Some(THEN));
                assert_eq!(stamp.server.unwrap().subject, "Time Server");
                let note = Note::ExpiredSinceStamped(THEN);
                assert_eq!(crypto.notes.contains(&note), time == OLD);
                assert!(!crypto.notes.contains(&Note::ExpiredSince));
                let lost = crypto.notes.contains(&Note::RevocationLost);
                assert_eq!(lost, time == OLD);
            }
        }
    }
}

/// The attribute is not signed: whatever somebody puts there, the signature is judged as if it were
/// not there, neither better nor worse.
#[test]
fn a_bad_time_stamp_changes_nothing() {
    let server = Server::new();
    for (time, without) in [(ALWAYS, State::Valid), (OLD, State::Qualified)] {
        let person = Person::new(Kind::Rsa, time);
        let _root = TrustedRoot::of(&[&person.cert, &server.cert]);
        let mut cms = person.signs();
        let (_, plain) = answer(cms.build(), ETSI, Some(THEN));
        for (what, make) in bad_stamps(&server) {
            cms.stamp = Some(make);
            let (state, crypto) = answer(cms.build(), ETSI, Some(THEN));
            let stamp = crypto.stamp.unwrap_or_else(|| panic!("{what}: not seen"));
            assert!(!stamp.proven && !stamp.notes.is_empty(), "{what}");
            assert_eq!(state, without, "{what}: {:?}", stamp.notes);
            assert_eq!(crypto.notes, plain.notes, "{what}");
        }
    }
}

#[test]
fn a_server_that_is_not_trusted_for_it_proves_nothing() {
    let person = Person::new(Kind::Rsa, OLD);
    let key_usage = |bits: u8| extension("2.5.29.15", &tlv(3, &[&[0, bits]]));
    let stamping = || usages(&[TIME_STAMPING]);
    for (what, server, root, note) in [
        ("unknown", Server::new(), false, Note::UntrustedRoot),
        (
            "expired",
            Server::with(OLD, &[stamping()]),
            true,
            Note::StampExpired,
        ),
        (
            "not valid yet",
            Server::with(("400101000000Z", "491231000000Z"), &[stamping()]),
            true,
            Note::StampExpired,
        ),
        (
            "no usage",
            Server::with(ALWAYS, &[]),
            true,
            Note::StampUsage,
        ),
        (
            "any usage",
            Server::with(ALWAYS, &[usages(&["2.5.29.37.0"])]),
            true,
            Note::StampUsage,
        ),
        (
            "also for mail",
            Server::with(ALWAYS, &[usages(&[TIME_STAMPING, "1.3.6.1.5.5.7.3.4"])]),
            true,
            Note::StampUsage,
        ),
        (
            "also for programs",
            Server::with(ALWAYS, &[usages(&["1.3.6.1.5.5.7.3.3", TIME_STAMPING])]),
            true,
            Note::StampUsage,
        ),
        (
            "also for anything",
            Server::with(ALWAYS, &[usages(&[TIME_STAMPING, "2.5.29.37.0"])]),
            true,
            Note::StampUsage,
        ),
        (
            "a web server",
            Server::with(ALWAYS, &[usages(&["1.3.6.1.5.5.7.3.1"])]),
            true,
            Note::StampUsage,
        ),
        (
            "a key that does not sign",
            Server::with(ALWAYS, &[stamping(), key_usage(0x20)]),
            true,
            Note::StampUsage,
        ),
    ] {
        let mut roots = vec![&person.cert[..]];
        if root {
            roots.push(&server.cert);
        }
        let _root = TrustedRoot::of(&roots);
        let mut cms = person.signs();
        cms.stamp = Some(Box::new(|sig| in_attribute(&server.stamp(sig, IN_TIME))));
        let (state, crypto) = answer(cms.build(), ETSI, Some(THEN));
        let stamp = crypto.stamp.unwrap();
        assert_eq!((state, stamp.proven), (State::Qualified, false), "{what}");
        assert!(stamp.notes.contains(&note), "{what}: {:?}", stamp.notes);
        // What it states is shown all the same.
        assert_eq!(stamp.time, Some(THEN));
        // And as a document time stamp.
        let (state, crypto) = answer(server.stamp(&content(), IN_TIME), SUB_FILTER, None);
        assert_eq!(state, State::UnknownSigner, "{what}");
        assert!(crypto.notes.contains(&note), "{what}: {:?}", crypto.notes);
    }
}

#[test]
fn a_time_outside_the_certificate_of_the_signer_does_not_help() {
    let server = Server::new();
    let person = Person::new(Kind::Rsa, OLD);
    let _root = TrustedRoot::of(&[&person.cert, &server.cert]);
    let mut cms = person.signs();
    // Not in the last second either, when the accuracy leaves the time after it open.
    let last = |sig: &[u8]| {
        let mut fields = about_data(sig, "20201230235959Z");
        let day = tlv(INTEGER, &[&86_400u32.to_be_bytes()[1..]]);
        fields.rest = vec![tlv(SEQUENCE, &[&day])];
        in_attribute(&server.token(&fields))
    };
    let makers: [Stamper; 2] = [
        Box::new(|sig| in_attribute(&server.stamp(sig, TOO_LATE))),
        Box::new(last),
    ];
    for make in makers {
        cms.stamp = Some(make);
        // The stamp is right, but the certificate had expired: the claim counts, as before.
        let (state, crypto) = answer(cms.build(), ETSI, Some(THEN));
        assert!(crypto.stamp.unwrap().proven);
        assert_eq!(state, State::Qualified);
        assert!(crypto.notes.contains(&Note::ExpiredSince));
        let (state, crypto) = answer(cms.build(), ETSI, None);
        assert_eq!(state, State::UnknownSigner);
        assert!(crypto.notes.contains(&Note::NotValidAtSigning));
    }
}

#[test]
fn a_time_stamp_lifts_no_other_reservation() {
    let server = Server::new();
    let person = Person::new(Kind::Rsa, ALWAYS);
    let good = |sig: &[u8]| in_attribute(&server.stamp(sig, IN_TIME));
    let mut cms = person.signs();
    cms.stamp = Some(Box::new(good));
    {
        // The signer is not known.
        let _root = TrustedRoot::of(&[&server.cert]);
        let (state, crypto) = answer(cms.build(), ETSI, None);
        assert!(crypto.stamp.unwrap().proven);
        assert_eq!(state, State::UnknownSigner);
    }
    let _root = TrustedRoot::of(&[&person.cert, &server.cert]);
    // The claimed time is after the stamp: a remark.
    let day = 24 * 60 * 60;
    for (claimed, late) in [(THEN - day, false), (THEN + 60, false), (THEN + day, true)] {
        let (state, crypto) = answer(cms.build(), ETSI, Some(claimed));
        assert_eq!(state, State::Valid);
        assert_eq!(crypto.notes.contains(&Note::ClaimedAfterStamp), late);
    }
    // No signing certificate attribute, SHA-1.
    cms.attrs = Some(signed_attributes(&content(), &[]));
    assert_eq!(answer(cms.build(), ETSI, None).0, State::Qualified);
    cms.attrs = Some(signed_attributes(&content(), &naming(&person.cert)));
    cms.sha1 = true;
    let (state, crypto) = answer(cms.build(), ETSI, None);
    // (The digest attribute of the builder is SHA-256, so the message is not right at all.)
    assert_ne!(state, State::Valid, "{crypto:?}");
}

/// The use has to be critical, but servers that forget it are taken, with a remark.
#[test]
fn a_usage_that_is_not_critical_is_only_a_remark() {
    let server = Server::with(ALWAYS, &[usages(&[TIME_STAMPING])]);
    let _root = TrustedRoot::of(&[&server.cert]);
    let (state, crypto) = answer(server.stamp(&content(), IN_TIME), SUB_FILTER, None);
    assert_eq!(state, State::Valid);
    assert!(crypto.notes.contains(&Note::StampUsageNotCritical));
    let server = Server::new();
    let _root = TrustedRoot::of(&[&server.cert]);
    let (_, crypto) = answer(server.stamp(&content(), IN_TIME), SUB_FILTER, None);
    assert!(!crypto.notes.contains(&Note::StampUsageNotCritical));
}

/// `seconds` from now, as a time stamp and as a certificate write it.
fn soon(seconds: i64) -> (String, String) {
    let time = chrono::DateTime::from_timestamp(crate::timestamp::now() + seconds, 0).unwrap();
    let write = |form| time.format(form).to_string();
    (write("%Y%m%d%H%M%SZ"), write("%y%m%d%H%M%SZ"))
}

#[test]
fn a_time_to_come_proves_nothing() {
    let server = Server::new();
    let person = Person::new(Kind::Rsa, ALWAYS);
    let _root = TrustedRoot::of(&[&person.cert, &server.cert]);
    for (seconds, good) in [(0, true), (240, true), (420, false), (86_400, false)] {
        let (time, _) = soon(seconds);
        let mut cms = person.signs();
        cms.stamp = Some(Box::new(|sig| in_attribute(&server.stamp(sig, &time))));
        let (state, crypto) = answer(cms.build(), ETSI, None);
        let stamp = crypto.stamp.unwrap();
        assert_eq!((state, stamp.proven), (State::Valid, good), "{seconds}");
        assert_eq!(stamp.notes.contains(&Note::StampInFuture), !good);
        let (state, crypto) = answer(server.stamp(&content(), &time), SUB_FILTER, None);
        assert_eq!(state == State::Valid, good, "{seconds}");
        assert_eq!(crypto.notes.contains(&Note::StampInFuture), !good);
    }
}

/// Neither a time stamp nor a claim makes a certificate good that is not valid yet.
#[test]
fn a_signer_who_is_not_valid_yet_is_not_excused() {
    let server = Server::new();
    // In a minute; the stamp is made after that, which its clock may say.
    let (from, stamped) = (soon(100).1, soon(200).0);
    let person = Person::new(Kind::Rsa, (&from, "491231000000Z"));
    let _root = TrustedRoot::of(&[&person.cert, &server.cert]);
    let mut cms = person.signs();
    let claimed = Some(crate::timestamp::now() + 200);
    let (state, crypto) = answer(cms.build(), ETSI, claimed);
    assert_eq!(state, State::UnknownSigner, "{:?}", crypto.notes);
    cms.stamp = Some(Box::new(|sig| in_attribute(&server.stamp(sig, &stamped))));
    let (state, crypto) = answer(cms.build(), ETSI, claimed);
    assert!(crypto.stamp.unwrap().proven);
    assert_eq!(state, State::UnknownSigner, "{:?}", crypto.notes);
    assert!(crypto.notes.contains(&Note::NotValidAtSigning));
}

/// Real messages have a handful of certificates; a flood of them could block the check.
#[test]
fn a_flood_of_certificates_is_not_looked_at() {
    let server = Server::new();
    let person = Person::new(Kind::Rsa, ALWAYS);
    let _root = TrustedRoot::of(&[&person.cert, &server.cert]);
    for (count, good) in [(1000, true), (1001, false)] {
        let mut signature = person.signs();
        signature.certs = vec![person.cert.clone(); count];
        let mut token = server.message(&about_data(&content(), IN_TIME).der());
        token.certs = vec![server.cert.clone(); count];
        for (der, sub_filter) in [(signature.build(), ETSI), (token.build(), SUB_FILTER)] {
            let (state, crypto) = answer(der, sub_filter, None);
            if good {
                assert_eq!(state, State::Valid, "{:?}", crypto.notes);
            } else {
                assert_eq!(state, State::CannotVerify);
                assert_eq!(crypto.notes, [Note::TooLarge]);
            }
        }
    }
}

/// Everything shown of a hostile message has an end.
#[test]
fn giant_names_are_cut() {
    let long = format!("1.2{}", ".1".repeat(50_000));
    let who = "A".repeat(20_000);
    let signer = Signer::new(Kind::Rsa);
    let cert = signer.certificate_with(&who, 7, ALWAYS, &[], None);
    let _root = TrustedRoot::of(&[&cert]);
    use crate::sigattrs::tests::{ess, signing};
    for more in [
        vec![attribute(
            V2,
            &[&signing(&[&ess(Some(&long), &[7; 32], &[])])],
        )],
        vec![attribute(&long, &[&[5, 0]])],
        naming(&cert),
    ] {
        let mut cms = Cms::about(&content(), &signer, &cert, &more);
        cms.sid = issuer_and_serial(&who, 7);
        let (_, crypto) = answer(cms.build(), ETSI, None);
        assert!(format!("{crypto:?}").len() < 2000);
    }
    let server = Server::new();
    let fields = Fields::new(imprint(&long, &[7; 32]), IN_TIME);
    let (state, crypto) = answer(server.token(&fields), SUB_FILTER, None);
    assert_ne!(state, State::Valid);
    assert!(format!("{crypto:?}").len() < 2000);
}

/// A certificate that was revoked after the time stamp: the time excuses the expiry at most.
#[test]
fn a_revoked_signer_stays_revoked() {
    let server = Server::new();
    let ca = Signer::new(Kind::Rsa);
    let authority = extension("2.5.29.19", &tlv(SEQUENCE, &[&tlv(1, &[&[0xFF]])]));
    let ca_cert = ca.certificate_with("Authority", 1, ALWAYS, &[authority], None);
    let signer = Signer::new(Kind::Rsa);
    let time = |t: &str| tlv(0x17, &[t.as_bytes()]);
    let algorithm = ca.algorithm();
    let revoked = tlv(SEQUENCE, &[&tlv(INTEGER, &[&[7]]), &time("190101000000Z")]);
    let list = |entries: &[u8]| {
        ca.sealed(&tlv(
            SEQUENCE,
            &[
                &tlv(INTEGER, &[&[1]]),
                &algorithm,
                &name("Authority"),
                &time("190102000000Z"),
                &time("491231000000Z"),
                entries,
            ],
        ))
    };
    let _root = TrustedRoot::of(&[&ca_cert, &server.cert]);
    for (validity, without_list) in [(ALWAYS, State::Valid), (OLD, State::Qualified)] {
        let cert = signer.certificate_with("Person", 7, validity, &[], Some((&ca, "Authority")));
        let mut cms = Cms::about(&content(), &signer, &cert, &naming(&cert));
        cms.sid = tlv(SEQUENCE, &[&name("Authority"), &tlv(INTEGER, &[&[7]])]);
        cms.certs.push(ca_cert.clone());
        cms.stamp = Some(Box::new(|sig| in_attribute(&server.stamp(sig, IN_TIME))));
        let (state, crypto) = answer(cms.build(), ETSI, Some(THEN));
        assert_eq!(state, without_list, "{crypto:?}");
        // The authority drops the entry once the certificate has expired: a list of today that does
        // not name it says nothing of the time before.
        cms.crls = vec![list(&[])];
        let (state, crypto) = answer(cms.build(), ETSI, Some(THEN));
        assert!(crypto.stamp.unwrap().proven);
        assert_eq!(state, without_list, "{:?}", crypto.notes);
        cms.crls = vec![list(&tlv(SEQUENCE, &[&revoked]))];
        let (state, crypto) = answer(cms.build(), ETSI, Some(THEN));
        assert!(crypto.stamp.unwrap().proven);
        assert_eq!(state, State::Invalid, "{:?}", crypto.notes);
        assert!(crypto.notes.contains(&Note::Revoked));
    }
}

#[test]
fn a_document_time_stamp_covers_the_two_parts_of_the_file() {
    let server = Server::new();
    let _root = TrustedRoot::of(&[&server.cert]);
    let (state, crypto) = answer(server.stamp(&content(), IN_TIME), SUB_FILTER, None);
    assert_eq!(state, State::Valid, "{:?}", crypto.notes);
    assert_eq!(crypto.signing_time, Some(THEN));
    assert_eq!(crypto.signer.unwrap().subject, "Time Server");
    let hash = digest(SHA384, &[&content()]).unwrap();
    let fields = Fields::new(imprint(SHA384, &hash), IN_TIME);
    assert_eq!(
        answer(server.token(&fields), SUB_FILTER, None).0,
        State::Valid
    );
    // Other bytes: the file was modified. (The time is still what the token states.)
    for other in [&b"other"[..], FILE, b""] {
        let (state, crypto) = answer(server.stamp(other, IN_TIME), SUB_FILTER, None);
        assert_eq!(state, State::Modified);
        assert_eq!(crypto.signing_time, Some(THEN));
    }
    drop(_root);
    let (state, _) = answer(server.stamp(&content(), IN_TIME), SUB_FILTER, None);
    assert_eq!(state, State::UnknownSigner);
}

#[test]
fn a_bad_document_time_stamp_is_never_valid() {
    let server = Server::new();
    let _root = TrustedRoot::of(&[&server.cert]);
    // As the attributes of a signature whose value is the content of the file.
    for (what, make) in bad_stamps(&server) {
        let attributes = make(&content());
        if attributes.len() != 1 || matches!(what, "two values" | "no value" | "over the document")
        {
            continue;
        }
        let header = attribute(TOKEN_ATTRIBUTE, &[]).len();
        let mut inner = crate::der::Reader::new(&attributes[0]);
        let mut parts = crate::der::Reader::new(inner.take(SEQUENCE).unwrap());
        parts.element().unwrap();
        let token = parts.take(SET).unwrap();
        assert!(header > 0 && !token.is_empty());
        let (state, crypto) = answer(token.to_vec(), SUB_FILTER, None);
        assert_ne!(state, State::Valid, "{what}: {:?}", crypto.notes);
        let expected = match what {
            "SHA-1 signature" => None,
            "of another signature" => Some(State::Modified),
            "before its own certificate" | "after its own certificate" => {
                Some(State::UnknownSigner)
            }
            "SHA-1 imprint"
            | "two signers"
            | "no certificate"
            | "a flood of algorithms"
            | "a flood of attributes"
            | "no signing certificate"
            | "certificate named by an unknown hash" => Some(State::CannotVerify),
            _ => Some(State::Invalid),
        };
        if let Some(expected) = expected {
            assert_eq!(state, expected, "{what}: {:?}", crypto.notes);
        }
    }
}

/// A signature under the name of a time stamp and the other way round.
#[test]
fn a_message_of_the_other_kind_is_refused() {
    let server = Server::new();
    // The certificate would do for both.
    let person = Person::new(Kind::Rsa, ALWAYS);
    let _root = TrustedRoot::of(&[&person.cert, &server.cert]);
    let token = server.stamp(&content(), IN_TIME);
    for (sub_filter, expected) in [
        (ETSI, State::Invalid),
        (ADBE, State::Invalid),
        // Its content is not the SHA-1 digest of the file.
        (ADBE_SHA1, State::Modified),
    ] {
        let (state, crypto) = answer(token.clone(), sub_filter, None);
        assert_eq!(state, expected, "{sub_filter}: {:?}", crypto.notes);
    }
    // A detached token over the file itself.
    let mut detached = server.message(&content());
    detached.inside = None;
    for sub_filter in [ETSI, ADBE, SUB_FILTER] {
        assert_eq!(answer(detached.build(), sub_filter, None).0, State::Invalid);
    }
    let mut signature = person.signs();
    assert_eq!(answer(signature.build(), ETSI, None).0, State::Valid);
    assert_eq!(
        answer(signature.build(), SUB_FILTER, None).0,
        State::Invalid
    );
    signature.inside = Some(tlv(OCTET_STRING, &[&content()]));
    assert_eq!(
        answer(signature.build(), SUB_FILTER, None).0,
        State::Invalid
    );
    // A signature over the content of a time stamp, as data.
    let inside = about_data(&content(), IN_TIME).der();
    let mut signature = Cms::about(&inside, &person.signer, &person.cert, &naming(&person.cert));
    signature.inside = Some(tlv(OCTET_STRING, &[&inside]));
    assert_eq!(
        answer(signature.build(), SUB_FILTER, None).0,
        State::Invalid
    );
}

// --- time stamps made by OpenSSL ----------------------------------------------------------------

fn sample(name: &str) -> Vec<u8> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/signatures");
    std::fs::read(dir.join(name)).unwrap()
}

fn only(data: &[u8]) -> crate::sigverify::SigReport {
    let mut report = crate::sigverify::verify_bytes(data, None).unwrap();
    assert_eq!(report.signatures.len(), 1);
    report.signatures.remove(0)
}

#[test]
fn a_time_stamp_of_openssl_is_checked() {
    let data = sample("stamped.pdf");
    let (person, server) = (sample("stamped_signer.der"), sample("stamped_server.der"));
    {
        let _root = TrustedRoot::new(&person);
        let sig = only(&data);
        assert_eq!(sig.state, State::Valid, "{:?}", sig.notes);
        let stamp = sig.stamp.unwrap();
        assert!(!stamp.proven && stamp.time.is_some());
        assert_eq!(stamp.notes, [Note::UntrustedRoot]);
    }
    let _root = TrustedRoot::of(&[&person, &server]);
    let sig = only(&data);
    assert_eq!(sig.state, State::Valid, "{:?}", sig.notes);
    let stamp = sig.stamp.unwrap();
    assert!(stamp.proven, "{:?}", stamp.notes);
    assert_eq!(stamp.latest, stamp.time.unwrap() + 1);
    assert_eq!(stamp.server.unwrap().subject, "MM PdfEdit Test Time Server");
}

#[test]
fn a_document_time_stamp_of_openssl_is_checked() {
    let data = sample("stamped_document.pdf");
    assert_eq!(only(&data).state, State::UnknownSigner);
    let _root = TrustedRoot::new(&sample("stamped_server.der"));
    let sig = only(&data);
    assert_eq!(sig.state, State::Valid, "{:?}", sig.notes);
    assert!(sig.document_stamp && sig.stamp.is_none());
    assert_eq!(sig.signer.unwrap().subject, "MM PdfEdit Test Time Server");
    // The time is the one of the token, not `/M`, which anybody can write (12:00 there).
    let time = chrono::DateTime::from_timestamp(sig.signing_time.unwrap(), 0).unwrap();
    assert!(time.format("%Y-%m-%d").to_string().as_str() > "2026-12-18");
    // Something after it, a changed byte before and behind the value, another kind.
    let mut longer = data.clone();
    longer.extend_from_slice(b"\n");
    assert_ne!(only(&longer).state, State::Valid);
    for at in [20, data.len() - 10] {
        let mut changed = data.clone();
        changed[at] ^= 1;
        if let Ok(report) = crate::sigverify::verify_bytes(&changed, None) {
            assert!(report.signatures.iter().all(|s| s.state != State::Valid));
        }
    }
    let kind = b"ETSI.RFC3161";
    let at = data.windows(kind.len()).position(|w| w == kind).unwrap();
    for other in [&b"ETSI.RFC3162"[..], b"adbe.x509.rs"] {
        let mut changed = data.clone();
        changed[at..at + kind.len()].copy_from_slice(other);
        assert_ne!(only(&changed).state, State::Valid);
    }
}

/// The value of a signature under the name of a time stamp and the other way round, in a file whose
/// bytes the message really covers.
#[test]
fn the_messages_of_openssl_are_not_exchangeable() {
    let _root = TrustedRoot::of(&[&sample("stamped_signer.der"), &sample("stamped_server.der")]);
    for (name, other) in [
        ("stamped.pdf", SUB_FILTER),
        ("stamped_document.pdf", ETSI),
        ("stamped_document.pdf", ADBE),
    ] {
        let data = sample(name);
        let found = crate::pdf::signature::scan(&data, None).unwrap();
        let content = found.entries.into_iter().next().unwrap().content;
        use crate::pdf::signature::Content;
        let (own, located) = match content {
            Content::Cms(located) => (ETSI, located),
            Content::TimeStamp(located) => (SUB_FILTER, located),
            other => panic!("{other:?}"),
        };
        let check = |sub_filter: &str| {
            crate::sigverify::crypto(&CryptoInput {
                bytes: &data,
                located: &located,
                sha1_message: false,
                sub_filter,
                claimed_time: None,
            })
        };
        assert_eq!(check(own).trust, Trust::Trusted);
        assert_eq!(check(own).integrity, Integrity::Intact);
        assert_eq!(check(other).integrity, Integrity::Broken, "{name}");
    }
}
