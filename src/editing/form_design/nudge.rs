//! The arrow keys in Edit Form (#205): they move the selected fields of the primary one's page. The
//! move is a gesture like a drag: it is shown live and made as one step when the keys are let go,
//! or before anything else is done with the fields.

use super::*;

impl DocEdit {
    /// One frame of the arrow keys. `step`: how far the presses (and repeats) of this frame move,
    /// in points of the page; `held`: an arrow key is still down; `pages`: the sizes of the pages.
    pub fn form_nudge(&mut self, step: (f32, f32), held: bool, pages: &[PageSize]) {
        if self.form.nudge_stopped {
            if held {
                return;
            }
            self.form.nudge_stopped = false;
        }
        if step != (0.0, 0.0) {
            self.start_nudge(pages);
            if let Some(Gesture::Nudge {
                by, size, start, ..
            }) = &mut self.form.gesture
            {
                let wanted = (by.0 + step.0, by.1 + step.1);
                // As when dragged: the block stops at the edge of the page.
                *by = Self::moved(start, (0.0, 0.0), wanted, *size);
            }
        }
        if !held {
            self.finish_form_nudge();
        }
    }

    fn start_nudge(&mut self, pages: &[PageSize]) {
        if self.phase != Phase::Ready || self.form.gesture.is_some() {
            return;
        }
        let Some(page) = self.form_primary_page() else {
            return;
        };
        let Some(size) = pages.get(page) else {
            return;
        };
        let start: Vec<(AnnotKey, Field)> = self
            .selected_fields()
            .into_iter()
            .filter(|(_, f)| f.page == page)
            .collect();
        self.form.gesture = Some(Gesture::Nudge {
            page,
            by: (0.0, 0.0),
            size: (size.width, size.height),
            start,
        });
    }

    /// Makes a move by the arrow keys that is still being shown.
    pub fn finish_form_nudge(&mut self) {
        if matches!(self.form.gesture, Some(Gesture::Nudge { .. })) {
            self.form_release();
        }
    }
}
