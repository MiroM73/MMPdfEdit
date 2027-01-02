//! PDFium in a helper process (#27). A crash or a hang of it costs one process, not the program: the
//! job that caused it fails with [`PdfError::Crashed`] or [`PdfError::Stopped`], the next one gets a
//! new process, in which the document is loaded again from where it came from – with its unsaved
//! changes, which live in the program (`backend.rs`).
//!
//! `PdfService` gives every open document an engine, and with it a process, of its own. A print job
//! has a process too: a printer driver that crashes does not take the document down.

pub mod bytes;
mod client;
mod server;
mod wire;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

pub use client::{Client, is_helper};
pub use server::serve;

use client::{Gone, Process};
use wire::{Call, Reply};

use super::MAX_SNAP_POINTS;
use super::edit::{Stamp, file_stamp};
use super::engine::{Facts, Origin, PageFacts, RawEngine, Which};
use super::links::PageLink;
use super::styles::PageStyles;
use super::text::{PageText, TextRect};
use super::{
    Bitmap, DocId, DocInfo, DocProperties, OutlineItem, PagePicture, PdfError, PrintId,
    PrintOpened, PrinterSupport, RenderSpec,
};
use crate::print::{PrintSettings, devmode::Sides, layout::Side};

/// After so many crashes a document gets no new process until it is opened again.
const MAX_CRASHES: u32 = 10;

/// The call an engine is waiting for, seen from another thread: how long it takes already, and the
/// way to end it.
#[derive(Clone, Default)]
pub struct Watch(Arc<Watched>);

#[derive(Default)]
struct Watched {
    waiting: Mutex<Waiting>,
}

#[derive(Default)]
struct Waiting {
    call: Option<(Instant, Process)>,
    /// The call is one of a print job.
    printing: bool,
    stopped: bool,
    /// The document is being closed: nothing more is started for it but the end of its print jobs.
    closing: bool,
}

impl Watch {
    fn state(&self) -> MutexGuard<'_, Waiting> {
        self.0.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A call starts; `false` when it must not, because the document is being closed.
    fn begin(&self, process: Process, printing: bool) -> bool {
        let mut state = self.state();
        if state.closing && !printing {
            return false;
        }
        state.call = Some((Instant::now(), process));
        state.printing = printing;
        state.stopped = false;
        true
    }

    /// The call ended; whether it was stopped.
    fn end(&self) -> bool {
        let mut state = self.state();
        state.call = None;
        std::mem::take(&mut state.stopped)
    }

    /// How long the engine has been busy with one call; `None` when it is not.
    pub fn waiting(&self) -> Option<Duration> {
        self.state().call.as_ref().map(|(since, _)| since.elapsed())
    }

    /// Nobody waits for the document any more: the job it is busy with is ended (it may never end by
    /// itself) and those before the close are refused. A page on its way to the printer may end, so
    /// that the job can be cancelled properly; the router ends it when it takes long.
    pub fn close(&self) {
        let mut state = self.state();
        state.closing = true;
        if !state.printing {
            Self::end_call(&mut state, Duration::ZERO);
        }
    }

    pub fn is_closing(&self) -> bool {
        self.state().closing
    }

    /// Ends the process when it has been busy with one call for `at_least`.
    pub fn stop(&self, at_least: Duration) -> bool {
        Self::end_call(&mut self.state(), at_least)
    }

    fn end_call(state: &mut Waiting, at_least: Duration) -> bool {
        let process = match &state.call {
            Some((since, process)) if since.elapsed() >= at_least => process.clone(),
            _ => return false,
        };
        state.stopped = true;
        client::lock(&process).kill().is_ok()
    }
}

/// How a document is loaded again after a crash.
struct Known {
    origin: Origin,
    password: Option<String>,
}

/// What a job was doing with a page when the engine crashed: it is not tried again.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Work {
    Render,
    Text,
    Pictures,
    Rules,
    SnapPoints,
    Styles,
    Links,
    Count,
}

pub struct RemoteEngine {
    watch: Watch,
    /// `None` after a crash, until the next call.
    client: Option<Client>,
    name: String,
    shown: HashMap<DocId, Known>,
    loaded: HashMap<DocId, Known>,
    /// The documents the current process does not have yet.
    missing: HashSet<DocId>,
    /// The work that ended a process, and how: it is refused with the same error.
    deadly: HashMap<(DocId, usize, Work), PdfError>,
    crashes: u32,
    prints: HashMap<PrintId, (DocId, Client)>,
}

