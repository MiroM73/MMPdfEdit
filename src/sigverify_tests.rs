//! Tests of the verification of signatures (#109): the state function over all inputs, the
//! meaning of the chain bits, and (on Windows, where the cryptography is) the signed samples of
//! `tests/signatures/` and what happens when they are damaged or extended.

use super::*;
use crate::pdf::signature::tests::{Builder, Opts, base, revise, with_comment};
use crate::sigchain::*;

// --- the state function ------------------------------------------------------------------------

const SHAPES: [Shape; 3] = [Shape::Fine, Shape::Malformed, Shape::Unsupported];
const INTEGRITY: [Integrity; 4] = [
    Integrity::Intact,
    Integrity::Cannot,
    Integrity::DigestMismatch,
    Integrity::Broken,
];
const TRUST: [Trust; 6] = [
    Trust::Trusted,
    Trust::Qualified,
    Trust::UnknownSigner,
    Trust::NotTrusted,
    Trust::Cannot,
    Trust::Revoked,
];
const LATER: [Later; 5] = [
    Later::Nothing,
    Later::NoChangeFound,
    Later::Allowed,
    Later::NotExamined,
    Later::NotAllowed,
];

fn all_facts() -> Vec<Facts> {
    let mut all = Vec::new();
    for signed in [false, true] {
        for shape in SHAPES {
            for integrity in INTEGRITY {
                for trust in TRUST {
                    for later in LATER {
                        all.push(Facts {
                            signed,
                            shape,
                            integrity,
                            trust,
                            later,
                        });
                    }
                }
            }
        }
    }
    all
}

/// 0 is the best; a state with a higher rank says less good about the signature.
fn rank(state: State) -> u8 {
    match state {
        State::Valid => 0,
        State::Qualified => 1,
        State::Extended => 2,
        State::UnknownSigner => 3,
        State::CannotVerify => 4,
        State::Modified => 5,
        State::Invalid => 6,
        State::Unsupported | State::NotSigned => 7,
    }
}

#[test]
fn valid_needs_every_fact_to_be_the_best_one() {
    for f in all_facts() {
        let best = f.signed
            && f.shape == Shape::Fine
            && f.integrity == Integrity::Intact
            && f.trust == Trust::Trusted
            && f.later == Later::Nothing;
        assert_eq!(derive(f) == State::Valid, best, "{f:?}");
    }
}

#[test]
fn the_worst_thing_found_decides() {
    for f in all_facts() {
        let state = derive(f);
        if !f.signed {
            assert_eq!(state, State::NotSigned, "{f:?}");
            continue;
        }
        match f.shape {
            Shape::Malformed => {
                assert_eq!(state, State::Invalid, "{f:?}");
                continue;
            }
            Shape::Unsupported => {
                assert_eq!(state, State::Unsupported, "{f:?}");
                continue;
            }
            Shape::Fine => {}
        }
        if f.integrity == Integrity::Broken || f.trust == Trust::Revoked {
            assert_eq!(state, State::Invalid, "{f:?}");
        } else if f.integrity == Integrity::DigestMismatch {
            assert_eq!(state, State::Modified, "{f:?}");
        } else if f.integrity == Integrity::Cannot || f.trust == Trust::Cannot {
            assert_eq!(state, State::CannotVerify, "{f:?}");
        } else if matches!(f.trust, Trust::UnknownSigner | Trust::NotTrusted) {
            assert_eq!(state, State::UnknownSigner, "{f:?}");
        } else if f.later != Later::Nothing {
            assert_eq!(state, State::Extended, "{f:?}");
        } else if f.trust == Trust::Qualified {
            assert_eq!(state, State::Qualified, "{f:?}");
        } else {
            assert_eq!(state, State::Valid, "{f:?}");
        }
    }
}

/// A fact that gets worse never makes the state better.
#[test]
fn a_worse_fact_never_improves_the_state() {
    fn pos<T: PartialEq + Copy>(list: &[T], v: T) -> usize {
        list.iter().position(|x| *x == v).unwrap()
    }
    // The orders from the best to the worst, as listed above (`Trust` and `Later` are in it).
    let trust_order = [
        Trust::Trusted,
        Trust::Qualified,
        Trust::UnknownSigner,
        Trust::NotTrusted,
        Trust::Cannot,
        Trust::Revoked,
    ];
    let integrity_order = [
        Integrity::Intact,
        Integrity::Cannot,
        Integrity::DigestMismatch,
        Integrity::Broken,
    ];
    let later_order = [
        Later::Nothing,
        Later::NoChangeFound,
        Later::Allowed,
        Later::NotExamined,
        Later::NotAllowed,
    ];
    let fine: Vec<Facts> = all_facts()
        .into_iter()
        .filter(|f| f.signed && f.shape == Shape::Fine)
        .collect();
    for a in &fine {
        for b in &fine {
            let worse = pos(&integrity_order, b.integrity) >= pos(&integrity_order, a.integrity)
                && pos(&trust_order, b.trust) >= pos(&trust_order, a.trust)
                && pos(&later_order, b.later) >= pos(&later_order, a.later);
            if worse {
                assert!(rank(derive(*b)) >= rank(derive(*a)), "{a:?} -> {b:?}");
            }
        }
    }
}

