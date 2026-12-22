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
                "prefs.sec.settings_file",
                "prefs.settings.export",
                "prefs.settings.import",
            ],
            Self::Documents => &[
                "prefs.restore_session",
                "prefs.single_instance",
                "prefs.view_history_max",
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
            Self::PageDisplay => &[
                "prefs.view_mode",
                "prefs.tile_cache",
                "prefs.pointer_size",
                "prefs.sec.zoom",
                "prefs.zoom_interface",
                "prefs.zoom_pane",
                "prefs.zoom_windows",
                "prefs.zoom_new",
            ],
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
        let mut out = PrefOut::default();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(uizoom::px(ui.ctx(), 190.0), height),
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
                                [width, uizoom::px(ui.ctx(), 26.0)],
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
                    .show(ui, |ui| {
                        out = category_content(ui, self.pref_category, &mut self.cfg);
                    });
            });
        });
        self.cfg_dirty |= out.dirty;
        for event in out.events {
            self.apply_pref_event(ui.ctx(), event);
        }
    }

    /// The effects of a change that need more than the settings.
    fn apply_pref_event(&mut self, ctx: &egui::Context, event: PrefEvent) {
        match event {
            PrefEvent::Language(code) => self.set_language(&code, false),
            PrefEvent::ReloadLanguage => {
                let code = self.cfg.language.clone();
                self.set_language(&code, true);
            }
            PrefEvent::Theme => self.apply_theme(ctx),
            PrefEvent::LogFileNames => crate::diag::set_file_names(self.cfg.log_file_names),
            PrefEvent::ViewMode(mode) => self.set_view_mode_chosen(mode),
            PrefEvent::TwoPageCover => {
                self.toggle_two_page_cover_chosen();
            }
            PrefEvent::RecoveryOff => self.recovery_turned_off(),
            PrefEvent::ViewHistoryMax => self.apply_history_limit(),
            PrefEvent::ClearPlaces => self.clear_places(),
            PrefEvent::Zoom(part) => self.apply_zoom_setting(ctx, part),
            PrefEvent::ExportSettings(recent) => self.export_settings(recent),
            PrefEvent::ImportSettings => self.import_settings(ctx),
        }
    }
}

/// What a category asks the application to do after the content was drawn.
#[derive(Debug, PartialEq)]
enum PrefEvent {
    Language(String),
    ReloadLanguage,
    Theme,
    LogFileNames,
    ViewMode(ViewMode),
    TwoPageCover,
    RecoveryOff,
    /// The number of remembered places changed (#175).
    ViewHistoryMax,
    /// The list of recent files was cleared: the remembered positions go too (#175).
    ClearPlaces,
    /// A start zoom of the interface, the left pane or the windows changed (#176).
    Zoom(uizoom::Part),
    /// Export the settings to a file (with the recent files, #127) / import them from a file.
    ExportSettings(bool),
    ImportSettings,
}

/// The result of drawing a category: settings changed and the effects to apply.
#[derive(Default)]
struct PrefOut {
    dirty: bool,
    events: Vec<PrefEvent>,
}

/// The settings of one category. Only the settings are needed (the effects come back in the
/// result), so the layout can be tested without a whole `App`.
fn category_content(ui: &mut egui::Ui, category: PrefCategory, cfg: &mut Config) -> PrefOut {
    let mut out = PrefOut::default();
    match category {
        PrefCategory::General => prefs_general(ui, cfg, &mut out),
        PrefCategory::Documents => prefs_documents(ui, cfg, &mut out),
        PrefCategory::PageDisplay => prefs_page_display(ui, cfg, &mut out),
    }
    out
}

