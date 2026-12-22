//! Comment -> Print Summary... (#136): the comments of the active document with its unsaved
//! changes are laid out as a PDF in memory (`summary_pdf.rs`) on a thread of its own, the engine
//! opens that file under an id of its own, and the Print window is shown for it. The file is not
//! written anywhere and belongs to the program from then on (`App::print_summary`): the tab it
//! came from may be closed or changed meanwhile.

use std::sync::Mutex;

use super::*;
use crate::app::comment_files::summary_labels;
use crate::pdf::edit::comments_of;
use crate::pdf::inmemory::{Engine, InMemory};
use crate::pdf::protocol::CancelToken;
use crate::pdf::xfdf;
use crate::summary_pdf::{self, Words};

/// What a summary print is made of; it is the `Derive::summary` of its job.
pub(in crate::app) struct SummaryRun {
    /// The name of the document, shown under the title of the summary.
    name: String,
    /// The file the thread has made and the engine has open; taken by the UI when the job is done.
    /// When the job is dropped before (the program ends), dropping the file closes it.
    made: Mutex<Option<InMemory>>,
}

impl SummaryRun {
    pub(in crate::app) fn new(name: String) -> Self {
        Self {
            name,
            made: Mutex::new(None),
        }
    }

    /// The made file with the name of the document it was made for.
    pub(in crate::app) fn take(&self) -> Option<(InMemory, String)> {
        let file = self.made.lock().ok()?.take()?;
        Some((file, self.name.clone()))
    }
}

/// Makes the file of `snapshot`. `font` is the list of the installed fonts and the font wanted;
/// without any usable one the font that comes with the program is used.
pub(super) fn start_summary(
    ctx: &egui::Context,
    snapshot: Snapshot,
    run: Arc<SummaryRun>,
    engine: Engine,
    font: (Vec<crate::fonts::FontEntry>, String),
) -> (Receiver<CopyEvent>, Sender<bool>) {
    let (tx, rx) = channel();
    // Nothing is asked: the answers of the other copies have no use here.
    let (answer, _asked) = channel();
    let repaint = ctx.clone();
    let failed = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("pdf-summary".into())
        .spawn(move || {
            let made = || {
                let bytes = snapshot.bytes().map_err(CopyFailure::Clean)?;
                let password = snapshot.password.as_ref().map(|s| s.0.as_str());
                let items = comments_of(&bytes, password).map_err(CopyFailure::Clean)?;
                drop(bytes);
                let entries = xfdf::entries(&items);
                if entries.is_empty() {
                    return Err(CopyFailure::NoComments);
                }
                let font = crate::fonts::load_wanted(&font.0, &font.1)
                    .or_else(summary_pdf::fallback_font)
                    .ok_or(CopyFailure::Clean(EditError::Font(
                        crate::pdf::appearance::FontError::Unreadable,
                    )))?;
                let labels = summary_labels();
                let words = Words {
                    labels: &labels,
                    document: &run.name,
                    footer: |page, pages| t!("summary.footer", page = page, pages = pages),
                };
                let file = summary_pdf::from_entries(&entries, &words, &font)
                    .map_err(|e| CopyFailure::Clean(EditError::Write(e)))?;
                let opened = engine
                    .open(Arc::new(file.bytes), None, &CancelToken::default())
                    .map_err(|e| CopyFailure::Clean(EditError::Write(e.to_string())))?;
                if opened.pages != file.pages {
                    return Err(CopyFailure::Clean(EditError::Write(
                        "the summary has another number of pages than it was made with".into(),
                    )));
                }
                if let Ok(mut slot) = run.made.lock() {
                    *slot = Some(opened);
                }
                Ok(0)
            };
            let _ = tx.send(CopyEvent::Done(made()));
            repaint.request_repaint();
        });
    if let Err(e) = spawned {
        let _ = failed.send(CopyEvent::Done(Err(CopyFailure::Save(SaveError::Io(e)))));
        ctx.request_repaint();
    }
    (rx, answer)
}

impl App {
    /// Comment -> Print Summary...: starts making the file; the Print window opens when it is
    /// ready (`summary_made`).
    pub(in crate::app) fn print_comment_summary(&mut self) {
        if self.print_job.is_some() {
            self.info(t!("print.busy"));
            return;
        }
        let Some((id, _)) = self.copy_source() else {
            return;
        };
        let name = self.tabs.get(self.active).map(|t| t.name());
        if let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) {
            doc.edit.finish_all();
        }
        self.saving.jobs.push(Job {
            doc: id,
            target: PathBuf::new(),
            save_as: false,
            stage: Stage::Ask,
            derive: Some(Derive {
                output: CopyOutput::Summary,
                keep: None,
                security: Security::Keep,
                layers: Vec::new(),
                after: AfterCopy::Nothing,
                split: None,
                optimise: None,
                marked: None,
                summary: Some(Arc::new(SummaryRun::new(name.unwrap_or_default()))),
            }),
        });
        self.info(t!("copy.working"));
    }

    /// The answer of the thread of a summary: the Print window for the file, or what went wrong.
    pub(super) fn summary_made(&mut self, run: &SummaryRun, result: Result<usize, CopyFailure>) {
        match result {
            Ok(_) => match run.take() {
                Some((file, name)) => {
                    // "Making the copy…" is over.
                    self.status_info = None;
                    self.open_summary_print(file, name);
                }
                None => self.info(t!("print.error", error = "internal error")),
            },
            Err(CopyFailure::NoComments) => self.info(t!("comments.none")),
            Err(CopyFailure::Clean(error)) => {
                self.info(t!("copy.error", error = format!("{error:?}")));
            }
            Err(CopyFailure::Save(error)) => {
                self.info(t!("copy.error", error = format!("{error:?}")));
            }
            Err(_) => {}
        }
    }
}
