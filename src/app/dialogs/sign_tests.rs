use super::*;

type Sender = std::sync::mpsc::Sender<Result<Done, Failure>>;

fn running() -> (Job, Sender, Arc<AtomicBool>) {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    (Job::Running(rx, cancel.clone()), tx, cancel)
}

fn done(path: &str) -> Result<Done, Failure> {
    Ok(Done {
        path: path.into(),
        state: State::Valid,
    })
}

#[test]
fn a_job_that_is_adopted_is_cancelled_and_kept() {
    let mut left = Leftovers::default();
    let (job, tx, cancel) = running();
    left.adopt(job);
    assert!(cancel.load(Ordering::Relaxed));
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