// --- the chain ---------------------------------------------------------------------------------

use trust_bits::*;

fn verdict(status: u32) -> ChainVerdict {
    judge_chain(
        status,
        || panic!("no time stamp expected"),
        || panic!("no second look expected"),
    )
}

#[test]
fn a_chain_without_errors_is_trusted() {
    let v = verdict(0);
    assert_eq!(v.trust, Trust::Trusted);
    assert!(v.notes.is_empty());
}

#[test]
fn an_untrusted_root_or_a_partial_chain_is_an_unknown_signer() {
    assert_eq!(verdict(UNTRUSTED_ROOT).trust, Trust::UnknownSigner);
    assert_eq!(verdict(PARTIAL_CHAIN).trust, Trust::UnknownSigner);
    assert_eq!(
        verdict(UNTRUSTED_ROOT | PARTIAL_CHAIN).notes,
        [Note::UntrustedRoot, Note::PartialChain]
    );
}

#[test]
fn a_revoked_certificate_is_revoked_whatever_else_is_true() {
    assert_eq!(verdict(REVOKED).trust, Trust::Revoked);
    assert_eq!(verdict(REVOKED | UNTRUSTED_ROOT).trust, Trust::Revoked);
}

#[test]
fn errors_of_the_chain_make_it_not_trusted() {
    for bit in [
        NOT_SIGNATURE_VALID,
        NOT_VALID_FOR_USAGE,
        CYCLIC,
        INVALID_EXTENSION,
        INVALID_POLICY_CONSTRAINTS,
        INVALID_BASIC_CONSTRAINTS,
        INVALID_NAME_CONSTRAINTS,
        HAS_NOT_SUPPORTED_NAME_CONSTRAINT,
        HAS_NOT_DEFINED_NAME_CONSTRAINT,
        HAS_NOT_PERMITTED_NAME_CONSTRAINT,
        HAS_EXCLUDED_NAME_CONSTRAINT,
        CTL_NOT_TIME_VALID,
        CTL_NOT_SIGNATURE_VALID,
        CTL_NOT_VALID_FOR_USAGE,
        HAS_WEAK_SIGNATURE,
        NO_ISSUANCE_CHAIN_POLICY,
        EXPLICIT_DISTRUST,
        NOT_SUPPORTED_CRITICAL_EXT,
        NOT_TIME_NESTED,
    ] {
        assert_eq!(verdict(bit).trust, Trust::NotTrusted, "{bit:#X}");
        assert_eq!(
            verdict(bit | UNTRUSTED_ROOT).trust,
            Trust::NotTrusted,
            "{bit:#X}"
        );
    }
}

#[test]
fn a_bit_nobody_knows_is_not_trusted() {
    for bit in [
        0x10_0000 << 3,
        0x4000_0000,
        0x8000_0000,
        0x20,
        0x10_0000 << 5,
    ] {
        let status = bit & !UNTRUSTED_ROOT;
        if status == 0 {
            continue;
        }
        let v = verdict(status);
        assert!(v.trust != Trust::Trusted, "{status:#X}");
    }
    assert_eq!(verdict(0x4000_0000).trust, Trust::NotTrusted);
    assert_eq!(verdict(0x8000_0000).trust, Trust::NotTrusted);
}

#[test]
fn an_unknown_revocation_state_is_only_a_remark() {
    for bits in [
        REVOCATION_STATUS_UNKNOWN,
        OFFLINE_REVOCATION,
        REVOCATION_UNKNOWN,
    ] {
        let v = verdict(bits);
        assert_eq!(v.trust, Trust::Trusted);
        assert_eq!(v.notes, [Note::RevocationNotChecked]);
    }
}

