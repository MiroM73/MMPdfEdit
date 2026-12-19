//! The Preferences window (Home -> Preferences, Ctrl+K): a list of categories on the left with a
//! search box, the settings of the chosen category on the right in titled sections, modelled on
//! PDF-XChange Editor. Every change is applied and saved at once. All settings of the application
//! are added here step by step (a category and its sections), the window is a tool window
//! (`native_window.rs`).

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::view::ViewMode;

/// The categories of the list, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum PrefCategory {
    General,
    Documents,
    PageDisplay,
}

impl PrefCategory {
    const ALL: [PrefCategory; 3] = [Self::General, Self::Documents, Self::PageDisplay];

    fn label(self) -> &'static str {
        match self {
            Self::General => "prefs.cat.general",
            Self::Documents => "prefs.cat.documents",
            Self::PageDisplay => "prefs.cat.page_display",
        }
    }

    /// The labels of the settings of the category (the search looks at them too).
    fn keywords(self) -> &'static [&'static str] {
        match self {
            Self::General => &[
                "prefs.language",
                "prefs.theme",
                "prefs.separate_windows",
                "prefs.animations",
                "lang.reload",
                "update.when",
                "prefs.log_file_names",
            ],
            Self::Documents => &[
                "prefs.restore_session",
                "prefs.single_instance",
                "prefs.sec.links",
                "prefs.web_links",
                "prefs.recovery",
                "prefs.sec.comments",
                "prefs.comment_author",
                "prefs.recent_max",
                "prefs.recent_full_path",
                "prefs.recent_hide_missing",
                "prefs.clear_recent",
            ],
            Self::PageDisplay => &["prefs.view_mode", "prefs.tile_cache", "prefs.pointer_size"],
        }
    }

    /// Whether the category matches the text typed into the search box.
    fn matches(self, needle: &str) -> bool {
        let needle = needle.trim().to_lowercase();
        needle.is_empty()
            || std::iter::once(self.label())
                .chain(self.keywords().iter().copied())
                .any(|key| t!(key).to_lowercase().contains(&needle))
    }
}

