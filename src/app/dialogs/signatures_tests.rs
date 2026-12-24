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