#[test]
fn an_expired_certificate_is_judged_at_the_time_of_signing() {
    // Fine then: trusted with a reservation, the time is only a claim.
    let v = judge_chain(NOT_TIME_VALID, || None, || Some(0));
    assert_eq!(v.trust, Trust::Qualified);
    assert_eq!(v.notes, [Note::ExpiredSince, Note::RevocationLost]);
    // Not valid then either, or no time to ask about: not trusted.
    let v = judge_chain(NOT_TIME_VALID, || None, || Some(NOT_TIME_VALID));
    assert_eq!(v.trust, Trust::NotTrusted);
    assert!(v.notes.contains(&Note::NotValidAtSigning));
    let v = judge_chain(NOT_TIME_VALID, || None, || None);
    assert_eq!(v.trust, Trust::NotTrusted);
    // The other errors stay: an untrusted root is still an unknown signer, a revoked one revoked.
    let v = judge_chain(
        NOT_TIME_VALID | UNTRUSTED_ROOT,
        || None,
        || Some(UNTRUSTED_ROOT),
    );
    assert_eq!(v.trust, Trust::UnknownSigner);
    let v = judge_chain(NOT_TIME_VALID | REVOKED, || None, || Some(REVOKED));
    assert_eq!(v.trust, Trust::Revoked);
    let v = judge_chain(NOT_TIME_VALID, || None, || Some(NOT_SIGNATURE_VALID));
    assert_eq!(v.trust, Trust::NotTrusted);
}

/// A signer who dates the signature back gets rid of the expiry at most.
#[test]
fn the_claimed_time_does_not_hide_the_errors_of_now() {
    for (bits, trust) in [
        (REVOKED, Trust::Revoked),
        (REVOKED | EXPLICIT_DISTRUST, Trust::Revoked),
        (EXPLICIT_DISTRUST, Trust::NotTrusted),
        (UNTRUSTED_ROOT, Trust::UnknownSigner),
        (0x4000_0000, Trust::NotTrusted),
    ] {
        let v = judge_chain(NOT_TIME_VALID | bits, || None, || Some(0));
        assert_eq!(v.trust, trust, "{bits:#X}");
    }
}

#[test]
fn the_certificate_of_a_web_server_does_not_sign_documents() {
    let list = |oids: &[&str]| oids.iter().map(|o| (*o).to_owned()).collect::<Vec<_>>();
    assert!(signs_documents(None));
    assert!(!signs_documents(Some(&[])));
    let web = list(&["1.3.6.1.5.5.7.3.1", "1.3.6.1.5.5.7.3.2"]);
    assert!(!signs_documents(Some(&web)));
    for oid in ["2.5.29.37.0", "1.3.6.1.5.5.7.3.4", "1.3.6.1.5.5.7.3.36"] {
        assert!(signs_documents(Some(&list(&["1.3.6.1.5.5.7.3.2", oid]))));
    }
}

#[test]
fn weak_digests_are_named() {
    assert!(digest_is_broken("1.2.840.113549.2.5") && !digest_is_broken("1.3.14.3.2.26"));
    assert_eq!(digest_name("1.3.14.3.2.26"), ("SHA-1".to_owned(), true));
    assert_eq!(digest_name("1.2.840.113549.2.5"), ("MD5".to_owned(), true));
    assert_eq!(
        digest_name("2.16.840.1.101.3.4.2.1"),
        ("SHA-256".to_owned(), false)
    );
}

// --- the signed samples (Windows: the cryptography is the system's) -----------------------------

#[cfg(windows)]
mod samples {
    use super::*;
    use crate::pdf::signature::tests::{find, page};
    use crate::sigverify_win::tests::TrustedRoot;

