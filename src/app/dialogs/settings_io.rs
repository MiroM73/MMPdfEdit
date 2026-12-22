//! Preferences → General → Settings file (#127): export the settings to one JSON file and import
//! them again (a second machine, a portable copy). The file format and the merge rules are in
//! `settings_file.rs`; here are the section, the file dialogs and the application of the result.

use crate::app::*;
use crate::settings_file::{self as sf, ImportError};

/// What the section asks for.
pub(super) enum SettingsAction {
    /// Export; the flag says whether the recent files and folders go into the file.
    Export(bool),
    Import,
}

/// The name of the copy of the settings made before an import.
const BACKUP_NAME: &str = "config.before-import.json";

/// The contents of the section; the checkbox is not a setting, it lives in the memory of the UI.
pub(super) fn settings_file_ui(ui: &mut egui::Ui) -> Option<SettingsAction> {
    let id = egui::Id::unique("pref_settings_recent");
    let mut include = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        if ui.button(t!("prefs.settings.export")).clicked() {
            action = Some(SettingsAction::Export(include));
        }
        if ui.button(t!("prefs.settings.import")).clicked() {
            action = Some(SettingsAction::Import);
        }
    });
    if ui
        .checkbox(&mut include, t!("prefs.settings.recent"))
        .changed()
    {
        ui.data_mut(|d| d.insert_temp(id, include));
    }
    ui.weak(t!("prefs.settings.hint"));
    if let Some(dir) = Config::dir() {
        let key = if crate::portable::is_on() {
            "prefs.settings.where_portable"
        } else {
            "prefs.settings.where"
        };
        ui.add(egui::Label::new(egui::RichText::new(t!(key, path = dir.display())).weak()).wrap());
    }
    action
}

impl App {
    pub(in crate::app) fn export_settings(&mut self, include_recent: bool) {
        let Some(path) = crate::modal::save_file(
            rfd::FileDialog::new()
                .set_title(t!("settings.export_title"))
                .set_file_name(sf::FILE_NAME)
                .add_filter(t!("filter.settings"), &["json"]),
        ) else {
            return;
        };
        let name = file_name(&path);
        match sf::write_atomic(&path, &sf::export(&self.cfg, include_recent)) {
            Ok(()) => self.info(t!("settings.exported", name = name)),
            Err(e) => self.info(t!("settings.export_failed", name = name, error = e)),
        }
    }

    pub(in crate::app) fn import_settings(&mut self, ctx: &egui::Context) {
        let Some(path) = crate::modal::pick_file(
            rfd::FileDialog::new()
                .set_title(t!("settings.import_title"))
                .add_filter(t!("filter.settings"), &["json"]),
        ) else {
            return;
        };
        let text = match sf::read_limited(&path) {
            Ok(Ok(text)) => text,
            Ok(Err(e)) => return self.import_failed(import_error_text(&e)),
            Err(e) => return self.import_failed(t!("settings.read_failed", error = e)),
        };
        let imported = match sf::import(&text, &self.cfg) {
            Ok(i) => i,
            Err(e) => return self.import_failed(import_error_text(&e)),
        };
        // The present settings are kept before anything changes; without the copy nothing is done.
        let Some(backup) = Config::dir().map(|d| d.join(BACKUP_NAME)) else {
            return self.import_failed(t!("settings.no_folder"));
        };
        let current = serde_json::to_string_pretty(&self.cfg).unwrap_or_default();
        let saved = backup
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| sf::write_atomic(&backup, &current));
        if let Err(e) = saved {
            return self.import_failed(t!("settings.backup_failed", error = e));
        }
        self.cfg = imported.config;
        self.apply_all_settings(ctx);
        let mut text = t!("settings.imported", count = imported.applied);
        if imported.skipped > 0 {
            text.push_str("\n\n");
            text.push_str(&t!("settings.imported.skipped", count = imported.skipped));
        }
        text.push_str("\n\n");
        text.push_str(&t!("settings.imported.backup", name = BACKUP_NAME));
        text.push_str("\n\n");
        text.push_str(&t!("settings.imported.restart"));
        crate::diag::info(
            "settings",
            format!(
                "imported {} values, {} skipped",
                imported.applied, imported.skipped
            ),
        );
        self.info(t!("settings.imported", count = imported.applied));
        crate::modal::message(
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Info)
                .set_title(t!("settings.import_title"))
                .set_description(text)
                .set_buttons(rfd::MessageButtons::Ok),
        );
    }

    fn import_failed(&mut self, reason: String) {
        crate::diag::warn("settings", format!("import refused: {reason}"));
        crate::modal::message(
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title(t!("settings.import_title"))
                .set_description(reason)
                .set_buttons(rfd::MessageButtons::Ok),
        );
    }

    /// Everything that can take effect at once after `self.cfg` was replaced as a whole.
    fn apply_all_settings(&mut self, ctx: &egui::Context) {
        crate::shortcuts::install(&self.cfg.shortcuts);
        let language = self.cfg.language.clone();
        self.set_language(&language, false);
        self.apply_theme(ctx);
        self.apply_zoom_settings(ctx);
        crate::diag::set_file_names(self.cfg.log_file_names);
        self.apply_history_limit();
        if !self.cfg.recovery {
            self.recovery_turned_off();
        }
        self.cfg_dirty = true;
        self.save_config(true);
        ctx.request_repaint();
    }
}

fn import_error_text(e: &ImportError) -> String {
    match e {
        ImportError::TooLarge => t!("settings.err.too_large"),
        ImportError::NotJson => t!("settings.err.not_json"),
        ImportError::Foreign => t!("settings.err.foreign"),
    }
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}
