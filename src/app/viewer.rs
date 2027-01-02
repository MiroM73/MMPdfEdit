//! The central panel: the views of the open document (#114: one, or two of a split document;
//! each is drawn by `viewport.rs`), or what is shown while the active tab has no document.
//!
//! Only the tiles that touch the visible part (plus a margin for scrolling ahead) are asked for;
//! requests that no view wants any more are cancelled, rendered tiles are cached as textures with
//! a memory limit. The whole document is never rendered.

use crate::app::second_view::Shown;
use crate::app::viewport::{FramesDone, ViewFrame, merge_frames};
use crate::app::*;
use crate::panes::PaneState;
use crate::pdf::RenderSpec;
use crate::pdf::service::SLOW;
use crate::previews;
use crate::splitview::{self, SplitDir};
use crate::tools;

impl App {
    /// What the central panel shows while the active tab has no document: nothing open, the file
    /// is being opened, or it failed (with a button to try again).
    fn no_document_view(&mut self, ui: &mut egui::Ui) {
        let Some(tab) = self.active_tab() else {
            ui.centered_and_justified(|ui| {
                ui.weak(t!("viewer.empty"));
            });
            return;
        };
        let mut reopen = false;
        let name = tab.name();
        if tab.opening.is_none() && tab.password.is_some() {
            self.password_form(ui);
            return;
        }
        match (&tab.error, tab.opening) {
            (Some(error), _) => {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.35);
                    ui.colored_label(ui.visuals().warn_fg_color, error);
                    ui.add_space(8.0);
                    reopen = ui.button(t!("tab.reopen")).clicked();
                });
            }
            _ => {
                ui.centered_and_justified(|ui| {
                    ui.weak(t!("tab.opening", file = name));
                });
            }
        }
        if reopen && let Some(index) = self.active() {
            self.start_opening(index);
        }
    }

    /// The form of a document that needs a password; Enter or the button sends it.
    fn password_form(&mut self, ui: &mut egui::Ui) {
        let Some(index) = self.active() else {
            return;
        };
        let name = self.tabs[index].name();
        // The document may ask in two windows: the keys belong to the one worked with (#130).
        let here = self.types_here();
        let Some(prompt) = self.tabs[index].password.as_mut() else {
            return;
        };
        let mut send = false;
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.label(t!("password.prompt", file = name));
            ui.add_space(8.0);
            if prompt.wrong {
                ui.colored_label(ui.visuals().warn_fg_color, t!("password.wrong"));
                ui.add_space(4.0);
            }
            let edit = ui.add(
                egui::TextEdit::singleline(&mut prompt.input)
                    .password(true)
                    .hint_text(t!("password.label"))
                    .desired_width(240.0),
            );
            if here && std::mem::take(&mut prompt.focus) {
                edit.request_focus();
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(8.0);
            let button = ui.add_enabled(
                !prompt.input.is_empty(),
                egui::Button::new(t!("password.open")),
            );
            send = button.clicked() || (enter && !prompt.input.is_empty());
            if enter && !send {
                edit.request_focus();
            }
        });
        if send {
            let password = self.tabs[index].take_password();
            self.start_opening_with(index, password);
        }
    }

    /// Asks what to do when the engine has been busy with the document of the active tab for long
    /// (#27): it may hang, or the page is only very complex. `PdfService` wakes the window for it.
    fn slow_engine_bar(&mut self, ui: &mut egui::Ui) {
        let tab = self.active_tab();
        let Some(id) = tab.and_then(|t| t.doc.as_ref().map(|d| d.id).or(t.opening)) else {
            return;
        };
        let Some(busy) = self.pdf.waiting(id).filter(|busy| *busy >= SLOW) else {
            return;
        };
        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .inner_margin(6.0)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        t!("tab.not_responding", seconds = busy.as_secs()),
                    );
                    let stop = ui.button(t!("tab.stop"));
                    if stop.on_hover_text(t!("tab.stop.hint")).clicked() {
                        self.pdf.stop(id, SLOW);
                    }
                });
            });
    }

    pub(in crate::app) fn central_panel(&mut self, ui: &mut egui::Ui) {
        self.slow_engine_bar(ui);
        if self.win.full_screen.is_none() {
            self.signed_version_bar(ui);
        }
        if self.doc().is_none() {
            self.no_document_view(ui);
            return;
        }
        self.want_form_fields();
        // Full screen and a presentation (#116) show only the focused view (in the scroll area of
        // its half, which knows where it is).
        let split = self.doc().and_then(|d| d.split.as_ref());
        let slot = split.map_or(0, |s| s.focused_slot);
        let split = split
            .filter(|_| self.win.full_screen.is_none())
            .map(|s| (s.dir, s.ratio, s.focused_slot));
        let frames = match split {
            None => vec![self.show_view(ui, true, slot)],
            Some((dir, ratio, focused)) => self.show_split(ui, dir, ratio, focused),
        };
        self.finish_views(ui.ctx(), frames);
        // A turned view (#113) types no text: what began now is dropped, with a word why.
        self.upright_typing_only();
    }

    /// Split View (#114): both views, each in its half. The half clicked or scrolled with the
    /// pointer over it takes the focus first, so that what the pointer does this frame belongs to
    /// the focused view (`doc.view`, the one all commands act on).
    fn show_split(
        &mut self,
        ui: &mut egui::Ui,
        dir: SplitDir,
        ratio: f32,
        focused: usize,
    ) -> Vec<ViewFrame> {
        let area = ui.available_rect_before_wrap();
        let (halves, divider) = splitview::halves(area, dir, ratio);
        let (pointer, active) = ui.input(|i| {
            // Raw wheel events, not the smoothed scroll: that coasts on after the last notch (#165).
            let active = splitview::takes_focus(
                i.pointer.any_pressed(),
                &i.events,
                i.multi_touch().is_some(),
            );
            (i.pointer.hover_pos(), active)
        });
        // A click into a menu or a window over the pages is not a click into a half.
        let pointer = pointer.filter(|pos| {
            let layer = ui.ctx().layer_id_at(*pos);
            layer.is_none_or(|l| l == ui.layer_id())
        });
        let focus = splitview::focus_after(focused, &halves, pointer, active);
        if let Some(tab) = self.win.tab_mut(&mut self.tabs)
            && let Some(doc) = tab.doc.as_mut()
        {
            if focus != focused {
                // The text typed into a field ends as it does when the field loses the focus
                // within one view; the other view has no editor of it (#170).
                doc.edit.finish_field();
                doc.focus_other();
            }
            // The zoom of the tab is the focused view's (the session stores it).
            tab.start_zoom = doc.view.zoom;
        }

        // The divider: dragged, it moves the share of the halves.
        let id = ui.scope_id().with("split_divider");
        let response = ui.interact(divider, id, egui::Sense::drag());
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(match dir {
                SplitDir::Horizontal => egui::CursorIcon::ResizeVertical,
                SplitDir::Vertical => egui::CursorIcon::ResizeHorizontal,
            });
        }
        if response.dragged()
            && let Some(split) = self.doc_mut().and_then(|d| d.split.as_mut())
        {
            split.ratio = splitview::dragged_ratio(area, dir, split.ratio, response.drag_delta());
        }
        let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
        let line = match dir {
            SplitDir::Horizontal => [divider.left_center(), divider.right_center()],
            SplitDir::Vertical => [divider.center_top(), divider.center_bottom()],
        };
        ui.painter().line_segment(line, stroke);

        let mut frames = Vec::with_capacity(2);
        for (slot, half) in halves.into_iter().enumerate() {
            let is_focused = slot == focus;
            // The other view is shown as `doc.view` for the time it is drawn: the layers that
            // keep per-view state (`view_rect`, `hover`, `view_centre`, ...) write into it.
            if !is_focused {
                self.swap_other_view();
            }
            let frame = ui
                .scope_builder(egui::UiBuilder::new().max_rect(half), |ui| {
                    ui.set_clip_rect(half.intersect(ui.clip_rect()));
                    self.show_view(ui, is_focused, slot)
                })
                .inner;
            if !is_focused {
                self.swap_other_view();
            }
            frames.push(frame);
        }
        // The focused view is marked with a thin line in the accent colour.
        let accent = ui.visuals().selection.bg_fill;
        ui.painter().rect_stroke(
            halves[focus],
            0.0,
            egui::Stroke::new(1.5, accent),
            egui::StrokeKind::Inside,
        );
        ui.advance_cursor_after_rect(area);
        frames
    }

    /// Swaps the two views of the active split document without moving the focus.
    fn swap_other_view(&mut self) {
        if let Some(doc) = self.doc_mut()
            && let Some(split) = doc.split.as_mut()
        {
            std::mem::swap(&mut doc.view, &mut split.other);
        }
    }

    /// What is done once a frame for all views: the requests no view wants any more are cancelled,
    /// the previews around the views are prepared, the action of the tool is run.
    fn finish_views(&mut self, ctx: &egui::Context, frames: Vec<ViewFrame>) {
        let dark = self.active_tab().map_or(Dark::Off, |t| t.dark);
        let FramesDone {
            wanted,
            in_view,
            action,
        } = merge_frames(frames);
        let pdf = &self.pdf;
        let snap = self.cfg.measure_snap;
        if let Some(doc) = self.win.doc_mut(&mut self.tabs) {
            // The points the measuring tools snap to: asked once per page (#200).
            doc.edit.set_measure_snap(snap);
            if let Some(page) = doc.edit.snap_wanted() {
                doc.edit.snap_asked(page);
                pdf.page_snap_points(doc.id, page);
            }
            // What is no longer in view is not rendered any more.
            let seats = &doc.seats;
            doc.pending.retain(|spec, token| {
                let elsewhere = || seats.iter().any(|s| s.shown.wanted.contains(spec));
                let keep = wanted.contains(spec) || elsewhere();
                if !keep {
                    token.cancel();
                }
                keep
            });
            let others = doc.seats.iter().filter(|s| !s.shown.in_view.is_empty());
            let windows = 1 + others.count();
            doc.tiles.share(windows);
            doc.pane.thumbs.share(windows);
            // With no tile waiting, prepare the previews of the pages around the views.
            let (around, others) = doc.previews_wanted(&in_view, dark);
            doc.previews.cancel_unwanted(&around, dark, &others);
            if doc.pending.is_empty() {
                let (id, pages, pane) = (doc.id, &doc.pages, &doc.pane);
                let revisions = &doc.revisions;
                let revision = |page| revisions.get(&page).copied().unwrap_or(0);
                let next = doc.previews.next(
                    &around,
                    |page| previews::spec(id, page, pages[page], dark, revision(page)),
                    // A thumbnail from before a change does not count.
                    |page| {
                        thumbnail_of(pane, page, dark).is_some_and(|s| s.revision == revision(page))
                    },
                );
                if let Some(spec) = next {
                    doc.previews.asked(spec, pdf.thumbnail(spec));
                }
            }
            doc.shown = Shown {
                wanted,
                in_view,
                dark,
            };
        }
        if let Some(action) = action {
            self.run_tool_action(ctx, action);
        }
    }

    /// Does what the tool asked for (on the focused view: the half the pointer works in has the
    /// focus by then).
    fn run_tool_action(&mut self, ctx: &egui::Context, action: tools::ToolAction) {
        match action {
            tools::ToolAction::Copy => self.start_copy(ctx),
            tools::ToolAction::AddBookmark => self.start_bookmark_from_selection(ctx),
            tools::ToolAction::Clip(key, op) => self.clip_op(ctx, key, op),
            tools::ToolAction::PasteAt(at) => self.paste_clip(Some(at)),
            tools::ToolAction::DeletePage(page) => self.delete_clicked_page(page),
            tools::ToolAction::DeletePagesWindow(page) => self.open_delete_on(page),
            tools::ToolAction::SaveAttachment(key) => self.save_attachment(ctx, key),
            tools::ToolAction::OpenAttachment(key) => self.open_attachment(ctx, key),
            tools::ToolAction::Mark(kind) => self.start_mark(kind),
            tools::ToolAction::EditComment(key) => self.edit_comment(key),
            tools::ToolAction::PickListed(at) => self.pick_listed(at),
            tools::ToolAction::Command(command) => self.run_action(ctx, command),
            tools::ToolAction::FollowLink(at) => self.follow_link(at),
            tools::ToolAction::CropDrawn { page, rect } => self.crop_drawn(page, rect),
            tools::ToolAction::LinkWindow { key, page, rect } => {
                self.open_link_window(key, page, rect)
            }
            tools::ToolAction::SnapshotDrawn { page, rect } => self.snapshot_drawn(ctx, page, rect),
            tools::ToolAction::SnapshotDpi(dpi) => self.set_snapshot_dpi(dpi),
            tools::ToolAction::SnapshotSave => self.save_snapshot(),
            tools::ToolAction::ZoomToRect { page, rect } => self.zoom_to_rect(page, rect),
            tools::ToolAction::ZoomStep { at, up } => self.zoom_step_at(ctx, at, up),
            tools::ToolAction::Calibrate => self.open_calibrate(),
            tools::ToolAction::FieldWindow => self.open_field_window(),
            tools::ToolAction::FormEdit => self.set_tool(tools::form_design::EDIT_TOOL),
        }
    }
}