    fn sample(name: &str) -> Vec<u8> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/signatures")
            .join(name);
        std::fs::read(path).unwrap()
    }

    fn only(bytes: &[u8]) -> SigReport {
        let mut report = verify_bytes(bytes, None).unwrap();
        assert_eq!(report.signatures.len(), 1);
        report.signatures.remove(0)
    }

    fn selfsigned() -> Vec<u8> {
        sample("signed_selfsigned.pdf")
    }

    /// Appends a revision to a sample (the objects of the sample script: 1..8, page 3).
    fn extended(data: Vec<u8>, f: impl FnOnce(&mut Builder)) -> Vec<u8> {
        let mut b = Builder::resume(data);
        f(&mut b);
        b.data
    }

    fn comment(data: Vec<u8>) -> Vec<u8> {
        extended(data, |b| {
            b.obj(3, &page("7 0 R 9 0 R"));
            b.obj(
                9,
                "<</Type/Annot/Subtype/Text/Rect[10 10 30 30]/Contents(Note)/P 3 0 R>>",
            );
            b.finish(1, 10, None);
        })
    }

    #[test]
    fn an_encrypted_file_is_verified_over_its_raw_bytes() {
        // Strings and streams of the file are encrypted with the empty user password; the signature
        // is over the bytes as they are in the file.
        let data = sample("signed_encrypted.pdf");
        let s = only(&data);
        assert_eq!(s.state, State::UnknownSigner, "{:?}", s.notes);
        assert_eq!(s.field, "Signature1");
        assert_eq!(s.reason.as_deref(), Some("Encrypted"));
        // The trusted signer makes it valid; a changed byte makes it modified.
        let _root = TrustedRoot::new(&sample("signer.der"));
        assert_eq!(only(&data).state, State::Valid);
        let mut bad = data;
        let at = find(&bad, b"/Contents<", 0) - 40;
        bad[at] ^= 1;
        assert_ne!(only(&bad).state, State::Valid);
    }

    #[test]
    fn a_self_signed_signature_is_intact_but_the_signer_is_unknown() {
        let s = only(&selfsigned());
        assert_eq!(s.state, State::UnknownSigner);
        assert!(s.notes.contains(&Note::UntrustedRoot), "{:?}", s.notes);
        assert!(s.covers_whole_file && s.changes.is_empty());
        let signer = s.signer.unwrap();
        assert_eq!(signer.subject, "MM PdfEdit Test Signer");
        assert_eq!(signer.issuer, "MM PdfEdit Test Signer");
        assert_eq!(s.sub_filter, "adbe.pkcs7.detached");
        assert_eq!(s.field, "Signature1");
        assert_eq!(s.page, Some(0));
        assert_eq!(s.reason.as_deref(), Some("Sample"));
        assert!(s.signing_time.is_some());
    }

    #[test]
    fn a_changed_byte_in_either_range_is_modified() {
        let original = selfsigned();
        // In the first range: the text of the page.
        let mut a = original.clone();
        let at = find(&a, b"Signed sample", 0);
        a[at] = b'X';
        let s = only(&a);
        assert_eq!(s.state, State::Modified);
        assert!(s.notes.contains(&Note::DigestMismatch), "{:?}", s.notes);
        // In the second range: after the signature (the last byte of the file).
        let mut b = original.clone();
        let last = b.len() - 1;
        b[last] = b' ';
        let s = only(&b);
        assert_eq!(s.state, State::Modified, "{:?}", s.notes);
        // In the signature value (the end of the blob): the signature is damaged.
        let mut c = original;
        let Content::Cms(l) = &crate::pdf::signature::scan(&c, None).unwrap().entries[0].content
        else {
            panic!("no blob")
        };
        let at = l.covered.gap_start + 1 + 2 * l.der.len() - 20;
        c[at] = if c[at] == b'0' { b'1' } else { b'0' };
        let s = only(&c);
        assert_eq!(s.state, State::Invalid, "{:?}", s.notes);
    }

    #[test]
    fn a_changed_certificate_is_not_trusted() {
        // A digit inside the certificate of the message: the signature is still the signer's, the
        // certificate is no longer one that checks out.
        let mut data = selfsigned();
        let at = find(&data, b"/Contents<", 0) + 10 + 600;
        data[at] = if data[at] == b'0' { b'1' } else { b'0' };
        let s = only(&data);
        let better = matches!(s.state, State::Valid | State::Qualified | State::Extended);
        assert!(!better, "{s:?}");
    }

    #[test]
    fn garbage_in_the_gap_is_invalid() {
        let mut data = selfsigned();
        // A DER header that fits, a body that is no message.
        let at = find(&data, b"/Contents<", 0) + 10;
        let end = find(&data, b">", at);
        data[at..end].fill(b'0');
        data[at..at + 16].copy_from_slice(b"3006020101020102");
        let s = only(&data);
        assert_eq!(s.state, State::Invalid);
        assert!(s.notes.contains(&Note::CmsUnreadable), "{:?}", s.notes);
    }

    #[test]
    fn a_damaged_byte_range_is_invalid() {
        let data = selfsigned();
        // The numbers of the byte range are swapped.
        let at = find(&data, b"/ByteRange[0 ", 0) + 13;
        let text = String::from_utf8_lossy(&data[at..at + 32]).into_owned();
        let numbers: Vec<&str> = text.split_whitespace().collect();
        let swapped = format!("{:<10} {:<10} {:<10}", numbers[1], numbers[0], numbers[2]);
        let mut bad = data.clone();
        bad[at..at + swapped.len()].copy_from_slice(swapped.as_bytes());
        let s = only(&bad);
        assert_eq!(s.state, State::Invalid, "{:?}", s.notes);
        // The second range is longer than the file.
        let mut long = data;
        let c_at = at + 22;
        long[c_at..c_at + 6].copy_from_slice(b"999999");
        let s = only(&long);
        assert_eq!(s.state, State::Invalid, "{:?}", s.notes);
    }

    #[test]
    fn sha1_as_the_digest_is_a_remark() {
        let s = only(&sample("signed_sha1_digest.pdf"));
        assert_eq!(s.state, State::UnknownSigner);
        assert!(
            s.notes.contains(&Note::WeakDigest("SHA-1".into())),
            "{:?}",
            s.notes
        );
    }

    #[test]
    fn the_sha1_sub_filter_checks_the_digest_in_the_message() {
        let original = sample("signed_pkcs7_sha1.pdf");
        let s = only(&original);
        assert_eq!(s.sub_filter, "adbe.pkcs7.sha1");
        assert_eq!(s.state, State::UnknownSigner, "{:?}", s.notes);
        let mut bad = original;
        let at = find(&bad, b"Signed sample", 0);
        bad[at] = b'X';
        let s = only(&bad);
        assert_eq!(s.state, State::Modified, "{:?}", s.notes);
        assert!(s.notes.contains(&Note::ContentDigestMismatch));
    }

    #[test]
    fn the_second_signature_is_an_allowed_change_of_the_first() {
        let report = verify_bytes(&sample("signed_two.pdf"), None).unwrap();
        assert_eq!(report.signatures.len(), 2);
        let (one, two) = (&report.signatures[0], &report.signatures[1]);
        assert_eq!(
            (one.field.as_str(), two.field.as_str()),
            ("Signature1", "Signature2")
        );
        assert!(!one.covers_whole_file && two.covers_whole_file);
        assert_eq!(
            one.changes.kinds().collect::<Vec<_>>(),
            [crate::pdf::signature_diff::ChangeKind::Signature]
        );
        // Both are intact; only the chain keeps them from being valid.
        assert_eq!(one.state, State::UnknownSigner);
        assert_eq!(two.state, State::UnknownSigner);
    }

    #[test]
    fn a_comment_and_a_changed_page_after_signing_are_listed() {
        let c = comment(selfsigned());
        let s = only(&c);
        assert_eq!(s.state, State::UnknownSigner);
        assert!(!s.covers_whole_file);
        assert_eq!(
            s.changes.kinds().collect::<Vec<_>>(),
            [crate::pdf::signature_diff::ChangeKind::Comment]
        );
        let changed = extended(selfsigned(), |b| {
            b.obj(4, "<</Length 15>>\nstream\nBT (Fake) Tj ET\nendstream");
            b.finish(1, 9, None);
        });
        let s = only(&changed);
        assert_eq!(s.later, Later::NotAllowed);
        assert!(!s.changes.others.is_empty());
    }

    #[test]
    fn bytes_after_the_range_without_any_change_are_not_valid() {
        let mut data = selfsigned();
        data.extend(b"\n");
        let s = only(&data);
        assert_eq!(s.bytes_after, 1);
        assert!(!s.covers_whole_file);
        assert!(s.changes.is_empty());
    }

    // The chain engine trusts only the certificate of the samples, in memory.

    #[test]
    fn a_trusted_signer_gives_valid_and_later_changes_are_judged() {
        let cert = sample("signer.der");
        let _root = TrustedRoot::new(&cert);
        let s = only(&selfsigned());
        assert_eq!(s.state, State::Valid, "{:?}", s.notes);
        // Whatever was added after the signature, it is not covered by it: never valid.
        let s = only(&comment(selfsigned()));
        assert_eq!(s.state, State::Extended, "{:?}", s.notes);
        let changed = extended(selfsigned(), |b| {
            b.obj(4, "<</Length 15>>\nstream\nBT (Fake) Tj ET\nendstream");
            b.finish(1, 9, None);
        });
        assert_eq!(only(&changed).state, State::Extended);
        // One byte of the signed range: modified.
        let mut flipped = selfsigned();
        let at = find(&flipped, b"Signed sample", 0);
        flipped[at] = b'X';
        assert_eq!(only(&flipped).state, State::Modified);
        // SHA-1 is not simply valid.
        let s = only(&sample("signed_sha1_digest.pdf"));
        assert_eq!(s.state, State::Qualified, "{:?}", s.notes);
        assert!(s.notes.contains(&Note::WeakDigest("SHA-1".into())));
        let s = only(&sample("signed_pkcs7_sha1.pdf"));
        assert_eq!(s.state, State::Qualified, "{:?}", s.notes);
        // Two signatures: only the second covers the whole file.
        let report = verify_bytes(&sample("signed_two.pdf"), None).unwrap();
        assert_eq!(report.signatures[0].state, State::Extended);
        assert_eq!(report.signatures[1].state, State::Valid);
        // Bytes after the range: never plain valid.
        let mut tail = selfsigned();
        tail.extend(b"\n");
        assert_eq!(only(&tail).state, State::Extended);
    }

    /// The forgeries of the independent review (`tests/signatures/attacks/`): the signed bytes are
    /// untouched and the signer is trusted, but in most of them the page shows another amount than
    /// the signed one. The comparison with the signed revision does not see all of them, so no
    /// state but "extended" may come out, also when a certification allows no change (P1).
    #[test]
    fn forgeries_after_signing_are_never_valid() {
        let mut seen = 0;
        for entry in std::fs::read_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/signatures/attacks"),
        )
        .unwrap()
        {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            // 1x and 2x of the first review, 4x a signature that locks fields (#188).
            if !name.starts_with(['1', '2', '4']) || !name.ends_with(".pdf") {
                continue;
            }
            let locks = name.starts_with('4');
            let root = if locks { "lock.der" } else { "root.der" };
            let _root = TrustedRoot::new(&sample(&format!("attacks/{root}")));
            for s in verify_file(&path, None).unwrap().signatures {
                if s.state != State::NotSigned {
                    assert_eq!(s.state, State::Extended, "{name}: {:?}", s.notes);
                    // These are seen by the comparison too.
                    assert!(
                        !locks || s.later == Later::NotAllowed,
                        "{name}: {:?}",
                        s.changes
                    );
                }
            }
            seen += 1;
        }
        assert_eq!(seen, 16);
    }

    /// The good case next to them (#188): two people sign one form, each locks a part of it.
    #[test]
    fn two_signatures_that_lock_their_own_fields_are_both_intact() {
        let _root = TrustedRoot::new(&sample("attacks/lock.der"));
        let one = verify_bytes(&sample("signed_locked_one.pdf"), None).unwrap();
        // The samples were made without the signing certificate attribute PAdES demands (#173).
        let intact = |s: &SigReport| {
            assert_eq!(s.state, State::Qualified);
            assert!(s.notes.contains(&Note::NoSigningCertificate));
        };
        intact(&one.signatures[0]);
        assert_eq!(one.signatures[1].state, State::NotSigned);
        let two = verify_bytes(&sample("signed_locked_two.pdf"), None).unwrap();
        let (first, second) = (&two.signatures[0], &two.signatures[1]);
        assert_eq!(first.state, State::Extended);
        assert_eq!(first.later, Later::Allowed, "{:?}", first.changes);
        intact(second);
        assert!(first.lock.covers("group.sum") && !first.lock.covers("note"));
        assert!(second.lock.covers("note") && !second.lock.covers("total"));
    }

    #[test]
    fn the_certificate_must_fit_and_be_in_its_time() {
        {
            let _root = TrustedRoot::new(&sample("attacks/tls.der"));
            let s = only(&sample("attacks/30_tls_cert.pdf"));
            assert_eq!(s.state, State::UnknownSigner, "{:?}", s.notes);
            assert!(s.notes.contains(&Note::KeyUsage));
        }
        let _root = TrustedRoot::new(&sample("attacks/expired.der"));
        let s = only(&sample("attacks/31_expired_backdated.pdf"));
        assert_eq!(s.state, State::Qualified, "{:?}", s.notes);
        assert!(s.notes.contains(&Note::ExpiredSince));
    }
}

