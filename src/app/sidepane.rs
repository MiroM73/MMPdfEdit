//! The side area left of the pages: a strip of buttons (one per pane) and the shown pane
//! (`panes/`). The shell owns everything that needs the PDF engine: the panes only say which
//! thumbnails they show, and the requests (`Priority::Low`, so they never hold up the view) are
//! sent from here.

use crate::app::*;
use crate::panes::{PaneAction, PaneContext};

/// Width of the strip of pane buttons and the size of their icons (points).
const STRIP_WIDTH: f32 = 36.0;
const STRIP_ICON: f32 = 20.0;
/// How wide the pane may get (points).
const PANE_WIDTH_RANGE: std::ops::RangeInclusive<f32> = 120.0..=600.0;
/// How many thumbnail requests may be waiting in the worker at once.
const MAX_PENDING_THUMBS: usize = 16;

impl App {
    /// Called every frame before the central panel; shows nothing without an open document. The
    /// strip of buttons stays when the pane is hidden (a click on a button brings the pane back);
    /// F4 hides / shows the whole area.
    pub(in crate::app) fn side_panes(&mut self, ui: &mut egui::Ui) {
        if self.doc().is_none() {
            return;
        }
        egui::Panel::left("side_pane_strip")
            .resizable(false)
            .exact_size(STRIP_WIDTH)
            .show(ui, |ui| self.pane_strip(ui));
        if !self.cfg.side_pane_visible {
            // Nobody looks at thumbnails: what is waiting for the worker is not needed.
            if let Some(doc) = self.doc_mut() {
                doc.pane.cancel_unwanted_thumbs(&[]);
            }
            return;
        }
        let shown = egui::Panel::left("side_pane")
            .resizable(true)
            .default_size(self.cfg.side_pane_width)
            .size_range(PANE_WIDTH_RANGE)
            .show(ui, |ui| self.pane_content(ui));
        // Remember the width, but only when the user changed it (a setting that is "changed" every
        // frame would keep the program repainting).
        let width = shown.response.rect.width();
        if (width - self.cfg.side_pane_width).abs() > 0.5 {
            self.cfg.side_pane_width = width;
            self.cfg_dirty = true;
        }
    }

    /// The buttons: a click on a pane shows it, a click on the shown one hides the pane.
    fn pane_strip(&mut self, ui: &mut egui::Ui) {
        let mut chosen = None;
        ui.vertical_centered(|ui| {
            ui.add_space(4.0);
            for pane in &self.panes {
                let active = self.cfg.side_pane_visible && self.cfg.side_pane_active == pane.id();
                let tint = if active {
                    ui.visuals().selection.stroke.color
                } else {
                    ui.visuals().text_color()
                };
                let Some(icon) = crate::icons::image(pane.id(), STRIP_ICON, tint) else {
                    continue;
                };
                let button = egui::Button::image(icon)
                    .selected(active)
                    .min_size(egui::vec2(STRIP_ICON + 8.0, STRIP_ICON + 8.0));
                if ui.add(button).on_hover_text(t!(pane.title())).clicked() {
                    chosen = Some(pane.id());
                }
            }
        });
        if let Some(id) = chosen {
            if self.cfg.side_pane_active == id && self.cfg.side_pane_visible {
                self.cfg.side_pane_visible = false;
            } else {
                self.cfg.side_pane_active = id.to_owned();
                self.cfg.side_pane_visible = true;
            }
            self.cfg_dirty = true;
        }
    }

    /// The active pane with the document of the active tab, and what follows from its output.
    fn pane_content(&mut self, ui: &mut egui::Ui) {
        let index = self
            .panes
            .iter()
            .position(|p| p.id() == self.cfg.side_pane_active)
            .unwrap_or(0);
        ui.strong(t!(self.panes[index].title()));
        ui.separator();
        if self.panes[index].id() == "comments" {
            self.want_comments();
        }
        let printing = self.printing_active();
        let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) else {
            return;
        };
        let mut ctx = PaneContext {
            doc: doc.id,
            pages: &doc.pages,
            current_page: doc.view.current,
            revisions: &doc.revisions,
            state: &mut doc.pane,
            edit: &mut doc.edit,
            printing,
            thumbs_wanted: Vec::new(),
        };
        let action = self.panes[index].ui(ui, &mut ctx);
        let wanted = std::mem::take(&mut ctx.thumbs_wanted);
        // Ask for the thumbnails that are missing (a few at a time) and drop the requests of the
        // ones that are not shown any more - nothing listed (another pane) cancels all.
        let state = &mut doc.pane;
        for spec in &wanted {
            if state.thumb_pending.len() >= MAX_PENDING_THUMBS {
                break;
            }
            if state.thumb_pending.contains_key(spec)
                || state.thumb_failed.contains(&spec.page)
                || state.thumbs.contains(spec)
            {
                continue;
            }
            state.thumb_pending.insert(*spec, self.pdf.thumbnail(*spec));
        }
        state.cancel_unwanted_thumbs(&wanted);
        self.bookmark_requests(ui.ctx());
        match action {
            Some(PaneAction::GoToPlace { page, top, zoom }) => {
                self.jump_in_document(page, top.map(|y| (None, Some(y))), zoom);
            }
            Some(PaneAction::GoToPage(page)) => {
                // Back returns from a jump of a pane, as from a link (#93).
                self.remember_place();
                self.go_to_page(page);
            }
            Some(PaneAction::GoToPoint { page, x, y }) => {
                if let Some(doc) = self.doc_mut() {
                    doc.view.goto_point = Some((page, x, y));
                }
            }
            Some(PaneAction::TypeInto(key, stamp)) => {
                // Typing ends in the next frame for any other tool.
                self.set_tool("typewriter");
                if let Some(doc) = self.doc_mut() {
                    doc.edit
                        .request(crate::editing::CommentOp::Type(key), stamp);
                }
            }
            Some(PaneAction::SaveAttachment(key)) => self.save_attachment(ui.ctx(), key),
            Some(PaneAction::OpenAttachment(key)) => self.open_attachment(ui.ctx(), key),
            Some(PaneAction::ReplacePages) => self.open_replace_dialog(),
            Some(PaneAction::CropPages) => self.open_crop_dialog(),
            Some(PaneAction::DuplicatePages) => self.duplicate_pages(),
            None => {}
        }
    }
}