/// Writes `message` on a page that cannot be drawn, in the middle of its part in view.
pub(in crate::app) fn paint_message(
    ui: &egui::Ui,
    page: egui::Rect,
    paper: egui::Color32,
    message: &str,
) {
    let seen = page.intersect(ui.clip_rect());
    if !seen.is_positive() {
        return;
    }
    let ink = if paper.intensity() > 0.5 {
        egui::Color32::from_rgb(150, 40, 20)
    } else {
        egui::Color32::from_rgb(255, 160, 130)
    };
    let font = egui::TextStyle::Body.resolve(ui.style());
    let width = (seen.width() - 24.0).max(40.0);
    let text = ui.painter().layout(message.to_owned(), font, ink, width);
    let at = seen.center() - text.size() / 2.0;
    ui.painter().with_clip_rect(seen).galley(at, text, ink);
}

/// The thumbnail the pane has of a page, usable as its preview. The thumbnails show the paper as
/// it is, so not with night reading.
pub(in crate::app) fn thumbnail_of(
    pane: &PaneState,
    page: usize,
    dark: Dark,
) -> Option<RenderSpec> {
    if dark.is_on() {
        return None;
    }
    pane.thumbs
        .keys()
        .filter(|s| s.page == page && s.width == pane.thumb_width_px)
        .max_by_key(|s| s.revision)
        .copied()
}

pub(in crate::app) fn paint_texture(
    ui: &egui::Ui,
    texture: &egui::TextureHandle,
    dest: egui::Rect,
) {
    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    ui.painter()
        .image(texture.id(), dest, uv, egui::Color32::WHITE);
}
