//! The whole UI. `App` and the frame loop live here; every other file of this folder is an
//! `impl App` block for one area (ribbon, tabs, dialogs, ...).
//!
//! Conventions (see `docs/source-layout.md`):
//! - each submodule starts with `use crate::app::*;` (gets the imports, private types and consts
//!   of this file - a child module may use private items of its ancestors),
//! - methods used outside their own file are `pub(in crate::app) fn`,
//! - a new window goes into `dialogs/<name>.rs` (+ `mod <name>;` in `dialogs/mod.rs`),
//! - keep files under ~800 lines.

mod attach;
mod bookmarks;
mod canvas;
mod clipboard;
mod comment_files;
mod dialogs;
mod document;
mod edits;
mod engine;
mod findall;
mod findbar;
mod folderfind;
mod form_design;
mod form_files;
mod forms;
mod frame;
mod fullscreen;
mod link_urls;
mod links;
mod lock_text;
mod lost_signatures;
mod loupe;
mod markup;
mod monitor;
mod native_window;
mod opening;
mod organize;
mod page_copy;
mod page_preview;
mod placesync;
mod placing;
mod printing;
mod quickaccess;
mod quicklaunch;
mod recover;
mod redact;
mod ribbon;
mod rotateview;
mod saving;
mod scrolltrack;
mod search;
mod second_view;
mod selection;
mod shapebar;
mod share;
mod sidepane;
mod signed_tab;
mod snapshot;
mod splitbutton;
mod stamps;
mod statusbar;
mod tabmenu;
mod tabs;
mod texteditor;
mod typebar;
mod typewriter;
mod uizoom;
mod viewer;
mod viewmode;
mod viewport;
mod viewstate;
#[cfg(windows)]
mod window_access;
mod window_state;
mod windows;
mod zoomparts;
mod zoomtool;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::commands::{self, Action, CommandState};
use crate::config::{Config, FindScope};
use crate::pageview::Turn;
use crate::pdf::dark::Dark;
use crate::pdf::service::{PdfService, Response};
use crate::pdf::shape::ShapeKind;
use crate::pdf::text::{Matcher, SearchOptions};
use crate::pdf::{DocId, PdfError};
use crate::session::Session;
use crate::{i18n, t};
use document::DocTab;
use findbar::limit_notes;

/// How often changed settings are written to disk at most.
const SAVE_INTERVAL: Duration = Duration::from_secs(2);

/// Program name and version, e.g. "MM PdfEdit v0.1.0".
pub fn base_title() -> String {
    format!("MM PdfEdit v{}", env!("CARGO_PKG_VERSION"))
}

/// Window title: the program first (it stays readable when a long document name is cut off),
/// then the active document.
pub fn window_title(document: Option<String>) -> String {
    match document {
        Some(name) => format!("{} – {name}", base_title()),
        None => base_title(),
    }
}

/// The zoom of the left pane while it is drawn (1.0 elsewhere), for the panes in `panes/`.
pub(crate) fn zoom_of_pane(ctx: &egui::Context) -> f32 {
    uizoom::factor(ctx)
}

/// Draws a bar of the interface at the zoom of the interface (#176).
fn in_interface<R>(ui: &mut egui::Ui, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    uizoom::with_zoom(ui, uizoom::Part::Interface, f)
}

