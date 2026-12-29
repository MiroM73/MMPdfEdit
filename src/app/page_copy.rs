//! Duplicate Pages, and the comments Replace Pages keeps (#103).
//!
//! Duplicate Pages is one page operation, `PageOp::Duplicate` (#143): the session makes the copies
//! itself, sharing the content of the pages (`pdf/edit/duplicate.rs`), so nothing is read twice.
//!
//! Replace Pages needs the pages of the document **as it is shown now** (comments of this
//! session, turns, inserted pages) to take their comments over, so its bytes are asked of the
//! worker like a save asks them; a thread of its own reads the pages out of them (`Source`, as
//! Insert Pages does with another file) and they go back as an ordinary page operation, one undo
//! step.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::app::*;
use crate::pdf::edit::{EditError, ImportSet, PageId, PageOp, Snapshot, Source};

/// What the pages of the snapshot are wanted for. Pages are named by slot: the user may reorder
/// while the pages are read.
pub(in crate::app) enum CopyJob {
    /// Replace the pages `slots` with those of `set` (page `k` for `slots[k]`), which get the
    /// comments of the old ones.
    Replace { slots: Vec<PageId>, set: ImportSet },
}

enum Stage {
    Ask(CopyJob),
    Asked(CopyJob),
    Reading(Receiver<Result<Ready, EditError>>),
}

/// What the thread made.
enum Ready {
    Replace { slots: Vec<PageId>, set: ImportSet },
}

impl Ready {
    /// The operation on the document as it is now; `None` when its pages are gone.
    fn op(self, view_of: impl Fn(PageId) -> Option<usize>) -> Option<PageOp> {
        match self {
            Ready::Replace { slots, set } => slots
                .iter()
                .any(|&slot| view_of(slot).is_some())
                .then(|| PageOp::Replace {
                    targets: slots.into_iter().zip(0..).collect(),
                    set: Arc::new(set),
                }),
        }
    }
}

/// Runs on the thread. `pages[k]`: where the page of `slots[k]` is in the snapshot.
fn read(snapshot: &Snapshot, job: CopyJob, pages: &[Option<usize>]) -> Result<Ready, EditError> {
    let bytes = snapshot.bytes()?;
    let password = snapshot.password.as_ref().map(|s| s.0.as_str());
    let source = Source::open(&bytes, password)?;
    match job {
        CopyJob::Replace { slots, mut set } => {
            set.adopt_annotations(&source, pages);
            Ok(Ready::Replace { slots, set })
        }
    }
}

struct Pending {
    doc: DocId,
    stage: Stage,
}

#[derive(Default)]
pub(in crate::app) struct PageCopyState {
    pending: Option<Pending>,
}

impl PageCopyState {
    /// Pages are being copied.
    pub(in crate::app) fn running(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether the bytes of `doc` were asked for and have not come yet.
    pub fn asking(&self, doc: DocId) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| p.doc == doc && matches!(p.stage, Stage::Asked(_)))
    }
}

impl App {
    /// Whether pages of the active document can be copied or replaced now; a refusal is told.
    pub(in crate::app) fn pages_may_change(&mut self) -> bool {
        if self.printing_active() {
            self.info(t!("edit.error.printing"));
            return false;
        }
        let Some(doc) = self.doc() else {
            return false;
        };
        let (id, allowed) = (doc.id, doc.edit.pages_allowed);
        if !allowed {
            self.info(t!("edit.error.pages_forbidden"));
            false
        } else if self.page_copy.pending.is_some() || self.saving.busy(id) {
            self.info(t!("edit.error.busy"));
            false
        } else {
            true
        }
    }

    /// Organize → Duplicate Pages: the picked pages (else the page in view) once more, as a block
    /// behind the last of them. One page operation (#143): text being typed is sent before it
    /// (`DocEdit::request_pages`), and the session makes the copies sharing the content.
    pub(in crate::app) fn duplicate_pages(&mut self) {
        let targets = self.page_targets();
        if !self.pages_may_change() {
            return;
        }
        let Some(doc) = self.doc() else {
            return;
        };
        let pages: Vec<PageId> = targets.iter().map(|&p| doc.edit.slot_of(p)).collect();
        let at = targets.iter().max().map_or(0, |last| last + 1);
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let prefix = format!("mm-{:x}", now.map_or(0, |d| d.as_nanos()));
        let count = targets.len();
        if self.request_pages(PageOp::Duplicate { pages, at, prefix }) {
            self.info(t!("organize.duplicated", count = count));
        }
    }

