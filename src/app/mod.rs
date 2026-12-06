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
mod tabs;
mod viewer;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::commands::{self, Action, CommandState};
use crate::config::Config;
use crate::pdf::PdfError;
use crate::pdf::pdfium::PdfiumBackend;
use crate::pdf::service::{PdfService, Response};
use crate::session::Session;
use crate::{i18n, t};
use document::DocTab;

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
    /// The document tabs and the index of the active one.
    tabs: Vec<DocTab>,
    active: usize,
    /// This instance owns the session file (the only one that writes it) and the listener of
    /// the other processes that open files.
    owns_session: bool,
    session_saved: Session,
    session_written: Instant,
    /// Tabs were reordered / closed: write the session at once.
    session_structure_changed: bool,
    /// Bring the active tab into view in the tab strip (many tabs scroll).
    scroll_to_active_tab: bool,
    /// Text typed into the Show Sorted Tabs list to narrow it down.
    tab_filter: String,
    instance: Option<crate::instance::Server>,
    /// The window title last sent.
    title: String,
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
            tabs: Vec::new(),
            active: 0,
            owns_session: false,
            session_saved: Session::default(),
            session_written: Instant::now(),
            session_structure_changed: false,
            scroll_to_active_tab: true,
            tab_filter: String::new(),
            instance: None,
            title: String::new(),
            elevated: crate::elevation::is_elevated(),
        };
        app.apply_theme(&cc.egui_ctx);
        cc.egui_ctx.set_zoom_factor(app.cfg.ui_zoom);
        // Only the instance that listens for the other processes owns the session (with
        // `single_instance` off, several windows would overwrite each other's session).
        if app.cfg.single_instance
            && crate::instance::is_owner()
            && let Some(dir) = Config::dir()
        {
            let repaint = cc.egui_ctx.clone();
            app.instance = crate::instance::Server::start(&dir, move || repaint.request_repaint());
            app.owns_session = app.instance.is_some();
        }
        if app.owns_session && app.cfg.restore_session && app.restore_session() {
            app.info(t!("status.restored_after_crash"));
        }
        // `mmpdfedit a.pdf b.pdf` opens the files (more command line options come with #11).
        let files: Vec<PathBuf> = std::env::args_os()
            .skip(1)
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .collect();
        app.open_files(files);
        let session = app.current_session(true);
        app.write_session(session);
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

    /// Documents other processes handed over (and the window comes to the front).
    fn handle_other_instances(&mut self, ctx: &egui::Context) {
        let Some(server) = &self.instance else { return };
        let batches = server.poll();
        for paths in batches {
            let files: Vec<PathBuf> = paths.into_iter().filter(|p| p.is_file()).collect();
            self.open_files(files);
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    /// The window title names the active document.
    fn update_title(&mut self, ctx: &egui::Context) {
        let title = match self.tabs.get(self.active) {
            Some(tab) => format!("{} – {}", tab.name(), base_title()),
            None => base_title(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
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
        self.handle_other_instances(&ctx);
        self.handle_shortcuts(&ctx);
        self.open_active_tab();
        self.update_title(&ctx);

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::top("tabs").show(ui, |ui| self.tab_strip(ui));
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
                if let Some(doc) = self.doc() {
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
        let session_pending = self.sync_session();
        // Keep the status message timeout and the delayed settings write running while idle.
        let opening = self.tabs.iter().any(|t| t.opening.is_some());
        if self.cfg_dirty || self.status_info.is_some() || opening || session_pending {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_config(true);
        self.save_session_at_exit();
    }
}