#[test]
fn a_file_that_is_not_a_pdf_is_not_read() {
    assert!(matches!(
        verify_bytes(b"hello", None),
        Err(VerifyError::Unreadable { .. })
    ));
    let mut b = Builder::new();
    b.obj(1, "<</Type/Catalog>>");
    b.finish(1, 2, None);
    let report = verify_bytes(&b.data, None).unwrap();
    assert!(report.signatures.is_empty());
}

/// The DocMDP level decides whether what came after the signature is allowed (the state also
/// needs the cryptography, which these made-up blobs do not have, so the fact is looked at).
#[test]
fn docmdp_decides_what_later_changes_mean() {
    let later = |p: Option<u8>, change: &dyn Fn(&[u8]) -> Vec<u8>| {
        let signed = base(&Opts {
            docmdp: p,
            perms: p.is_some(),
            ..Opts::default()
        });
        let report = verify_bytes(&change(&signed), None).unwrap();
        assert_eq!(report.signatures.len(), 1);
        assert_eq!(report.signatures[0].docmdp, p);
        report.signatures[0].later
    };
    let fill = |data: &[u8]| {
        revise(data, |b| {
            b.obj(
                9,
                "<</Type/Annot/Subtype/Widget/FT/Tx/T(name)/V(new)/Rect[72 500 272 550]/P 3 0 R>>",
            );
            b.finish(1, 11, Some(10));
        })
    };
    let page_change = |data: &[u8]| {
        revise(data, |b| {
            b.obj(4, "<</Length 15>>\nstream\nBT (Fake) Tj ET\nendstream");
            b.finish(1, 11, Some(10));
        })
    };
    let comment = |data: &[u8]| with_comment(data);
    // (level, comment, form filling, page content)
    for (p, c, f) in [
        (None, Later::Allowed, Later::Allowed),
        (Some(1), Later::NotAllowed, Later::NotAllowed),
        (Some(2), Later::NotAllowed, Later::Allowed),
        (Some(3), Later::Allowed, Later::Allowed),
    ] {
        assert_eq!(later(p, &comment), c, "comment, {p:?}");
        assert_eq!(later(p, &fill), f, "form, {p:?}");
        assert_eq!(later(p, &page_change), Later::NotAllowed, "page, {p:?}");
    }
    assert_eq!(later(None, &|d| d.to_vec()), Later::Nothing);
}

