use super::*;

type Sender = std::sync::mpsc::Sender<Result<Done, Failure>>;

fn running() -> (Job, Sender, Arc<Control>) {
    let (tx, rx) = channel();
    let control = Arc::new(Control::default());
    (Job::Running(rx, control.clone()), tx, control)
}

fn done(path: &str) -> Result<Done, Failure> {
    Ok(Done {
        path: path.into(),
        state: State::Valid,
        stamp: None,
    })
}

#[test]
fn a_job_that_is_adopted_is_cancelled_and_kept() {
    let mut left = Leftovers::default();
    let (job, tx, control) = running();
    left.adopt(job);
    assert!(control.cancel.load(Ordering::Relaxed));
    assert!(!left.is_empty());
    assert!(left.poll().is_empty(), "still running: nothing to say");
    assert!(!left.is_empty());
    tx.send(done("a.pdf")).unwrap();
    assert_eq!(
        left.poll(),
        vec![Outcome::Written(std::path::PathBuf::from("a.pdf"))]
    );
    assert!(left.is_empty());
}

#[test]
fn cancelled_and_failed_jobs_are_silent() {
    let mut left = Leftovers::default();
    let (job, tx, _) = running();
    left.adopt(job);
    tx.send(Err(SignError::Cancelled.into())).unwrap();
    let (job, tx, _) = running();
    left.adopt(job);
    tx.send(Err(Failure::Changed)).unwrap();
    let (job, tx, _) = running();
    left.adopt(job);
    drop(tx);
    assert!(left.poll().is_empty());
    assert!(left.is_empty());
}

#[test]
fn only_a_running_job_is_adopted() {
    let mut left = Leftovers::default();
    left.adopt(Job::Idle);
    left.adopt(done_job());
    assert!(left.is_empty());
}

fn done_job() -> Job {
    Job::Done(done("b.pdf").unwrap())
}

#[test]
fn several_jobs_report_independently() {
    let mut left = Leftovers::default();
    let (first, tx1, _) = running();
    let (second, tx2, _) = running();
    left.adopt(first);
    left.adopt(second);
    tx2.send(done("two.pdf")).unwrap();
    assert_eq!(
        left.poll(),
        vec![Outcome::Written(std::path::PathBuf::from("two.pdf"))]
    );
    assert!(!left.is_empty());
    tx1.send(done("one.pdf")).unwrap();
    assert_eq!(
        left.poll(),
        vec![Outcome::Written(std::path::PathBuf::from("one.pdf"))]
    );
}

#[test]
fn a_failed_write_is_reported_as_it_may_leave_a_file() {
    let mut left = Leftovers::default();
    let (job, tx, _) = running();
    left.adopt(job);
    tx.send(Err(Failure::Write("stranded".into()))).unwrap();
    assert_eq!(left.poll(), vec![Outcome::WriteFailed("stranded".into())]);
    assert!(left.is_empty());
}

#[test]
fn the_wanted_field_is_chosen_once_or_reported_missing() {
    let listed = |number| EmptyField {
        id: (number, 0),
        name: format!("f{number}"),
        page: Some(0),
        unseen: None,
        locked: None,
        lock: Default::default(),
    };
    let fields = [listed(4), listed(7)];
    let mut wanted = Some((7, 0));
    assert_eq!(take_wanted(&fields, &mut wanted), Some(Ok(1)));
    assert_eq!(wanted, None);
    assert_eq!(take_wanted(&fields, &mut wanted), None);
    // Not offered (signed, locked, removed), or another generation of the number.
    for id in [(9, 0), (7, 1)] {
        let mut wanted = Some(id);
        assert_eq!(take_wanted(&fields, &mut wanted), Some(Err(())));
        assert_eq!(wanted, None);
    }
}

#[test]
fn the_permissions_switch_the_choices_off_with_the_reason() {
    let field = EmptyField {
        id: (4, 0),
        name: "f".into(),
        page: Some(0),
        unseen: None,
        locked: Some(Blocked::Unclear),
        lock: Default::default(),
    };
    let mut found = Found {
        certs: Vec::new(),
        fields: vec![field],
        new_locked: None,
        rights: SignRights::ALL,
        signed: false,
    };
    assert_eq!(found.refused(None), None);
    assert_eq!(
        found.refused(Some(0)),
        Some(blocked_text(&Blocked::Unclear))
    );
    assert!(found.certifiable());
    // Filling only: no new signature, no certification; the lock still says why.
    found.rights = SignRights {
        field: true,
        ..SignRights::default()
    };
    assert_eq!(
        found.refused(None),
        Some(forbidden_text(Forbidden::NewField))
    );
    assert_eq!(
        found.refused(Some(0)),
        Some(blocked_text(&Blocked::Unclear))
    );
    assert!(!found.certifiable());
    found.rights = SignRights::default();
    assert_eq!(
        found.refused(Some(0)),
        Some(forbidden_text(Forbidden::Field))
    );
    found.rights = SignRights::ALL;
    found.signed = true;
    assert!(!found.certifiable());
}

