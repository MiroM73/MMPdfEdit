//! Tests of `service.rs`, with the mock engine.

use super::*;
use crate::pdf::Tile;
use crate::pdf::mock::MockBackend;
use crate::print::devmode::Sides;
use crate::print::layout::Side;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Duration;

fn matcher(query: &str) -> Arc<Matcher> {
    Arc::new(Matcher::new(query, Default::default()).unwrap())
}

/// A render job for a whole page of `w` x `h` pixels.
fn spec(doc: DocId, page: usize, w: u32, h: u32) -> RenderSpec {
    RenderSpec {
        doc,
        page,
        width: w,
        height: h,
        tile: Tile { x: 0, y: 0, w, h },
        dark: Default::default(),
        revision: 0,
        turn: crate::pageview::Turn::R0,
    }
}

/// Waits until the mock engine has entered its gated render, i.e. the worker is busy with it.
fn wait_entered(entered: &Receiver<()>) {
    entered
        .recv_timeout(Duration::from_secs(10))
        .expect("the worker never started the gated render");
}

fn wait_for(svc: &PdfService, mut want: impl FnMut(&Response) -> bool) -> Response {
    // A deadline, not a count of sleeps: under load a sleep lasts much longer than asked.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        while let Some(r) = svc.poll() {
            if want(&r) {
                return r;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("no matching answer from the worker");
}

#[test]
fn open_and_render_roundtrip() {
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    let mut svc = PdfService::start(
        || Ok(MockBackend::default()),
        move || {
            w.fetch_add(1, Ordering::Relaxed);
        },
    );
    let doc = svc.open("a.pdf".into(), None);
    let Response::Opened { result, .. } = wait_for(&svc, |r| matches!(r, Response::Opened { .. }))
    else {
        unreachable!()
    };
    assert_eq!(result.unwrap().pages.len(), 3);
    svc.render(spec(doc, 1, 4, 2), Priority::High);
    let Response::Rendered { result, .. } =
        wait_for(&svc, |r| matches!(r, Response::Rendered { .. }))
    else {
        unreachable!()
    };
    let bmp = result.unwrap();
    assert_eq!((bmp.width, bmp.height, bmp.rgba.len()), (4, 2, 32));
    assert!(wakes.load(Ordering::Relaxed) >= 1);
}

/// Waits for the answer to a thumbnail job and to an outline job (they may come in any order).
fn thumbnail_and_outline_answers(
    svc: &PdfService,
) -> (
    Result<crate::pdf::Bitmap, PdfError>,
    Result<Vec<crate::pdf::OutlineItem>, PdfError>,
) {
    let (mut thumbnail, mut outline) = (None, None);
    while thumbnail.is_none() || outline.is_none() {
        match wait_for(svc, |r| {
            matches!(r, Response::Thumbnail { .. } | Response::Outline { .. })
        }) {
            Response::Thumbnail { result, .. } => thumbnail = Some(result),
            Response::Outline { result, .. } => outline = Some(result),
            _ => unreachable!(),
        }
    }
    (thumbnail.unwrap(), outline.unwrap())
}

/// A thumbnail is answered as a `Thumbnail` (never as a `Rendered` tile) and the outline
/// comes back from the engine.
#[test]
fn thumbnail_and_outline_have_their_own_answers() {
    let mut svc = PdfService::start(|| Ok(MockBackend::default()), || {});
    let doc = svc.open("a.pdf".into(), None);
    wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
    svc.thumbnail(spec(doc, 2, 3, 4));
    svc.outline(doc);
    let (thumbnail, outline) = thumbnail_and_outline_answers(&svc);
    assert_eq!(thumbnail.unwrap().rgba.len(), 48);
    let outline = outline.unwrap();
    assert_eq!(outline.len(), 3);
    assert_eq!(outline[0].children[0].page, Some(1));
    assert_eq!(outline[2].page, None);
    // Nothing was answered as a tile.
    thread::sleep(Duration::from_millis(50));
    while let Some(r) = svc.poll() {
        assert!(!matches!(r, Response::Rendered { .. }));
    }
}

/// A page is searched by its own job, the answer carries the id of the search, and the text of
/// a page can be asked for too.
#[test]
fn find_and_page_text_answers() {
    let mut svc = PdfService::start(|| Ok(MockBackend::default()), || {});
    let doc = svc.open("a.pdf".into(), None);
    wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
    svc.find(doc, 1, 7, matcher("HELLO"), Default::default());
    match wait_for(&svc, |r| matches!(r, Response::Found { .. })) {
        Response::Found {
            page,
            search,
            result,
            ..
        } => {
            assert_eq!((page, search), (1, 7));
            let found = result.unwrap().found;
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].hit, crate::pdf::text::Hit { start: 7, len: 5 });
        }
        _ => unreachable!(),
    }
    svc.page_text(doc, 0);
    match wait_for(&svc, |r| matches!(r, Response::PageText { .. })) {
        Response::PageText { result, .. } => assert_eq!(result.unwrap().chars.len(), 11),
        _ => unreachable!(),
    }
    svc.copy_text(doc, 0, 7, 6, usize::MAX);
    match wait_for(&svc, |r| matches!(r, Response::CopiedText { .. })) {
        Response::CopiedText { copy, result, .. } => {
            assert_eq!(copy, 7);
            let copied = result.unwrap();
            assert_eq!(copied.text.chars().count(), 5);
            assert_eq!(copied.rects.len(), 1);
        }
        _ => unreachable!(),
    }
}

