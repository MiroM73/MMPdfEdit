//! Compare Documents (#124, #201): the thread that reads the text of the two documents (or draws
//! their pages) and compares, and what it hands back. A child of `compare.rs`.

use super::*;
use crate::compare_visual::{self, Pictures};
use crate::compare_visual_align::Grey;

/// How far the work is: pages of both documents for the text, per mille for the look of the pages
/// (the fingerprints and then the pairs of pages, weighed so the bar never goes back).
pub(super) struct Progress {
    pub(super) done: AtomicUsize,
    pub(super) total: AtomicUsize,
    pub(super) visual: bool,
}

/// What the thread hands back.
pub(super) struct Finished {
    pub(super) cmp: Comparison,
    pub(super) marks: [BTreeMap<usize, Vec<Mark>>; 2],
}

/// The thread that reads and compares; dropping it cancels it.
pub(super) struct Running {
    pub(super) result: Receiver<Result<Finished, CompareError>>,
    pub(super) cancel: CancelToken,
    pub(super) progress: Arc<Progress>,
    pub(super) ids: [(DocId, u64); 2],
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// The per mille the bar shows for a part done.
const WHOLE: usize = 1000;

impl App {
    pub(super) fn start_compare(
        &self,
        ctx: &egui::Context,
        inputs: [Source; 2],
        visual: bool,
    ) -> std::io::Result<Running> {
        let engine = self.pdf.engine();
        let leave_out = self.cfg.compare_leave_out_edges;
        let cancel = CancelToken::default();
        let total: usize = if visual {
            WHOLE
        } else {
            inputs.iter().map(|i| i.2.len()).sum()
        };
        let progress = Arc::new(Progress {
            done: AtomicUsize::new(0),
            total: AtomicUsize::new(total),
            visual,
        });
        let ids = [(inputs[0].0, inputs[0].1), (inputs[1].0, inputs[1].1)];
        let (token, repaint, shown) = (cancel.clone(), ctx.clone(), progress.clone());
        let (tx, result) = channel();
        std::thread::Builder::new()
            .name("compare".into())
            .spawn(move || {
                let read = |(id, _, sizes): &Source| {
                    compare::read_words(
                        sizes.len(),
                        |p| sizes[p],
                        |p| match engine.text(*id, p, &token) {
                            Ok(text) => Ok(text),
                            Err(PdfError::Cancelled) => Err(CompareError::Cancelled),
                            Err(_) if token.is_cancelled() => Err(CompareError::Cancelled),
                            // A page that cannot be read counts as a page without text.
                            Err(_) => Ok(PageText::default()),
                        },
                        leave_out,
                        |_| {
                            shown.done.fetch_add(1, Ordering::Relaxed);
                            repaint.request_repaint_after(Duration::from_millis(100));
                        },
                    )
                };
                let sizes_of = |i: usize| -> Vec<(f32, f32)> {
                    inputs[i]
                        .2
                        .iter()
                        .map(|s| s.unwrap_or((595.0, 842.0)))
                        .collect()
                };
                let made = || -> Result<Finished, CompareError> {
                    let cmp = if visual {
                        let sizes = [sizes_of(0), sizes_of(1)];
                        let pictures: Pictures = &|side, page, w, h| match engine.render(
                            inputs[side].0,
                            page,
                            (w, h),
                            &token,
                        ) {
                            Ok(b) => Some(Grey::from_rgba(
                                b.width as usize,
                                b.height as usize,
                                &b.rgba,
                            )),
                            Err(_) => None,
                        };
                        compare_visual::compare_visual(
                            [&sizes[0], &sizes[1]],
                            pictures,
                            &|| token.is_cancelled(),
                            &mut |part| {
                                let now = (part.clamp(0.0, 1.0) * WHOLE as f32) as usize;
                                shown.done.fetch_max(now, Ordering::Relaxed);
                                repaint.request_repaint_after(Duration::from_millis(100));
                            },
                        )?
                    } else {
                        let older = read(&inputs[0])?;
                        let newer = read(&inputs[1])?;
                        compare::compare(older, newer, leave_out, &|| token.is_cancelled())?
                    };
                    let marks = [cmp.marks(Side::Older), cmp.marks(Side::Newer)];
                    Ok(Finished { cmp, marks })
                };
                let _ = tx.send(made());
                repaint.request_repaint();
            })?;
        Ok(Running {
            result,
            cancel,
            progress,
            ids,
        })
    }
}
