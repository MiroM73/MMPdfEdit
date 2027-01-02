//! Printing, the application side: the state of the Print dialog, starting a job and following its
//! progress. The dialog itself is `dialogs/print.rs`; the printer, the device context and PDFium
//! work on the PDF worker (`pdf/winprint.rs`), the UI sends one page at a time and so can show the
//! progress and cancel between pages.

use std::sync::mpsc::{Receiver, TryRecvError};

use crate::app::dialogs::print::{Kind, Preview, booklet_sides};
use crate::app::*;
use crate::pdf::PrintId;
use crate::pdf::inmemory::InMemory;
use crate::pdf::remote::{self, Watch};
use crate::pdf::{PrinterSupport, winprint};
use crate::print::layout::{self, Layout, Part, SheetSetup, Side};
use crate::print::{PrintSettings, RangeKind, devmode, devmode::Sides, print_sequence};
use crate::summary_pdf;

/// What the Print dialog edits.
#[derive(Default)]
pub(in crate::app) struct PrintDialog {
    pub printers: Vec<String>,
    pub printer: String,
    /// The `DEVMODE` of `printer`, changed by the driver's property box or by the controls of the
    /// window, which show what is in it (empty = the defaults).
    pub devmode: Vec<u8>,
    /// What `printer` can do; asked when another printer is selected.
    pub device: Device,
    pub range: RangeKind,
    pub range_text: String,
    pub copies: u32,
    /// Pages per sheet (#260); not remembered, like the sides.
    pub kind: Kind,
    /// Which sides of a booklet are printed.
    pub part: Part,
    /// The chosen pages and their preview (#254).
    pub preview: Preview,
    /// The property box of the driver is open on a thread of its own (it blocks its thread, and
    /// the window must keep painting): the printer it was opened for and the answer to wait for.
    pub properties: Option<(String, std::sync::mpsc::Receiver<Option<Vec<u8>>>)>,
}

/// What the driver says about a printer (#253), asked on a thread of its own, which waits for a
/// process of its own. Both end when this is dropped.
#[derive(Default)]
pub(in crate::app) struct Device {
    /// The printer that was asked.
    printer: String,
    support: Option<PrinterSupport>,
    answer: Option<Receiver<PrinterSupport>>,
    watch: Watch,
}

impl Drop for Device {
    fn drop(&mut self) {
        self.watch.close();
    }
}

impl Device {
    /// Asks about `printer` when it is another one than before, and takes the answer. That of a
    /// printer no longer selected is lost with its channel. A driver that crashed or hung says
    /// nothing.
    pub fn follow(&mut self, printer: &str, ctx: &egui::Context) {
        if self.printer != printer {
            let (tx, rx) = std::sync::mpsc::channel();
            *self = Self {
                printer: printer.to_owned(),
                support: None,
                answer: Some(rx),
                watch: Watch::default(),
            };
            let (name, ctx) = (printer.to_owned(), ctx.clone());
            let watch = self.watch.clone();
            // Without a thread the sender is dropped, which reads as "the driver says nothing".
            let _ = std::thread::Builder::new()
                .name("print-support".into())
                .spawn(move || {
                    let support = remote::printer_support(&name, &watch);
                    let _ = tx.send(support.unwrap_or_default());
                    ctx.request_repaint();
                });
        }
        let Some(answer) = &self.answer else { return };
        match answer.try_recv() {
            Err(TryRecvError::Empty) => {}
            got => {
                self.support = Some(got.unwrap_or_default());
                self.answer = None;
            }
        }
    }

    /// `None` = not known yet.
    pub fn support(&self) -> Option<&PrinterSupport> {
        self.support.as_ref()
    }

    #[cfg(test)]
    pub fn pretend(printer: &str, support: PrinterSupport) -> Self {
        Self {
            printer: printer.to_owned(),
            support: Some(support),
            answer: None,
            watch: Watch::default(),
        }
    }

    /// A driver that has not answered yet.
    #[cfg(test)]
    pub fn asking(printer: &str) -> Self {
        Self {
            printer: printer.to_owned(),
            support: None,
            answer: None,
            watch: Watch::default(),
        }
    }

    #[cfg(test)]
    pub fn watch(&self) -> Watch {
        self.watch.clone()
    }
}

impl PrintDialog {
    /// The settings the job will use, as far as they are known: those of the window, else the
    /// defaults of the printer.
    pub fn mode(&self) -> &[u8] {
        match self.device.support() {
            Some(support) if self.devmode.is_empty() => &support.defaults,
            _ => &self.devmode,
        }
    }

    /// The layout of the sheets; `order` and `border` are those of a grid.
    pub fn layout(&self, order: layout::Order, border: bool) -> Layout {
        match self.kind {
            Kind::Single => Layout::Single,
            Kind::Grid(count) => Layout::Grid {
                count,
                order,
                border,
            },
            Kind::Booklet => Layout::Booklet { part: self.part },
        }
    }