/// What the state is when the cryptography is not there: never better than "cannot verify" for
/// an intact file, and worse when something came after the signature that is not allowed.
#[cfg(not(windows))]
#[test]
fn without_the_system_cryptography_nothing_is_valid() {
    let data = base(&Opts::default());
    let report = verify_bytes(&data, None).unwrap();
    assert_eq!(report.signatures[0].state, State::CannotVerify);
    assert!(report.signatures[0].notes.contains(&Note::NotWindows));
}

/// `/Perms /DocMDP` can name anything: a time stamp certifies nothing, but the rule written there holds.
#[test]
fn a_time_stamp_is_no_certification() {
    use crate::pdf::signature::tests::{Opts, base};
    for (sub_filter, certifies) in [("ETSI.RFC3161", false), ("ETSI.CAdES.detached", true)] {
        let data = base(&Opts {
            sub_filter,
            docmdp: Some(1),
            perms: true,
            unsigned: false,
        });
        let sig = verify_bytes(&data, None).unwrap().signatures.remove(0);
        assert_eq!((sig.certifying, sig.docmdp), (certifies, Some(1)));
        let remark = sig.notes.contains(&Note::StampAsCertification);
        assert_eq!(remark, !certifies);
    }
}

/// The names in a file are as long as the file likes.
#[test]
fn a_name_from_the_file_is_cut_for_a_remark() {
    let long = "1.".repeat(100_000);
    let (name, weak) = digest_name(&long);
    assert!(!weak && name.chars().count() <= 201 && name.ends_with('…'));
    let sub_filter: &str = Box::leak("X".repeat(5000).into_boxed_str());
    let data = crate::pdf::signature::tests::base(&crate::pdf::signature::tests::Opts {
        sub_filter,
        ..Default::default()
    });
    let sig = verify_bytes(&data, None).unwrap().signatures.remove(0);
    let [Note::Unsupported(Unsupported::SubFilter(name))] = &sig.notes[..] else {
        panic!("{} remarks", sig.notes.len());
    };
    assert_eq!(name.chars().count(), 201);
}

