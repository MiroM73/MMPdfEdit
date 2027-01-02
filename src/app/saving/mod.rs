//! Save, Save As and not losing changes (#14). The bytes of an edited document come from the
//! worker, the file is written by a thread of its own (`save.rs`), and closing a tab or the window
//! waits until every unsaved document is saved or given up. The question is in
//! `dialogs/unsaved.rs`.

mod closing;
mod copies;
mod marked;
mod summary;
use copies::{start_cleaning, start_splitting};
pub(in crate::app) use marked::MarkedCopy;
use marked::start_marking;
pub(in crate::app) use summary::SummaryRun;
use summary::start_summary;

use crate::app::comment_files::{CopyOutput, comment_file};
use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use crate::app::document::{lexical_key, path_key};
use crate::app::window_state::{TabKey, WinId};
use crate::app::*;
use crate::editing::{Phase, Saved};
use crate::ocr::OcrPage;
use crate::pdf::edit::{
    EditError, Flatten, OptimiseOptions, OptimiseProgress, Security, Snapshot, Splitter, Stamp,
    optimise, rewrite_flattened_with, sanitize,
};
use crate::pdf::fileinfo::size_text;
use crate::pdf::formdata::Format;
use crate::save::{self, Content, SaveError};
use crate::splitmerge::{self, Progress, SplitSpec};
use std::sync::atomic::{AtomicU64, Ordering};

/// One save on its way.
struct Job {
    doc: DocId,
    target: PathBuf,
    /// The tab goes to `target`, whatever is there now. Otherwise `target` is its own file and
    /// is replaced only if nothing else changed it.
    save_as: bool,
    stage: Stage,
    /// A new file is made from the document (a cleaned copy, extracted pages); the document stays
    /// as it is.
    derive: Option<Derive>,
}

/// What a copy is made of.
struct Derive {
    output: CopyOutput,
    /// The pages (as shown) that make the copy; `None`: all of them.
    keep: Option<Vec<usize>>,
    /// What the copy gets for passwords and permissions (#19).
    security: Security,
    /// The recognised pages whose text is added (#20).
    layers: Vec<(usize, OcrPage)>,
    /// What happens when the copy is written.
    after: AfterCopy,
    /// Several files instead of one (Split Document, #105); the job's target is their folder.
    split: Option<SplitRun>,
    /// The progress and the sizes of Optimise (#120).
    optimise: Option<Arc<OptimiseProgress>>,
    /// The copy is the document with the comments of a comparison (Compare Documents, #202).
    marked: Option<Arc<MarkedCopy>>,
    /// The copy is the comment summary as a PDF in memory that goes to the Print window (#136).
    summary: Option<Arc<SummaryRun>>,
}

/// What is done with a copy once it is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum AfterCopy {
    Nothing,
    /// The copy is opened in a tab (Duplicate Tab, #87).
    Open,
    /// The copy is attached to a new e-mail (Share → Send by E-mail, #118).
    Mail,
}

/// A split on its way.
#[derive(Clone)]
struct SplitRun {
    spec: SplitSpec,
    progress: Arc<Progress>,
}

/// Why a copy could not be made.
enum CopyFailure {
    Clean(EditError),
    Save(SaveError),
    /// The user did not want the signatures lost, or stopped a split.
    Cancelled,
    /// Optimise made a file that is not smaller: nothing was written.
    NotSmaller,
    /// A split that failed, after writing this many files.
    Split(usize, String),
    /// The form data of a document without form fields (#123).
    NoFields,
    /// The summary of a document without comments (#136).
    NoComments,
}

enum Stage {
    /// The bytes are asked for after the changes still to be sent.
    Ask,
    Asked,
    /// With the text boxes in the bytes (`None`: an unchanged file is copied).
    Writing(Receiver<Result<Stamp, SaveError>>, Option<Box<Saved>>),
    /// A copy is cleaned and written; the sender answers its question about signatures.
    Cleaning(Receiver<CopyEvent>, Sender<bool>),
}

/// What happens once nothing is unsaved.
#[derive(Clone)]
pub(in crate::app) enum Then {
    CloseTab(DocId),
    /// Several tabs (Close Other Tabs, Close Tabs to the Right, #92): the documents that have
    /// something to lose. `keep` (`DocTab::lexical`) is the tab to show again afterwards.
    CloseTabs {
        ids: Vec<DocId>,
        keep: Option<String>,
    },
    /// The program ends; every window is asked about.
    Exit,
    /// These windows close with their tabs, others go on (#130).
    CloseWindows(Vec<WinId>),
    /// An update was installed: start it and close the window.
    Restart(PathBuf),
}

