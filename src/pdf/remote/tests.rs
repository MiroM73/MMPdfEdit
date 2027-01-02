//! Tests with real helper processes. The helper is this test program, told to run one test
//! ([`helper`]) that never returns. All of them need `pdfium.dll` and skip themselves without it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::Instant;

use super::*;
use crate::pdf::backend::Backend;
use crate::pdf::service::{CancelToken, PdfService, Priority, Response};
use crate::pdf::{PageSize, PdfBackend, Tile, edit};
#[cfg(windows)]
use crate::print::layout::Side;

/// How long anything is waited for: a fault of the tested mechanism fails the test and says which
/// wait it was, instead of hanging the run. Generous, as processes are started and tests run in
/// parallel.
const LIMIT: Duration = Duration::from_secs(30);

/// Asks `poll` until it has something; panics when it has nothing within [`LIMIT`].
#[track_caller]
fn wait_for<T>(what: &str, mut poll: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + LIMIT;
    loop {
        if let Some(value) = poll() {
            return value;
        }
        assert!(Instant::now() < deadline, "no {what} within {LIMIT:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The next answer of the service that is `wanted`; the ones before it are dropped.
#[track_caller]
fn answer(service: &PdfService, what: &str, wanted: impl Fn(&Response) -> bool) -> Response {
    wait_for(what, || service.poll().filter(&wanted))
}

/// A call that may block for ever goes to a thread of its own, which [`result_of`] waits for. The
/// thread starts processes with the faults of this one.
fn start_call<T: Send + 'static>(call: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
    let fault = FAULT.with_borrow(Clone::clone);
    std::thread::spawn(move || {
        FAULT.set(fault);
        call()
    })
}

/// What the thread returns. A thread that does not end in time is left alone, a panic in it is
/// passed on.
#[track_caller]
fn result_of<T>(what: &str, thread: JoinHandle<T>) -> T {
    wait_for(what, || thread.is_finished().then_some(()));
    thread
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// The full name of [`helper`].
pub(super) const HELPER: &str = "pdf::remote::tests::helper";
pub(super) const IS_HELPER: &str = "MMPDFEDIT_TEST_HELPER";

thread_local! {
    /// The fault of the processes this thread starts (see `server::FAULT`).
    pub(super) static FAULT: RefCell<Option<String>> = const { RefCell::new(None) };
}

#[test]
#[ignore = "started by the other tests as the helper process"]
fn helper() {
    if std::env::var_os(IS_HELPER).is_some() {
        serve();
    }
}

/// A service whose helpers fail as `fault` says (see `server::FAULT`), for tests of the program;
/// `None` without PDFium.
pub(crate) fn faulty_service(fault: &'static str) -> Option<PdfService> {
    super::super::pdfium::library_path()?;
    Some(PdfService::start_lanes(
        move |watch| {
            FAULT.set(Some(fault.to_owned()));
            RemoteEngine::start(watch).map(Backend::new)
        },
        || {},
        None,
    ))
}

/// Three pages of 200 x 100 points: red, green, blue.
fn three_pages() -> Vec<u8> {
    let mut pdf = String::from("%PDF-1.4\n");
    pdf += "1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n";
    pdf += "2 0 obj<</Type/Pages/Kids[3 0 R 4 0 R 5 0 R]/Count 3>>endobj\n";
    for (page, color) in [(3, "1 0 0"), (4, "0 1 0"), (5, "0 0 1")] {
        pdf += &format!(
            "{page} 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents {} 0 R>>endobj\n",
            page + 3
        );
        let content = format!("{color} rg 0 0 200 100 re f");
        pdf += &format!(
            "{} 0 obj<</Length {}>>stream\n{content}\nendstream endobj\n",
            page + 3,
            content.len()
        );
    }
    // A whole file: an edit session refuses one whose table has to be rebuilt.
    let mut offsets = Vec::new();
    for n in 1..=8 {
        offsets.push(pdf.find(&format!("\n{n} 0 obj")).unwrap() + 1);
    }
    let start = pdf.len();
    pdf += "xref\n0 9\n0000000000 65535 f \n";
    for offset in offsets {
        pdf += &format!("{offset:010} 00000 n \n");
    }
    pdf += &format!("trailer<</Size 9/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n");
    pdf.into_bytes()
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let file = format!("mmpdfedit-remote-{name}-{}.pdf", std::process::id());
        let path = std::env::temp_dir().join(file);
        std::fs::write(&path, three_pages()).unwrap();
        Self(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn spec(doc: DocId, page: usize) -> RenderSpec {
    RenderSpec {
        doc,
        page,
        width: 20,
        height: 10,
        tile: Tile {
            x: 0,
            y: 0,
            w: 20,
            h: 10,
        },
        dark: Default::default(),
        revision: 0,
        turn: crate::pageview::Turn::R0,
    }
}

/// An engine whose processes fail as `fault` says; `None` without PDFium.
fn start(fault: Option<&str>, watch: Watch) -> Option<Backend<RemoteEngine>> {
    FAULT.set(fault.map(str::to_owned));
    match RemoteEngine::start(watch) {
        Ok(engine) => Some(Backend::new(engine)),
        Err(PdfError::Library(e)) if super::super::pdfium::library_path().is_none() => {
            eprintln!("skipped, no PDFium: {e}");
            None
        }
        Err(e) => panic!("the helper does not start: {e}"),
    }
}

fn color(bitmap: &Bitmap) -> [u8; 4] {
    bitmap.rgba[..4].try_into().unwrap()
}

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

#[test]
fn a_document_is_shown_by_another_process() {
    let Some(mut backend) = start(None, Watch::default()) else {
        return;
    };
    let file = Temp::new("shown");
    let info = backend.open(1, &file.0, None).unwrap();
    let size = PageSize {
        width: 200.0,
        height: 100.0,
    };
    assert_eq!(info.pages, [size; 3]);
    for (page, wanted) in [RED, GREEN, BLUE].into_iter().enumerate() {
        assert_eq!(color(&backend.render(&spec(1, page)).unwrap()), wanted);
    }
    assert_eq!(backend.render(&spec(1, 3)), Err(PdfError::NoSuchTarget));
    assert_eq!(backend.page_text(1, 0).unwrap(), PageText::default());
    assert_eq!(backend.outline(1).unwrap(), []);
    assert_eq!(
        backend.properties(1).unwrap().file_size,
        Some(three_pages().len() as u64)
    );
    // The process has let go of the file when `close` returns.
    backend.close(1);
    std::fs::remove_file(&file.0).unwrap();
    assert_eq!(backend.render(&spec(1, 0)), Err(PdfError::NoSuchTarget));
}

#[test]
fn the_points_to_snap_to_come_through_the_process_boundary() {
    let Some(mut backend) = start(None, Watch::default()) else {
        return;
    };
    let file = Temp::new("snap");
    backend.open(1, &file.0, None).unwrap();
    // Each page is one filled rectangle over all of it: its four corners.
    let mut points = backend.page_snap_points(1, 1).unwrap();
    points.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let corners = [(0.0, 0.0), (0.0, 100.0), (200.0, 0.0), (200.0, 100.0)];
    assert_eq!(points.len(), 4, "{points:?}");
    for (p, c) in points.iter().zip(corners) {
        assert!(
            (p.0 - c.0).abs() < 0.1 && (p.1 - c.1).abs() < 0.1,
            "{points:?}"
        );
    }
    assert_eq!(backend.page_snap_points(1, 3), Err(PdfError::NoSuchTarget));
    assert_eq!(backend.page_snap_points(9, 0), Err(PdfError::NoSuchTarget));
}

#[test]
fn a_crash_costs_one_job() {
    let Some(mut backend) = start(Some("crash@2"), Watch::default()) else {
        return;
    };
    let file = Temp::new("crash");
    backend.open(1, &file.0, None).unwrap();
    assert_eq!(backend.render(&spec(1, 1)), Err(PdfError::Crashed));
    // The document is there again, in another process.
    assert_eq!(color(&backend.render(&spec(1, 0)).unwrap()), RED);
    // The page is not tried again (a crash would count), its text still is.
    for _ in 0..2 * MAX_CRASHES {
        assert_eq!(backend.render(&spec(1, 1)), Err(PdfError::Crashed));
    }
    assert_eq!(backend.engine.crashes, 1);
    assert!(backend.page_text(1, 1).is_ok());
    assert_eq!(color(&backend.render(&spec(1, 2)).unwrap()), BLUE);
}

/// The changes live in the program: they are there after the crash, on the page and for Save.
#[test]
fn unsaved_changes_survive_a_crash() {
    let Some(mut backend) = start(Some("crash@2"), Watch::default()) else {
        return;
    };
    let file = Temp::new("changes");
    backend.open(1, &file.0, None).unwrap();
    let loaded = edit::load_file(&file.0, None).unwrap();
    backend.edit_install(1, loaded).unwrap();
    // Without its first page the document starts green.
    let delete = edit::EditOp::Pages(edit::PageOp::Delete { pages: vec![0] });
    let edited = backend.edit(1, &delete).unwrap();
    assert!(edited.reorganised.is_some());
    assert_eq!(color(&backend.render(&spec(1, 0)).unwrap()), GREEN);
    // The page that crashes is the blue one now.
    assert_eq!(backend.render(&spec(1, 1)), Err(PdfError::Crashed));
    assert_eq!(color(&backend.render(&spec(1, 0)).unwrap()), GREEN);
    let bytes = backend.snapshot(1).unwrap().bytes().unwrap();
    assert!(bytes.len() > three_pages().len());
    // And it can be changed further.
    let edited = backend.edit(1, &delete).unwrap();
    assert!(edited.reorganised.is_some());
    assert_eq!(color(&backend.render(&spec(1, 0)).unwrap()), BLUE);
}

/// A base on disk goes to the helper as a handle: the file can be replaced under it.
#[test]
fn a_large_base_is_read_through_a_handle() {
    let Some(mut backend) = start(None, Watch::default()) else {
        return;
    };
    let file = Temp::new("handle");
    backend.open(1, &file.0, None).unwrap();
    let loaded = edit::load_file_from(&file.0, None, 0).unwrap();
    backend.edit_install(1, loaded).unwrap();
    let other = file.0.with_extension("new");
    std::fs::write(&other, b"something else").unwrap();
    std::fs::rename(&other, &file.0).unwrap();
    for (page, wanted) in [RED, GREEN, BLUE].into_iter().enumerate() {
        assert_eq!(color(&backend.render(&spec(1, page)).unwrap()), wanted);
    }
    // Also by a process that is started later.
    backend.engine.client = None;
    assert_eq!(color(&backend.render(&spec(1, 1)).unwrap()), GREEN);
}

#[test]
fn a_replaced_file_is_not_shown_after_a_crash() {
    let Some(mut backend) = start(None, Watch::default()) else {
        return;
    };
    let file = Temp::new("replaced");
    backend.open(1, &file.0, None).unwrap();
    backend.engine.client = None;
    let mut bytes = three_pages();
    bytes.extend_from_slice(b"\n% longer\n");
    std::fs::write(&file.0, bytes).unwrap();
    for _ in 0..2 {
        assert!(matches!(
            backend.render(&spec(1, 0)),
            Err(PdfError::Open(_))
        ));
    }
}

#[test]
fn a_hang_is_stopped_from_another_thread() {
    let watch = Watch::default();
    let Some(mut backend) = start(Some("hang@3"), watch.clone()) else {
        return;
    };
    let file = Temp::new("hang");
    backend.open(1, &file.0, None).unwrap();
    assert_eq!(watch.waiting(), None);
    assert!(!watch.stop(Duration::ZERO), "nothing to stop");
    // The page is rendered on another thread and stopped from this one: nothing but the stop ends it.
    let rendering = start_call(move || (backend.render(&spec(1, 2)), backend));
    wait_for("stop of the hanging render", || {
        (rendering.is_finished() || watch.stop(Duration::from_millis(300))).then_some(())
    });
    let (result, mut backend) = result_of("end of the stopped render", rendering);
    assert_eq!(result, Err(PdfError::Stopped));
    // Asked again, the page says the same.
    let again = start_call(move || (backend.render(&spec(1, 2)), backend));
    let (result, mut backend) = result_of("answer about the page that was stopped", again);
    assert_eq!(result, Err(PdfError::Stopped));
    assert_eq!(color(&backend.render(&spec(1, 0)).unwrap()), RED);
}

#[test]
fn a_panic_in_the_helper_is_an_error() {
    let Some(mut backend) = start(Some("panic@1"), Watch::default()) else {
        return;
    };
    let file = Temp::new("panic");
    backend.open(1, &file.0, None).unwrap();
    assert!(matches!(
        backend.render(&spec(1, 0)),
        Err(PdfError::Failed(_))
    ));
    assert_eq!(backend.engine.crashes, 0);
    assert_eq!(color(&backend.render(&spec(1, 1)).unwrap()), GREEN);
}

#[test]
fn a_process_that_somebody_ended_is_replaced() {
    let Some(mut backend) = start(None, Watch::default()) else {
        return;
    };
    let file = Temp::new("ended");
    backend.open(1, &file.0, None).unwrap();
    let process = backend.engine.client.as_ref().unwrap().process();
    client::lock(&process).kill().unwrap();
    // Not `wait`: the lock it would keep is taken again when the backend is dropped.
    wait_for("end of the killed process", || {
        client::lock(&process).try_wait().unwrap()
    });
    assert_eq!(color(&backend.render(&spec(1, 0)).unwrap()), RED);
    assert_eq!(backend.engine.crashes, 0);
}

/// The service gives every document its own process: one that hangs holds up nobody.
#[test]
fn a_document_that_hangs_holds_up_nobody() {
    if super::super::pdfium::library_path().is_none() {
        return;
    }
    let (good, bad) = (Temp::new("good"), Temp::new("bad"));
    let mut service = PdfService::start_lanes(
        |watch| {
            FAULT.set(Some("hang@3".into()));
            RemoteEngine::start(watch).map(Backend::new)
        },
        || {},
        None,
    );
    let next = |service: &PdfService, what: &str| {
        answer(service, what, |r| !matches!(r, Response::Ready { .. }))
    };
    let hanging = service.open(bad.0.clone(), None);
    assert!(matches!(
        next(&service, "Opened of the hanging document"),
        Response::Opened { result: Ok(_), .. }
    ));
    let _token: CancelToken = service.render(spec(hanging, 2), Priority::High);
    let doc = service.open(good.0.clone(), None);
    assert!(matches!(
        next(&service, "Opened of the good document"),
        Response::Opened { doc: d, result: Ok(_), .. } if d == doc
    ));
    let _token = service.render(spec(doc, 0), Priority::High);
    let Response::Rendered { spec: s, result } = next(&service, "Rendered of the good document")
    else {
        panic!("another answer");
    };
    assert_eq!((s.doc, color(&result.unwrap())), (doc, RED));
    assert!(service.waiting(hanging).is_some());
    assert_eq!(service.waiting(doc), None);
    service.stop(hanging, Duration::ZERO);
    let Response::Rendered { spec: s, result } = next(&service, "Rendered of the stopped page")
    else {
        panic!("another answer");
    };
    assert_eq!((s.doc, result), (hanging, Err(PdfError::Stopped)));
    // Closed first, asked afterwards: the file is free when the answer comes.
    service.close(hanging);
    service.release(hanging);
    assert!(matches!(
        next(&service, "Released of the hanging document"),
        Response::Released { doc } if doc == hanging
    ));
    std::fs::remove_file(&bad.0).unwrap();
}

/// A tab whose document hangs can be closed: its process does not stay behind.
#[test]
fn closing_ends_a_hang() {
    if super::super::pdfium::library_path().is_none() {
        return;
    }
    let file = Temp::new("close-hang");
    let mut service = PdfService::start_lanes(
        |watch| {
            FAULT.set(Some("hang@1".into()));
            RemoteEngine::start(watch).map(Backend::new)
        },
        || {},
        None,
    );
    let doc = service.open(file.0.clone(), None);
    let _first = service.render(spec(doc, 0), Priority::High);
    let _second = service.render(spec(doc, 1), Priority::High);
    wait_for("500 ms of the hanging render", || {
        service
            .waiting(doc)
            .filter(|t| *t >= Duration::from_millis(500))
    });
    service.close(doc);
    service.release(doc);
    wait_for("Released after the close", || match service.poll()? {
        Response::Released { .. } => Some(()),
        // What was asked before the close is refused, in no new process.
        Response::Rendered { spec, result } if spec.page == 1 => {
            assert_eq!(result, Err(PdfError::NoSuchTarget));
            None
        }
        _ => None,
    });
    std::fs::remove_file(&file.0).unwrap();
}

/// A thread that waits for a file in memory is let go when it is cancelled.
#[test]
fn a_cancelled_thread_does_not_wait_for_a_hang() {
    if super::super::pdfium::library_path().is_none() {
        return;
    }
    let service = PdfService::start_lanes(
        |watch| {
            FAULT.set(Some("hang@1".into()));
            RemoteEngine::start(watch).map(Backend::new)
        },
        || {},
        None,
    );
    let cancel = CancelToken::default();
    let bytes = Arc::new(three_pages());
    let file = service.engine().open(bytes, None, &cancel).unwrap();
    let (id, tile) = (file.id(), spec(0, 0).tile);
    let waiting = start_call({
        let cancel = cancel.clone();
        move || file.render(0, (20, 10), tile, &cancel)
    });
    wait_for("call to the hanging helper", || service.waiting(id));
    cancel.cancel();
    let result = result_of("end of the cancelled wait", waiting);
    assert_eq!(result, Err(PdfError::Cancelled));
    assert_eq!(service.waiting(id), None);
}

/// Nothing is started for a document that is being closed, but its print job may end.
#[test]
fn a_closing_document_starts_nothing() {
    let watch = Watch::default();
    let Some(backend) = start(None, watch.clone()) else {
        return;
    };
    let process = || backend.engine.client.as_ref().unwrap().process();
    assert!(watch.begin(process(), true));
    watch.close();
    assert!(!watch.end(), "a page for the printer is not stopped");
    assert!(!watch.begin(process(), false));
    assert!(watch.begin(process(), true));
    assert!(watch.stop(Duration::ZERO));
    assert!(watch.end());
}

/// Cancelling overtakes the end of a print job that still waits (#56), also between lanes.
#[test]
fn an_abort_overtakes_the_end_of_a_job() {
    use crate::pdf::mock::MockBackend;
    let (open_gate, gate) = std::sync::mpsc::channel();
    let (entered, is_in) = std::sync::mpsc::channel();
    let first = MockBackend {
        gate: Some(Mutex::new(gate)),
        entered: Some(entered),
        ..MockBackend::default()
    };
    let prints = first.prints.clone();
    let first = Mutex::new(Some(first));
    let mut service = PdfService::start_lanes(
        move |_| Ok(first.lock().unwrap().take().unwrap_or_default()),
        || {},
        None,
    );
    let settings = PrintSettings {
        printer: "mock".into(),
        devmode: Vec::new(),
        scaling: Default::default(),
        sheet: Default::default(),
        annotations: true,
        auto_rotate: true,
        grey: false,
        ask_sides: false,
        job_name: String::new(),
        output: None,
    };
    // Only the lane that will get the document exists until the open, and it says `Ready` once it
    // has its engine: the gate is in that one, not in the lane started in reserve (#210).
    answer(&service, "Ready", |r| matches!(r, Response::Ready { .. }));
    let doc = service.open("a.pdf".into(), None);
    service.print_start(3, doc, settings);
    answer(&service, "PrintStarted", |r| {
        matches!(r, Response::PrintStarted { .. })
    });
    let _token = service.render(spec(doc, 0), Priority::High);
    is_in
        .recv_timeout(LIMIT)
        .expect("the render did not enter the gate of the mock");
    service.print_end(3);
    service.print_abort(3);
    open_gate.send(()).unwrap();
    answer(&service, "PrintFinished", |r| {
        matches!(r, Response::PrintFinished { .. })
    });
    service.release(doc);
    answer(&service, "Released", |r| {
        matches!(r, Response::Released { .. })
    });
    assert_eq!(*prints.lock().unwrap(), ["start", "abort"]);
}

/// The time limit of the command line.
#[test]
fn a_hang_ends_by_itself_with_a_limit() {
    if super::super::pdfium::library_path().is_none() {
        return;
    }
    let file = Temp::new("limit");
    let mut service = PdfService::start_lanes(
        |watch| {
            FAULT.set(Some("hang@1".into()));
            RemoteEngine::start(watch).map(Backend::new)
        },
        || {},
        Some(Duration::from_millis(2500)),
    );
    let doc = service.open(file.0.clone(), None);
    let _token = service.render(spec(doc, 0), Priority::High);
    let result = wait_for("Rendered of the hanging page", || match service.poll()? {
        Response::Rendered { result, .. } => Some(result),
        Response::Opened { result, .. } => {
            assert!(result.is_ok());
            None
        }
        _ => None,
    });
    assert_eq!(result, Err(PdfError::Stopped));
}

/// A print job has a process of its own, which gets the document as it is shown.
#[cfg(windows)]
#[test]
fn prints_from_a_process_of_its_own() {
    use crate::print::{PrintSettings, Scaling};
    const DRIVER: &str = "Microsoft Print to PDF";
    let Some(mut backend) = start(None, Watch::default()) else {
        return;
    };
    if !crate::pdf::winprint::list_printers()
        .iter()
        .any(|p| p == DRIVER)
    {
        eprintln!("skipped, no {DRIVER}");
        return;
    }
    let (file, out) = (Temp::new("print"), Temp::new("print-out"));
    std::fs::remove_file(&out.0).unwrap();
    backend.open(1, &file.0, None).unwrap();
    let settings = PrintSettings {
        printer: DRIVER.into(),
        devmode: Vec::new(),
        scaling: Scaling::Fit,
        sheet: Default::default(),
        annotations: true,
        auto_rotate: true,
        grey: false,
        ask_sides: false,
        job_name: "MM PdfEdit test".into(),
        output: Some(out.0.clone()),
    };
    let opened = Backend::<RemoteEngine>::open_print(1, &settings).unwrap();
    backend.print_start(5, 1, &settings, opened).unwrap();
    assert!(backend.engine.is_printing(1));
    // The view goes on from the process of the document.
    assert_eq!(color(&backend.render(&spec(1, 1)).unwrap()), GREEN);
    backend.print_side(5, &Side::single(Some(0))).unwrap();
    backend.print_side(5, &Side::single(None)).unwrap();
    backend.print_side(5, &Side::single(Some(2))).unwrap();
    backend.print_end(5).unwrap();
    assert!(!backend.engine.is_printing(1));
    assert_eq!(backend.open(2, &out.0, None).unwrap().pages.len(), 3);
    backend.close(2);
    // Never another file than the one on screen.
    let mut other = three_pages();
    other.extend_from_slice(b"\n% longer\n");
    let new = file.0.with_extension("new");
    std::fs::write(&new, other).unwrap();
    backend.engine.unload(1);
    std::fs::rename(&new, &file.0).unwrap();
    let opened = Backend::<RemoteEngine>::open_print(1, &settings).unwrap();
    assert!(matches!(
        backend.print_start(6, 1, &settings, opened),
        Err(PdfError::Open(_))
    ));
}

/// What a printer can do is asked in a process of its own (#253): the answer is that of the
/// driver. Skipped without the driver or `pdfium.dll`.
#[cfg(windows)]
#[test]
fn a_helper_asks_what_the_printer_can_do() {
    use crate::pdf::winprint;
    const DRIVER: &str = "Microsoft Print to PDF";
    if super::super::pdfium::library_path().is_none()
        || !winprint::list_printers().iter().any(|p| p == DRIVER)
    {
        eprintln!("skipped, no PDFium or no {DRIVER}");
        return;
    }
    let support = printer_support(DRIVER, &Watch::default()).expect("an answer");
    assert_eq!((support.duplex, support.color), (Some(false), Some(true)));
    assert!(crate::print::devmode::can_change(&support.defaults));
}

/// A driver that crashes or hangs costs the helper only, and nobody waits for ever.
#[test]
fn a_printer_driver_that_fails_says_nothing() {
    if super::super::pdfium::library_path().is_none() {
        return;
    }
    let ask = |fault: &str, watch: &Watch, limit| {
        FAULT.set(Some(fault.into()));
        let watch = watch.clone();
        start_call(move || ask_support("p", &watch, limit))
    };
    let watch = Watch::default();
    let crashed = ask("crash-printer", &watch, LIMIT);
    assert_eq!(result_of("end of the crash", crashed), None);
    // The time limit.
    let hung = ask("hang-printer", &watch, Duration::from_millis(300));
    assert_eq!(result_of("end by the limit", hung), None);
    // The window is closed while the driver hangs: its process is ended, far before the limit.
    let hung = ask("hang-printer", &watch, LIMIT * 100);
    let process = wait_for("call of the driver", || {
        let state = watch.state();
        state.call.as_ref().map(|(_, process)| process.clone())
    });
    watch.close();
    assert_eq!(result_of("end by the close", hung), None);
    assert!(matches!(client::lock(&process).try_wait(), Ok(Some(_))));
    // From then on nothing is started.
    let late = ask("hang-printer", &watch, LIMIT * 100);
    assert_eq!(result_of("refusal", late), None);
}