    /// Changes the settings; from then on the window has its own.
    pub fn change(&mut self, change: impl FnOnce(&mut [u8]) -> bool) {
        let mut mode = self.mode().to_vec();
        if change(&mut mode) {
            self.devmode = mode;
        }
    }
}

/// The comment summary the Print window is about (#136): a file in memory that the engine has open
/// under an id of its own. It does not depend on any tab. Dropping it closes the file, which
/// happens when the job ends, when the window is closed without printing, when the window is
/// opened for something else, and with the program.
pub(in crate::app) struct SummaryDoc {
    pub file: InMemory,
    /// The name of the document the comments are from.
    pub name: String,
}

/// The running print job.
pub(in crate::app) struct PrintJob {
    id: PrintId,
    doc: DocId,
    pub settings: PrintSettings,
    /// The pages in print order, the copies and whether they are collated.
    order: (Vec<usize>, u32, bool),
    /// What one copy prints: the sides of the sheets with their pages.
    sides: Vec<Side>,
    /// What to send, as indices into `sides`, `None` = a blank side between copies: known when the printer has said how many sides it
    /// prints. And how much of it was sent.
    sequence: Vec<Option<usize>>,
    sent: usize,
}

impl PrintJob {
    /// The document being printed.
    pub fn doc(&self) -> DocId {
        self.doc
    }

    #[cfg(test)]
    pub fn pages(&self) -> &[usize] {
        &self.order.0
    }

    /// Several pages per sheet: what is counted are sides of sheets, not pages.
    pub fn counts_sides(&self) -> bool {
        self.settings.sheet.layout != Layout::Single
    }

    /// What there is to print (pages, or sides of sheets), without the blank sides added between
    /// copies.
    fn total(&self) -> usize {
        self.sides.len() * self.order.1.max(1) as usize
    }

    /// The page or side being printed (1-based) and how many there are.
    pub fn progress(&self) -> (usize, usize) {
        let total = self.total();
        let printed = self.sequence[..self.sent].iter().flatten().count();
        ((printed + 1).min(total), total)
    }
}

impl App {
    /// File → Print (Ctrl+P): opens the dialog for the active document.
    pub(in crate::app) fn open_print_dialog(&mut self) {
        if self.doc().is_none() {
            return;
        }
        if self.print_job.is_some() {
            self.info(t!("print.busy"));
            return;
        }
        self.show_print_dialog(None);
    }

    /// The Print window for the comment summary that was made (#136).
    pub(in crate::app) fn open_summary_print(&mut self, file: InMemory, name: String) {
        if self.print_job.is_some() {
            // Dropping `file` closes it.
            self.info(t!("print.busy"));
            return;
        }
        self.show_print_dialog(Some(SummaryDoc { file, name }));
    }

    /// Opens the window for the active document, or for `summary`. What an earlier summary held
    /// is closed.
    fn show_print_dialog(&mut self, summary: Option<SummaryDoc>) {
        // Nothing is asked of a file that is about to be closed.
        self.print_dlg.preview.view.release();
        self.print_summary = summary;
        let printers = winprint::list_printers();
        let wanted = [
            self.cfg.print_printer.clone(),
            winprint::default_printer().unwrap_or_default(),
        ];
        let printer = wanted
            .into_iter()
            .find(|p| printers.contains(p))
            .or_else(|| printers.first().cloned())
            .unwrap_or_default();
        self.print_dlg = PrintDialog {
            printers,
            printer,
            copies: 1,
            ..PrintDialog::default()
        };
        // The summary is a file of its own.
        let about = self.doc().map(|d| d.id);
        let about = about.filter(|_| self.print_summary.is_none());
        self.print_win.open_for((self.win.id, about), false);
    }