pub struct App {
    cfg: Config,
    /// Settings changed since the last write.
    cfg_dirty: bool,
    last_save: Instant,
    /// Code of the language in use, e.g. "sk".
    lang_code: String,
    /// The About and Preferences windows, the category chosen in Preferences and its search box.
    about: native_window::ToolWindow,
    /// Help → Report a Problem (#126).
    report_win: native_window::ToolWindow,
    report: Option<dialogs::ReportDialog>,
    /// The Keyboard Shortcuts window and what it edits (#117).
    shortcuts_win: native_window::ToolWindow,
    shortcuts_dlg: dialogs::ShortcutsDialog,
    /// The Snapshot tool (#115): the picture being made, the last one; the loupe window.
    snapshot: snapshot::SnapshotState,
    loupe: loupe::LoupeState,
    stamps: stamps::StampState,
    handwriting: dialogs::HandwritingDialog,
    /// The comment that was cut or copied (#101), or the form fields that were copied (#122).
    clip: clipboard::Kept,
    attaching: attach::AttachState,
    importing: Option<comment_files::Importing>,
    /// The form data file being read for a document (#123).
    form_importing: Option<form_files::FormImporting>,
    pending_text: Option<clipboard::PendingText>,
    preferences: native_window::ToolWindow,
    pref_category: dialogs::PrefCategory,
    pref_search: String,
    /// The Print window, what it edits, the running print job and the next job id.
    print_win: native_window::ToolWindow,
    insert_win: native_window::ToolWindow,
    split_win: native_window::ToolWindow,
    signatures_win: native_window::ToolWindow,
    signatures_dlg: dialogs::SignaturesDialog,
    /// Protect → Sign Document… (#110).
    sign_win: native_window::ToolWindow,
    sign_dlg: dialogs::SignDialog,
    /// Signing jobs whose window is gone (#189).
    sign_left: dialogs::SignLeftovers,
    split_dlg: dialogs::SplitDialog,
    merge_win: native_window::ToolWindow,
    merge_dlg: dialogs::MergeDialog,
    security_win: native_window::ToolWindow,
    optimise_win: native_window::ToolWindow,
    /// Review → Compare Documents… (#124).
    compare_win: native_window::ToolWindow,
    compare_dlg: dialogs::CompareDialog,
    word_win: native_window::ToolWindow,
    word_dlg: dialogs::WordDialog,
    tables_win: native_window::ToolWindow,
    tables_dlg: dialogs::TablesDialog,
    optimise_dlg: dialogs::OptimiseDialog,
    sanitize_win: native_window::ToolWindow,
    sanitize_dlg: dialogs::SanitizeDialog,
    unlock_win: native_window::ToolWindow,
    export_win: native_window::ToolWindow,
    export_dlg: dialogs::ExportDialog,
    ocr_win: native_window::ToolWindow,
    ocr_dlg: dialogs::OcrDialog,
    enhance_win: native_window::ToolWindow,
    enhance_dlg: dialogs::EnhanceDialog,
    scan_win: native_window::ToolWindow,
    scan_dlg: dialogs::ScanDialog,
    create_pdf_win: native_window::ToolWindow,
    create_pdf_dlg: dialogs::CreatePdfDialog,
    security_dlg: dialogs::SecurityDialog,
    unlock_dlg: dialogs::UnlockDialog,
    insert_dlg: dialogs::InsertDialog,
    /// The Default app window: the state of the registration while it is open.
    assoc: Option<crate::fileassoc::Info>,
    assoc_win: native_window::ToolWindow,
    /// The windows of the tab menu (#87): the new name of a file, the properties of a document.
    rename: Option<tabmenu::RenameState>,
    rename_win: native_window::ToolWindow,
    properties: Option<tabmenu::PropertiesState>,
    properties_win: native_window::ToolWindow,
    /// Bookmarks → Import Bookmarks… (#95).
    bookmark_import: Option<dialogs::ImportDialog>,
    bookmark_import_win: native_window::ToolWindow,
    /// Bookmarks → Generate Bookmarks… (#85).
    bookmark_gen: Option<dialogs::GenDialog>,
    bookmark_gen_win: native_window::ToolWindow,
    /// The window of a link of the Link tool (#96).
    link_dialog: Option<dialogs::LinkDialog>,
    link_win: native_window::ToolWindow,
    /// The properties window of the selected form fields (#122).
    field_dialog: Option<dialogs::FieldDialog>,
    field_win: native_window::ToolWindow,
    /// Comment → Link Web Addresses running over the pages (#96).
    url_job: Option<link_urls::UrlJob>,
    /// Documents closed for Move to Trash: the file is moved when the worker let go of it (#92).
    trashing: Vec<(DocId, PathBuf)>,
    print_dlg: printing::PrintDialog,
    print_job: Option<printing::PrintJob>,
    /// The comment summary the Print window is about, a file in memory (#136).
    print_summary: Option<printing::SummaryDoc>,
    /// The document whose comments are being read for the Comments pane (one at a time).
    listing: Option<DocId>,
    next_print: crate::pdf::PrintId,
    /// Updates: the check / installation, the window and the newer version found.
    update: dialogs::UpdateState,
    update_win: native_window::ToolWindow,
    update_available: Option<String>,
    /// A message for the status bar (text, since when); cleared after a few seconds.
    status_info: Option<(String, Instant)>,
    /// The PDF engine on its worker thread (documents are opened through it, see `engine.rs`).
    pdf: PdfService,
    /// The document tabs of all windows (`DocTab::window`); which one is shown is in `win`.
    tabs: Vec<DocTab>,
    /// The current main window: its active tab, its bars (#130), and all the others.
    win: window_state::WindowState,
    windows: windows::Windows,
    /// This instance owns the session file (the only one that writes it) and the listener of
    /// the other processes that open files.
    owns_session: bool,
    session_saved: Session,
    /// Writes it (the tests have no file).
    session_store: fn(&Session) -> std::io::Result<()>,
    /// The remembered positions of the documents (#175).
    places: placesync::PlacesState,
    session_written: Instant,
    /// Tabs were reordered / closed: write the session at once.
    session_structure_changed: bool,
    /// Which recent files are gone.
    recent_check: crate::recent::ExistCheck,
    /// Whether the files of the restored session still exist, while that is being found out.
    session_check: Option<crate::recent::ExistCheck>,
    instance: Option<crate::instance::Server>,
    /// The typewriter: fonts, the style of new boxes, the editor on the page, running saves.
    typing: typewriter::TypeState,
    saving: saving::SaveState,
    /// The Share tab: what its threads report (#118).
    share: share::ShareState,
    /// A signed version on its way to its tab (#173).
    cutting: Option<signed_tab::Cutting>,
    /// The searches for signatures documents do not list any more (#230).
    lost_signatures: lost_signatures::LostSignatures,
    /// Replace Pages on its way (#103); Duplicate Pages is a page operation of its own (#143).
    page_copy: page_copy::PageCopyState,
    replace_win: native_window::ToolWindow,
    replace_dlg: dialogs::ReplaceDialog,
    /// Organize → Number Pages… (#107).
    number_win: native_window::ToolWindow,
    delete_win: native_window::ToolWindow,
    crop_win: native_window::ToolWindow,
    marks_win: native_window::ToolWindow,
    number_dlg: dialogs::NumberDialog,
    delete_dlg: dialogs::DeleteDialog,
    /// Comment → Calibrate (#125).
    calibrate_win: native_window::ToolWindow,
    calibrate_dlg: dialogs::CalibrateDialog,
    crop_dlg: dialogs::CropDialog,
    marks_dlg: dialogs::MarksDialog,
    /// Protect → Redact (#108): marks being made, Search and Mark, Apply Redactions.
    redact: redact::RedactState,
    redact_search_win: native_window::ToolWindow,
    redact_search: dialogs::RedactSearch,
    redact_apply_win: native_window::ToolWindow,
    redact_apply: dialogs::RedactApply,
    /// Recovery copies of unsaved changes (#62) and the window that offers them at start.
    recovery: recover::RecoverState,
    recovery_win: native_window::ToolWindow,
    unsaved_win: native_window::ToolWindow,
    /// The side panes (Bookmarks, Thumbnails, ...); what they keep per document is in `DocView`.
    panes: Vec<Box<dyn crate::panes::SidePane>>,
    /// The id of the last search.
    next_search: u64,
    /// The copy of a selection whose pages are still being read, and the id of the last one.
    copy_job: Option<selection::CopyJob>,
    /// Marking a selection (Highlight, Underline, Strikeout) that waits for the text of its pages.
    mark_job: Option<selection::CopyJob>,
    next_copy: u64,
    /// Find in all open documents: the documents still to search (see `findall.rs`).
    find_all: findall::FindAll,
    folder_find: folderfind::FolderFind,
    find_results: native_window::ToolWindow,
    /// Running as administrator: drag and drop from a normal Explorer window does not work.
    elevated: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, startup: crate::Startup) -> Self {
        let (cfg, _first_run) = Config::load();
        crate::shortcuts::install(&cfg.shortcuts);
        let repaint = cc.egui_ctx.clone();
        let wake = Arc::<std::sync::atomic::AtomicU32>::default();
        let target = wake.clone();
        let wake_up = move || {
            repaint.request_repaint_of(egui::ViewportId::ROOT);
            let id = window_state::WinId(target.load(std::sync::atomic::Ordering::Relaxed));
            if id != window_state::WinId::ROOT {
                repaint.request_repaint_of(id.viewport());
            }
        };
        let mut pdf = PdfService::start_engine(wake_up, None);
        // A file on a server that does not answer must not hold up the worker for ~20 s (#58).
        pdf.check_before_open(std::path::Path::try_exists);
        let lang = i18n::set_language(startup.lang.as_deref().unwrap_or(&cfg.language));
        let places = placesync::PlacesState::new();
        let mut app = Self::with(&cc.egui_ctx, cfg, lang, pdf, places);
        app.windows.wake = wake;
        egui_extras::install_image_loaders(&cc.egui_ctx);
        app.apply_theme(&cc.egui_ctx);
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = cc.window_handle()
                && let RawWindowHandle::Win32(h) = handle.as_raw()
            {
                app.win.window_handle = h.hwnd.get();
                // eframe shows the window before it carries out the commands of the first frame, so
                // the window is moved while it is still hidden.
                if let Some((pos, size, scale)) = app.restore_first_window(monitor::nearest) {
                    monitor::put(h.hwnd.get(), pos, size * scale);
                }
                crate::endsession::install(
                    h.hwnd.get(),
                    cc.egui_ctx.clone(),
                    &t!("recovery.block_reason"),
                );
            }
        }
        #[cfg(not(windows))]
        app.restore_first_window(monitor::nearest);
        // The zoom of the parts is the program's own (`uizoom.rs`), not egui's.
        cc.egui_ctx.set_zoom_factor(1.0);
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        app.apply_zoom_settings(&cc.egui_ctx);
        crate::diag::info(
            "start",
            format!(
                "{} ({}), {}, language {}",
                base_title(),
                dialogs::build_info(),
                crate::diag::windows_version(),
                app.lang_code
            ),
        );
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
        if app.owns_session && Session::load().running {
            crate::diag::warn(
                "start",
                "the previous run did not end properly (the session was still marked as running)",
            );
        }
        let restore = app.cfg.restore_session || startup.after_update;
        if app.owns_session && restore && app.restore_session(&cc.egui_ctx) {
            app.info(t!("status.restored_after_crash"));
        }
        // A portable copy on a read-only place keeps no settings: say so once, no fallback to
        // `%APPDATA%` (it would break the promise that nothing is written there, #127).
        if let Some(dir) = crate::portable::dir()
            && let Err(e) = crate::portable::check_writable(dir)
        {
            crate::diag::warn("start", format!("portable data folder not writable: {e}"));
            app.info(t!("status.portable_unwritable", path = dir.display()));
        }
        // `mmpdfedit a.pdf b.pdf --page 3`: the files (`--page` counts from 1, for the first file).
        app.open_files_at(startup.files, startup.page.map(|p| p.saturating_sub(1)));
        app.recovery_start(&cc.egui_ctx);
        app.clean_mail_folders();
        app.clean_opened_attachments();
        app.clean_signed_versions();
        let session = app.current_session(true);
        app.write_session(session);
        if !startup.after_update {
            app.auto_update_check(&cc.egui_ctx);
        }
        app
    }

    /// The program with nothing open yet. Reads and writes no file, so that tests can have one.
    fn with(
        ctx: &egui::Context,
        cfg: Config,
        lang_code: String,
        pdf: PdfService,
        places: placesync::PlacesState,
    ) -> Self {
        Self {
            lang_code,
            cfg,
            cfg_dirty: false,
            last_save: Instant::now(),
            about: native_window::ToolWindow::new("about"),
            report_win: native_window::ToolWindow::new("report"),
            report: None,
            shortcuts_win: native_window::ToolWindow::new("shortcuts"),
            shortcuts_dlg: Default::default(),
            snapshot: Default::default(),
            loupe: Default::default(),
            stamps: Default::default(),
            handwriting: Default::default(),
            clip: clipboard::Kept::Nothing,
            attaching: Default::default(),
            importing: None,
            form_importing: None,
            pending_text: None,
            preferences: native_window::ToolWindow::new("preferences"),
            pref_category: dialogs::PrefCategory::General,
            pref_search: String::new(),
            print_win: native_window::ToolWindow::new("print"),
            insert_win: native_window::ToolWindow::new("insert"),
            split_win: native_window::ToolWindow::new("split"),
            signatures_win: native_window::ToolWindow::new("signatures"),
            signatures_dlg: dialogs::SignaturesDialog::default(),
            sign_win: native_window::ToolWindow::new("sign"),
            sign_dlg: dialogs::SignDialog::default(),
            sign_left: dialogs::SignLeftovers::default(),
            split_dlg: dialogs::SplitDialog::default(),
            merge_win: native_window::ToolWindow::new("merge"),
            merge_dlg: dialogs::MergeDialog::default(),
            page_copy: page_copy::PageCopyState::default(),
            replace_win: native_window::ToolWindow::new("replace"),
            replace_dlg: dialogs::ReplaceDialog::default(),
            number_win: native_window::ToolWindow::new("number"),
            delete_win: native_window::ToolWindow::new("delete_pages"),
            crop_win: native_window::ToolWindow::new("crop"),
            marks_win: native_window::ToolWindow::new("marks"),
            number_dlg: dialogs::NumberDialog::default(),
            delete_dlg: dialogs::DeleteDialog::default(),
            calibrate_win: native_window::ToolWindow::new("calibrate"),
            calibrate_dlg: dialogs::CalibrateDialog::default(),
            crop_dlg: dialogs::CropDialog::default(),
            marks_dlg: dialogs::MarksDialog::default(),
            redact: Default::default(),
            redact_search_win: native_window::ToolWindow::new("redact_search"),
            redact_search: Default::default(),
            redact_apply_win: native_window::ToolWindow::new("redact_apply"),
            redact_apply: Default::default(),
            security_win: native_window::ToolWindow::new("security"),
            optimise_win: native_window::ToolWindow::new("optimise"),
            compare_win: native_window::ToolWindow::new("compare"),
            compare_dlg: dialogs::CompareDialog::default(),
            word_win: native_window::ToolWindow::new("word"),
            word_dlg: dialogs::WordDialog::default(),
            tables_win: native_window::ToolWindow::new("tables"),
            tables_dlg: dialogs::TablesDialog::default(),
            optimise_dlg: dialogs::OptimiseDialog::default(),
            sanitize_win: native_window::ToolWindow::new("sanitize"),
            sanitize_dlg: dialogs::SanitizeDialog::default(),
            unlock_win: native_window::ToolWindow::new("unlock"),
            export_win: native_window::ToolWindow::new("export"),
            export_dlg: dialogs::ExportDialog::default(),
            ocr_win: native_window::ToolWindow::new("ocr"),
            ocr_dlg: dialogs::OcrDialog::default(),
            enhance_win: native_window::ToolWindow::new("enhance"),
            enhance_dlg: dialogs::EnhanceDialog::default(),
            scan_win: native_window::ToolWindow::new("scan"),
            scan_dlg: dialogs::ScanDialog::default(),
            create_pdf_win: native_window::ToolWindow::new("create_pdf"),
            create_pdf_dlg: dialogs::CreatePdfDialog::default(),
            security_dlg: dialogs::SecurityDialog::default(),
            unlock_dlg: dialogs::UnlockDialog::default(),
            insert_dlg: dialogs::InsertDialog::default(),
            assoc: None,
            assoc_win: native_window::ToolWindow::new("assoc"),
            rename: None,
            rename_win: native_window::ToolWindow::new("rename"),
            properties: None,
            properties_win: native_window::ToolWindow::new("props"),
            bookmark_import: None,
            bookmark_import_win: native_window::ToolWindow::new("bookmarks_import"),
            bookmark_gen: None,
            bookmark_gen_win: native_window::ToolWindow::new("bookmarks_gen"),
            link_dialog: None,
            link_win: native_window::ToolWindow::new("link_props"),
            field_dialog: None,
            field_win: native_window::ToolWindow::new("field_props"),
            url_job: None,
            trashing: Vec::new(),
            print_dlg: printing::PrintDialog::default(),
            print_job: None,
            print_summary: None,
            listing: None,
            next_print: 1,
            update: dialogs::UpdateState::default(),
            update_win: native_window::ToolWindow::new("update"),
            update_available: None,
            status_info: None,
            pdf,
            tabs: Vec::new(),
            win: window_state::WindowState::new(window_state::WinId::ROOT),
            windows: windows::Windows::new(),
            owns_session: false,
            session_saved: Session::default(),
            session_store: Session::save,
            places,
            session_written: Instant::now(),
            session_structure_changed: false,
            recent_check: crate::recent::ExistCheck::default(),
            session_check: None,
            instance: None,
            typing: Default::default(),
            saving: Default::default(),
            share: share::ShareState::new(ctx),
            cutting: None,
            lost_signatures: Default::default(),
            recovery: Default::default(),
            recovery_win: native_window::ToolWindow::new("recovery"),
            unsaved_win: native_window::ToolWindow::new("unsaved"),
            panes: crate::panes::all(),
            next_search: 0,
            copy_job: None,
            mark_job: None,
            next_copy: 0,
            find_all: findall::FindAll::default(),
            folder_find: folderfind::FolderFind::default(),
            find_results: native_window::ToolWindow::new("find_results"),
            elevated: crate::elevation::is_elevated(),
        }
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

    /// Writes the settings when they changed (at most every `SAVE_INTERVAL`, or `force`d).
    fn save_config(&mut self, force: bool) {
        if !self.cfg_dirty || (!force && self.last_save.elapsed() < SAVE_INTERVAL) {
            return;
        }
        if cfg!(test) {
            // The settings of the user are not for the tests.
            self.cfg_dirty = false;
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
        for handover in batches {
            let files: Vec<PathBuf> = handover.paths.into_iter().filter(|p| p.is_file()).collect();
            self.open_files_at(files, handover.page.map(|p| p.saturating_sub(1)));
            // The window worked with last, or the one a file is open in already.
            self.raise_window(self.win.id);
            self.show_raised(ctx);
        }
    }

    /// eframe runs no `ui` for a minimized window, but the answers of the worker, saving, the
    /// recovery copies and the end of the Windows session are handled there: while one of them
    /// waits, a frame is asked for anyway. Every condition has to end by itself (a job only
    /// counts while something asks for a repaint), or a minimized window would paint all the
    /// time.
    fn work_while_hidden(&mut self, ctx: &egui::Context) {
        if ui_follows(ctx) {
            return;
        }
        // A job whose answer never comes (the worker drops requests for pages that changed
        // meanwhile) and a printer that waits for the user ask for nothing: no frames then.
        // Only requests from this program's code (its files are relative, `src…`) count: egui
        // files one for the command sent below, which would keep the guard open for good.
        let ours = |c: &egui::RepaintCause| c.file.starts_with("src");
        let job_moved = self.jobs_running() && ctx.repaint_causes().iter().any(ours);
        let due = self.recovery_due_in();
        let waiting = crate::endsession::ending()
            // The OS window of a main window that was closed ends only in `ui`.
            || self.windows.gone
            || self.saving.active()
            || self
                .tabs
                .iter()
                .filter_map(|t| t.doc.as_ref())
                .any(|d| !d.edit.settled())
            || self.recovery_busy()
            || due == Some(Duration::ZERO)
            || job_moved;
        if waiting {
            let paint = egui::ViewportCommand::RequestPaintWhileHidden;
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, paint);
        } else if let Some(after) = due {
            // Asked for again: a logic-only pass takes the pending request with it.
            ctx.request_repaint_after(after);
        }
    }

    /// A long job is under way that only `ui` moves on: it takes the answers of the worker or of
    /// a thread and asks for the next step (#150). Short reads that follow a click (Insert,
    /// Replace, page marks, stamps, attachments, comment import) and the updater are left out.
    fn jobs_running(&self) -> bool {
        self.print_job.is_some()
            || self.export_dlg.running()
            || self.ocr_dlg.running()
            || self.enhance_dlg.running()
            || self.scan_dlg.running()
            || self.create_pdf_dlg.running()
            || self.merge_dlg.running()
            || self.bookmark_gen.as_ref().is_some_and(|g| g.running())
            || self.url_job.is_some()
            || self.find_all.running()
            || self.folder_find.running()
            || self.copy_job.is_some()
            || self.mark_job.is_some()
            || self.page_copy.running()
            || self.redact.running()
            || self.redact_apply.running()
            || !self.trashing.is_empty()
    }

    fn info(&mut self, s: String) {
        self.status_info = Some((s, Instant::now()));
    }
}