// --- signatures the document does not list any more (#215) ----------------------------------------

/// Appends a revision with this trailer (its `/Prev` and `/Size` are added) to a file with a
/// classic table.
fn with_trailer(data: &[u8], objects: &[(u32, &str)], trailer: &str) -> Vec<u8> {
    let mut b = Builder::resume(data.to_vec());
    for (number, body) in objects {
        b.obj(*number, body);
    }
    b.finish(1, 60, None);
    let at = b.data.windows(9).rposition(|w| w == b"/Root 1 0").unwrap();
    let end = b.data.len();
    let tail = String::from_utf8_lossy(&b.data[at..end]).into_owned();
    b.data.truncate(at);
    b.data
        .extend(tail.replace("/Root 1 0 R", trailer).into_bytes());
    b.data
}

fn encrypted_sample() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/signatures/signed_encrypted.pdf"
    );
    std::fs::read(path).unwrap()
}

/// How many signatures the check lists, and how many it says are only in the bytes.
fn listed_and_lost(data: &[u8]) -> (usize, usize) {
    match verify_bytes(data, None) {
        Ok(report) => (report.signatures.len(), report.lost),
        Err(VerifyError::WrongPassword { held } | VerifyError::Unreadable { held, .. }) => {
            (0, held)
        }
        Err(e) => panic!("{e:?}"),
    }
}