    /// Asks for the bytes of the active document; `job` runs on them.
    pub(in crate::app) fn start_page_copy(&mut self, job: CopyJob) {
        let Some(doc) = self.win.doc_mut(&mut self.tabs) else {
            return;
        };
        // A text being typed is part of the page.
        doc.edit.finish_all();
        self.page_copy.pending = Some(Pending {
            doc: doc.id,
            stage: Stage::Ask(job),
        });
    }

    /// Asks the worker for the bytes, after the changes still to be sent (see `ask_snapshots`).
    pub(in crate::app) fn ask_page_copy(&mut self) {
        let Some(pending) = self.page_copy.pending.take() else {
            return;
        };
        let held = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .any(|d| d.id == pending.doc && d.edit.has_outbox())
            || self.recovery.asking(pending.doc);
        let stage = match pending.stage {
            Stage::Ask(job) if !held => {
                self.pdf.snapshot(pending.doc);
                Stage::Asked(job)
            }
            stage => stage,
        };
        self.page_copy.pending = Some(Pending {
            doc: pending.doc,
            stage,
        });
    }

    /// The bytes came: start the thread. `false`: they were not asked for here.
    pub(in crate::app) fn page_copy_snapshot(
        &mut self,
        ctx: &egui::Context,
        id: DocId,
        result: &Result<Snapshot, EditError>,
    ) -> bool {
        if !self.page_copy.asking(id) {
            return false;
        }
        let Some(Stage::Asked(job)) = self.page_copy.pending.take().map(|p| p.stage) else {
            return true;
        };
        let doc = self.tab_of(id).and_then(|i| self.tabs[i].doc.as_ref());
        let (Ok(snapshot), Some(doc)) = (result, doc) else {
            self.info(t!("organize.error.copy", error = t!("save.error.snapshot")));
            return true;
        };
        // The worker answers in order: the pages the UI knows now are those of the bytes.
        let CopyJob::Replace { slots, .. } = &job;
        let pages: Vec<Option<usize>> = slots.iter().map(|&s| doc.edit.view_of_slot(s)).collect();
        let (tx, rx) = channel();
        let (repaint, snapshot) = (ctx.clone(), snapshot.clone());
        let spawned = std::thread::Builder::new()
            .name("pdf-pages".into())
            .spawn(move || {
                let _ = tx.send(read(&snapshot, job, &pages));
                repaint.request_repaint();
            });
        match spawned {
            Ok(_) => {
                self.page_copy.pending = Some(Pending {
                    doc: id,
                    stage: Stage::Reading(rx),
                });
            }
            Err(e) => self.info(t!("organize.error.copy", error = e)),
        }
        true
    }

    /// Takes the answer of the thread: the pages go into the document.
    pub(in crate::app) fn poll_page_copy(&mut self, ctx: &egui::Context) {
        let Some(Pending {
            doc,
            stage: Stage::Reading(rx),
        }) = &self.page_copy.pending
        else {
            return;
        };
        let id = *doc;
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Err(TryRecvError::Disconnected) => Err(EditError::Unreadable("internal error".into())),
        };
        self.page_copy.pending = None;
        let ready = match result {
            Ok(ready) => ready,
            Err(e) => {
                self.info(t!("organize.error.copy", error = format!("{e:?}")));
                return;
            }
        };
        // The document may be gone, or its window shows another one.
        let Some(window) = self.window_showing(id) else {
            self.info(t!("organize.error.moved"));
            return;
        };
        self.in_window(window, |app| app.finish_page_copy(ready));
    }

    /// The pages are ready: they replace those of the active document they were made for.
    fn finish_page_copy(&mut self, ready: Ready) {
        let Some(doc) = self.doc() else {
            return;
        };
        let Ready::Replace { set, .. } = &ready;
        let count = set.len();
        match ready.op(|slot| doc.edit.view_of_slot(slot)) {
            Some(op) => {
                if self.request_pages(op) {
                    self.info(t!("replace.done", count = count));
                }
            }
            None => self.info(t!("organize.error.gone")),
        }
    }
}
