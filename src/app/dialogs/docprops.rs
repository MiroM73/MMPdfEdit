//! The windows of the tab menu (#87): Rename and Document Properties (tool windows).

use crate::app::edits::message;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::tabmenu::PropertiesState;
use crate::app::*;
use crate::editing::Phase;
use crate::pdf::fileinfo;

impl App {
    pub(in crate::app) fn rename_window(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.rename.take() else {
            return;
        };
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("tabmenu.rename_title"),
            default_size: [420.0, 130.0],
            min_size: [300.0, 110.0],
            on_top: true,
        };
        let mut window = std::mem::replace(&mut self.rename_win, ToolWindow::new("rename"));
        let mut geometry = std::mem::take(&mut self.cfg.rename_window);
        let before = geometry.clone();
        let (mut ok, mut cancel) = (false, false);
        window.show(ctx, native, &spec, &mut geometry, |ui| {
            let edit =
                ui.add(egui::TextEdit::singleline(&mut state.input).desired_width(f32::INFINITY));
            if state.focus {
                edit.request_focus();
                state.focus = false;
            }
            if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                ok = true;
            }
            if let Some(error) = &state.error {
                ui.colored_label(egui::Color32::from_rgb(230, 150, 40), error);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ok |= ui.button(t!("tabmenu.rename_ok")).clicked();
                cancel = ui.button(t!("tabmenu.cancel")).clicked();
            });
        });
        if ok {
            match self.rename_to(state.doc, &state.input) {
                Ok(()) => cancel = true,
                Err(e) => state.error = Some(e),
            }
        }
        if cancel {
            window.close();
        }
        if geometry != before {
            self.cfg_dirty = true;
        }
        self.cfg.rename_window = geometry;
        self.rename = window.is_open().then_some(state);
        self.rename_win = window;
    }

    pub(in crate::app) fn properties_window(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.properties.take() else {
            return;
        };
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("props.title"),
            default_size: [520.0, 430.0],
            min_size: [380.0, 300.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.properties_win, ToolWindow::new("props"));
        let mut geometry = std::mem::take(&mut self.cfg.properties_window);
        let before = geometry.clone();
        let mut open_folder = false;
        let mut apply = false;
        let mut unlock = false;
        // What the permissions of the document forbid (#172).
        let restrictions: Vec<String> = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .find(|d| d.id == state.doc)
            .map(|d| d.rights.denied().into_iter().map(|key| t!(key)).collect())
            .unwrap_or_default();
        window.show(ctx, native, &spec, &mut geometry, |ui| {
            let name = state
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let location = state
                .path
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            props_grid(ui, |ui| {
                row(ui, &t!("props.file_name"), &name);
                open_folder = location_row(ui, &t!("props.location"), &location).clicked;
                match &state.result {
                    Some(Ok(p)) => {
                        let size = p.file_size.map(size_text).unwrap_or_default();
                        row(ui, &t!("props.file_size"), &size);
                        if let Some(f) = state.fields.as_mut() {
                            edit_row(ui, &t!("props.title_field"), &mut f.title);
                            edit_row(ui, &t!("props.author"), &mut f.author);
                            edit_row(ui, &t!("props.subject"), &mut f.subject);
                            edit_row(ui, &t!("props.keywords"), &mut f.keywords);
                        }
                        row(ui, &t!("props.producer"), &p.producer);
                        row(ui, &t!("props.application"), &p.creator);
                        row(ui, &t!("props.version"), &p.version);
                        row(ui, &t!("props.created"), &p.created);
                        row(ui, &t!("props.modified"), &p.modified);
                    }
                    Some(Err(e)) => {
                        row(ui, &t!("props.error"), e);
                    }
                    None => {
                        row(ui, "", &t!("props.reading"));
                    }
                }
                row(ui, &t!("props.pages"), &state.pages.to_string());
                if let Some((w, h)) = state.page_size {
                    row(ui, &t!("props.page_size"), &fileinfo::page_size_text(w, h));
                }
                if !restrictions.is_empty() {
                    row(ui, &t!("props.restrictions"), &restrictions.join(", "));
                }
            });
            if !restrictions.is_empty() {
                ui.add_space(6.0);
                unlock = ui.button(t!("unlock.button")).clicked();
            }
            if let (Some(Ok(p)), Some(f)) = (&state.result, &state.fields) {
                let same = f.cleaned()
                    == crate::pdf::edit::InfoFields {
                        title: p.title.clone(),
                        author: p.author.clone(),
                        subject: p.subject.clone(),
                        keywords: p.keywords.clone(),
                    };
                ui.add_space(6.0);
                apply = ui
                    .add_enabled(
                        !same && state.queued.is_none(),
                        egui::Button::new(t!("props.apply")),
                    )
                    .on_disabled_hover_text(t!("props.apply_hint"))
                    .clicked();
            }
        });
        if unlock
            && let Some(index) = self
                .tabs
                .iter()
                .position(|t| t.doc.as_ref().is_some_and(|d| d.id == state.doc))
        {
            self.activate_tab(index);
            self.open_unlock_dialog();
        }
        if apply && let Some(fields) = state.fields.clone() {
            self.apply_info(&mut state, fields);
        }
        self.send_queued_info(&mut state);
        if open_folder
            && let Some(dir) = state.path.parent()
            && let Err(e) = open::that_detached(dir)
        {
            self.info(t!("tabmenu.folder_failed", error = e));
        }
        if geometry != before {
            self.cfg_dirty = true;
        }
        self.cfg.properties_window = geometry;
        self.properties = window.is_open().then_some(state);
        self.properties_win = window;
    }
}