    /// Starts the job for `pages` (0-based, in print order) of the active document.
    pub(in crate::app) fn start_print(&mut self, pages: &[usize]) {
        // The summary is a file of its own; otherwise the document of the active tab.
        let (doc, job_name, annotations) = match &self.print_summary {
            Some(s) => (s.file.id(), t!("print.summary.job", name = s.name), false),
            None => {
                let Some(tab) = self.active_tab() else {
                    return;
                };
                let Some(doc) = tab.doc.as_ref().map(|d| d.id) else {
                    return;
                };
                (doc, tab.name(), self.cfg.print_annotations)
            }
        };
        // The first chosen page turns the layout on the sheet for the whole job.
        let first = pages.first().copied().unwrap_or(0);
        let reference = match &self.print_summary {
            Some(_) => summary_pdf::PAGE,
            None => {
                let doc = self.doc().and_then(|d| d.pages.get(first));
                doc.map_or((0.0, 0.0), |s| (s.width, s.height))
            }
        };
        let dlg = &self.print_dlg;
        let layout = dlg.layout(self.cfg.print_order, self.cfg.print_border);
        // A booklet decides about the sides by itself, on a copy: the settings of the window
        // stay as they are for another layout.
        let mut mode = dlg.devmode.clone();
        if let Layout::Booklet { part } = layout
            && let Some(sides) = booklet_sides(dlg, part)
        {
            let mut wanted = dlg.mode().to_vec();
            if devmode::set_sides(&mut wanted, sides) {
                mode = wanted;
            }
        }
        let settings = PrintSettings {
            printer: dlg.printer.clone(),
            devmode: mode,
            scaling: self.cfg.print_scaling,
            sheet: SheetSetup { layout, reference },
            annotations,
            auto_rotate: self.cfg.print_auto_rotate,
            // Only what was chosen here or in the property box: a printer whose default is black
            // and white gets the page as ever.
            grey: devmode::color(&dlg.devmode) == Some(false),
            // The back sides of a booklet are turned according to what is printed.
            ask_sides: dlg.copies > 1 || matches!(layout, Layout::Booklet { .. }),
            job_name,
            output: None,
        };
        let order = (pages.to_vec(), dlg.copies, self.cfg.print_collate);
        self.cfg.print_printer = dlg.printer.clone();
        self.cfg_dirty = true;
        self.begin_print(doc, settings, order);
    }

    /// Sends the first request of a job (the pages follow as the answers arrive).
    fn begin_print(&mut self, doc: DocId, settings: PrintSettings, order: (Vec<usize>, u32, bool)) {
        let id = self.next_print;
        self.next_print += 1;
        let sides = layout::sides(&order.0, settings.sheet.layout);
        self.print_job = Some(PrintJob {
            id,
            doc,
            settings: settings.clone(),
            order,
            sides,
            sequence: Vec::new(),
            sent: 0,
        });
        self.pdf.print_start(id, doc, settings);
    }

    /// Cancels the running job (what was already sent to the printer is dropped from its queue).
    pub(in crate::app) fn cancel_print(&mut self) {
        if let Some(job) = self.print_job.take() {
            self.pdf.print_abort(job.id);
            self.print_summary = None;
            self.info(t!("print.cancelled"));
        }
    }

    /// Sends the next side of the job, or the end when all were sent.
    fn print_next(&mut self) {
        let Some(job) = &self.print_job else { return };
        match job.sequence.get(job.sent) {
            Some(&index) => {
                let side = index.and_then(|i| job.sides.get(i).cloned());
                let side = side.unwrap_or_else(|| Side::single(None));
                self.pdf.print_side(job.id, side);
            }
            None => self.pdf.print_end(job.id),
        }
    }

    /// Stops a job that failed and tells why.
    fn print_failed(&mut self, id: PrintId, error: PdfError) {
        self.pdf.print_abort(id);
        self.print_job = None;
        self.print_summary = None;
        if error != PdfError::Cancelled {
            crate::diag::warn("print", format!("job failed: {error}"));
        }
        if error == PdfError::Cancelled {
            self.info(t!("print.cancelled"));
        } else {
            self.info(t!("print.error", error = error));
        }
    }

    pub(in crate::app) fn print_started(&mut self, id: PrintId, result: Result<Sides, PdfError>) {
        let Some(job) = self.print_job.as_mut().filter(|j| j.id == id) else {
            // Cancelled meanwhile: the abort request ends the session, or – when it overtook a
            // start that was still queued – drops that start, which then answers "cancelled".
            return;
        };
        match result {
            Ok(sides) => {
                let (_, copies, collate) = &job.order;
                let indices: Vec<usize> = (0..job.sides.len()).collect();
                job.sequence = print_sequence(&indices, *copies, *collate, sides);
                self.print_next();
            }
            Err(e) => self.print_failed(id, e),
        }
    }

    pub(in crate::app) fn print_side_done(&mut self, id: PrintId, result: Result<(), PdfError>) {
        let Some(job) = self.print_job.as_mut().filter(|j| j.id == id) else {
            return;
        };
        match result {
            Ok(()) => {
                job.sent += 1;
                self.print_next();
            }
            Err(e) => self.print_failed(id, e),
        }
    }

    pub(in crate::app) fn print_finished(&mut self, id: PrintId, result: Result<(), PdfError>) {
        let Some(job) = self.print_job.take_if(|j| j.id == id) else {
            return;
        };
        self.print_summary = None;
        match result {
            Ok(()) if job.counts_sides() => self.info(t!(
                "print.done.sides",
                sides = job.total(),
                printer = job.settings.printer
            )),
            Ok(()) => self.info(t!(
                "print.done",
                pages = job.total(),
                printer = job.settings.printer
            )),
            Err(e) => self.info(t!("print.error", error = e)),
        }
    }
}