#[test]
fn an_encrypted_file_that_loses_its_signature_says_so() {
    let data = encrypted_sample();
    assert_eq!(listed_and_lost(&data), (1, 0));
    let id = "/ID[<000102030405060708090A0B0C0D0E0F><000102030405060708090A0B0C0D0E0F>]";
    let other = id.replace("0001", "FF01");
    let lookup = |trailer: &str| listed_and_lost(&with_trailer(&data, &[(20, "null")], trailer));
    // The same trailer: the signature is there as before.
    assert_eq!(lookup(&format!("/Root 1 0 R/Encrypt 9 0 R{id}")), (1, 0));
    // Nothing can be decrypted any more.
    for trailer in [
        "/Root 1 0 R/Encrypt 9 0 R".to_owned(),
        format!("/Root 1 0 R/Encrypt 9 0 R{other}"),
        "/Root 1 0 R/Encrypt null".to_owned(),
    ] {
        assert_eq!(lookup(&trailer), (0, 1), "{trailer}");
    }
    // Read without decrypting: it is listed, as an invalid one.
    for trailer in ["/Root 1 0 R".to_owned(), format!("/Root 1 0 R{id}")] {
        let update = with_trailer(&data, &[(20, "null")], &trailer);
        let report = verify_bytes(&update, None).unwrap();
        assert_eq!((report.signatures.len(), report.lost), (1, 0), "{trailer}");
        assert_eq!(report.signatures[0].state, State::Invalid, "{trailer}");
    }
    // A password that does not open the file.
    let wrong = verify_bytes(&data, Some("wrong"));
    assert!(
        matches!(wrong, Ok(_) | Err(VerifyError::WrongPassword { held: 1 })),
        "{wrong:?}"
    );
}

#[test]
fn a_signature_the_document_forgets_is_counted() {
    let data = base(&Opts::default());
    let lost = |objects: &[(u32, &str)]| {
        listed_and_lost(&with_trailer(&data, objects, "/Root 1 0 R/Info 10 0 R"))
    };
    assert_eq!(lost(&[(20, "null")]), (1, 0));
    // The form is gone, its list is empty, the field is empty, its value is something else.
    let catalog = "<</Type/Catalog/Pages 2 0 R>>";
    let field = |value: &str| {
        format!(
            "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1){value}/Rect[72 600 272 650]/P 3 0 R/F 132>>"
        )
    };
    assert_eq!(lost(&[(1, catalog)]), (0, 1));
    assert_eq!(lost(&[(6, "<</Fields[]/SigFlags 3>>")]), (0, 1));
    assert_eq!(lost(&[(7, &field(""))]), (1, 1));
    assert_eq!(lost(&[(7, &field("/V<</Type/Sig>>"))]), (1, 1));
    // The whole file made anew by another program holds no signature any more.
    let mut anew = crate::pdf::signature::load(&data, None).unwrap().doc;
    let mut bytes = Vec::new();
    anew.catalog_mut().unwrap().remove(b"AcroForm");
    anew.save_to(&mut bytes).unwrap();
    assert_eq!(listed_and_lost(&bytes), (0, 0));
    // Unreadable altogether.
    let cut = [&data[..], b"\nstartxref\n5\n%%EOF\n"].concat();
    let (listed, held) = listed_and_lost(&cut);
    assert_eq!(listed + held, 1);
}

/// The first of two signatures disappears, the second one stays.
#[test]
fn one_of_several_signatures_that_is_gone_is_counted() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/signatures/signed_two.pdf"
    );
    let data = std::fs::read(path).unwrap();
    let report = verify_bytes(&data, None).unwrap();
    assert_eq!((report.signatures.len(), report.lost), (2, 0));
    let id = report.signatures[0].field_id.unwrap().0;
    let update = with_trailer(&data, &[(id, "<</FT/Sig/T(x)>>")], "/Root 1 0 R");
    let report = verify_bytes(&update, None).unwrap();
    assert_eq!((report.signatures.len(), report.lost), (2, 1));
    assert!(
        report
            .signatures
            .iter()
            .any(|s| s.state == State::NotSigned)
    );
}