/// Unpacks the answer that belongs to a call; any other means that the helper is confused.
macro_rules! expect {
    ($answer:expr, $kind:ident) => {
        match $answer? {
            Reply::$kind(value) => Ok(value),
            _ => Err(PdfError::Failed("internal error in the PDF engine".into())),
        }
    };
}

impl RemoteEngine {
    /// Starts the first process; an error when that is not possible or it has no PDFium.
    pub fn start(watch: Watch) -> Result<Self, PdfError> {
        let client = Client::start().inspect_err(|e| crate::diag::pdfium_failed(&e.to_string()))?;
        client::note_library(super::pdfium::library_path().as_deref());
        Ok(Self {
            watch,
            name: client.engine.clone(),
            client: Some(client),
            shown: HashMap::new(),
            loaded: HashMap::new(),
            missing: HashSet::new(),
            deadly: HashMap::new(),
            crashes: 0,
            prints: HashMap::new(),
        })
    }

    /// Makes sure that there is a process.
    fn ready(&mut self) -> Result<(), PdfError> {
        if self.watch.is_closing() {
            return Err(PdfError::NoSuchTarget);
        }
        if self.client.as_ref().is_some_and(|c| !c.is_alive()) {
            // Between two calls: no document is to blame (somebody ended it).
            crate::diag::warn("engine", "the process of the PDF engine was gone");
            self.client = None;
        }
        if self.client.is_none() {
            if self.crashes >= MAX_CRASHES {
                return Err(PdfError::Crashed);
            }
            // A start that fails counts too: not every job of a long queue shall try it.
            self.client = Some(Client::start().inspect_err(|_| self.crashes += 1)?);
            self.missing = self.shown.keys().copied().collect();
        }
        Ok(())
    }

    /// Makes sure that there is a process and that it has `doc`, if it was shown before.
    fn ready_for(&mut self, doc: DocId) -> Result<(), PdfError> {
        self.ready()?;
        if !self.missing.contains(&doc) {
            return Ok(());
        }
        let Some(known) = self.shown.get(&doc) else {
            self.missing.remove(&doc);
            return Ok(());
        };
        let (origin, password) = (known.origin.clone(), known.password.clone());
        check_unchanged(&origin)?;
        self.run(doc, |client| {
            let loaded = client.load(doc, &origin, password.as_deref())?;
            match loaded {
                Ok(_) => client.ask(&Call::Show(doc)),
                Err(e) => Ok(Err(e)),
            }
        })?;
        self.missing.remove(&doc);
        Ok(())
    }

    /// Lets the process work under the eye of the [`Watch`] and notes how it ends.
    fn run<T>(
        &mut self,
        doc: DocId,
        work: impl FnOnce(&mut Client) -> Result<Result<T, PdfError>, Gone>,
    ) -> Result<T, PdfError> {
        let client = self.client.as_mut().ok_or(PdfError::Crashed)?;
        let result = watched(&self.watch, client, (doc, false), work);
        if matches!(&result, Err(e) if e.is_crash()) {
            self.client = None;
            self.crashes += 1;
        }
        result
    }

    fn ask(&mut self, doc: DocId, call: &Call) -> Result<Reply, PdfError> {
        self.ready_for(doc)?;
        self.run(doc, |client| client.ask(call))
    }

    /// A call about one page. One that ended the engine once is not sent again: a page that
    /// crashes would otherwise start a process every time it comes into view.
    fn ask_page(
        &mut self,
        doc: DocId,
        page: usize,
        work: Work,
        call: &Call,
    ) -> Result<Reply, PdfError> {
        if let Some(error) = self.deadly.get(&(doc, page, work)) {
            return Err(error.clone());
        }
        self.ready_for(doc)?;
        let result = self.run(doc, |client| client.ask(call));
        if let Err(e) = &result
            && e.is_crash()
        {
            self.deadly.insert((doc, page, work), e.clone());
        }
        result
    }

    fn print(&mut self, id: PrintId, call: &Call) -> Result<(), PdfError> {
        let (doc, client) = self.prints.get_mut(&id).ok_or(PdfError::NoSuchTarget)?;
        let doc = *doc;
        watched(&self.watch, client, (doc, true), |client| client.ask(call)).map(|_| ())
    }
}