/// While any window of the program is shown, eframe runs `ui` itself (the same rule).
fn ui_follows(ctx: &egui::Context) -> bool {
    let shown = |v: &egui::ViewportInfo| v.visible().unwrap_or(true);
    ctx.input(|i| i.raw.viewports.values().any(shown))
}

impl eframe::App for App {
    /// Runs before every `logic`. Only here is the input known that waits for the next `ui` when
    /// eframe runs `logic` alone.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.note_input(raw_input);
    }

    /// Runs before every `ui`, and alone while the window is hidden (minimized): eframe calls no
    /// `ui` then, so what must not wait for the window to be shown belongs here.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.follow_focus(ctx);
        self.guard_window_close(ctx);
        self.handle_other_instances(ctx);
        self.work_while_hidden(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.program_frame(&ctx);
        self.draw_windows(ui);
        self.input_handled();
        self.save_config(false);
        let session_pending = self.sync_session() | self.sync_places();
        // Keep the status message timeout and the delayed settings write running while idle.
        let opening = self.tabs.iter().any(|t| t.opening.is_some());
        if self.cfg_dirty || self.status_info.is_some() || opening || session_pending {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_config(true);
        self.save_session_at_exit();
        self.places_at_exit();
        self.recovery_exit();
        self.signed_versions_exit();
        crate::diag::info("exit", "clean exit");
    }
}

#[cfg(test)]
mod title_tests {
    use super::*;

    #[test]
    fn the_program_name_comes_before_the_document() {
        assert_eq!(window_title(None), base_title());
        let t = window_title(Some("a long name.pdf".into()));
        assert_eq!(t, format!("{} – a long name.pdf", base_title()));
    }
}