impl App {
    /// Properties → Apply: asks for the new entries; a document that is not prepared for editing
    /// yet is prepared first (the request goes when it is ready).
    fn apply_info(&mut self, state: &mut PropertiesState, fields: crate::pdf::edit::InfoFields) {
        let id = state.doc;
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        if let Some(error) = doc.edit.failure.as_ref() {
            let text = message(error);
            self.info(text);
            return;
        }
        if !doc.edit.pages_allowed {
            self.info(t!("edit.error.pages_forbidden"));
            return;
        }
        if doc.edit.phase == Phase::Ready {
            if !doc.edit.request_info(fields) {
                self.info(t!("edit.error.busy"));
            }
        } else {
            state.queued = Some(fields);
            self.prepare_session(id);
        }
    }

    fn send_queued_info(&mut self, state: &mut PropertiesState) {
        if state.queued.is_none() {
            return;
        }
        let Some(doc) = self.doc_by_id(state.doc) else {
            state.queued = None;
            return;
        };
        if let Some(error) = doc.edit.failure.as_ref() {
            let text = message(error);
            state.queued = None;
            self.info(text);
        } else if doc.edit.phase == Phase::Ready
            && let Some(fields) = state.queued.take()
        {
            doc.edit.request_info(fields);
        }
    }
}

fn edit_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.label(egui::RichText::new(label).weak());
    ui.add(egui::TextEdit::singleline(value).desired_width(uizoom::px(ui.ctx(), 260.0)));
    ui.end_row();
}

fn size_text(bytes: u64) -> String {
    fileinfo::size_text(bytes)
}

fn row(ui: &mut egui::Ui, label: &str, value: &str) -> egui::Rect {
    ui.label(egui::RichText::new(label).weak());
    let rect = ui.add(egui::Label::new(value).wrap().selectable(true)).rect;
    ui.end_row();
    rect
}

/// The grid of the properties window. Its last column gets the width that is left of the window
/// (egui measures the other columns from the previous frame), which the wrapping values use.
fn props_grid(ui: &mut egui::Ui, add_rows: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new("props_grid")
        .num_columns(2)
        .spacing([16.0, 4.0])
        .show(ui, add_rows);
}

/// Where the *Location* row put its parts.
struct LocationRow {
    /// The "open folder" button was clicked.
    clicked: bool,
    text: egui::Rect,
    button: egui::Rect,
}