/// A file is loaded into another process only while it is still the one on screen.
fn check_unchanged(origin: &Origin) -> Result<(), PdfError> {
    match origin {
        Origin::File { path, stamp } if file_stamp(path) != *stamp => Err(PdfError::Open(
            "the file was changed or moved by another program".into(),
        )),
        _ => Ok(()),
    }
}

/// How long a driver may take to say what its printer can do.
const SUPPORT_LIMIT: Duration = Duration::from_secs(60);

/// Asks the driver what a printer can do (#253), in a process that ends with the answer: the
/// driver's code may crash or hang, and this runs as soon as the Print window opens. `None` when
/// it did, or when [`Watch::close`] said that nobody waits any more. Blocks: not on the UI thread.
pub fn printer_support(printer: &str, watch: &Watch) -> Option<PrinterSupport> {
    ask_support(printer, watch, SUPPORT_LIMIT)
}

fn ask_support(printer: &str, watch: &Watch, limit: Duration) -> Option<PrinterSupport> {
    let failed = |why: &str| {
        crate::diag::warn("print", format!("the printer driver was not asked: {why}"));
    };
    if watch.is_closing() {
        return None;
    }
    let mut client = Client::start()
        .inspect_err(|e| failed(&e.to_string()))
        .ok()?;
    if !watch.begin(client.process(), false) {
        return None;
    }
    let answer = client::with_limit(client.process(), limit, || {
        client.ask(&Call::PrinterSupport(printer.to_owned()))
    });
    let stopped = watch.end();
    match answer {
        Ok(Ok(Reply::PrinterSupport(support))) => Some(support),
        Ok(Ok(_)) => None,
        Ok(Err(e)) => {
            failed(&e.to_string());
            None
        }
        Err(Gone) => {
            if !stopped {
                failed(&format!("its process ended ({})", client.ended()));
            }
            None
        }
    }
}

/// The time limit of opening a printer, set by the command line: nobody answers the box of a driver
/// there.
static PRINTER_LIMIT: OnceLock<Duration> = OnceLock::new();

pub fn limit_printer(limit: Duration) {
    let _ = PRINTER_LIMIT.set(limit);
}

/// Runs `work` with a process and turns its end into an error; `printing`: see [`Watch::close`].
fn watched<T>(
    watch: &Watch,
    client: &mut Client,
    (doc, printing): (DocId, bool),
    work: impl FnOnce(&mut Client) -> Result<Result<T, PdfError>, Gone>,
) -> Result<T, PdfError> {
    if !watch.begin(client.process(), printing) {
        return Err(PdfError::NoSuchTarget);
    }
    let result = work(client);
    let stopped = watch.end();
    result.unwrap_or_else(|Gone| {
        let how = client.ended();
        if stopped {
            crate::diag::warn("engine", format!("doc {doc}: the PDF engine was stopped"));
            return Err(PdfError::Stopped);
        }
        crate::diag::error(
            "engine",
            format!("doc {doc}: the process of the PDF engine crashed ({how})"),
        );
        Err(PdfError::Crashed)
    })
}

impl RawEngine for RemoteEngine {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn open(
        &mut self,
        doc: DocId,
        path: &Path,
        password: Option<&str>,
    ) -> Result<DocInfo, PdfError> {
        let password = password.map(str::to_owned);
        let stamp = file_stamp(path);
        let call = Call::Open {
            doc,
            path: path.to_path_buf(),
            password: password.clone(),
        };
        let info = expect!(self.ask(doc, &call), Opened)?;
        let origin = Origin::File {
            path: path.to_path_buf(),
            stamp,
        };
        self.shown.insert(doc, Known { origin, password });
        Ok(info)
    }

    fn load(
        &mut self,
        doc: DocId,
        origin: &Origin,
        password: Option<&str>,
    ) -> Result<Facts, PdfError> {
        self.loaded.remove(&doc);
        // Not `ready_for`: what is shown now may be what cannot be loaded any more.
        self.ready()?;
        let facts = self.run(doc, |client| client.load(doc, origin, password))?;
        let known = Known {
            origin: origin.clone(),
            password: password.map(str::to_owned),
        };
        self.loaded.insert(doc, known);
        Ok(facts)
    }