fn print_settings(printer: &str) -> PrintSettings {
    PrintSettings {
        printer: printer.into(),
        devmode: Vec::new(),
        scaling: crate::print::Scaling::Fit,
        sheet: Default::default(),
        annotations: true,
        auto_rotate: true,
        grey: false,
        ask_sides: false,
        job_name: "test".into(),
        output: None,
    }
}

/// A print job runs as start, one job per page (or blank side), end; each step has its own answer, and an
/// abort has none but reaches the engine.
#[test]
fn print_job_runs_page_by_page() {
    let backend = MockBackend::default();
    let prints = backend.prints.clone();
    let mut svc = PdfService::start(move || Ok(backend), || {});
    let doc = svc.open("a.pdf".into(), None);
    wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
    let mut settings = print_settings("p");
    settings.devmode = crate::print::devmode::tests::sample();
    crate::print::devmode::set_sides(&mut settings.devmode, Sides::ShortEdge);
    svc.print_start(5, doc, settings);
    let r = wait_for(&svc, |r| matches!(r, Response::PrintStarted { .. }));
    assert!(matches!(
        r,
        Response::PrintStarted {
            id: 5,
            result: Ok(Sides::ShortEdge)
        }
    ));
    for page in [Some(2), None, Some(0)] {
        svc.print_side(5, Side::single(page));
        let r = wait_for(&svc, |r| matches!(r, Response::PrintedSide { .. }));
        assert!(matches!(
            r,
            Response::PrintedSide {
                id: 5,
                result: Ok(())
            }
        ));
    }
    // A side with several pages goes through as it is.
    let side = Side {
        pages: vec![Some(7), None],
        back: true,
    };
    svc.print_side(5, side);
    wait_for(&svc, |r| matches!(r, Response::PrintedSide { .. }));
    svc.print_end(5);
    let r = wait_for(&svc, |r| matches!(r, Response::PrintFinished { .. }));
    assert!(matches!(
        r,
        Response::PrintFinished {
            id: 5,
            result: Ok(())
        }
    ));
    svc.print_start(6, doc, print_settings("p"));
    wait_for(&svc, |r| matches!(r, Response::PrintStarted { .. }));
    svc.print_abort(6);
    svc.print_start(7, doc, print_settings("broken"));
    let r = wait_for(&svc, |r| matches!(r, Response::PrintStarted { .. }));
    assert!(matches!(
        r,
        Response::PrintStarted {
            id: 7,
            result: Err(_)
        }
    ));
    let log = prints.lock().unwrap().clone();
    assert_eq!(
        log,
        [
            "start",
            "page 2",
            "blank",
            "page 0",
            "side 7 - back",
            "end",
            "start",
            "abort"
        ]
    );
}

/// When the worker is gone, `recv` ends with `None` (the `--print` loop must not hang), also
/// with the file check turned on: nothing but the worker holds the answer channel (#58).
#[test]
fn recv_ends_when_the_worker_is_gone() {
    let mut svc = PdfService::start(
        || -> Result<MockBackend, PdfError> { panic!("engine start failed") },
        || {},
    );
    svc.check_before_open(fake_check);
    svc.open("gone.pdf".into(), None);
    let (tx, rx) = channel();
    thread::spawn(move || {
        let mut answers = 0;
        while svc.recv().is_some() {
            answers += 1;
        }
        let _ = tx.send(answers);
    });
    let answers = rx.recv_timeout(Duration::from_secs(2));
    assert_eq!(answers, Ok(0), "recv did not end");
}

