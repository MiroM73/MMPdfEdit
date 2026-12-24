use super::*;
use crate::pdf::signature::tests::{Opts, base};
use crate::sigverify::{CertInfo, verify_bytes};

fn report(sub_filter: &'static str) -> SigReport {
    let data = base(&Opts {
        sub_filter,
        ..Opts::default()
    });
    let mut sig = verify_bytes(&data, None).unwrap().signatures.remove(0);
    sig.name = Some("The Director".into());
    sig.reason = Some("I agree".into());
    sig.location = Some("Head office".into());
    sig.signer = Some(CertInfo {
        subject: "Somebody".into(),
        ..CertInfo::default()
    });
    sig.signing_time = Some(1_700_000_000);
    sig.state = State::Valid;
    sig.notes.clear();
    sig
}

fn text(sig: &SigReport) -> String {
    let rows = lines(sig).into_iter().map(|(l, v)| format!("{l}: {v}\n"));
    rows.collect()
}

/// Anybody can have any file stamped and write a name beside it.
#[test]
fn a_document_time_stamp_is_not_shown_as_a_signature() {
    let shown = text(&report("ETSI.RFC3161"));
    for never in ["The Director", "I agree", "Head office"] {
        assert!(!shown.contains(never), "{shown}");
    }
    let signer = t!("signatures.signer");
    assert!(!shown.contains(&signer) && shown.contains(&t!("signatures.stamp.server")));
    let shown = text(&report("ETSI.CAdES.detached"));
    assert!(shown.contains("The Director") && shown.contains(&signer));
}

#[test]
fn every_state_of_a_time_stamp_has_words_of_its_own() {
    let (mut stamp, mut plain) = (report("ETSI.RFC3161"), report("ETSI.CAdES.detached"));
    for state in [
        State::Valid,
        State::Qualified,
        State::Extended,
        State::UnknownSigner,
        State::Modified,
        State::Invalid,
        State::CannotVerify,
    ] {
        stamp.state = state;
        plain.state = state;
        assert_ne!(state_key(&stamp), state_key(&plain));
        let cannot = state == State::CannotVerify;
        assert_eq!(state_hint(&stamp) == state_hint(&plain), cannot);
    }
}

#[test]
fn a_time_stamp_that_proves_nothing_says_so() {
    let mut stamp = TimeStamp {
        time: Some(1_700_000_000),
        latest: 1_700_000_000,
        server: Some(CertInfo {
            subject: "Time Server".into(),
            ..CertInfo::default()
        }),
        proven: true,
        notes: Vec::new(),
    };
    let no_proof = t!("signatures.stamp.no_proof");
    let shown = stamp_text(&stamp);
    assert!(shown.contains("Time Server") && !shown.contains(&no_proof));
    stamp.proven = false;
    stamp.notes = vec![Note::UntrustedRoot];
    let shown = stamp_text(&stamp);
    assert!(shown.contains(&no_proof) && shown.contains(&note_text(&Note::UntrustedRoot)));
    let shown = stamp_text(&TimeStamp::unusable(Note::StampOfAnother));
    assert!(shown.starts_with(&no_proof), "{shown}");
}

/// The hint says what is wrong with the time stamp, and promises the time only when it is proven.
#[test]
fn the_hint_of_a_time_stamp_fits_the_reason() {
    let mut stamp = report("ETSI.RFC3161");
    stamp.state = State::UnknownSigner;
    let mut hint = |notes: &[Note]| {
        stamp.notes = notes.to_vec();
        state_hint(&stamp)
    };
    let expired = hint(&[Note::StampExpired]);
    assert_eq!(expired, "signatures.stamp.hint.expired");
    let unknown = hint(&[Note::UntrustedRoot, Note::StampExpired]);
    assert_eq!(unknown, "signatures.stamp.hint.unknown");
    for note in [Note::StampUsage, Note::StampInFuture] {
        assert_eq!(hint(&[note]), "signatures.stamp.hint.no_proof");
    }
    stamp.state = State::Extended;
    stamp.trust = Trust::Trusted;
    assert_eq!(state_hint(&stamp), "signatures.stamp.hint.extended");
    stamp.trust = Trust::Qualified;
    let reserved = "signatures.stamp.hint.extended_reserved";
    assert_eq!(state_hint(&stamp), reserved);
}

#[test]
fn a_time_stamp_shows_no_certification() {
    for (kind, shows) in [("ETSI.RFC3161", false), ("ETSI.CAdES.detached", true)] {
        let mut sig = report(kind);
        sig.docmdp = Some(2);
        assert_eq!(text(&sig).contains(&t!("signatures.docmdp")), shows);
    }
}

/// Signatures the document does not list any more (#215) are said in the window, in the copied report
/// and beside an error, and "no signatures" is not said then.
#[test]
fn lost_signatures_are_told() {
    let data = base(&Opts::default());
    let mut report = verify_bytes(&data, None).unwrap();
    assert_eq!(summary(&report), None);
    report.lost = 2;
    let told = t!("signatures.lost", count = 2);
    assert_eq!(summary(&report), Some((told.clone(), true)));
    report.signatures.clear();
    assert_eq!(summary(&report), Some((told.clone(), true)));
    let copied = report_text("a.pdf", &report);
    assert!(copied.contains(&told) && !copied.contains(&t!("signatures.none")));
    report.lost = 0;
    assert_eq!(summary(&report), Some((t!("signatures.none"), false)));
    assert!(report_text("a.pdf", &report).contains(&t!("signatures.none")));

    let held = t!("signatures.held", count = 1);
    assert!(error_text(&VerifyError::WrongPassword { held: 1 }).contains(&held));
    let why = String::from("odd");
    assert!(error_text(&VerifyError::Unreadable { why, held: 1 }).contains(&held));
    let none = error_text(&VerifyError::WrongPassword { held: 0 });
    assert_eq!(none, t!("signatures.err.password"));
}
