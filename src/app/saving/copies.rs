//! Copies of a document: a cleaned copy, extracted pages, a duplicate tab, a copy for an e-mail and
//! Split Document (#105); the threads that make them and the answers they give.

use super::*;

/// Reads the document again, writes it without what is not reachable from its pages and puts it
/// into `target` (`pdf/edit/clean.rs`), on a thread of its own. The signatures of the file are
/// invalidated by a rewrite: when there are any, the thread asks (`CopyEvent::Signed`) before it
/// writes anything.
#[expect(clippy::too_many_arguments)]
pub(super) fn start_cleaning(
    ctx: &egui::Context,
    target: PathBuf,
    snapshot: Snapshot,
    keep: Option<Vec<usize>>,
    security: Security,
    layers: Vec<(usize, OcrPage)>,
    output: CopyOutput,
    progress: Option<Arc<OptimiseProgress>>,
    form_font: Option<(Vec<crate::fonts::FontEntry>, String)>,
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
                let bytes;
                if let Some((path, stamp)) = &snapshot.file {
                    if crate::pdf::edit::file_stamp(path) != *stamp {
                        return Err(CopyFailure::Clean(EditError::Changed));
                    }
                    bytes = std::fs::read(path).map_err(|e| CopyFailure::Save(SaveError::Io(e)))?;
                } else {
                    bytes = snapshot.bytes().map_err(CopyFailure::Clean)?;
                }
                let cleaned = match output {
                    CopyOutput::Pdf { flatten } => {
                        // Read here, off the UI thread, and only when a form with
                        // /NeedAppearances draws its fields again (#198).
                        let font = || {
                            let (list, wanted) = form_font.as_ref()?;
                            crate::fonts::load_wanted(list, wanted)
                        };
                        rewrite_flattened_with(
                            &bytes,
                            password,
                            keep.as_deref(),
                            &security,
                            &layers,
                            flatten,
                            &font,
                        )
                    }
                    CopyOutput::Sanitized(items) => sanitize(&bytes, password, items, &security),
                    CopyOutput::Optimised(options) => {
                        let progress = progress.clone().unwrap_or_default();
                        match optimise(&bytes, password, &options, &security, &progress) {
                            Ok(Some(made)) if made.bytes.len() < bytes.len() => Ok(made),
                            Ok(Some(_)) => return Err(CopyFailure::NotSmaller),
                            Ok(None) => return Err(CopyFailure::Cancelled),
                            Err(e) => Err(e),
                        }
                    }
                    CopyOutput::FormData => {
                        let data = crate::pdf::edit::form_data_of(&bytes, password)
                            .map_err(CopyFailure::Clean)?;
                        if data.entries.is_empty() {
                            return Err(CopyFailure::NoFields);
                        }
                        // The extension of the file picks the format; none: XFDF.
                        let format = Format::from_path(&target).unwrap_or(Format::Xfdf);
                        let file = crate::pdf::formdata::write(format, &data);
                        return save::write(&target, &Content::Bytes(file), None)
                            .map(|_| 0)
                            .map_err(CopyFailure::Save);
                    }
                    CopyOutput::Xfdf | CopyOutput::Summary => {
                        let (data, left_out) = comment_file(&bytes, password, output, &target)
                            .map_err(CopyFailure::Clean)?;
                        if left_out > 0 {
                            // Not the pages of the OCR: told before the answer (#135).
                            let _ = tx.send(CopyEvent::DataLeftOut(left_out));
                        }
                        return save::write(&target, &Content::Bytes(data), None)
                            .map(|_| 0)
                            .map_err(CopyFailure::Save);
                    }
                }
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
/// replaced; a file open in a tab or the original of a signed version (`open`, their keys) never is.
pub(super) fn start_splitting(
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
                let kept = |path: &Path| {
                    open.contains(&lexical_key(path))
                        || (path.exists() && open.contains(&path_key(path)))
                };
                if targets.iter().any(|t| kept(&t.path)) {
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

impl Derive {
    /// The copy is another document, not pages or comments of the one that is open.
    fn changes_document(&self) -> bool {
        let changed = match self.output {
            CopyOutput::Pdf { flatten } => flatten != Flatten::NOTHING,
            CopyOutput::Sanitized(_) | CopyOutput::Optimised(_) => true,
            CopyOutput::FormData | CopyOutput::Xfdf | CopyOutput::Summary => false,
        };
        changed || !matches!(self.security, Security::Keep) || !self.layers.is_empty()
    }
}

impl App {
    /// Takes the answers of the threads that make cleaned copies and extracted pages.
    pub(super) fn poll_copies(&mut self) {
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
                Some(CopyEvent::DataLeftOut(count)) => {
                    let target = self.saving.jobs[at].target.clone();
                    self.saving.data_left_out.insert(target, count);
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
            // The summary of the comments goes to the Print window, not to a file (#136).
            if let Some(run) = job.derive.as_ref().and_then(|d| d.summary.clone()) {
                self.summary_made(&run, result);
                continue;
            }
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
            let left_out = self.saving.data_left_out.remove(&job.target).unwrap_or(0);
            let split = job.derive.as_ref().is_some_and(|d| d.split.is_some());
            let optimised = job.derive.as_ref().and_then(|d| d.optimise.clone());
            let message = match result {
                Ok(written) if split => {
                    t!("split.done", count = written, path = job.target.display())
                }
                Err(CopyFailure::Split(written, error)) => {
                    t!("split.failed", error = error, count = written)
                }
                Ok(_) if optimised.is_some() => {
                    let sizes = optimised.as_ref().map(|p| {
                        let read = |v: &AtomicU64| v.load(Ordering::Relaxed);
                        (size_text(read(&p.before)), size_text(read(&p.after)))
                    });
                    let (before, after) = sizes.unwrap_or_default();
                    t!(
                        "optimise.done",
                        path = job.target.display(),
                        before = before,
                        after = after
                    )
                }
                Err(CopyFailure::NotSmaller) => t!("optimise.not_smaller"),
                Ok(0) if left_out > 0 => t!(
                    "copy.done_no_data",
                    path = job.target.display(),
                    count = left_out
                ),
                Ok(0) => t!("copy.done", path = job.target.display()),
                Ok(skipped) => t!(
                    "copy.done_skipped",
                    path = job.target.display(),
                    count = skipped
                ),
                Err(CopyFailure::Cancelled) => t!("copy.cancelled"),
                Err(CopyFailure::NoFields) => t!("form.error.no_fields"),
                Err(CopyFailure::NoComments) => t!("comments.none"),
                Err(CopyFailure::Clean(EditError::NoLook(count))) => {
                    t!("flatten.form.no_look", count = count)
                }
                Err(CopyFailure::Clean(EditError::NoRefresh(count))) => {
                    t!("flatten.form.no_refresh", count = count)
                }
                Err(CopyFailure::Clean(EditError::Damaged)) => t!("copy.error.damaged"),
                Err(CopyFailure::Clean(EditError::Hidden(blocked))) => {
                    t!(
                        "sanitize.err.hidden",
                        reason = dialogs::blocked_text(&blocked)
                    )
                }
                Err(CopyFailure::Clean(EditError::Changed)) => t!("save.error.changed"),
                Err(CopyFailure::Clean(EditError::TextReadable)) => {
                    t!("edit.error.text_readable")
                }
                Err(CopyFailure::Clean(EditError::Undecrypted)) => {
                    t!("edit.error.undecrypted")
                }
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

    /// Convert → Optimise…: a smaller copy of the document (#120). The progress of the run, or
    /// `None` when it was not started.
    pub(in crate::app) fn start_optimise(
        &mut self,
        options: OptimiseOptions,
    ) -> Option<Arc<OptimiseProgress>> {
        let started = self.start_copy_with(
            None,
            Security::Keep,
            Vec::new(),
            "dialog.optimise",
            "dialog.optimise_name",
            CopyOutput::Optimised(options),
        );
        let derive = self.saving.jobs.last_mut().filter(|_| started)?;
        let progress = Arc::new(OptimiseProgress::default());
        derive.derive.as_mut()?.optimise = Some(progress.clone());
        Some(progress)
    }

    /// Asks where the copy goes and starts it; the document and its tab stay as they are.
    pub(in crate::app) fn start_copy_of(
        &mut self,
        keep: Option<Vec<usize>>,
        security: Security,
        title: &str,
        name: &str,
    ) -> bool {
        let pdf = CopyOutput::Pdf {
            flatten: Flatten::NOTHING,
        };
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
            CopyOutput::Pdf {
                flatten: Flatten::NOTHING,
            },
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
            CopyOutput::Pdf { .. } | CopyOutput::Sanitized(_) | CopyOutput::Optimised(_) => {
                dialog.add_filter(t!("filter.pdf"), &["pdf"])
            }
            CopyOutput::Xfdf => dialog.add_filter(t!("filter.xfdf"), &["xfdf"]),
            CopyOutput::FormData => dialog
                .add_filter(t!("filter.formdata_xfdf"), &["xfdf"])
                .add_filter(t!("filter.fdf"), &["fdf"])
                .add_filter(t!("filter.csv"), &["csv"]),
            CopyOutput::Summary => dialog
                .add_filter(t!("filter.text"), &["txt"])
                .add_filter(t!("filter.html"), &["html"]),
        };
        if let Some(dir) = source.parent() {
            dialog = dialog.set_directory(dir);
        }
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let extension = match output {
            CopyOutput::Pdf { .. } | CopyOutput::Sanitized(_) | CopyOutput::Optimised(_) => "pdf",
            CopyOutput::Xfdf | CopyOutput::FormData => "xfdf",
            CopyOutput::Summary => "txt",
        };
        dialog = dialog.set_file_name(format!("{}.{extension}", t!(name, name = stem)));
        let Some(target) = self.save_target(dialog) else {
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
            optimise: None,
            marked: None,
            summary: None,
        };
        self.queue_copy(id, target, derive);
        true
    }

    /// The active document and its file, when a copy can be started now (told in the status bar
    /// otherwise).
    pub(super) fn copy_source(&mut self) -> Option<(DocId, PathBuf)> {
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
        // A window opened for another document may still be there (#173).
        if derive.changes_document() && self.refuse_read_only() {
            return;
        }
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
            output: CopyOutput::Pdf {
                flatten: Flatten::NOTHING,
            },
            keep: None,
            security: Security::Keep,
            layers: Vec::new(),
            after: AfterCopy::Mail,
            split: None,
            optimise: None,
            marked: None,
            summary: None,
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
                output: CopyOutput::Pdf {
                    flatten: Flatten::NOTHING,
                },
                keep: None,
                security: Security::Keep,
                layers: Vec::new(),
                after: AfterCopy::Nothing,
                split: Some(SplitRun {
                    spec,
                    progress: progress.clone(),
                }),
                optimise: None,
                marked: None,
                summary: None,
            }),
        });
        Some((id, progress))
    }
}
