//! The find bar under the tabs: the text box, the options, the scope (this document / all open
//! documents / the PDF files of a folder), next / previous hit, the results button and the count.

use crate::app::*;
use crate::pdf::text::MAX_HITS;

/// What a count of hits does not cover: the hit limit and pages searched only in part. Appended
/// to the count; empty when there is nothing to say.
pub(in crate::app) fn limit_notes(limited: bool, cut_pages: usize) -> String {
    let mut text = String::new();
    if limited {
        text += &format!(" – {}", t!("find.limit", max = MAX_HITS));
    }
    if cut_pages > 0 {
        text += &format!(" – {}", t!("find.cut_pages", pages = cut_pages));
    }
    text
}

impl App {
    pub(in crate::app) fn find_bar(&mut self, ui: &mut egui::Ui) {
        let folder = self.cfg.find_scope == FindScope::Folder;
        let mut restart = false;
        let mut step = None;
        let mut close = false;
        let mut search_folder = false;
        ui.horizontal(|ui| {
            let field = egui::TextEdit::singleline(&mut self.win.find_input)
                .hint_text(t!("find.placeholder"))
                .desired_width(uizoom::px(ui.ctx(), 220.0));
            let response = ui.add(field);
            if std::mem::take(&mut self.win.find_focus) {
                response.request_focus();
            }
            // A folder is searched on Enter, not on every key (it would reopen every file).
            if response.changed() && !folder {
                restart = true;
            }
            if response.has_focus() || response.lost_focus() {
                // Esc is consumed: whatever runs later in the frame must not act on it too (#168).
                let (enter, shift, escape) = ui.input_mut(|i| {
                    (
                        i.key_pressed(egui::Key::Enter),
                        i.modifiers.shift,
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                    )
                });
                if enter && folder && !shift {
                    search_folder = true;
                    response.request_focus();
                } else if enter {
                    step = Some(!shift);
                    response.request_focus();
                }
                close |= escape;
            }
            for (value, key) in [
                (&mut self.cfg.find_match_case, "find.match_case"),
                (&mut self.cfg.find_whole_words, "find.whole_words"),
                (&mut self.cfg.find_regex, "find.regex"),
            ] {
                if ui.checkbox(value, t!(key)).changed() {
                    self.cfg_dirty = true;
                    restart = !folder;
                }
            }
            self.scope_combo(ui, &mut restart);
            for (forward, icon, key) in [
                (false, "prev_page", "find.prev"),
                (true, "next_page", "find.next"),
            ] {
                let tint = ui.visuals().text_color();
                if let Some(img) = crate::icons::image(icon, uizoom::px(ui.ctx(), 14.0), tint)
                    && ui
                        .add(egui::Button::image(img))
                        .on_hover_text(t!(key))
                        .clicked()
                {
                    step = Some(forward);
                }
            }
            if folder {
                if self.folder_find.active() && self.folder_find.by == self.win.id {
                    if ui.button(t!("find.stop")).clicked() {
                        self.stop_folder_find();
                    }
                } else if ui.button(t!("find.search")).clicked() {
                    search_folder = true;
                }
            }
            if ui.button(t!("find.results")).clicked() {
                self.find_results.open_from(self.win.id, false);
            }
            self.find_count_label(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("✕").on_hover_text(t!("find.close")).clicked() {
                    close = true;
                }
            });
        });
        if folder {
            self.folder_row(ui);
            // Also here: the results window may be closed during a search.
            if let Some(doc) = self.folder_slow_line(ui) {
                self.skip_folder_file(doc);
                ui.ctx().request_repaint();
            }
        }
        if close {
            self.close_find();
        } else if search_folder {
            self.start_folder_find(&ui.ctx().clone());
        } else if restart {
            self.start_find();
        } else if let Some(forward) = step {
            self.find_step(forward);
        }
    }

    fn scope_combo(&mut self, ui: &mut egui::Ui, restart: &mut bool) {
        let key = |scope| match scope {
            FindScope::Document => "find.scope_doc",
            FindScope::AllOpen => "find.scope_all",
            FindScope::Folder => "find.scope_folder",
        };
        egui::ComboBox::from_id_salt("find_scope")
            .selected_text(t!(key(self.cfg.find_scope)))
            .width(uizoom::px(ui.ctx(), 170.0))
            .show_ui(ui, |ui| {
                for scope in [FindScope::Document, FindScope::AllOpen, FindScope::Folder] {
                    if ui
                        .selectable_value(&mut self.cfg.find_scope, scope, t!(key(scope)))
                        .clicked()
                    {
                        self.cfg_dirty = true;
                        *restart = true; // ends a search of another scope
                        if scope != FindScope::Document {
                            self.find_results.open_from(self.win.id, false);
                        }
                    }
                }
            });
    }

    /// The second line of the bar in the folder scope: the folder and whether to look into its
    /// subfolders.
    fn folder_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(t!("find.folder"));
            let field = egui::TextEdit::singleline(&mut self.cfg.find_folder)
                .hint_text(t!("find.folder_hint"))
                .desired_width(uizoom::px(ui.ctx(), 360.0));
            if ui.add(field).changed() {
                self.cfg_dirty = true;
            }
            if ui.button(t!("find.browse")).clicked() {
                let mut dialog = rfd::FileDialog::new().set_title(t!("find.pick_folder"));
                let current = std::path::Path::new(self.cfg.find_folder.trim());
                if current.is_dir() {
                    dialog = dialog.set_directory(current);
                }
                if let Some(dir) = crate::modal::pick_folder(dialog) {
                    self.cfg.find_folder = dir.to_string_lossy().into_owned();
                    self.cfg_dirty = true;
                }
            }
            if ui
                .checkbox(&mut self.cfg.find_subfolders, t!("find.subfolders"))
                .changed()
            {
                self.cfg_dirty = true;
            }
        });
    }

    /// "n of m" for the shown document, or the summary of the search over several documents.
    fn find_count_label(&mut self, ui: &mut egui::Ui) {
        if !self.find_query().is_empty()
            && let Err(error) = self.find_matcher()
        {
            let color = ui.visuals().error_fg_color;
            ui.colored_label(color, t!("find.bad_regex"))
                .on_hover_text(error);
            return;
        }
        match self.cfg.find_scope {
            FindScope::AllOpen if self.finds_in_all() => {
                ui.label(self.find_all_summary());
                if self.find_all.running() {
                    ui.add(egui::Spinner::new().size(uizoom::px(ui.ctx(), 14.0)));
                }
                return;
            }
            FindScope::Folder if self.finds_in_folder() => {
                ui.label(self.folder_summary());
                if self.folder_find.active() {
                    ui.add(egui::Spinner::new().size(uizoom::px(ui.ctx(), 14.0)));
                }
                return;
            }
            _ => {}
        }
        let Some(doc) = self.doc() else { return };
        let find = &doc.find;
        if !find.is_for(self.find_query(), self.find_options()) {
            return;
        }
        let text = if find.total() == 0 {
            if find.running {
                String::new()
            } else {
                t!("find.none")
            }
        } else if find.running {
            t!(
                "find.count_running",
                current = find.current_number(),
                total = find.total()
            )
        } else {
            t!(
                "find.count",
                current = find.current_number(),
                total = find.total()
            )
        };
        ui.label(text + &limit_notes(find.limited, find.cut_pages));
        if find.running {
            ui.add(egui::Spinner::new().size(uizoom::px(ui.ctx(), 14.0)));
        }
    }
}
