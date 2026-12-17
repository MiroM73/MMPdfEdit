//! Save, Save As and not losing changes (#14). The bytes of an edited document come from the
//! worker, the file is written by a thread of its own (`save.rs`), and closing a tab or the window
//! waits until every unsaved document is saved or given up. The question is in
//! `dialogs/unsaved.rs`.

use crate::app::comment_files::{CopyOutput, comment_file};
use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use crate::app::document::{lexical_key, path_key};
use crate::app::*;
use crate::editing::{Phase, Saved};
use crate::ocr::OcrPage;
use crate::pdf::edit::{EditError, Security, Snapshot, Splitter, Stamp, rewrite};
use crate::save::{self, Content, SaveError};
use crate::splitmerge::{self, Progress, SplitSpec};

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
    /// A split that failed, after writing this many files.
    Split(usize, String),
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
    CloseWindow,
    /// An update was installed: start it and close the window.
    Restart(PathBuf),
}

/// A tab or the window waits to be closed.
pub(in crate::app) struct Closing {
    pub then: Then,
    /// The documents whose changes the user gave up.
    pub discarded: HashSet<DocId>,
    /// The document the question is about.
    pub asking: Option<DocId>,
}

#[derive(Default)]
pub(in crate::app) struct SaveState {
    jobs: Vec<Job>,
    pub closing: Option<Closing>,
    /// The next request to close the window is ours: let it through.
    allow_close: bool,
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
    match error {
        SaveError::Changed => t!("save.error.changed"),
        SaveError::ReadOnly => t!("save.error.read_only"),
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
    /// How many pages kept their own text instead of getting a recognised one (#20).
    Done(Result<usize, CopyFailure>),
}

/// Reads the document again, writes it without what is not reachable from its pages and puts it
/// into `target` (`pdf/edit/clean.rs`), on a thread of its own. The signatures of the file are
/// invalidated by a rewrite: when there are any, the thread asks (`CopyEvent::Signed`) before it
/// writes anything.
fn start_cleaning(
    ctx: &egui::Context,
    target: PathBuf,
    snapshot: Snapshot,
    keep: Option<Vec<usize>>,
    security: Security,
    layers: Vec<(usize, OcrPage)>,
    output: CopyOutput,
) -> (Receiver<CopyEvent>, Sender<bool>) {
    let (tx, rx) = channel();
    let (answer, asked) = channel();
    let repaint = ctx.clone();
    let failed = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("pdf-clean".into())
        .spawn(move || {
            let made = || {
                let password = snapshot.password.as_ref().map(|s| s.0.as_str());
                let mut bytes;
                if let Some((path, stamp)) = &snapshot.file {
                    if crate::pdf::edit::file_stamp(path) != *stamp {
                        return Err(CopyFailure::Clean(EditError::Changed));
                    }
                    bytes = std::fs::read(path).map_err(|e| CopyFailure::Save(SaveError::Io(e)))?;
                } else {
                    bytes = Vec::with_capacity(snapshot.base.len() + snapshot.tail.len());
                    bytes.extend_from_slice(&snapshot.base);
                    bytes.extend_from_slice(&snapshot.tail);
                }
                let CopyOutput::Pdf { flatten } = output else {
                    let data = comment_file(&bytes, password, output, &target)
                        .map_err(CopyFailure::Clean)?;
                    return save::write(&target, &Content::Bytes(data), None)
                        .map(|_| 0)
                        .map_err(CopyFailure::Save);
                };
                let cleaned = rewrite(
                    &bytes,
                    password,
                    keep.as_deref(),
                    &security,
                    &layers,
                    flatten,
                )
                .map_err(CopyFailure::Clean)?;
                let skipped = cleaned.ocr_skipped;
                drop(bytes);
                if cleaned.signatures > 0 {
                    let _ = tx.send(CopyEvent::Signed(cleaned.signatures));
                    repaint.request_repaint();
                    if !asked.recv().unwrap_or(false) {
                        return Err(CopyFailure::Cancelled);
                    }
                }
                save::write(&target, &Content::Bytes(cleaned.bytes), None)
                    .map(|_| skipped)
                    .map_err(CopyFailure::Save)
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

/// Splits on a thread of its own. It asks before signatures are lost and before files are
/// replaced; a file open in a tab (`open`, their `lexical_key`s) is never replaced.
fn start_splitting(
    ctx: &egui::Context,
    snapshot: Snapshot,
    run: SplitRun,
    open: Vec<String>,
) -> (Receiver<CopyEvent>, Sender<bool>) {
    let (tx, rx) = channel();
    let (answer, asked) = channel();
    let repaint = ctx.clone();
    let failed = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("pdf-split".into())
        .spawn(move || {
            let ask = |event| {
                let _ = tx.send(event);
                repaint.request_repaint();
                asked.recv().unwrap_or(false)
            };
            let made = || {
                let refuse = |text: String| CopyFailure::Split(0, text);
                let bytes = snapshot.bytes().map_err(CopyFailure::Clean)?;
                let password = snapshot.password.as_ref().map(|s| s.0.as_str());
                let splitter = Splitter::open(&bytes, password).map_err(CopyFailure::Clean)?;
                drop(bytes);
                let targets = splitmerge::targets(&splitter, &run.spec)
                    .map_err(|e| refuse(splitmerge::plan_message(&e)))?;
                if targets.iter().any(|t| open.contains(&lexical_key(&t.path))) {
                    return Err(refuse(t!("save.error.open")));
                }
                let signatures = splitter.signatures();
                if signatures > 0 && !ask(CopyEvent::Signed(signatures)) {
                    return Err(CopyFailure::Cancelled);
                }
                let existing = targets.iter().filter(|t| t.path.exists()).count();
                if existing > 0 && !ask(CopyEvent::Exists(existing)) {
                    return Err(CopyFailure::Cancelled);
                }
                splitmerge::write_parts(&splitter, &targets, &run.progress, &|| {
                    repaint.request_repaint()
                })
                .map_err(|(written, e)| CopyFailure::Split(written, splitmerge::split_message(&e)))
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

impl App {
    pub(in crate::app) fn tab_of(&self, id: DocId) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| t.doc.as_ref().is_some_and(|d| d.id == id))
    }

    /// Whether closing the tab with the document `id` would lose something.
    pub(in crate::app) fn would_lose(&self, id: DocId) -> bool {
        self.saving.busy(id)
            || self
                .tabs
                .iter()
                .filter_map(|t| t.doc.as_ref())
                .any(|d| d.id == id && d.edit.unsaved())
    }

    /// File → Save: writes the changes into the file of the document.
    pub(in crate::app) fn save(&mut self, id: DocId) {
        let Some(index) = self.tab_of(id) else {
            return;
        };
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
        let Some(tab) = self.tabs.get(self.active) else {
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
        dialog = dialog.set_file_name(format!("{}.pdf", t!("dialog.copy_name", name = stem)));
        let Some(target) = crate::modal::save_file(dialog) else {
            return;
        };
        if self.open_elsewhere(&target) {
            self.info(t!("save.error.open"));
            return;
        }
        let stage = if phase == Phase::Ready {
            Stage::Ask
        } else if self.is_tab_file(self.active, &target) {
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

    fn is_tab_file(&self, index: usize, path: &Path) -> bool {
        let Some(tab) = self.tabs.get(index) else {
            return false;
        };
        // `path` comes from the file dialog, which has just read its folder.
        tab.matches(&lexical_key(path)) || (path.exists() && tab.matches(&path_key(path)))
    }

    /// Another tab shows `path`, or another document is being saved there.
    pub(in crate::app) fn open_elsewhere(&self, path: &Path) -> bool {
        let key = lexical_key(path);
        (0..self.tabs.len()).any(|i| i != self.active && self.is_tab_file(i, path))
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
        let job = &mut self.saving.jobs[at];
        if let Some(derive) = &job.derive {
            if let Some(run) = &derive.split {
                let open = self.tabs.iter().map(|t| t.lexical.clone()).collect();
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

    /// Takes the answers of the threads that make cleaned copies and extracted pages.
    fn poll_copies(&mut self) {
        let mut done = Vec::new();
        let mut asks = Vec::new();
        let mut at = 0;
        while at < self.saving.jobs.len() {
            let event = match &self.saving.jobs[at].stage {
                Stage::Cleaning(rx, _) => match rx.try_recv() {
                    Ok(event) => Some(event),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        Some(CopyEvent::Done(Err(CopyFailure::Save(SaveError::Io(
                            std::io::Error::other("internal error while writing"),
                        )))))
                    }
                },
                _ => None,
            };
            match event {
                Some(CopyEvent::Done(result)) => {
                    done.push((self.saving.jobs.remove(at), result));
                }
                Some(CopyEvent::Signed(count)) => {
                    let text = t!("copy.signed.text", count = count);
                    asks.push((at, "copy.signed.title", text));
                    at += 1;
                }
                Some(CopyEvent::Exists(count)) => {
                    let text = t!("split.exists.text", count = count);
                    asks.push((at, "split.exists.title", text));
                    at += 1;
                }
                None => at += 1,
            }
        }
        for (at, title, text) in asks {
            // A question of its own window: the copy is ready and waits for it.
            let go = crate::modal::message(
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Warning)
                    .set_title(t!(title))
                    .set_description(text)
                    .set_buttons(rfd::MessageButtons::YesNo),
            ) == rfd::MessageDialogResult::Yes;
            if let Stage::Cleaning(_, answer) = &self.saving.jobs[at].stage {
                let _ = answer.send(go);
            }
        }
        for (job, result) in done {
            // The password of the owner was wrong: the window of #19 asks again.
            if let Err(CopyFailure::Clean(
                error @ (EditError::OwnerPassword | EditError::OwnerRequired),
            )) = &result
            {
                self.security_failed(error);
                continue;
            }
            let after = job
                .derive
                .as_ref()
                .filter(|_| result.is_ok())
                .map_or(AfterCopy::Nothing, |d| d.after);
            let split = job.derive.as_ref().is_some_and(|d| d.split.is_some());
            let message = match result {
                Ok(written) if split => {
                    t!("split.done", count = written, path = job.target.display())
                }
                Err(CopyFailure::Split(written, error)) => {
                    t!("split.failed", error = error, count = written)
                }
                Ok(0) => t!("copy.done", path = job.target.display()),
                Ok(skipped) => t!(
                    "copy.done_skipped",
                    path = job.target.display(),
                    count = skipped
                ),
                Err(CopyFailure::Cancelled) => t!("copy.cancelled"),
                Err(CopyFailure::Clean(EditError::Damaged)) => t!("copy.error.damaged"),
                Err(CopyFailure::Clean(EditError::Changed)) => t!("save.error.changed"),
                Err(CopyFailure::Clean(error)) => t!("copy.error", error = format!("{error:?}")),
                Err(CopyFailure::Save(error)) => failure(&error),
            };
            match after {
                AfterCopy::Nothing => self.info(message),
                AfterCopy::Open => {
                    self.info(message);
                    self.open_file_at(job.target, true, None);
                }
                // The message names a temporary file: the mail window is what the user wants.
                AfterCopy::Mail => self.mail_file(job.target),
            }
        }
    }

    /// File → Save a Cleaned Copy…: the whole document again as a new file, without what was
    /// deleted or replaced (#60).
    pub(in crate::app) fn save_cleaned_copy(&mut self) {
        self.start_copy_of(
            None,
            Security::Keep,
            "dialog.clean_copy",
            "dialog.clean_name",
        );
    }

    /// Organize → Extract Pages…: the picked pages (else the page in view) as a file of their own.
    pub(in crate::app) fn extract_pages(&mut self) {
        let pages = self.page_targets();
        if !pages.is_empty() {
            self.start_copy_of(
                Some(pages),
                Security::Keep,
                "dialog.extract",
                "dialog.extract_name",
            );
        }
    }

    /// Asks where the copy goes and starts it; the document and its tab stay as they are.
    pub(in crate::app) fn start_copy_of(
        &mut self,
        keep: Option<Vec<usize>>,
        security: Security,
        title: &str,
        name: &str,
    ) -> bool {
        let pdf = CopyOutput::Pdf { flatten: false };
        self.start_copy_with(keep, security, Vec::new(), title, name, pdf)
    }

    /// [`start_copy_of`](Self::start_copy_of) that also writes the recognised text of pages (#20).
    pub(in crate::app) fn start_copy_with(
        &mut self,
        keep: Option<Vec<usize>>,
        security: Security,
        layers: Vec<(usize, OcrPage)>,
        title: &str,
        name: &str,
        output: CopyOutput,
    ) -> bool {
        self.start_copy_full(
            keep,
            security,
            layers,
            title,
            name,
            AfterCopy::Nothing,
            output,
        )
    }

    /// Tab menu → Duplicate: a copy of the document with its changes, opened as a tab.
    pub(in crate::app) fn duplicate_active(&mut self) {
        self.start_copy_full(
            None,
            Security::Keep,
            Vec::new(),
            "dialog.duplicate",
            "dialog.copy_name",
            AfterCopy::Open,
            CopyOutput::Pdf { flatten: false },
        );
    }

    #[expect(clippy::too_many_arguments)]
    fn start_copy_full(
        &mut self,
        keep: Option<Vec<usize>>,
        security: Security,
        layers: Vec<(usize, OcrPage)>,
        title: &str,
        name: &str,
        after: AfterCopy,
        output: CopyOutput,
    ) -> bool {
        let Some((id, source)) = self.copy_source() else {
            return false;
        };
        let mut dialog = rfd::FileDialog::new().set_title(t!(title));
        dialog = match output {
            CopyOutput::Pdf { .. } => dialog.add_filter(t!("filter.pdf"), &["pdf"]),
            CopyOutput::Xfdf => dialog.add_filter(t!("filter.xfdf"), &["xfdf"]),
            CopyOutput::Summary => dialog
                .add_filter(t!("filter.text"), &["txt"])
                .add_filter(t!("filter.html"), &["html"]),
        };
        if let Some(dir) = source.parent() {
            dialog = dialog.set_directory(dir);
        }
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let extension = match output {
            CopyOutput::Pdf { .. } => "pdf",
            CopyOutput::Xfdf => "xfdf",
            CopyOutput::Summary => "txt",
        };
        dialog = dialog.set_file_name(format!("{}.{extension}", t!(name, name = stem)));
        let Some(target) = crate::modal::save_file(dialog) else {
            return false;
        };
        // Not over a document that is open (its own file included).
        if self.open_elsewhere(&target) || self.is_tab_file(self.active, &target) {
            self.info(t!("save.error.open"));
            return false;
        }
        let derive = Derive {
            output,
            keep,
            security,
            layers,
            after,
            split: None,
        };
        self.queue_copy(id, target, derive);
        true
    }

    /// The active document and its file, when a copy can be started now (told in the status bar
    /// otherwise).
    fn copy_source(&mut self) -> Option<(DocId, PathBuf)> {
        self.finish_typing();
        let tab = self.tabs.get(self.active)?;
        let doc = tab.doc.as_ref()?;
        let (id, phase) = (doc.id, doc.edit.phase);
        if phase == Phase::Preparing || self.saving.busy(id) {
            self.info(t!("save.busy"));
            return None;
        }
        Some((id, tab.path.clone()))
    }

    fn queue_copy(&mut self, id: DocId, target: PathBuf, derive: Derive) {
        if let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) {
            doc.edit.finish_all();
        }
        self.saving.jobs.push(Job {
            doc: id,
            target,
            save_as: false,
            stage: Stage::Ask,
            derive: Some(derive),
        });
        self.info(t!("copy.working"));
    }

    /// Share → Send by E-mail with the unsaved changes: the active document with its changes is
    /// written to `target` (a temporary file, no question asked); the mail is started when it is
    /// written.
    pub(in crate::app) fn start_mail_copy(&mut self, target: PathBuf) -> bool {
        let Some((id, _)) = self.copy_source() else {
            return false;
        };
        let derive = Derive {
            output: CopyOutput::Pdf { flatten: false },
            keep: None,
            security: Security::Keep,
            layers: Vec::new(),
            after: AfterCopy::Mail,
            split: None,
        };
        self.queue_copy(id, target, derive);
        true
    }

    /// Organize → Split Document: the active document, as it is shown, into several files. `None`:
    /// it cannot start now (told in the status bar).
    pub(in crate::app) fn start_split(
        &mut self,
        spec: SplitSpec,
    ) -> Option<(DocId, Arc<Progress>)> {
        self.finish_typing();
        let doc = self.tabs.get(self.active).and_then(|t| t.doc.as_ref())?;
        let id = doc.id;
        if doc.edit.phase == Phase::Preparing || self.saving.busy(id) {
            self.info(t!("save.busy"));
            return None;
        }
        if let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) {
            doc.edit.finish_all();
        }
        let progress = Arc::new(Progress::default());
        self.saving.jobs.push(Job {
            doc: id,
            target: spec.folder.clone(),
            save_as: false,
            stage: Stage::Ask,
            derive: Some(Derive {
                output: CopyOutput::Pdf { flatten: false },
                keep: None,
                security: Security::Keep,
                layers: Vec::new(),
                after: AfterCopy::Nothing,
                split: Some(SplitRun {
                    spec,
                    progress: progress.clone(),
                }),
            }),
        });
        Some((id, progress))
    }

    fn saved(&mut self, job: Job, stamp: Stamp) {
        self.info(t!("edit.saved", path = job.target.display()));
        let Some(index) = self.tab_of(job.doc) else {
            return;
        };
        let tab = &mut self.tabs[index];
        if let (Stage::Writing(_, Some(boxes)), Some(doc)) = (job.stage, tab.doc.as_mut()) {
            doc.edit.mark_saved(*boxes, stamp);
        }
        if let Some(doc) = tab.doc.as_mut() {
            // Read from the other file again when it is needed.
            doc.pane.comments = crate::panes::CommentList::Unknown;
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
        self.scroll_to_active_tab = true;
    }

    /// Closes a tab at the user's request: asks first when it has unsaved changes.
    pub(in crate::app) fn request_close_tab(&mut self, index: usize) {
        let Some(doc) = self.tabs.get_mut(index).and_then(|t| t.doc.as_mut()) else {
            self.close_tab(index);
            return;
        };
        doc.edit.finish_all();
        let id = doc.id;
        if !self.would_lose(id) {
            self.close_tab(index);
        } else if !self.closing_window() {
            self.start_closing(Then::CloseTab(id));
        }
    }

    /// Closes the tabs `indices` (Close Other Tabs, Close Tabs to the Right): what has nothing to
    /// lose goes at once, the documents with unsaved changes are asked about one by one (Cancel
    /// keeps them). `keep` is the tab to show again when it is over (the question shows the
    /// documents it is about).
    pub(in crate::app) fn request_close_tabs(&mut self, indices: &[usize], keep: Option<usize>) {
        if self.saving.closing.is_some() {
            // A question is open: it would be replaced and its tabs forgotten.
            self.info(t!("tabmenu.closing_busy"));
            return;
        }
        let keep = keep
            .and_then(|i| self.tabs.get(i))
            .map(|t| t.lexical.clone());
        let (mut docless, mut ids) = (Vec::new(), Vec::new());
        for &index in indices {
            let Some(tab) = self.tabs.get_mut(index) else {
                continue;
            };
            match tab.doc.as_mut() {
                Some(doc) => {
                    doc.edit.finish_all();
                    ids.push(doc.id);
                }
                None => docless.push(index),
            }
        }
        // From the end, so the indices that are left stay right.
        docless.sort_unstable_by(|a, b| b.cmp(a));
        for index in docless {
            self.close_tab(index);
        }
        let (lossy, easy): (Vec<DocId>, Vec<DocId>) =
            ids.into_iter().partition(|id| self.would_lose(*id));
        for id in easy {
            if let Some(index) = self.tab_of(id) {
                self.close_tab(index);
            }
        }
        if lossy.is_empty() {
            self.show_tab_of(keep.as_deref());
        } else {
            self.start_closing(Then::CloseTabs { ids: lossy, keep });
        }
    }

    /// Shows the tab whose `DocTab::lexical` is `key`.
    fn show_tab_of(&mut self, key: Option<&str>) {
        if let Some(index) = key.and_then(|k| self.tabs.iter().position(|t| t.matches(k))) {
            self.activate_tab(index);
        }
    }

    fn closing_window(&self) -> bool {
        let then = self.saving.closing.as_ref().map(|c| &c.then);
        matches!(then, Some(Then::CloseWindow | Then::Restart(_)))
    }

    fn start_closing(&mut self, then: Then) {
        self.saving.closing = Some(Closing {
            then,
            discarded: HashSet::new(),
            asking: None,
        });
    }

    /// Something would be lost if the program ended now. Finishes what is being typed.
    fn anything_unsaved(&mut self) -> bool {
        for doc in self.tabs.iter_mut().filter_map(|t| t.doc.as_mut()) {
            doc.edit.finish_all();
        }
        !self.saving.jobs.is_empty()
            || self
                .tabs
                .iter()
                .filter_map(|t| t.doc.as_ref())
                .any(|d| d.edit.unsaved())
    }

    /// The window is asked to close (×, Alt+F4, Exit): held back while something is unsaved.
    pub(in crate::app) fn guard_window_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested())
            || self.saving.allow_close
            || !self.anything_unsaved()
        {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // No focus for the main window: it would cover the question.
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        if self.closing_window() {
            self.unsaved_win.open();
        } else {
            self.start_closing(Then::CloseWindow);
        }
    }

    /// An update is installed: restart into it, after asking about unsaved changes.
    pub(in crate::app) fn restart_when_saved(&mut self, ctx: &egui::Context, exe: PathBuf) {
        if self.anything_unsaved() {
            self.start_closing(Then::Restart(exe));
        } else {
            self.restart_now(ctx, &exe);
        }
    }

    fn restart_now(&mut self, ctx: &egui::Context, exe: &Path) {
        match self.restart_after_update(exe) {
            Ok(()) => {
                self.saving.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(error) => self.info(error),
        }
    }

    pub(in crate::app) fn cancel_closing(&mut self) {
        if let Some(closing) = self.saving.closing.take() {
            self.unsaved_win.close();
            if matches!(closing.then, Then::Restart(_)) {
                self.info(t!("update.installed_later"));
            }
        }
    }

    /// Moves the closing on: asks about the next unsaved document, or closes.
    pub(in crate::app) fn advance_closing(&mut self, ctx: &egui::Context) {
        let Some(closing) = &self.saving.closing else {
            return;
        };
        // The documents the closing is about; the whole program asks about every one.
        let only: Option<Vec<DocId>> = match &closing.then {
            Then::CloseTab(id) => Some(vec![*id]),
            Then::CloseTabs { ids, .. } => Some(ids.clone()),
            Then::CloseWindow | Then::Restart(_) => None,
        };
        let waiting = match &only {
            Some(ids) => ids.iter().any(|id| self.saving.busy(*id)),
            None => !self.saving.jobs.is_empty(),
        };
        let next = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .filter(|d| only.as_ref().is_none_or(|ids| ids.contains(&d.id)))
            .find(|d| !closing.discarded.contains(&d.id) && d.edit.unsaved())
            .map(|d| d.id);
        let asked = closing.asking;
        let then = closing.then.clone();
        if waiting {
            self.unsaved_win.close();
            if let Some(closing) = &mut self.saving.closing {
                closing.asking = None;
            }
            return;
        }
        if let Some(id) = next {
            if asked != Some(id) {
                if let Some(index) = self.tab_of(id) {
                    self.activate_tab(index);
                }
                if let Some(closing) = &mut self.saving.closing {
                    closing.asking = Some(id);
                }
                self.unsaved_win.open();
                ctx.request_repaint();
            }
            return;
        }
        self.saving.closing = None;
        self.unsaved_win.close();
        match then {
            Then::CloseTab(id) => {
                if let Some(index) = self.tab_of(id) {
                    self.close_tab(index);
                }
            }
            Then::CloseTabs { ids, keep } => {
                for id in ids {
                    if let Some(index) = self.tab_of(id) {
                        self.close_tab(index);
                    }
                }
                self.show_tab_of(keep.as_deref());
            }
            Then::CloseWindow => {
                self.saving.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Then::Restart(exe) => self.restart_now(ctx, &exe),
        }
        ctx.request_repaint();
    }
}
