//! The side area left of the pages: a strip of buttons (one per pane) and the shown pane
//! (`panes/`). The shell owns everything that needs the PDF engine: the panes only say which
//! thumbnails they show, and the requests (`Priority::Low`, so they never hold up the view) are
//! sent from here.

use crate::app::*;
use crate::panes::{PaneAction, PaneContext};

/// Width of the strip of pane buttons and the size of their icons (points).
const STRIP_WIDTH: f32 = 36.0;
const STRIP_ICON: f32 = 20.0;
/// How wide the pane may get (points, unzoomed).
const PANE_WIDTH_RANGE: std::ops::RangeInclusive<f32> = 120.0..=600.0;

/// The least and the largest width of the pane at `zoom` in a window `window` wide: the range
/// scaled, but never more than 70 % of the window (the pages need room), and never less than the
/// smallest.
fn pane_width_range(zoom: f32, window: f32) -> (f32, f32) {
    let min = PANE_WIDTH_RANGE.start() * zoom;
    let max = (PANE_WIDTH_RANGE.end() * zoom).min(window * 0.7).max(min);
    (min, max)
}

/// The panel of the shown pane. Its width is kept unzoomed in the settings (`setting`); it is as
/// wide as that times its zoom, as far as the window allows. Returns the width for the settings.
fn pane_panel(
    ui: &mut egui::Ui,
    zoom: f32,
    setting: f32,
    content: impl FnOnce(&mut egui::Ui),
) -> f32 {
    let ctx = ui.ctx().clone();
    let (min, max) = pane_width_range(zoom, ctx.content_rect().width());
    let wanted = (setting * zoom).clamp(min, max);
    // A new id per zoom gives it the new width at once.
    let salt = ("side_pane", (zoom * 100.0).round() as i32);
    // Each main window keeps the width its pane had, the setting is one for all of them (#130).
    // When it was changed in another window, this pane follows instead of writing its old width
    // back.
    let id = ui.scope_id().with(salt);
    let seen_id = window_state::window_id(&ctx, "pane_width_seen");
    let seen = ctx.data(|d| d.get_temp::<(f32, f32)>(seen_id));
    if seen.is_some_and(|(z, width)| z == zoom && width != setting)
        && let Some(mut state) = egui::PanelState::load(&ctx, id)
    {
        state.outer_rect.set_width(wanted);
        ctx.data_mut(|d| d.insert_persisted(id, state));
    }
    let shown = egui::Panel::left(salt)
        .resizable(true)
        .default_size(wanted)
        .size_range(min..=max)
        .show(ui, content);
    // Remember the width, but only when the user changed it (a setting that is "changed" every
    // frame would keep the program repainting): not in the frame the zoom changed in, and not
    // while the window holds it at another width than the wanted one.
    let width = shown.response.rect.width();
    let changed = seen.is_some_and(|(z, _)| z == zoom) && (width - wanted).abs() > 0.5;
    let setting = if changed { width / zoom } else { setting };
    ctx.data_mut(|d| d.insert_temp(seen_id, (zoom, setting)));
    setting
}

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
        let ctx = ui.ctx().clone();
        let zoom = uizoom::zoom(&ctx, uizoom::Part::Pane);
        egui::Panel::left("side_pane_strip")
            .resizable(false)
            .exact_size(STRIP_WIDTH * zoom)
            .show(ui, |ui| {
                uizoom::with_zoom(ui, uizoom::Part::Pane, |ui| self.pane_strip(ui))
            });
        if !self.cfg.side_pane_visible {
            // Nobody looks at thumbnails: what is waiting for the worker is not needed.
            if let Some(doc) = self.doc_mut() {
                doc.pane.cancel_unwanted_thumbs(&[]);
            }
            return;
        }
        let width = pane_panel(ui, zoom, self.cfg.side_pane_width, |ui| {
            uizoom::with_zoom(ui, uizoom::Part::Pane, |ui| self.pane_content(ui));
        });
        if width != self.cfg.side_pane_width {
            self.cfg.side_pane_width = width;
            self.cfg_dirty = true;
        }
    }

    /// The buttons: a click on a pane shows it, a click on the shown one hides the pane.
    fn pane_strip(&mut self, ui: &mut egui::Ui) {
        let mut chosen = None;
        ui.vertical_centered(|ui| {
            ui.add_space(uizoom::px(ui.ctx(), 4.0));
            for pane in &self.panes {
                let active = self.cfg.side_pane_visible && self.cfg.side_pane_active == pane.id();
                let tint = if active {
                    ui.visuals().selection.stroke.color
                } else {
                    ui.visuals().text_color()
                };
                let icon_size = uizoom::px(ui.ctx(), STRIP_ICON);
                let Some(icon) = crate::icons::image(pane.id(), icon_size, tint) else {
                    continue;
                };
                let button = egui::Button::image(icon)
                    .selected(active)
                    .min_size(egui::Vec2::splat(icon_size + uizoom::px(ui.ctx(), 8.0)));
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
        let live = self.types_here();
        let Some(doc) = self.win.doc_mut(&mut self.tabs) else {
            return;
        };
        let mut ctx = PaneContext {
            doc: doc.id,
            pages: &doc.pages,
            current_page: doc.view.current,
            revisions: &doc.revisions,
            state: &mut doc.pane,
            edit: &mut doc.edit,
            live,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::window_state::WinId;

    /// A frame of a window with the pane; returns the setting and the width of the pane.
    fn frame(ctx: &egui::Context, window: u32, setting: f32) -> (f32, f32) {
        let viewport = WinId(window).viewport();
        let input = egui::RawInput {
            viewport_id: viewport,
            viewports: std::iter::once((viewport, egui::ViewportInfo::default())).collect(),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let mut out = (0.0, 0.0);
        let output = ctx.run_ui(input, |ui| {
            let before = ui.available_width();
            let setting = pane_panel(ui, 1.0, setting, |ui| {
                ui.take_available_space();
            });
            out = (setting, before - ui.available_width());
        });
        output.drop_without_applying_deltas();
        out
    }

    #[test]
    fn the_pane_of_every_window_follows_the_width_of_the_settings() {
        let ctx = egui::Context::default();
        for window in [0, 1, 0, 1] {
            let (setting, width) = frame(&ctx, window, 220.0);
            assert_eq!(setting, 220.0);
            assert!((width - 220.0).abs() < 1.0, "{width}");
        }
        // It was dragged wider in one window: the other one takes it over, and neither writes its
        // old width back.
        for window in [1, 0, 1, 0] {
            let (setting, width) = frame(&ctx, window, 300.0);
            assert_eq!(setting, 300.0, "window {window}");
            assert!((width - 300.0).abs() < 1.0, "window {window}: {width}");
        }
    }
}