/// A tab or the window waits to be closed.
pub(in crate::app) struct Closing {
    pub then: Then,
    /// The documents whose changes the user gave up.
    /// Each with what it had been asked for then (`DocEdit::requests`): what is changed later is not
    /// given up.
    pub discarded: HashMap<DocId, u64>,
    /// The document the question is about.
    pub asking: Option<DocId>,
    /// The question goes to the front again in the next frame: a window came there for it.
    front: bool,
    /// The tabs the windows to close showed: Cancel shows them again (`CloseWindows`).
    shown: Vec<TabKey>,
}

impl Closing {
    /// The user chose Don't Save, and nothing was changed since.
    pub fn given_up(&self, doc: &document::DocView) -> bool {
        self.discarded.get(&doc.id) == Some(&doc.edit.requests())
    }
}

/// Main windows that were asked to close together with input (#245).
struct HeldClose {
    ids: Vec<WinId>,
    /// `ui` ran since: what the input changed is known.
    drawn: bool,
    /// How many times `logic` ran without it.
    passes: u32,
}

#[derive(Default)]
pub(in crate::app) struct SaveState {
    jobs: Vec<Job>,
    pub closing: Option<Closing>,
    /// The next request to close the window is ours: let it through.
    allow_close: bool,
    /// Requests to close that wait until `ui` has handled the input that came with them (#245).
    held: Option<HeldClose>,
    /// This frame brings input that `ui` has not seen, or may do so (`note_input`).
    input_waits: bool,
    /// The comments an XFDF export wrote without their data, by the file it wrote (#135).
    data_left_out: HashMap<PathBuf, usize>,
}

impl SaveState {
    pub fn busy(&self, doc: DocId) -> bool {
        self.jobs.iter().any(|j| j.doc == doc)
    }

    /// Something is being saved or copied.
    pub fn active(&self) -> bool {
        !self.jobs.is_empty()
    }
}

fn failure(error: &SaveError) -> String {
    // The kind only: the text of an I/O error names the file.
    crate::diag::warn(
        "save",
        match error {
            SaveError::Changed => "failed: the file was changed by another program".to_owned(),
            SaveError::ReadOnly => "failed: the file is read-only".to_owned(),
            SaveError::TextReadable => "failed: text would not be encrypted".to_owned(),
            SaveError::Io(e) => format!("failed: {}", crate::diag::io_kind(e)),
            SaveError::Stranded { error, .. } => {
                format!(
                    "failed, the new version stays in a temporary file: {}",
                    crate::diag::io_kind(error)
                )
            }
        },
    );
    match error {
        SaveError::Changed => t!("save.error.changed"),
        SaveError::ReadOnly => t!("save.error.read_only"),
        SaveError::TextReadable => t!("edit.error.text_readable"),
        SaveError::Io(e) => t!("save.error.io", error = e),
        SaveError::Stranded { temporary, error } => t!(
            "save.error.stranded",
            error = error,
            path = temporary.display()
        ),
    }
}

/// What the thread that makes a copy tells.
enum CopyEvent {
    /// The copy is ready but the file had signatures that it cannot keep: the thread waits for the
    /// answer (write it or not).
    Signed(usize),
    /// A split would replace this many files: the thread waits for the answer.
    Exists(usize),
    /// An XFDF export had to write this many comments without the data of their stamp, picture or
    /// file (#135); it comes before `Done`.
    DataLeftOut(usize),
    /// How many pages kept their own text instead of getting a recognised one (#20).
    Done(Result<usize, CopyFailure>),
}

/// Writes on a thread of its own: a large file or a share that stopped answering takes long.
fn start_writing(
    ctx: &egui::Context,
    target: PathBuf,
    content: Content,
    expected: Option<Stamp>,
) -> Receiver<Result<Stamp, SaveError>> {
    let (tx, rx) = channel();
    let repaint = ctx.clone();
    let failed = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("pdf-save".into())
        .spawn(move || {
            let _ = tx.send(save::write(&target, &content, expected));
            repaint.request_repaint();
        });
    if let Err(e) = spawned {
        let _ = failed.send(Err(SaveError::Io(e)));
        ctx.request_repaint();
    }
    rx
}

/// The name the dialog gave, with `extension` when it has none.
fn completed(mut target: PathBuf, extension: Option<&str>) -> PathBuf {
    if let Some(extension) = extension.filter(|_| target.extension().is_none()) {
        target.set_extension(extension);
    }
    target
}

