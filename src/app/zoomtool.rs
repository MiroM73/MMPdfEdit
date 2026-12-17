//! The Zoom tool (#115): zoom to a dragged rectangle, or one step in / out at the clicked point.
//! The arithmetic is in `tools/zoom.rs`; here the zoom and the place to show are handed to the
//! viewer, which resolves them in the next frame (`goto_place`, see `viewer.rs`).

use crate::app::links::GotoPlace;
use crate::app::*;
use crate::pdf::text::TextRect;
use crate::tools::{PagePos, zoom};
use crate::view::{self, ZoomMode};

impl App {
    /// Zooms so that `rect` of `page` fills the view, and puts it in the middle.
    pub(in crate::app) fn zoom_to_rect(&mut self, page: usize, rect: TextRect) {
        let Some(view_size) = self.doc().map(|d| d.view_rect.size()) else {
            return;
        };
        if view_size.x < 1.0 || view_size.y < 1.0 {
            return;
        }
        let percent = zoom::fit_percent(rect.x1 - rect.x0, rect.y1 - rect.y0, view_size);
        let centre = ((rect.x0 + rect.x1) / 2.0, (rect.y0 + rect.y1) / 2.0);
        let top_left = zoom::top_left_centred(centre, view_size, percent);
        self.show_zoomed(page, percent, top_left);
    }

    /// One zoom step in or out; the clicked point stays where the pointer is (in the middle of the
    /// view when the pointer is not known).
    pub(in crate::app) fn zoom_step_at(&mut self, ctx: &egui::Context, at: PagePos, up: bool) {
        let Some((shown, view_rect)) = self.doc().map(|d| (d.percent, d.view_rect)) else {
            return;
        };
        let percent = view::step_zoom(shown, up);
        if (percent - shown).abs() < 0.5 || view_rect.width() < 1.0 {
            return;
        }
        let offset = ctx
            .input(|i| i.pointer.latest_pos())
            .map(|p| p - view_rect.min)
            .filter(|o| {
                o.x >= 0.0 && o.y >= 0.0 && o.x <= view_rect.width() && o.y <= view_rect.height()
            })
            .unwrap_or(view_rect.size() / 2.0);
        let top_left = zoom::top_left_keeping((at.x, at.y), offset, percent);
        self.show_zoomed(at.page, percent, top_left);
    }

    /// Sets the zoom and the point of `page` at the top left of the view for the next frame.
    fn show_zoomed(&mut self, page: usize, percent: f32, (x, y): (f32, f32)) {
        self.set_zoom_mode(ZoomMode::Percent(percent));
        if let Some(doc) = self.doc_mut() {
            doc.goto_place = Some(GotoPlace {
                page,
                x: Some(x),
                y: Some(y),
            });
        }
    }
}
