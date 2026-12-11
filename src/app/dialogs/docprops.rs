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
            egui::Grid::new("props_grid")
                .num_columns(2)
                .spacing([16.0, 4.0])
                .show(ui, |ui| {
                    row(ui, &t!("props.file_name"), &name);
                    ui.label(egui::RichText::new(t!("props.location")).weak());
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(&location).wrap().selectable(true));
                        open_folder = ui
                            .small_button("📂")
                            .on_hover_text(t!("tabmenu.open_folder"))
                            .clicked();
                    });
                    ui.end_row();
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
                });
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
    ui.add(egui::TextEdit::singleline(value).desired_width(260.0));
    ui.end_row();
}

fn size_text(bytes: u64) -> String {
    fileinfo::size_text(bytes)
}

fn row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(egui::RichText::new(label).weak());
    ui.add(egui::Label::new(value).wrap().selectable(true));
    ui.end_row();
}