// Rows that can be longer than the window are `horizontal_wrapped` (#181): a row that does not
// wrap makes the group wider than the window, and the hints below it wrap at that width.
fn prefs_general(ui: &mut egui::Ui, cfg: &mut Config, out: &mut PrefOut) {
    section(ui, "prefs.sec.appearance", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("prefs.language"));
            let current = if cfg.language.is_empty() {
                t!("lang.auto")
            } else {
                i18n::available()
                    .into_iter()
                    .find(|l| l.code == cfg.language)
                    .map_or_else(|| cfg.language.clone(), |l| l.name)
            };
            let mut chosen = None;
            egui::ComboBox::from_id_salt(egui::Id::unique("pref_language"))
                .selected_text(current)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(cfg.language.is_empty(), t!("lang.auto"))
                        .clicked()
                    {
                        chosen = Some(String::new());
                    }
                    for l in i18n::available() {
                        if ui
                            .selectable_label(cfg.language == l.code, &l.name)
                            .clicked()
                        {
                            chosen = Some(l.code.clone());
                        }
                    }
                });
            if let Some(code) = chosen {
                out.events.push(PrefEvent::Language(code));
            }
            if ui.button(t!("lang.reload")).clicked() {
                out.events.push(PrefEvent::ReloadLanguage);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("prefs.theme"));
            let mut chosen = None;
            let key = |v: &str| match v {
                "light" => "theme.light",
                "dark" => "theme.dark",
                _ => "theme.system",
            };
            egui::ComboBox::from_id_salt(egui::Id::unique("pref_theme"))
                .selected_text(t!(key(&cfg.theme)))
                .show_ui(ui, |ui| {
                    for v in ["system", "light", "dark"] {
                        if ui.selectable_label(cfg.theme == v, t!(key(v))).clicked() {
                            chosen = Some(v);
                        }
                    }
                });
            if let Some(v) = chosen {
                cfg.theme = v.to_owned();
                out.events.push(PrefEvent::Theme);
                out.dirty = true;
            }
        });
    });
    section(ui, "prefs.sec.windows", |ui| {
        out.dirty |= ui
            .checkbox(&mut cfg.separate_windows, t!("prefs.separate_windows"))
            .changed();
        ui.weak(t!("prefs.separate_windows.hint"));
        out.dirty |= ui
            .checkbox(&mut cfg.animations, t!("prefs.animations"))
            .changed();
        ui.weak(t!("prefs.animations.hint"));
    });
    section(ui, "prefs.sec.updates", |ui| {
        out.dirty |= crate::app::dialogs::update_when_row(ui, cfg);
    });
    section(ui, "prefs.sec.diagnostics", |ui| {
        if ui
            .checkbox(&mut cfg.log_file_names, t!("prefs.log_file_names"))
            .changed()
        {
            out.events.push(PrefEvent::LogFileNames);
            out.dirty = true;
        }
        ui.weak(t!("prefs.log_file_names.hint"));
    });
    section(
        ui,
        "prefs.sec.settings_file",
        |ui| match super::settings_io::settings_file_ui(ui) {
            Some(super::settings_io::SettingsAction::Export(recent)) => {
                out.events.push(PrefEvent::ExportSettings(recent));
            }
            Some(super::settings_io::SettingsAction::Import) => {
                out.events.push(PrefEvent::ImportSettings);
            }
            None => {}
        },
    );
}

fn prefs_documents(ui: &mut egui::Ui, cfg: &mut Config, out: &mut PrefOut) {
    section(ui, "prefs.sec.open", |ui| {
        out.dirty |= ui
            .checkbox(&mut cfg.restore_session, t!("prefs.restore_session"))
            .changed();
        out.dirty |= ui
            .checkbox(&mut cfg.single_instance, t!("prefs.single_instance"))
            .changed();
        ui.weak(t!("prefs.restart_hint"));
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("prefs.view_history_max"));
            let changed = ui
                .add(
                    egui::DragValue::new(&mut cfg.view_history_max)
                        .range(crate::config::VIEW_HISTORY_RANGE),
                )
                .changed();
            if changed {
                out.dirty = true;
                out.events.push(PrefEvent::ViewHistoryMax);
            }
        });
        ui.weak(t!("prefs.view_history_max.hint"));
    });
    section(ui, "prefs.sec.links", |ui| {
        use crate::config::WebLinks;
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("prefs.web_links"));
            let key = |v: WebLinks| match v {
                WebLinks::Ask => "prefs.web_links.ask",
                WebLinks::Open => "prefs.web_links.open",
                WebLinks::Never => "prefs.web_links.never",
            };
            egui::ComboBox::from_id_salt(egui::Id::unique("pref_web_links"))
                .selected_text(t!(key(cfg.web_links)))
                .show_ui(ui, |ui| {
                    for v in [WebLinks::Ask, WebLinks::Open, WebLinks::Never] {
                        if ui
                            .selectable_label(cfg.web_links == v, t!(key(v)))
                            .clicked()
                        {
                            cfg.web_links = v;
                            out.dirty = true;
                        }
                    }
                });
        });
        ui.weak(t!("prefs.web_links.hint"));
    });
    section(ui, "prefs.sec.recovery", |ui| {
        if ui
            .checkbox(&mut cfg.recovery, t!("prefs.recovery"))
            .changed()
        {
            out.dirty = true;
            if !cfg.recovery {
                out.events.push(PrefEvent::RecoveryOff);
            }
        }
        ui.weak(t!("prefs.recovery.hint"));
    });
    section(ui, "prefs.sec.comments", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("prefs.comment_author"));
            out.dirty |= ui
                .add(
                    egui::TextEdit::singleline(&mut cfg.comment_author)
                        .hint_text(t!("prefs.comment_author.empty"))
                        .desired_width(uizoom::px(ui.ctx(), 240.0)),
                )
                .changed();
        });
        ui.weak(t!("prefs.comment_author.hint"));
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("prefs.stamp_max_px"));
            out.dirty |= ui
                .add(egui::DragValue::new(&mut cfg.stamp_max_px).range(0..=20_000))
                .changed();
        });
        ui.weak(t!("prefs.stamp_max_px.hint"));
    });
    section(ui, "prefs.sec.recent", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("prefs.recent_max"));
            let changed = ui
                .add(
                    egui::DragValue::new(&mut cfg.max_recent_files)
                        .range(0..=crate::config::MAX_RECENT_FILES_LIMIT),
                )
                .changed();
            if changed {
                cfg.trim_recent();
                out.dirty = true;
            }
        });
        out.dirty |= ui
            .checkbox(&mut cfg.recent_full_path, t!("prefs.recent_full_path"))
            .changed();
        out.dirty |= ui
            .checkbox(
                &mut cfg.recent_hide_missing,
                t!("prefs.recent_hide_missing"),
            )
            .changed();
        ui.add_space(4.0);
        let has_recent = !cfg.recent_files.is_empty();
        if ui
            .add_enabled(has_recent, egui::Button::new(t!("prefs.clear_recent")))
            .clicked()
        {
            cfg.recent_files.clear();
            out.dirty = true;
            out.events.push(PrefEvent::ClearPlaces);
        }
    });
}