/// The fake file check of the tests: "gone" files are unreachable, "slow" ones take 300 ms,
/// "gated" ones wait for their gate (`mock::make_gate` with the file name, unique to the test).
fn fake_check(path: &std::path::Path) -> std::io::Result<bool> {
    let name = path.to_string_lossy();
    if name.starts_with("gated") {
        crate::pdf::mock::wait_at_gate(&name);
    } else if name.contains("slow") {
        thread::sleep(Duration::from_millis(300));
    }
    Ok(!name.contains("gone"))
}

/// A file that cannot be reached is answered without the engine (#58).
#[test]
fn an_unreachable_file_never_reaches_the_engine() {
    let backend = MockBackend::default();
    let docs = backend.docs.clone();
    let mut svc = PdfService::start(move || Ok(backend), || {});
    svc.check_before_open(fake_check);
    let gone = svc.open("gone.pdf".into(), None);
    let r = wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
    assert!(matches!(
        r,
        Response::Opened { doc, result: Err(PdfError::Unreachable), .. } if doc == gone
    ));
    let ok = svc.open("a.pdf".into(), None);
    let r = wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
    assert!(matches!(r, Response::Opened { doc, result: Ok(_), .. } if doc == ok));
    assert_eq!(*docs.lock().unwrap(), ["open a.pdf"]);
}

/// While a file is being checked the worker serves the other documents (#58).
#[test]
fn a_slow_check_does_not_hold_up_other_documents() {
    let mut svc = PdfService::start(|| Ok(MockBackend::default()), || {});
    svc.check_before_open(fake_check);
    let a = svc.open("a.pdf".into(), None);
    wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
    // The check of this file blocks until the gate is opened: the render can only be answered
    // first when the worker is not held up by the check.
    let gate = crate::pdf::mock::make_gate("gated-slow-check.pdf");
    let slow = svc.open("gated-slow-check.pdf".into(), None);
    svc.render(spec(a, 0, 2, 2), Priority::High);
    let first = wait_for(&svc, |r| {
        matches!(r, Response::Rendered { .. } | Response::Opened { .. })
    });
    assert!(matches!(first, Response::Rendered { .. }), "{first:?}");
    gate.send(()).unwrap();
    let r = wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
    assert!(matches!(r, Response::Opened { doc, result: Ok(_), .. } if doc == slow));
}

/// A document closed while its file is checked is never opened, and its close never reaches the
/// engine before an open (#58: the close of Find in a folder that is stopped).
#[test]
fn a_close_during_the_check_cancels_the_open() {
    let backend = MockBackend::default();
    let docs = backend.docs.clone();
    let mut svc = PdfService::start(move || Ok(backend), || {});
    svc.check_before_open(fake_check);
    let slow = svc.open("slow.pdf".into(), None);
    svc.close(slow);
    let a = svc.open("a.pdf".into(), None);
    wait_for(
        &svc,
        |r| matches!(r, Response::Opened { doc, .. } if *doc == a),
    );
    thread::sleep(Duration::from_millis(500));
    assert!(
        !std::iter::from_fn(|| svc.poll())
            .any(|r| matches!(r, Response::Opened { doc, .. } if doc == slow))
    );
    assert_eq!(*docs.lock().unwrap(), ["open a.pdf"]);
}