    fn show(&mut self, doc: DocId) -> Result<(), PdfError> {
        let known = self.loaded.remove(&doc).ok_or(PdfError::NoSuchTarget)?;
        self.ready()?;
        self.run(doc, |client| client.ask(&Call::Show(doc)))?;
        self.shown.insert(doc, known);
        self.missing.remove(&doc);
        Ok(())
    }

    fn discard(&mut self, doc: DocId) {
        if self.loaded.remove(&doc).is_some() && self.client.is_some() {
            let _ = self.run(doc, |client| client.ask(&Call::Discard(doc)));
        }
    }

    fn unload(&mut self, doc: DocId) {
        if self.client.is_some() {
            let _ = self.run(doc, |client| client.ask(&Call::Unload(doc)));
        }
    }

    fn reopen(&mut self, doc: DocId) {
        let _ = self.ask(doc, &Call::Reopen(doc));
    }

    fn page_changed(&mut self, doc: DocId, page: usize) {
        self.deadly.retain(|(d, p, _), _| (*d, *p) != (doc, page));
    }

    fn file_moved(&mut self, doc: DocId, path: &Path, stamp: Stamp) {
        if let Some(known) = self.shown.get_mut(&doc) {
            known.origin.move_file(path, stamp);
        }
    }

    fn pages_changed(&mut self, doc: DocId) {
        self.deadly.retain(|(d, ..), _| *d != doc);
    }

    fn page_facts(&mut self, doc: DocId, page: usize, of: Which) -> Result<PageFacts, PdfError> {
        expect!(self.ask(doc, &Call::PageFacts { doc, page, of }), PageFacts)
    }

    fn labels(&mut self, doc: DocId) -> Result<Vec<String>, PdfError> {
        expect!(self.ask(doc, &Call::Labels(doc)), Labels)
    }

    fn render(&mut self, spec: &RenderSpec) -> Result<Bitmap, PdfError> {
        let call = Call::Render(*spec);
        let bitmap = expect!(
            self.ask_page(spec.doc, spec.page, Work::Render, &call),
            Bitmap
        )?;
        // The size is used to read the pixels: it is not taken on trust.
        let size = u64::from(spec.tile.w) * u64::from(spec.tile.h) * 4;
        if (bitmap.width, bitmap.height) != (spec.tile.w, spec.tile.h)
            || bitmap.rgba.len() as u64 != size
        {
            return Err(PdfError::Failed("the picture has a wrong size".into()));
        }
        Ok(bitmap)
    }

    fn outline(&mut self, doc: DocId) -> Result<Vec<OutlineItem>, PdfError> {
        expect!(self.ask(doc, &Call::Outline(doc)), Outline)
    }

    fn page_text(&mut self, doc: DocId, page: usize, styled: bool) -> Result<PageText, PdfError> {
        let call = Call::PageText { doc, page, styled };
        expect!(self.ask_page(doc, page, Work::Text, &call), Text)
    }

    fn page_pictures(&mut self, doc: DocId, page: usize) -> Result<Vec<PagePicture>, PdfError> {
        let call = Call::PagePictures(doc, page);
        let pictures = expect!(self.ask_page(doc, page, Work::Pictures, &call), Pictures)?;
        let sound =
            |p: &PagePicture| p.rgba.len() as u64 == u64::from(p.width) * u64::from(p.height) * 4;
        Ok(pictures.into_iter().filter(sound).collect())
    }

    fn page_rules(&mut self, doc: DocId, page: usize) -> Result<Vec<TextRect>, PdfError> {
        let call = Call::PageRules(doc, page);
        expect!(self.ask_page(doc, page, Work::Rules, &call), Rules)
    }

    fn page_snap_points(&mut self, doc: DocId, page: usize) -> Result<Vec<(f32, f32)>, PdfError> {
        let call = Call::PageSnapPoints(doc, page);
        let mut points = expect!(
            self.ask_page(doc, page, Work::SnapPoints, &call),
            SnapPoints
        )?;
        // What comes from the helper is not trusted: a number that is no place goes, and so
        // does what is beyond the limit.
        points.truncate(MAX_SNAP_POINTS);
        points.retain(|p| p.0.is_finite() && p.1.is_finite());
        Ok(points)
    }