/// The *Location* row: the wrapping path and the small "open folder" button after it. The path
/// is limited to the width left of the button; a plain `ui.horizontal` would give the label the
/// whole line and push the button out of the window.
fn location_row(ui: &mut egui::Ui, label: &str, location: &str) -> LocationRow {
    ui.label(egui::RichText::new(label).weak());
    let mut out = LocationRow {
        clicked: false,
        text: egui::Rect::NOTHING,
        button: egui::Rect::NOTHING,
    };
    ui.horizontal_top(|ui| {
        let font = egui::TextStyle::Button.resolve(ui.style());
        let glyph = ui.fonts_mut(|f| {
            f.layout_no_wrap("📂".into(), font, egui::Color32::PLACEHOLDER)
                .size()
                .x
        });
        // small_button: padding 2 px on both sides, plus the gap and a little slack.
        let button_width = glyph + 4.0 + ui.spacing().item_spacing.x + 6.0;
        let text_width = (ui.available_width() - button_width).max(60.0);
        ui.scope(|ui| {
            ui.set_max_width(text_width);
            out.text = ui
                .add(egui::Label::new(location).wrap().selectable(true))
                .rect;
        });
        let button = ui
            .small_button("📂")
            .on_hover_text(t!("tabmenu.open_folder"));
        out.clicked = button.clicked();
        out.button = button.rect;
    });
    ui.end_row();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH: &str = "C:\\Users\\someone\\Documents\\Projects\\A very long folder name with spaces\\Reports and invoices 2026\\Quarter three\\Final";
    const TITLE: &str = "Quarterly report of the regional offices with the full list of appendices and the notes of the audit committee";

    struct Measured {
        title: egui::Rect,
        location: egui::Rect,
        button: egui::Rect,
        /// The value of the row below the location.
        below: egui::Rect,
        grid: egui::Rect,
        line: f32,
    }

    /// Runs the grid for several frames in a window of `width` points; returns the last frame.
    fn run(ctx: &egui::Context, width: f32, path: &str, title: &str) -> Measured {
        let mut result = None;
        for _ in 0..6 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 600.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let (mut t, mut l, mut below) = (egui::Rect::NOTHING, None, egui::Rect::NOTHING);
                props_grid(ui, |ui| {
                    t = row(ui, "Title", title);
                    l = Some(location_row(ui, "Location", path));
                    below = row(ui, "Pages", "12");
                });
                let l = l.unwrap();
                let line = ui.text_style_height(&egui::TextStyle::Body);
                result = Some(Measured {
                    title: t,
                    location: l.text,
                    button: l.button,
                    below,
                    grid: ui.min_rect(),
                    line,
                });
            });
            output.textures_delta.clear();
        }
        result.unwrap()
    }

    fn lines(rect: egui::Rect, line: f32) -> usize {
        (rect.height() / line).round() as usize
    }

    #[test]
    fn long_values_wrap_to_the_window_width_and_reflow() {
        let ctx = egui::Context::default();
        let wide = run(&ctx, 700.0, PATH, TITLE);
        let narrow = run(&ctx, 350.0, PATH, TITLE);
        let wide_again = run(&ctx, 700.0, PATH, TITLE);
        for (m, width) in [(&wide, 700.0), (&narrow, 350.0), (&wide_again, 700.0)] {
            // The rows do not overlap.
            assert!(
                m.title.bottom() <= m.location.top() && m.location.bottom() <= m.below.top(),
                "title {:?} location {:?} below {:?}",
                m.title,
                m.location,
                m.below
            );
            // Everything stays inside the window, the button next to the path.
            assert!(m.grid.right() <= width + 0.5, "grid {:?}", m.grid);
            assert!(m.button.right() <= width + 0.5, "button {:?}", m.button);
            // A wrapped value uses most of the line, not a narrow column.
            assert!(m.title.width() > width * 0.5, "title {:?}", m.title);
            assert!(
                m.location.width() > width * 0.4,
                "location {:?}",
                m.location
            );
        }
        assert!(lines(narrow.title, narrow.line) > lines(wide.title, wide.line));
        assert!(lines(narrow.location, narrow.line) > lines(wide.location, wide.line));
        assert!(lines(wide.title, wide.line) <= 3);
        // Back to the wide window: the same layout, no growth from frame to frame.
        assert_eq!(wide.grid, wide_again.grid);
        assert_eq!(wide.title, wide_again.title);
    }

    #[test]
    fn short_values_keep_their_natural_size() {
        let ctx = egui::Context::default();
        let m = run(&ctx, 700.0, "C:\\docs", "Short");
        assert_eq!(lines(m.title, m.line), 1);
        assert_eq!(lines(m.location, m.line), 1);
        assert!(m.title.width() < 100.0 && m.location.width() < 100.0);
        assert!(m.button.left() - m.location.right() < 20.0);
    }
}
