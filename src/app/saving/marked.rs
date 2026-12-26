//! Compare Documents → Save marked copy… (#202): the newer document with its unsaved changes and a
//! comment for every difference of the comparison, written as a new file on a thread of its own.
//! The comments are made from the result on that thread (`compare_comments.rs`); the document and
//! its tab stay as they are, whichever tab is active.

use super::*;
use crate::compare::Comparison;
use crate::compare_comments;

/// What a marked copy is made of: the result and the sizes of the pages of the newer document as
/// shown, and the revision of the document the result was made for.
pub(in crate::app) struct MarkedCopy {
    pub cmp: Arc<Comparison>,
    pub sizes: Vec<(f32, f32)>,
    pub revision: u64,
}

/// Writes the copy of `snapshot` with the comments into `target`. Nothing is rewritten: the file is
/// followed by one incremental update, so signatures and encryption stay as they are.
pub(super) fn start_marking(
    ctx: &egui::Context,
    target: PathBuf,
    snapshot: Snapshot,
    marked: Arc<MarkedCopy>,
) -> (Receiver<CopyEvent>, Sender<bool>) {
    let (tx, rx) = channel();
    // Nothing is asked: the answers of the other copies have no use here.
    let (answer, _asked) = channel();
    let repaint = ctx.clone();
    let failed = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("pdf-marked".into())
        .spawn(move || {
            let made = || {
                // The copy is the document as it is, followed by the marks.
                if snapshot.text_readable {
                    return Err(CopyFailure::Clean(EditError::TextReadable));
                }
                let bytes = snapshot.bytes().map_err(CopyFailure::Clean)?;
                let password = snapshot.password.as_ref().map(|s| s.0.as_str());
                let annots = compare_comments::annotations(&marked.cmp, &marked.sizes);
                let copy = compare_comments::write_copy(
                    bytes,
                    password,
                    annots,
                    &t!("compare.comment.author"),
                    &t!("compare.comment.subject"),
                )
                .map_err(CopyFailure::Clean)?;
                save::write(&target, &Content::Bytes(copy), None)
                    .map(|_| 0)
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

impl App {
    /// Asks where the copy of the document `id` (the newer one of a comparison, not necessarily the
    /// active tab) goes and starts it. `false`: nothing was started (told in the status bar).
    pub(in crate::app) fn start_marked_copy(&mut self, id: DocId, marked: MarkedCopy) -> bool {
        self.finish_typing();
        let Some(index) = self.tab_of(id) else {
            return false;
        };
        let Some(doc) = self.tabs[index].doc.as_mut() else {
            return false;
        };
        doc.edit.finish_all();
        // The positions are those of the revision that was compared.
        if doc.edit.revision != marked.revision {
            self.info(t!("compare.marked_stale"));
            return false;
        }
        if doc.edit.phase == Phase::Preparing || self.saving.busy(id) {
            self.info(t!("save.busy"));
            return false;
        }
        let source = self.tabs[index].path.clone();
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("compare.marked_title"))
            .add_filter(t!("filter.pdf"), &["pdf"]);
        if let Some(dir) = source.parent() {
            dialog = dialog.set_directory(dir);
        }
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        dialog = dialog.set_file_name(format!("{}.pdf", t!("compare.marked_name", name = stem)));
        let Some(target) = self.save_target(dialog) else {
            return false;
        };
        // Not over a document that is open, or a file that is being written.
        let key = lexical_key(&target);
        let open = (0..self.tabs.len()).any(|i| self.is_tab_file(i, &target))
            || self
                .saving
                .jobs
                .iter()
                .any(|j| lexical_key(&j.target) == key);
        if open {
            self.info(t!("save.error.open"));
            return false;
        }
        // The window of the file dialog may have let something change.
        let current = self
            .tab_of(id)
            .and_then(|i| self.tabs[i].doc.as_ref())
            .is_some_and(|d| d.edit.revision == marked.revision && !self.saving.busy(id));
        if !current {
            self.info(t!("compare.marked_stale"));
            return false;
        }
        self.saving.jobs.push(Job {
            doc: id,
            target,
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
                split: None,
                optimise: None,
                marked: Some(Arc::new(marked)),
                summary: None,
            }),
        });
        self.info(t!("copy.working"));
        true
    }
}