fn found(ids: &[u32]) -> Found {
    let field = |&number: &u32| EmptyField {
        id: (number, 0),
        name: format!("f{number}"),
        page: Some(0),
        unseen: None,
        locked: None,
        lock: Default::default(),
    };
    Found {
        certs: Vec::new(),
        fields: ids.iter().map(field).collect(),
        new_locked: None,
        rights: SignRights::ALL,
        signed: false,
    }
}

const SOME: Rights = Rights {
    may_modify: false,
    ..Rights::ALL
};

/// As `sign_step` does it: the reading is started and what it found is taken.
fn read_again(dlg: &mut SignDialog, revision: u64, rights: Rights) {
    assert!(matches!(dlg.phase, Phase::Waiting));
    dlg.revision = revision;
    dlg.rights = Some(rights);
    dlg.field = None;
}

#[test]
fn the_window_reads_again_and_keeps_the_chosen_field() {
    let mut dlg = SignDialog::default();
    read_again(&mut dlg, 1, SOME);
    dlg.fill(found(&[4, 7]), 1, SOME);
    dlg.field = Some(1);
    dlg.error = Some("old".into());
    dlg.refresh(1, SOME);
    assert!(matches!(dlg.phase, Phase::Ready(_)) && dlg.error.is_some());
    // The owner password was entered; the field is at another place of the list.
    dlg.refresh(1, Rights::ALL);
    assert!(dlg.error.is_none());
    read_again(&mut dlg, 1, Rights::ALL);
    // The document changed meanwhile: read once more, the choice is not lost.
    dlg.fill(found(&[7]), 2, Rights::ALL);
    dlg.refresh(2, Rights::ALL);
    read_again(&mut dlg, 2, Rights::ALL);
    dlg.fill(found(&[2, 4, 7]), 2, Rights::ALL);
    assert_eq!(dlg.field, Some(2));
    // A field that is gone is not an error, a new signature is chosen.
    dlg.refresh(3, Rights::ALL);
    read_again(&mut dlg, 3, Rights::ALL);
    dlg.fill(found(&[4]), 3, Rights::ALL);
    assert_eq!((dlg.field, &dlg.error), (None, &None));
}

#[test]
fn a_failed_reading_is_tried_again_only_after_a_change() {
    let mut dlg = SignDialog::default();
    read_again(&mut dlg, 1, SOME);
    dlg.phase = Phase::Failed("no".into());
    dlg.refresh(1, SOME);
    assert!(matches!(dlg.phase, Phase::Failed(_)));
    dlg.refresh(1, Rights::ALL);
    read_again(&mut dlg, 1, Rights::ALL);
    dlg.phase = Phase::Failed("again".into());
    for _ in 0..3 {
        dlg.refresh(1, Rights::ALL);
        assert!(matches!(dlg.phase, Phase::Failed(_)), "no loop");
    }
    dlg.refresh(2, Rights::ALL);
    assert!(matches!(dlg.phase, Phase::Waiting));
}

#[test]
fn a_time_stamp_needs_the_address_of_a_server() {
    let mut settings = SignSettings::default();
    assert!(!settings.time_stamp && settings.time_stamp_url.is_empty());
    assert!(!address_missing(&settings));
    settings.time_stamp_url = "nonsense".into();
    assert!(!address_missing(&settings), "not ticked: nothing is asked");
    settings.time_stamp = true;
    for bad in [
        "",
        "  ",
        "tsa.test",
        "ftp://tsa.test",
        "https://user@tsa.test",
    ] {
        settings.time_stamp_url = bad.into();
        assert!(address_missing(&settings), "{bad}");
    }
    for good in ["http://tsa.test/tsr", " https://tsa.test "] {
        settings.time_stamp_url = good.into();
        assert!(!address_missing(&settings), "{good}");
    }
}

#[test]
fn a_failed_time_stamp_says_that_signing_works_without_it() {
    use crate::timestamp::StampError;
    for e in [
        StampError::Address,
        StampError::Server("HTTP 500".into()),
        StampError::Unreadable,
        StampError::Refused("no".into()),
        StampError::Another,
        StampError::Bad(vec![crate::sigverify::Note::StampUsage]),
        StampError::TooLarge,
        StampError::Write("no".into()),
    ] {
        let text = failure_text(&Failure::Sign(e.into()));
        assert!(text.ends_with(&t!("sign.stamp.without")), "{text}");
    }
}