fn prefs_page_display(ui: &mut egui::Ui, cfg: &mut Config, out: &mut PrefOut) {
    section(ui, "prefs.sec.view", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("prefs.view_mode"));
            // The mode new documents start with; a change also applies to the active one.
            let before = ViewMode::from_flags(cfg.view_continuous, cfg.view_two_pages);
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
                out.events.push(PrefEvent::ViewMode(mode));
            }
        });
        let mut cover = cfg.two_page_cover;
        if ui
            .checkbox(&mut cover, t!("menu.view.cover_page"))
            .changed()
        {
            out.events.push(PrefEvent::TwoPageCover);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("prefs.presentation_advance"));
            out.dirty |= ui
                .add(
                    egui::DragValue::new(&mut cfg.presentation_advance_secs)
                        .range(0..=3600)
                        .suffix(" s"),
                )
                .on_hover_text(t!("prefs.presentation_advance.hint"))
                .changed();
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("prefs.tile_cache"));
            out.dirty |= ui
                .add(
                    egui::DragValue::new(&mut cfg.tile_cache_mb)
                        .range(16..=2048)
                        .suffix(" MB"),
                )
                .changed();
        });
        ui.weak(t!("prefs.tile_cache.hint"));
        // A slider does not wrap: its row is one line only when label, slider, value and button
        // fit, else the label has a line of its own.
        let label = t!("prefs.pointer_size");
        let reset = t!("prefs.pointer_size.reset");
        let text_width = |text: &str| {
            let font = egui::TextStyle::Body.resolve(ui.style());
            let color = ui.visuals().text_color();
            ui.painter()
                .layout_no_wrap(text.to_owned(), font, color)
                .size()
                .x
        };
        let spacing = ui.spacing();
        let needed = text_width(&label)
            + text_width(&reset)
            + spacing.slider_width
            + 2.0 * spacing.interact_size.x
            + 6.0 * spacing.item_spacing.x
            + 2.0 * spacing.button_padding.x;
        let one_line = ui.available_width() >= needed;
        if !one_line {
            ui.label(&label);
        }
        ui.horizontal_wrapped(|ui| {
            if one_line {
                ui.label(&label);
            }
            out.dirty |= ui
                .add(
                    egui::Slider::new(
                        &mut cfg.pointer_size_percent,
                        crate::cursors::MIN_PERCENT..=crate::cursors::MAX_PERCENT,
                    )
                    .suffix(" %"),
                )
                .changed();
            if ui.button(&reset).clicked() {
                cfg.pointer_size_percent = crate::cursors::DEFAULT_PERCENT;
                out.dirty = true;
            }
        });
        crate::cursors::preview(ui, cfg.pointer_size_percent);
        ui.weak(t!("prefs.pointer_size.hint"));
    });
    prefs_zoom(ui, cfg, out);
}

