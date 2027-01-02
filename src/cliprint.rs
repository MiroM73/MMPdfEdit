//! `--print` (#11): prints PDF files without a window, for Explorer's "Print" verb, scripts and
//! scheduled tasks. It uses the same PDF worker and the same print path as File → Print
//! (`pdf::winprint`), only the UI is missing: open the file, print every page once with the
//! saved print options, wait for the end.
//!
//! Nothing here may wait for a click: errors (also a password protected file) end the run with
//! a message on the console and a non-zero exit code.

use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::pdf::service::{PdfService, Response};
use crate::pdf::{PdfError, PrintId, winprint};
use crate::print::{PrintSettings, devmode::Sides, layout::Side, print_sequence};
use crate::t;

/// What to print and where.
pub struct Job {
    pub files: Vec<PathBuf>,
    /// The printer; `None` = the default printer of the system.
    pub printer: Option<String>,
    /// Print into this file instead of to a printer (only for one file).
    pub output: Option<PathBuf>,
}

/// Prints the files one after another. `Ok` = the report (what was printed where), `Err` = the
/// message for the first file that failed (the files before it were printed).
pub fn run(job: &Job, cfg: &Config) -> Result<String, String> {
    if !cfg!(windows) {
        return Err(t!("cli.print.windows_only"));
    }
    let printer = match &job.printer {
        Some(p) if job.output.is_some() || winprint::list_printers().contains(p) => p.clone(),
        Some(p) => return Err(t!("cli.print.no_printer", printer = p)),
        None => winprint::default_printer().ok_or_else(|| t!("cli.print.no_default"))?,
    };
    let mut pdf = PdfService::start_engine(|| {}, Some(crate::cli::ENGINE_LIMIT));
    let mut report = Vec::new();
    for (n, file) in job.files.iter().enumerate() {
        let name = file.file_name().map_or_else(
            || file.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let settings = PrintSettings {
            printer: printer.clone(),
            devmode: Vec::new(),
            scaling: cfg.print_scaling,
            // Always one page per sheet.
            sheet: Default::default(),
            annotations: cfg.print_annotations,
            auto_rotate: cfg.print_auto_rotate,
            grey: false,
            ask_sides: false,
            job_name: name.clone(),
            output: job.output.clone(),
        };
        let pages = print_file(&mut pdf, file, settings, n as PrintId + 1)
            .map_err(|e| t!("cli.print.failed", file = name, error = e))?;
        report.push(t!(
            "cli.print.done",
            file = name,
            pages = pages,
            printer = printer
        ));
    }
    Ok(report.join("\n"))
}

/// The next answer of the worker (blocking); an error when the worker is gone.
fn next(pdf: &PdfService) -> Result<Response, PdfError> {
    pdf.recv()
        .ok_or_else(|| PdfError::Failed("the PDF worker stopped".into()))
}

/// Opens `file`, prints all its pages and returns their number.
fn print_file(
    pdf: &mut PdfService,
    file: &Path,
    settings: PrintSettings,
    id: PrintId,
) -> Result<usize, PdfError> {
    let doc = pdf.open(file.to_path_buf(), None);
    let pages = loop {
        match next(pdf)? {
            Response::Unavailable(e) => return Err(e),
            Response::Opened { doc: d, result, .. } if d == doc => {
                let info = result?;
                if !info.may_print {
                    pdf.close(doc);
                    return Err(PdfError::Failed(t!("cli.print.denied")));
                }
                break info.pages.len();
            }
            _ => {}
        }
    };
    // One copy is in the same order on one or both sides.
    let sequence = print_sequence(&(0..pages).collect::<Vec<_>>(), 1, true, Sides::One);
    let result = print_pages(pdf, doc, id, settings, &sequence);
    pdf.close(doc);
    result.map(|()| pages)
}

fn print_pages(
    pdf: &PdfService,
    doc: u64,
    id: PrintId,
    settings: PrintSettings,
    sequence: &[Option<usize>],
) -> Result<(), PdfError> {
    pdf.print_start(id, doc, settings);
    let mut sent = 0;
    loop {
        match next(pdf)? {
            Response::PrintStarted { id: i, result } if i == id => {
                if let Err(e) = result {
                    pdf.print_abort(id);
                    return Err(e);
                }
                send_next(pdf, id, sequence, sent);
            }
            Response::PrintedSide { id: i, result } if i == id => {
                if let Err(e) = result {
                    pdf.print_abort(id);
                    return Err(e);
                }
                sent += 1;
                send_next(pdf, id, sequence, sent);
            }
            Response::PrintFinished { id: i, result } if i == id => return result,
            _ => {}
        }
    }
}

/// The next page of the job, or the end after the last one.
fn send_next(pdf: &PdfService, id: PrintId, sequence: &[Option<usize>], sent: usize) {
    match sequence.get(sent) {
        Some(&page) => pdf.print_side(id, Side::single(page)),
        None => pdf.print_end(id),
    }
}