/// An abort that overtakes the still queued start of its job drops the start, which is answered
/// as cancelled and never reaches the engine (#56); other jobs stay.
#[test]
fn an_abort_drops_the_queued_start_of_its_job() {
    let (gate_tx, gate_rx) = channel::<()>();
    let (entered_tx, entered_rx) = channel::<()>();
    let backend = MockBackend {
        gate: Some(Mutex::new(gate_rx)),
        entered: Some(entered_tx),
        ..Default::default()
    };
    let prints = backend.prints.clone();
    let mut svc = PdfService::start(move || Ok(backend), || {});
    let doc = svc.open("a.pdf".into(), None);
    wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
    // The worker is busy with this render while the print requests arrive.
    svc.render(spec(doc, 0, 1, 1), Priority::Low);
    wait_entered(&entered_rx);
    svc.print_start(8, doc, print_settings("p"));
    svc.print_start(9, doc, print_settings("p"));
    svc.print_abort(8);
    gate_tx.send(()).unwrap();
    // The printers are opened on threads of their own, so the two answers come in any order.
    let (mut eight, mut nine) = (None, None);
    while eight.is_none() || nine.is_none() {
        match wait_for(&svc, |r| matches!(r, Response::PrintStarted { .. })) {
            Response::PrintStarted { id: 8, result } => eight = Some(result),
            Response::PrintStarted { id: 9, result } => nine = Some(result),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(eight, Some(Err(PdfError::Cancelled)));
    assert_eq!(nine, Some(Ok(Sides::One)));
    // Job 8 never started; the engine only saw the (harmless) abort of an unknown id.
    assert_eq!(*prints.lock().unwrap(), ["abort", "start"]);
}

/// A printer that takes long to open (a driver's box is open) does not hold the worker (#40), and a
/// job aborted meanwhile is cancelled when the printer arrives, without reaching the engine.
#[test]
fn a_slow_printer_does_not_hold_the_worker_and_an_abort_cancels_it() {
    let backend = MockBackend::default();
    let prints = backend.prints.clone();
    let mut svc = PdfService::start(move || Ok(backend), || {});
    let doc = svc.open("a.pdf".into(), None);
    wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
    // The printer is held at its gate until the test opens it.
    let gate = crate::pdf::mock::make_gate("gated-slow-printer");
    svc.print_start(10, doc, print_settings("gated-slow-printer"));
    // The worker answers other jobs while the printer is being opened.
    svc.render(spec(doc, 0, 1, 1), Priority::High);
    wait_for(&svc, |r| matches!(r, Response::Rendered { .. }));
    svc.print_abort(10);
    // Open the gate only after the worker has processed the abort (it logs "abort").
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !prints.lock().unwrap().contains(&"abort".to_string()) {
        assert!(
            std::time::Instant::now() < deadline,
            "the worker never processed the abort"
        );
        thread::sleep(Duration::from_millis(2));
    }
    gate.send(()).unwrap();
    let r = wait_for(&svc, |r| matches!(r, Response::PrintStarted { id: 10, .. }));
    assert!(matches!(
        r,
        Response::PrintStarted {
            id: 10,
            result: Err(PdfError::Cancelled)
        }
    ));
    assert_eq!(
        *prints.lock().unwrap(),
        ["abort"],
        "the engine never started it"
    );
}

/// Without an engine the new jobs are answered with the error too (the UI never waits for ever).
#[test]
fn thumbnail_and_outline_fail_without_an_engine() {
    let svc = PdfService::start(
        || -> Result<MockBackend, PdfError> { Err(PdfError::Library("no dll".into())) },
        || {},
    );
    svc.thumbnail(spec(1, 0, 2, 2));
    svc.outline(1);
    let (thumbnail, outline) = thumbnail_and_outline_answers(&svc);
    assert!(matches!(thumbnail, Err(PdfError::Library(_))));
    assert!(matches!(outline, Err(PdfError::Library(_))));
}

#[test]
fn password_error_is_reported() {
    let mut svc = PdfService::start(|| Ok(MockBackend::default()), || {});
    svc.open("locked.pdf".into(), None);
    let Response::Opened { result, .. } = wait_for(&svc, |r| matches!(r, Response::Opened { .. }))
    else {
        unreachable!()
    };
    assert_eq!(result.unwrap_err(), PdfError::Password);
}

#[test]
fn missing_library_fails_every_job_but_keeps_running() {
    let mut svc = PdfService::start(
        || -> Result<MockBackend, PdfError> { Err(PdfError::Library("no dll".into())) },
        || {},
    );
    assert!(matches!(
        wait_for(&svc, |r| matches!(r, Response::Unavailable(_))),
        Response::Unavailable(PdfError::Library(_))
    ));
    svc.open("a.pdf".into(), None);
    let Response::Opened { result, .. } = wait_for(&svc, |r| matches!(r, Response::Opened { .. }))
    else {
        unreachable!()
    };
    assert!(matches!(result, Err(PdfError::Library(_))));
}

/// While the worker is busy, an urgent job overtakes older low priority ones and a cancelled
/// job is never run.
#[test]
fn priority_order_and_cancellation() {
    let (gate_tx, gate_rx) = channel::<()>();
    let (entered_tx, entered_rx) = channel::<()>();
    let log = Arc::new(Mutex::new(Vec::new()));
    let backend = MockBackend {
        gate: Some(Mutex::new(gate_rx)),
        entered: Some(entered_tx),
        log: log.clone(),
        ..Default::default()
    };
    let mut svc = PdfService::start(move || Ok(backend), || {});
    let doc = svc.open("a.pdf".into(), None);
    wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
    // The first render blocks in the mock until the gate opens.
    svc.render(spec(doc, 0, 1, 1), Priority::Low);
    wait_entered(&entered_rx);
    svc.render(spec(doc, 1, 1, 1), Priority::Low);
    let dropped = svc.render(spec(doc, 2, 1, 1), Priority::Normal);
    svc.render(spec(doc, 3, 1, 1), Priority::High);
    dropped.cancel();
    gate_tx.send(()).unwrap();
    for _ in 0..3 {
        wait_for(&svc, |r| matches!(r, Response::Rendered { .. }));
    }
    thread::sleep(Duration::from_millis(100));
    assert_eq!(*log.lock().unwrap(), vec![0, 3, 1]);
}

/// A thumbnail asked for after the pages of a search does not wait for them (#50).
#[test]
fn a_search_lets_thumbnails_go_first() {
    let (gate_tx, gate_rx) = channel::<()>();
    let (entered_tx, entered_rx) = channel::<()>();
    let backend = MockBackend {
        gate: Some(Mutex::new(gate_rx)),
        entered: Some(entered_tx),
        ..Default::default()
    };
    let mut svc = PdfService::start(move || Ok(backend), || {});
    let doc = svc.open("a.pdf".into(), None);
    wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
    // The worker is busy with this one while the others arrive.
    svc.render(spec(doc, 0, 1, 1), Priority::High);
    wait_entered(&entered_rx);
    for page in 0..2 {
        svc.find(doc, page, 1, matcher("hello"), Default::default());
    }
    svc.thumbnail(spec(doc, 1, 1, 1));
    gate_tx.send(()).unwrap();
    wait_for(&svc, |r| matches!(r, Response::Rendered { .. }));
    let next = wait_for(&svc, |_| true);
    assert!(matches!(next, Response::Thumbnail { .. }), "{next:?}");
    wait_for(&svc, |r| matches!(r, Response::Found { page: 1, .. }));
}

/// The comments are read on a thread of their own and checked by the worker (#13).
#[test]
fn comments_are_listed_through_the_worker() {
    let path = std::env::temp_dir().join(format!("mmpdfedit-svc-list-{}.pdf", std::process::id()));
    std::fs::write(&path, b"no pdf").unwrap();
    let mut svc = PdfService::start(|| Ok(MockBackend::default()), || {});
    let doc = svc.open(path.clone(), None);
    svc.list_annotations(doc);
    let Response::Annotations {
        doc: answered,
        result,
    } = wait_for(&svc, |r| matches!(r, Response::Annotations { .. }))
    else {
        unreachable!()
    };
    assert_eq!(answered, doc);
    assert!(
        matches!(result, Err(EditError::Unreadable(_))),
        "{result:?}"
    );
    // A document that is not open.
    svc.list_annotations(99);
    let Response::Annotations { result, .. } =
        wait_for(&svc, |r| matches!(r, Response::Annotations { .. }))
    else {
        unreachable!()
    };
    assert_eq!(result, Err(EditError::NoSuchTarget));
    let _ = std::fs::remove_file(&path);

    // Without an engine the list is refused too.
    let svc = PdfService::start(
        || Err::<MockBackend, _>(PdfError::Library("none".into())),
        || {},
    );
    let mut svc = svc;
    let doc = svc.open("x.pdf".into(), None);
    svc.list_annotations(doc);
    let Response::Annotations { result, .. } =
        wait_for(&svc, |r| matches!(r, Response::Annotations { .. }))
    else {
        unreachable!()
    };
    assert!(result.is_err());
}

/// A job that names pages and was sent before a page operation is not run after it (#16): the
/// pages it names are others by then. A job sent after the operation runs.
#[test]
fn jobs_sent_before_a_page_operation_are_dropped() {
    use crate::pdf::edit::{PageOp, PageState};
    let (gate_tx, gate_rx) = channel::<()>();
    let (entered_tx, entered_rx) = channel::<()>();
    let log = Arc::new(Mutex::new(Vec::new()));
    let backend = MockBackend {
        gate: Some(Mutex::new(gate_rx)),
        entered: Some(entered_tx),
        log: log.clone(),
        ..Default::default()
    };
    let mut svc = PdfService::start(move || Ok(backend), || {});
    let doc = svc.open("a.pdf".into(), None);
    wait_for(&svc, |r| matches!(r, Response::Opened { .. }));
    // The worker is busy with the first one; the others wait behind it.
    svc.render(spec(doc, 0, 1, 1), Priority::High);
    wait_entered(&entered_rx);
    svc.render(spec(doc, 1, 1, 1), Priority::Normal);
    svc.thumbnail(spec(doc, 2, 1, 1));
    svc.page_text(doc, 1);
    svc.edit(doc, EditOp::Pages(PageOp::Set(PageState::identity(3))));
    svc.render(spec(doc, 2, 1, 1), Priority::Normal);
    gate_tx.send(()).unwrap();
    wait_for(&svc, |r| matches!(r, Response::Edited { .. }));
    wait_for(
        &svc,
        |r| matches!(r, Response::Rendered { spec, .. } if spec.page == 2),
    );
    thread::sleep(Duration::from_millis(100));
    // Page 0 ran before the operation, page 2 after it; the ones sent before it never ran.
    assert_eq!(*log.lock().unwrap(), vec![0, 2]);
    while let Some(answer) = svc.poll() {
        assert!(
            !matches!(
                answer,
                Response::Thumbnail { .. } | Response::PageText { .. }
            ),
            "{answer:?}"
        );
    }
}

/// The owner password of an open document (#172): a wrong one changes nothing, the right one
/// becomes the password of the document for the threads that read the file again, and no
/// `Debug` output of a job shows it.
#[test]
fn unlocking_replaces_the_password_of_the_document_only_when_it_is_the_owners() {
    let mut svc = PdfService::start(|| Ok(MockBackend::default()), || {});
    let doc = svc.open("restricted.pdf".into(), None);
    let Response::Opened { result, .. } = wait_for(&svc, |r| matches!(r, Response::Opened { .. }))
    else {
        unreachable!()
    };
    let rights = result.unwrap().rights;
    assert!(!rights.may_print && !rights.may_copy && rights.may_assemble);
    assert_eq!(svc.source_of(doc).unwrap().1, None);

    svc.unlock(doc, "nope".into());
    let Response::Unlocked { result, .. } =
        wait_for(&svc, |r| matches!(r, Response::Unlocked { .. }))
    else {
        unreachable!()
    };
    assert_eq!(result.unwrap_err(), crate::pdf::UnlockError::Password);
    assert_eq!(svc.source_of(doc).unwrap().1, None);

    svc.unlock(doc, "owner".into());
    let Response::Unlocked {
        doc: answered,
        result,
    } = wait_for(&svc, |r| matches!(r, Response::Unlocked { .. }))
    else {
        unreachable!()
    };
    assert_eq!(answered, doc);
    assert!(result.unwrap().all());
    assert_eq!(svc.source_of(doc).unwrap().1.as_deref(), Some("owner"));

    // A closed document is forgotten with its pending password.
    svc.unlock(doc, "owner2".into());
    svc.close(doc);
    assert!(svc.unlocking.borrow().is_empty());

    let job = Request::Unlock {
        doc,
        password: crate::pdf::edit::Secret("owner".into()),
    };
    assert!(!format!("{job:?}").contains("owner"));
}

/// A thread asks the engine itself (#108): the answer comes to it and not to the UI, and a job
/// that is cancelled while the worker is busy ends the waiting.
#[test]
fn a_thread_asks_the_engine_and_can_be_cancelled() {
    let (open_gate, gate) = channel();
    let (entered_tx, entered) = channel();
    let backend = MockBackend {
        gate: Some(Mutex::new(gate)),
        entered: Some(entered_tx),
        ..MockBackend::default()
    };
    let svc = PdfService::start(move || Ok(backend), || {});
    let (engine, cancel) = (svc.engine(), CancelToken::default());
    assert_eq!(
        engine.text(1, 0, &cancel).unwrap().all_text(),
        "Hello world"
    );
    // The mock has no files in memory.
    assert!(engine.open(Arc::default(), None, &cancel).is_err());

    svc.render(spec(1, 0, 10, 10), Priority::High);
    wait_entered(&entered);
    let (asked, token) = (engine.clone(), cancel.clone());
    let waiting = thread::spawn(move || asked.text(1, 0, &token));
    cancel.cancel();
    open_gate.send(()).unwrap();
    assert_eq!(waiting.join().unwrap(), Err(PdfError::Cancelled));
    while let Some(answer) = svc.poll() {
        let of_the_ui = matches!(answer, Response::Ready { .. } | Response::Rendered { .. });
        assert!(of_the_ui, "{answer:?}");
    }
}
