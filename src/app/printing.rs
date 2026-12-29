//! Printing, the application side: the state of the Print dialog, starting a job and following its
//! progress. The dialog itself is `dialogs/print.rs`; the printer, the device context and PDFium
//! work on the PDF worker (`pdf/winprint.rs`), the UI sends one page at a time and so can show the
//! progress and cancel between pages.

use crate::app::*;
use crate::pdf::PrintId;
use crate::pdf::inmemory::InMemory;
use crate::pdf::winprint;
use crate::print::{PrintSettings, RangeKind};

/// What the Print dialog edits.
#[derive(Default)]
pub(in crate::app) struct PrintDialog {
    pub printers: Vec<String>,
    pub printer: String,
    /// The `DEVMODE` of the driver's property box for `printer` (empty = the defaults).
    pub devmode: Vec<u8>,
    pub range: RangeKind,
    pub range_text: String,
    pub copies: u32,
    /// Why the last click on Print did nothing.
    pub error: Option<String>,
    /// The property box of the driver is open on a thread of its own (it blocks its thread, and
    /// the window must keep painting): the printer it was opened for and the answer to wait for.
    pub properties: Option<(String, std::sync::mpsc::Receiver<Option<Vec<u8>>>)>,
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
    printer: String,
    /// The pages to send (copies already expanded), and how many were printed.
    sequence: Vec<usize>,
    done: usize,
}

impl PrintJob {
    /// The document being printed.
    pub fn doc(&self) -> DocId {
        self.doc
    }

    /// The page being printed (1-based) and the number of pages to print.
    pub fn progress(&self) -> (usize, usize) {
        let total = self.sequence.len();
        ((self.done + 1).min(total), total)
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
        let dlg = &self.print_dlg;
        let settings = PrintSettings {
            printer: dlg.printer.clone(),
            devmode: dlg.devmode.clone(),
            scaling: self.cfg.print_scaling,
            annotations,
            auto_rotate: self.cfg.print_auto_rotate,
            job_name,
            output: None,
        };
        let sequence = crate::print::print_sequence(pages, dlg.copies, self.cfg.print_collate);
        self.cfg.print_printer = dlg.printer.clone();
        self.cfg_dirty = true;
        self.begin_print(doc, settings, sequence);
    }

    /// Sends the first request of a job (the pages follow as the answers arrive).
    fn begin_print(&mut self, doc: DocId, settings: PrintSettings, sequence: Vec<usize>) {
        let id = self.next_print;
        self.next_print += 1;
        self.print_job = Some(PrintJob {
            id,
            doc,
            printer: settings.printer.clone(),
            sequence,
            done: 0,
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

    /// Sends the next page of the job, or the end when all pages were sent.
    fn print_next(&mut self) {
        let Some(job) = &self.print_job else { return };
        match job.sequence.get(job.done) {
            Some(&page) => self.pdf.print_page(job.id, page),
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

    pub(in crate::app) fn print_started(&mut self, id: PrintId, result: Result<(), PdfError>) {
        if self.print_job.as_ref().is_none_or(|j| j.id != id) {
            // Cancelled meanwhile: the abort request ends the session, or – when it overtook a
            // start that was still queued – drops that start, which then answers "cancelled".
            return;
        }
        match result {
            Ok(()) => self.print_next(),
            Err(e) => self.print_failed(id, e),
        }
    }

    pub(in crate::app) fn print_page_done(&mut self, id: PrintId, result: Result<(), PdfError>) {
        let Some(job) = self.print_job.as_mut().filter(|j| j.id == id) else {
            return;
        };
        match result {
            Ok(()) => {
                job.done += 1;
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
            Ok(()) => self.info(t!(
                "print.done",
                pages = job.sequence.len(),
                printer = job.printer
            )),
            Err(e) => self.info(t!("print.error", error = e)),
        }
    }
}
