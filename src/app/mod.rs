//! The whole UI. `App` and the frame loop live here; every other file of this folder is an
//! `impl App` block for one area (menu, dialogs, ...).
//!
//! Conventions (see `docs/source-layout.md`):
//! - each submodule starts with `use crate::app::*;` (gets the imports, private types and consts
//!   of this file - a child module may use private items of its ancestors),
//! - methods used outside their own file are `pub(in crate::app) fn`,
//! - a new window goes into `dialogs/<name>.rs` (+ `mod <name>;` in `dialogs/mod.rs`),
//! - keep files under ~800 lines.

mod dialogs;
mod document;
mod engine;
mod menu;
mod viewer;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::commands::{self, Action, CommandState};
use crate::config::Config;
use crate::pdf::PdfError;
use crate::pdf::pdfium::PdfiumBackend;
use crate::pdf::service::{PdfService, Response};
use crate::{i18n, t};
use document::DocView;

/// How often changed settings are written to disk at most.
const SAVE_INTERVAL: Duration = Duration::from_secs(2);
/// The range of the UI zoom (Ctrl + plus / minus / mouse wheel).
const UI_ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.5..=3.0;

/// Program name and version, e.g. "MM PdfEdit v0.1.0".
pub fn base_title() -> String {
    format!("MM PdfEdit v{}", env!("CARGO_PKG_VERSION"))
}

pub struct App {
    cfg: Config,
    /// Settings changed since the last write.
    cfg_dirty: bool,
    last_save: Instant,
    /// Code of the language in use, e.g. "sk".
    lang_code: String,
    show_about: bool,
    /// A message for the status bar (text, since when); cleared after a few seconds.
    status_info: Option<(String, Instant)>,
    /// The PDF engine on its worker thread (documents are opened through it, see `engine.rs`).
    pdf: PdfService,
    /// The open document (document tabs, #4, make this a list).
    doc: Option<DocView>,
    /// The document that is being opened by the worker.
    opening: Option<crate::pdf::DocId>,
    /// Running as administrator: drag and drop from a normal Explorer window does not work.
    elevated: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (cfg, _first_run) = Config::load();
        let repaint = cc.egui_ctx.clone();
        let pdf = PdfService::start(PdfiumBackend::load, move || repaint.request_repaint());
        let mut app = Self {
            lang_code: i18n::set_language(&cfg.language),
            cfg,
            cfg_dirty: false,
            last_save: Instant::now(),
            show_about: false,
            status_info: None,
            pdf,
            doc: None,
            opening: None,
            elevated: crate::elevation::is_elevated(),
        };
        app.apply_theme(&cc.egui_ctx);
        cc.egui_ctx.set_zoom_factor(app.cfg.ui_zoom);
        // `mmpdfedit file.pdf` opens the file (more command line options come with #11).
        if let Some(path) = std::env::args_os()
            .nth(1)
            .map(PathBuf::from)
            .filter(|p| p.is_file())
        {
            app.open_file(path);
        }
        app
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        let pref = match self.cfg.theme.as_str() {
            "dark" => egui::ThemePreference::Dark,
            "light" => egui::ThemePreference::Light,
            _ => egui::ThemePreference::System,
        };
        ctx.set_theme(pref);
    }

    /// Switches the UI language ("" = system language).
    fn set_language(&mut self, code: &str, reload_files: bool) {
        self.cfg.language = code.to_owned();
        self.lang_code = if reload_files {
            i18n::reload(code)
        } else {
            i18n::set_language(code)
        };
        self.cfg_dirty = true;
    }

    /// Remembers the UI zoom changed with Ctrl + plus / minus / wheel.
    fn track_zoom(&mut self, ctx: &egui::Context) {
        let zoom = ctx
            .zoom_factor()
            .clamp(*UI_ZOOM_RANGE.start(), *UI_ZOOM_RANGE.end());
        if (zoom - self.cfg.ui_zoom).abs() > 0.001 {
            self.cfg.ui_zoom = zoom;
            self.cfg_dirty = true;
        }
    }

    /// Writes the settings when they changed (at most every `SAVE_INTERVAL`, or `force`d).
    fn save_config(&mut self, force: bool) {
        if !self.cfg_dirty || (!force && self.last_save.elapsed() < SAVE_INTERVAL) {
            return;
        }
        match self.cfg.save() {
            Ok(()) => self.cfg_dirty = false,
            Err(e) => self.info(t!("error.save_settings", error = e)),
        }
        self.last_save = Instant::now();
    }

    fn info(&mut self, s: String) {
        self.status_info = Some((s, Instant::now()));
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.track_zoom(&ctx);
        self.poll_pdf(&ctx);
        self.handle_dropped_files(&ctx);
        self.handle_shortcuts(&ctx);

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| {
            if let Some((_, at)) = &self.status_info
                && at.elapsed() > Duration::from_secs(8)
            {
                self.status_info = None;
            }
            ui.horizontal(|ui| {
                ui.label(self.status_info.as_ref().map_or("", |(s, _)| s.as_str()));
                if self.elevated {
                    ui.colored_label(ui.visuals().warn_fg_color, t!("warn.elevated"))
                        .on_hover_text(t!("warn.elevated.hint"));
                }
                if let Some(doc) = &self.doc {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(t!("status.zoom", percent = doc.percent.round() as i32));
                        ui.separator();
                        ui.label(t!(
                            "status.page",
                            page = doc.current + 1,
                            pages = doc.pages.len()
                        ));
                    });
                }
            });
        });
        egui::CentralPanel::default().show(ui, |ui| self.central_panel(ui));

        self.about_window(&ctx);
        self.save_config(false);
        // Keep the status message timeout and the delayed settings write running while idle.
        if self.cfg_dirty || self.status_info.is_some() || self.opening.is_some() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_config(true);
    }
}