    fn page_styles(&mut self, doc: DocId, page: usize) -> Result<PageStyles, PdfError> {
        let call = Call::PageStyles(doc, page);
        expect!(self.ask_page(doc, page, Work::Styles, &call), Styles)
    }

    fn page_links(&mut self, doc: DocId, page: usize) -> Result<Vec<PageLink>, PdfError> {
        let call = Call::PageLinks(doc, page);
        expect!(self.ask_page(doc, page, Work::Links, &call), Links)
    }

    fn annotation_count(&mut self, doc: DocId, page: usize) -> Result<usize, PdfError> {
        let call = Call::AnnotationCount(doc, page);
        expect!(self.ask_page(doc, page, Work::Count, &call), Count)
    }

    fn properties(&mut self, doc: DocId) -> Result<DocProperties, PdfError> {
        expect!(self.ask(doc, &Call::Properties(doc)), Properties)
    }

    /// The printer is opened in a process of its own, where the pages are printed from too: a
    /// device context cannot go from one process to another. No time limit in
    /// the window: the driver may wait for the user.
    fn open_print(doc: DocId, settings: &PrintSettings) -> Result<PrintOpened, PdfError> {
        let mut client = Client::start()?;
        client.allow_foreground();
        let call = Call::PrintOpen(doc, settings.clone());
        let answer = match PRINTER_LIMIT.get() {
            Some(limit) => client::with_limit(client.process(), *limit, || client.ask(&call)),
            None => client.ask(&call),
        };
        match answer {
            Ok(answer) => answer.map(|_| {
                client.printing = true;
                PrintOpened::Process(Box::new(client))
            }),
            Err(Gone) => {
                let how = client.ended();
                crate::diag::error("engine", format!("opening the printer crashed ({how})"));
                Err(PdfError::Crashed)
            }
        }
    }

    fn print_start(
        &mut self,
        id: PrintId,
        doc: DocId,
        settings: &PrintSettings,
        opened: PrintOpened,
    ) -> Result<Sides, PdfError> {
        let PrintOpened::Process(mut client) = opened else {
            return Err(PdfError::Failed("the printer was not opened".into()));
        };
        let known = self.shown.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        check_unchanged(&known.origin)?;
        let result = watched(&self.watch, &mut client, (doc, false), |client| {
            let loaded = client.load(doc, &known.origin, known.password.as_deref())?;
            if let Err(e) = loaded {
                return Ok(Err(e));
            }
            if let Err(e) = client.ask(&Call::Show(doc))? {
                return Ok(Err(e));
            }
            client.ask(&Call::PrintStart(id, doc, settings.clone()))
        });
        // Dropping the client cancels the job in the spooler.
        let sides: Sides = expect!(result, PrintStarted)?;
        self.prints.insert(id, (doc, *client));
        Ok(sides)
    }

    fn print_side(&mut self, id: PrintId, side: &Side) -> Result<(), PdfError> {
        self.print(id, &Call::PrintSide(id, side.clone()))
    }

    fn print_end(&mut self, id: PrintId) -> Result<(), PdfError> {
        let result = self.print(id, &Call::PrintEnd(id));
        if let Some((_, mut client)) = self.prints.remove(&id) {
            client.printing = false;
        }
        result
    }

    fn print_abort(&mut self, id: PrintId) {
        let _ = self.print(id, &Call::PrintAbort(id));
        if let Some((_, mut client)) = self.prints.remove(&id) {
            client.printing = false;
        }
    }

    fn is_printing(&self, doc: DocId) -> bool {
        self.prints.values().any(|(d, _)| *d == doc)
    }

    fn close(&mut self, doc: DocId) {
        let jobs: Vec<PrintId> = self
            .prints
            .iter()
            .filter(|(_, (d, _))| *d == doc)
            .map(|(id, _)| *id)
            .collect();
        for id in jobs {
            self.print_abort(id);
        }
        self.shown.remove(&doc);
        self.loaded.remove(&doc);
        self.missing.remove(&doc);
        self.pages_changed(doc);
        if self.shown.is_empty() {
            // Its only document: everything PDFium kept for it goes with the process.
            self.client = None;
        } else if self.client.is_some() {
            let _ = self.run(doc, |client| client.ask(&Call::Close(doc)));
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
pub(super) mod tests;