impl App {
    pub(in crate::app) fn preferences_window(&mut self, ctx: &egui::Context) {
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("prefs.title"),
            default_size: [720.0, 480.0],
            min_size: [520.0, 340.0],
            on_top: false,
        };
        // The window and its geometry are taken out of `self`, so the content may use `self`.
        let mut window = std::mem::replace(&mut self.preferences, ToolWindow::new("preferences"));
        let mut state = std::mem::take(&mut self.cfg.preferences_window);
        let before = state.clone();
        window.show(ctx, native, &spec, &mut state, |ui| self.preferences_ui(ui));
        self.preferences = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.preferences_window = state;
    }

    fn preferences_ui(&mut self, ui: &mut egui::Ui) {
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(190.0, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.pref_search)
                            .hint_text(t!("prefs.find"))
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(4.0);
                    let search = self.pref_search.clone();
                    for cat in PrefCategory::ALL {
                        if !cat.matches(&search) {
                            continue;
                        }
                        let selected = self.pref_category == cat;
                        let width = ui.available_width();
                        if ui
                            .add_sized(
                                [width, 26.0],
                                egui::Button::selectable(selected, t!(cat.label())),
                            )
                            .clicked()
                        {
                            self.pref_category = cat;
                        }
                    }
                },
            );
            ui.separator();
            ui.vertical(|ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.pref_category {
                        PrefCategory::General => self.prefs_general(ui),
                        PrefCategory::Documents => self.prefs_documents(ui),
                        PrefCategory::PageDisplay => self.prefs_page_display(ui),
                    });
            });
        });
    }

    fn prefs_general(&mut self, ui: &mut egui::Ui) {
        section(ui, "prefs.sec.appearance", |ui| {
            ui.horizontal(|ui| {
                ui.label(t!("prefs.language"));
                let current = if self.cfg.language.is_empty() {
                    t!("lang.auto")
                } else {
                    i18n::available()
                        .into_iter()
                        .find(|l| l.code == self.cfg.language)
                        .map_or_else(|| self.cfg.language.clone(), |l| l.name)
                };
                let mut chosen = None;
                egui::ComboBox::from_id_salt(egui::Id::unique("pref_language"))
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(self.cfg.language.is_empty(), t!("lang.auto"))
                            .clicked()
                        {
                            chosen = Some(String::new());
                        }
                        for l in i18n::available() {
                            if ui
                                .selectable_label(self.cfg.language == l.code, &l.name)
                                .clicked()
                            {
                                chosen = Some(l.code.clone());
                            }
                        }
                    });
                if let Some(code) = chosen {
                    self.set_language(&code, false);
                }
                if ui.button(t!("lang.reload")).clicked() {
                    let code = self.cfg.language.clone();
                    self.set_language(&code, true);
                }
            });
            ui.horizontal(|ui| {
                ui.label(t!("prefs.theme"));
                let mut chosen = None;
                let key = |v: &str| match v {
                    "light" => "theme.light",
                    "dark" => "theme.dark",
                    _ => "theme.system",
                };
                egui::ComboBox::from_id_salt(egui::Id::unique("pref_theme"))
                    .selected_text(t!(key(&self.cfg.theme)))
                    .show_ui(ui, |ui| {
                        for v in ["system", "light", "dark"] {
                            if ui
                                .selectable_label(self.cfg.theme == v, t!(key(v)))
                                .clicked()
                            {
                                chosen = Some(v);
                            }
                        }
                    });
                if let Some(v) = chosen {
                    self.cfg.theme = v.to_owned();
                    self.apply_theme(ui.ctx());
                    self.cfg_dirty = true;
                }
            });
        });
        section(ui, "prefs.sec.windows", |ui| {
            if ui
                .checkbox(&mut self.cfg.separate_windows, t!("prefs.separate_windows"))
                .changed()
            {
                self.cfg_dirty = true;
            }
            ui.weak(t!("prefs.separate_windows.hint"));
            if ui
                .checkbox(&mut self.cfg.animations, t!("prefs.animations"))
                .changed()
            {
                self.cfg_dirty = true;
            }
            ui.weak(t!("prefs.animations.hint"));
        });
        section(ui, "prefs.sec.updates", |ui| self.update_when_ui(ui));
        section(ui, "prefs.sec.diagnostics", |ui| {
            if ui
                .checkbox(&mut self.cfg.log_file_names, t!("prefs.log_file_names"))
                .changed()
            {
                crate::diag::set_file_names(self.cfg.log_file_names);
                self.cfg_dirty = true;
            }
            ui.weak(t!("prefs.log_file_names.hint"));
        });
    }

    fn prefs_documents(&mut self, ui: &mut egui::Ui) {
        section(ui, "prefs.sec.open", |ui| {
            let mut changed = false;
            changed |= ui
                .checkbox(&mut self.cfg.restore_session, t!("prefs.restore_session"))
                .changed();
            changed |= ui
                .checkbox(&mut self.cfg.single_instance, t!("prefs.single_instance"))
                .changed();
            ui.weak(t!("prefs.restart_hint"));
            self.cfg_dirty |= changed;
        });
        section(ui, "prefs.sec.links", |ui| {
            use crate::config::WebLinks;
            ui.horizontal(|ui| {
                ui.label(t!("prefs.web_links"));
                let key = |v: WebLinks| match v {
                    WebLinks::Ask => "prefs.web_links.ask",
                    WebLinks::Open => "prefs.web_links.open",
                    WebLinks::Never => "prefs.web_links.never",
                };
                egui::ComboBox::from_id_salt(egui::Id::unique("pref_web_links"))
                    .selected_text(t!(key(self.cfg.web_links)))
                    .show_ui(ui, |ui| {
                        for v in [WebLinks::Ask, WebLinks::Open, WebLinks::Never] {
                            if ui
                                .selectable_label(self.cfg.web_links == v, t!(key(v)))
                                .clicked()
                            {
                                self.cfg.web_links = v;
                                self.cfg_dirty = true;
                            }
                        }
                    });
            });
            ui.weak(t!("prefs.web_links.hint"));
        });
        section(ui, "prefs.sec.recovery", |ui| {
            if ui
                .checkbox(&mut self.cfg.recovery, t!("prefs.recovery"))
                .changed()
            {
                self.cfg_dirty = true;
                if !self.cfg.recovery {
                    self.recovery_turned_off();
                }
            }
            ui.weak(t!("prefs.recovery.hint"));
        });
        section(ui, "prefs.sec.comments", |ui| {
            ui.horizontal(|ui| {
                ui.label(t!("prefs.comment_author"));
                let changed = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.cfg.comment_author)
                            .hint_text(t!("prefs.comment_author.empty"))
                            .desired_width(240.0),
                    )
                    .changed();
                self.cfg_dirty |= changed;
            });
            ui.weak(t!("prefs.comment_author.hint"));
            ui.horizontal(|ui| {
                ui.label(t!("prefs.stamp_max_px"));
                let changed = ui
                    .add(egui::DragValue::new(&mut self.cfg.stamp_max_px).range(0..=20_000))
                    .changed();
                self.cfg_dirty |= changed;
            });
            ui.weak(t!("prefs.stamp_max_px.hint"));
        });
        section(ui, "prefs.sec.recent", |ui| {
            ui.horizontal(|ui| {
                ui.label(t!("prefs.recent_max"));
                let changed = ui
                    .add(
                        egui::DragValue::new(&mut self.cfg.max_recent_files)
                            .range(0..=crate::config::MAX_RECENT_FILES_LIMIT),
                    )
                    .changed();
                if changed {
                    self.cfg.trim_recent();
                    self.cfg_dirty = true;
                }
            });
            let mut changed = ui
                .checkbox(&mut self.cfg.recent_full_path, t!("prefs.recent_full_path"))
                .changed();
            changed |= ui
                .checkbox(
                    &mut self.cfg.recent_hide_missing,
                    t!("prefs.recent_hide_missing"),
                )
                .changed();
            self.cfg_dirty |= changed;
            ui.add_space(4.0);
            let has_recent = !self.cfg.recent_files.is_empty();
            if ui
                .add_enabled(has_recent, egui::Button::new(t!("prefs.clear_recent")))
                .clicked()
            {
                self.cfg.recent_files.clear();
                self.cfg_dirty = true;
            }
        });
    }

    fn prefs_page_display(&mut self, ui: &mut egui::Ui) {
        section(ui, "prefs.sec.view", |ui| {
            ui.horizontal(|ui| {
                ui.label(t!("prefs.view_mode"));
                // The mode new documents start with; a change also applies to the active one.
                let before = self.default_view_mode();
                let mut mode = before;
                for (m, key) in [
                    (ViewMode::Continuous, "menu.view.continuous"),
                    (ViewMode::Single, "menu.view.single_page"),
                    (
                        ViewMode::TwoPagesContinuous,
                        "menu.view.two_pages_continuous",
                    ),
                    (ViewMode::TwoPages, "menu.view.two_pages"),
                ] {
                    ui.radio_value(&mut mode, m, t!(key));
                }
                if mode != before {
                    self.set_view_mode_chosen(mode);
                }
            });
            let mut cover = self.cfg.two_page_cover;
            if ui
                .checkbox(&mut cover, t!("menu.view.cover_page"))
                .changed()
            {
                self.toggle_two_page_cover_chosen();
            }
            ui.horizontal(|ui| {
                ui.label(t!("prefs.presentation_advance"));
                let changed = ui
                    .add(
                        egui::DragValue::new(&mut self.cfg.presentation_advance_secs)
                            .range(0..=3600)
                            .suffix(" s"),
                    )
                    .on_hover_text(t!("prefs.presentation_advance.hint"))
                    .changed();
                self.cfg_dirty |= changed;
            });
            ui.horizontal(|ui| {
                ui.label(t!("prefs.tile_cache"));
                let changed = ui
                    .add(
                        egui::DragValue::new(&mut self.cfg.tile_cache_mb)
                            .range(16..=2048)
                            .suffix(" MB"),
                    )
                    .changed();
                self.cfg_dirty |= changed;
            });
            ui.weak(t!("prefs.tile_cache.hint"));
            ui.horizontal(|ui| {
                ui.label(t!("prefs.pointer_size"));
                let changed = ui
                    .add(
                        egui::Slider::new(
                            &mut self.cfg.pointer_size_percent,
                            crate::cursors::MIN_PERCENT..=crate::cursors::MAX_PERCENT,
                        )
                        .suffix(" %"),
                    )
                    .changed();
                self.cfg_dirty |= changed;
                if ui.button(t!("prefs.pointer_size.reset")).clicked() {
                    self.cfg.pointer_size_percent = crate::cursors::DEFAULT_PERCENT;
                    self.cfg_dirty = true;
                }
            });
            crate::cursors::preview(ui, self.cfg.pointer_size_percent);
            ui.weak(t!("prefs.pointer_size.hint"));
        });
    }
}

/// A titled group of settings.
fn section(ui: &mut egui::Ui, title_key: &str, content: impl FnOnce(&mut egui::Ui)) {
    ui.label(egui::RichText::new(t!(title_key)).strong());
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        content(ui);
    });
    ui.add_space(8.0);
}