impl App {
    pub(in crate::app) fn tab_of(&self, id: DocId) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| t.doc.as_ref().is_some_and(|d| d.id == id))
    }

    /// Whether closing the tab with the document `id` would lose something.
    pub(in crate::app) fn would_lose(&self, id: DocId) -> bool {
        self.working_on(id)
            || self
                .tabs
                .iter()
                .filter_map(|t| t.doc.as_ref())
                .any(|d| d.id == id && d.edit.unsaved())
    }

    /// A save of the document that ends when the sender says so.
    #[cfg(test)]
    pub(in crate::app) fn pretend_saving(
        &mut self,
        doc: DocId,
    ) -> Sender<Result<Stamp, SaveError>> {
        let (tx, rx) = channel();
        self.saving.jobs.push(Job {
            doc,
            target: PathBuf::from("/saved"),
            save_as: false,
            stage: Stage::Writing(rx, None),
            derive: None,
        });
        tx
    }

    /// The file of the document is being written, or moved: its tab has to wait for the end, or
    /// Recent Files would keep the old path.
    fn working_on(&self, id: DocId) -> bool {
        let moving = |t: &DocTab| t.relocating && t.doc.as_ref().is_some_and(|d| d.id == id);
        self.saving.busy(id) || self.tabs.iter().any(moving)
    }

    /// File → Save: writes the changes into the file of the document.
    pub(in crate::app) fn save(&mut self, id: DocId) {
        let Some(index) = self.tab_of(id) else {
            return;
        };
        if self.tabs[index].signed.is_some() {
            return;
        }
        let target = self.tabs[index].path.clone();
        let Some(doc) = self.tabs[index].doc.as_mut() else {
            return;
        };
        doc.edit.finish_all();
        if doc.edit.unsaved() && !self.saving.busy(id) {
            self.saving.jobs.push(Job {
                doc: id,
                target,
                save_as: false,
                stage: Stage::Ask,
                derive: None,
            });
        }
    }

    /// File → Save As: the document goes to a new file and the tab with it.
    pub(in crate::app) fn save_as(&mut self, ctx: &egui::Context) {
        self.finish_typing();
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(doc) = tab.doc.as_ref() else {
            return;
        };
        let (id, phase) = (doc.id, doc.edit.phase);
        if phase == Phase::Preparing || self.saving.busy(id) {
            self.info(t!("save.busy"));
            return;
        }
        let source = tab.path.clone();
        // A recovered document is read from the copy made for it.
        let read = tab.read_from.clone().unwrap_or_else(|| source.clone());
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("dialog.save_pdf"))
            .add_filter(t!("filter.pdf"), &["pdf"]);
        if let Some(dir) = source.parent() {
            dialog = dialog.set_directory(dir);
        }
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        // The path of a signed version is a name for a copy already (#173).
        let name = if tab.signed.is_some() {
            stem.into_owned()
        } else {
            t!("dialog.copy_name", name = stem)
        };
        dialog = dialog.set_file_name(format!("{name}.pdf"));
        let Some(target) = self.save_target(dialog) else {
            return;
        };
        if self.open_elsewhere(&target) {
            self.info(t!("save.error.open"));
            return;
        }
        let stage = if phase == Phase::Ready {
            Stage::Ask
        } else if self.is_active_file(&target) {
            // The unchanged file onto itself: there is nothing to do.
            self.info(t!("edit.saved", path = target.display()));
            return;
        } else {
            let content = Content::CopyOf(read);
            Stage::Writing(start_writing(ctx, target.clone(), content, None), None)
        };
        self.saving.jobs.push(Job {
            doc: id,
            target,
            save_as: true,
            stage,
            derive: None,
        });
    }

    pub(in crate::app) fn is_tab_file(&self, index: usize, path: &Path) -> bool {
        let Some(tab) = self.tabs.get(index) else {
            return false;
        };
        // `path` comes from the file dialog, which has just read its folder.
        tab.matches(&lexical_key(path)) || (path.exists() && tab.matches(&path_key(path)))
    }

    /// Whether `path` is the file of the active tab.
    pub(in crate::app) fn is_active_file(&self, path: &Path) -> bool {
        self.active().is_some_and(|i| self.is_tab_file(i, path))
    }

    /// Asks where to write a file: every "save as" dialog of the program is shown here. `None`:
    /// cancelled, or it would have replaced the file a signed version was cut from (#173), which
    /// is told. (The tab of that file itself may save it.)
    pub(in crate::app) fn save_target(&mut self, dialog: rfd::FileDialog) -> Option<PathBuf> {
        self.save_target_as(dialog, None)
    }

    /// [`Self::save_target`]; a name without an extension gets `extension`, before it is checked.
    pub(in crate::app) fn save_target_as(
        &mut self,
        dialog: rfd::FileDialog,
        extension: Option<&str>,
    ) -> Option<PathBuf> {
        let target = completed(crate::modal::save_file(dialog)?, extension);
        let original = self
            .tabs
            .iter()
            .any(|t| signed_tab::is_original(t, &target));
        if original && !self.is_active_file(&target) {
            self.info(t!("signed.over_original"));
            return None;
        }
        Some(target)
    }

    /// The keys of the files that are never written over: those of the tabs and the originals of
    /// signed versions. For a thread that works out its targets itself.
    pub(in crate::app) fn kept_files(&self) -> Vec<String> {
        let own = self.tabs.iter().filter(|t| t.signed.is_none());
        let own = own.flat_map(|t| t.canonical.iter().chain([&t.lexical]).cloned());
        let signed = self.tabs.iter().filter_map(|t| t.signed.as_ref());
        own.chain(signed.flat_map(signed_tab::SignedVersion::original_keys))
            .collect()
    }

    /// Another tab shows `path`, or another document is being saved there.
    pub(in crate::app) fn open_elsewhere(&self, path: &Path) -> bool {
        let key = lexical_key(path);
        let active = self.active();
        (0..self.tabs.len()).any(|i| Some(i) != active && self.is_tab_file(i, path))
            || self
                .saving
                .jobs
                .iter()
                .any(|j| lexical_key(&j.target) == key)
    }

    /// Asks for the bytes of the documents to save. Called after the changes were sent; a
    /// document whose changes still wait for a font is asked later.
    pub(in crate::app) fn ask_snapshots(&mut self) {
        for job in &mut self.saving.jobs {
            let held = self
                .tabs
                .iter()
                .filter_map(|t| t.doc.as_ref())
                .any(|d| d.id == job.doc && d.edit.has_outbox())
                || self.recovery.asking(job.doc)
                || self.page_copy.asking(job.doc);
            if matches!(job.stage, Stage::Ask) && !held {
                self.pdf.snapshot(job.doc);
                job.stage = Stage::Asked;
            }
        }
        self.ask_page_copy();
    }

    /// A change was refused: a file without it must not be reported as saved, and nothing is
    /// closed.
    pub(in crate::app) fn change_refused(&mut self, id: DocId) {
        self.saving
            .jobs
            .retain(|j| j.doc != id || matches!(j.stage, Stage::Writing(..)));
        self.cancel_closing();
    }

    /// The bytes to save arrived: write them.
    pub(in crate::app) fn snapshot_received(
        &mut self,
        ctx: &egui::Context,
        id: DocId,
        result: Result<Snapshot, EditError>,
    ) {
        if self.recovery_snapshot(ctx, id, &result) || self.page_copy_snapshot(ctx, id, &result) {
            return;
        }
        let asked = |j: &Job| j.doc == id && matches!(j.stage, Stage::Asked);
        let Some(at) = self.saving.jobs.iter().position(asked) else {
            return;
        };
        let doc = self.tab_of(id).and_then(|i| self.tabs[i].doc.as_ref());
        let (Ok(snapshot), Some(doc)) = (result, doc) else {
            self.saving.jobs.remove(at);
            self.cancel_closing();
            self.info(t!("save.error.snapshot"));
            return;
        };
        // The worker answers in order, so these are the boxes in the bytes.
        let boxes = doc.edit.current();
        let stamp = doc.edit.stamp;
        let revision = doc.edit.revision;
        // What a form with /NeedAppearances is drawn again with when it is flattened (#198).
        let form_font = self.saving.jobs[at]
            .derive
            .as_ref()
            .is_some_and(|d| matches!(d.output, CopyOutput::Pdf { flatten } if flatten.form))
            .then(|| (self.typing.list().to_vec(), self.cfg.type_font.clone()));
        // What the summary of the comments is set in (#136).
        let summary_font = self.saving.jobs[at]
            .derive
            .as_ref()
            .is_some_and(|d| d.summary.is_some())
            .then(|| (self.typing.list().to_vec(), self.cfg.type_font.clone()));
        let engine = self.pdf.engine();
        let open = self.kept_files();
        let job = &mut self.saving.jobs[at];
        if let Some(derive) = &job.derive {
            if let (Some(run), Some(font)) = (&derive.summary, summary_font) {
                let (rx, answer) = start_summary(ctx, snapshot, run.clone(), engine, font);
                job.stage = Stage::Cleaning(rx, answer);
                return;
            }
            if let Some(marked) = &derive.marked {
                // The comments are positions in the revision that was compared.
                if marked.revision != revision {
                    self.saving.jobs.remove(at);
                    self.info(t!("compare.marked_stale"));
                    return;
                }
                let (rx, answer) = start_marking(ctx, job.target.clone(), snapshot, marked.clone());
                job.stage = Stage::Cleaning(rx, answer);
                return;
            }
            if let Some(run) = &derive.split {
                let (rx, answer) = start_splitting(ctx, snapshot, run.clone(), open);
                job.stage = Stage::Cleaning(rx, answer);
                return;
            }
            let (rx, answer) = start_cleaning(
                ctx,
                job.target.clone(),
                snapshot,
                derive.keep.clone(),
                derive.security.clone(),
                derive.layers.clone(),
                derive.output,
                derive.optimise.clone(),
                form_font,
            );
            job.stage = Stage::Cleaning(rx, answer);
            return;
        }
        let expected = (!job.save_as).then_some(stamp);
        let content = Content::Edited(snapshot);
        let rx = start_writing(ctx, job.target.clone(), content, expected);
        job.stage = Stage::Writing(rx, Some(Box::new(boxes)));
    }

    /// Takes the answers of the writing threads.
    pub(in crate::app) fn poll_saves(&mut self) {
        self.poll_copies();
        let mut done = Vec::new();
        let mut at = 0;
        while at < self.saving.jobs.len() {
            let result = match &self.saving.jobs[at].stage {
                Stage::Writing(rx, _) => match rx.try_recv() {
                    Ok(result) => Some(result),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => Some(Err(SaveError::Io(
                        std::io::Error::other("internal error while writing"),
                    ))),
                },
                _ => None,
            };
            match result {
                Some(result) => done.push((self.saving.jobs.remove(at), result)),
                None => at += 1,
            }
        }
        for (job, result) in done {
            match result {
                Ok(stamp) => self.saved(job, stamp),
                Err(error) => {
                    self.cancel_closing();
                    self.info(failure(&error));
                }
            }
        }
    }

    fn saved(&mut self, job: Job, stamp: Stamp) {
        self.info(t!("edit.saved", path = job.target.display()));
        let Some(index) = self.tab_of(job.doc) else {
            return;
        };
        // A signed version stays what it is; the copy is a file like any other (#173).
        if self.tabs[index].signed.is_some() {
            return;
        }
        let tab = &mut self.tabs[index];
        if let (Stage::Writing(_, Some(boxes)), Some(doc)) = (job.stage, tab.doc.as_mut()) {
            doc.edit.mark_saved(*boxes, stamp);
        }
        if let Some(doc) = tab.doc.as_mut() {
            // Read from the other file again when it is needed.
            doc.pane.comments = crate::panes::CommentList::Unknown;
            // A saved mark looks as if something had been removed (#108).
            let marks = doc.edit.redactions().count();
            if marks > 0 {
                let text = t!("redact.saved", path = job.target.display(), count = marks);
                self.status_info = Some((text, Instant::now()));
            }
        }
        self.pdf.moved(job.doc, job.target.clone(), stamp);
        // The file written is the base and the changes: the copy made for a recovered document is
        // not read any more.
        tab.read_from = None;
        Self::forget_restored(tab.restored.take());
        if !job.save_as {
            return;
        }
        let key = lexical_key(&job.target);
        // The folder has just answered, so the file system may be asked here (#57).
        tab.canonical = Some(path_key(&job.target));
        tab.lexical = key.clone();
        tab.path = job.target;
        let path = tab.path.to_string_lossy().into_owned();
        self.cfg
            .recent_files
            .retain(|p| lexical_key(Path::new(p)) != key);
        self.cfg.push_recent(&path);
        self.cfg_dirty = true;
        self.session_structure_changed = true;
        self.win.scroll_to_active_tab = true;
    }
}

#[cfg(test)]
mod name_tests {
    use super::*;

    #[test]
    fn a_name_is_completed_before_it_is_checked() {
        let of = |name: &str, extension| completed(PathBuf::from(name), extension);
        assert_eq!(
            of("a/contract", Some("pdf")),
            PathBuf::from("a/contract.pdf")
        );
        assert_eq!(
            of("a/contract.PDF", Some("pdf")),
            PathBuf::from("a/contract.PDF")
        );
        assert_eq!(of("a/contract", None), PathBuf::from("a/contract"));
    }
}