/// The section Zoom (#176): the start zoom of the interface, the left pane and the windows (each
/// Default or a value) and the zoom of the documents the program has no zoom for.
fn prefs_zoom(ui: &mut egui::Ui, cfg: &mut Config, out: &mut PrefOut) {
    section(ui, "prefs.sec.zoom", |ui| {
        use uizoom::Part;
        for (key, part, value) in [
            (
                "prefs.zoom_interface",
                Part::Interface,
                &mut cfg.zoom_interface,
            ),
            ("prefs.zoom_pane", Part::Pane, &mut cfg.zoom_pane),
            ("prefs.zoom_windows", Part::Windows, &mut cfg.zoom_windows),
        ] {
            if zoom_row(ui, &t!(key), value) {
                out.dirty = true;
                out.events.push(PrefEvent::Zoom(part));
            }
        }
        // New documents: Default (the last zoom used), Fit Page, Fit Width or a percentage.
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("prefs.zoom_new"));
            let before = cfg.zoom_new_mode.clone();
            for (mode, key) in [
                ("", "prefs.zoom_default"),
                ("fit_page", "menu.view.fit_page"),
                ("fit_width", "menu.view.fit_width"),
                ("percent", "prefs.zoom_value"),
            ] {
                ui.radio_value(&mut cfg.zoom_new_mode, mode.to_owned(), t!(key));
            }
            let percent = ui.add_enabled(
                cfg.zoom_new_mode == "percent",
                egui::DragValue::new(&mut cfg.zoom_new_percent)
                    .range(crate::view::ZOOM_MIN..=crate::view::ZOOM_MAX)
                    .speed(1.0)
                    .max_decimals(0)
                    .suffix(" %"),
            );
            out.dirty |= percent.changed() || cfg.zoom_new_mode != before;
        });
        ui.weak(t!("prefs.zoom.hint"));
    });
}

/// One row of the start zoom of a part: Default or a percentage. Whether it changed.
fn zoom_row(ui: &mut egui::Ui, label: &str, value: &mut Option<f32>) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        let mut set = value.is_some();
        let before = set;
        ui.radio_value(&mut set, false, t!("prefs.zoom_default"));
        ui.radio_value(&mut set, true, t!("prefs.zoom_value"));
        let mut percent = value.map_or(100.0, |z| (z * 100.0).round());
        let edited = ui
            .add_enabled(
                set,
                egui::DragValue::new(&mut percent)
                    .range(50.0..=300.0)
                    .speed(1.0)
                    .max_decimals(0)
                    .suffix(" %"),
            )
            .changed();
        if set != before || edited {
            *value = set.then_some(percent / 100.0);
            changed = true;
        }
    });
    changed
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The language is global: tests that switch it run one after another.
    static LANGUAGE: Mutex<()> = Mutex::new(());

    /// The width of the settings column: the window (default 720, minimum 520) without the list
    /// (190), the separator and the margins of the window and the scroll bar.
    const WIDE: f32 = 720.0 - 190.0 - 40.0;
    const NARROW: f32 = 520.0 - 190.0 - 40.0;

    /// The right edge of the category's content laid out in a column of `width` points.
    fn right_edge(category: PrefCategory, width: f32) -> f32 {
        let ctx = egui::Context::default();
        let mut cfg = Config::default();
        let mut right = 0.0;
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width + 40.0, 3000.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let column =
                    egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(width, 2900.0));
                let scope = ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                    category_content(ui, category, &mut cfg);
                });
                right = scope.response.rect.right() - column.left();
            });
            output.textures_delta.clear();
        }
        right
    }

    /// Nothing is laid out beyond the right edge of the window in any category, at the default and
    /// the minimum size, in English and Slovak (#181).
    #[test]
    fn nothing_runs_out_of_the_window_to_the_right() {
        let _lock = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
        let mut too_wide = Vec::new();
        for lang in ["sk", "en"] {
            i18n::set_language(lang);
            for category in PrefCategory::ALL {
                for width in [WIDE, NARROW] {
                    let right = right_edge(category, width);
                    if right > width + 0.5 {
                        too_wide.push(format!("{lang} {category:?}: {right} in {width}"));
                    }
                }
            }
        }
        i18n::set_language("en");
        assert!(too_wide.is_empty(), "runs out to the right: {too_wide:?}");
    }
}
