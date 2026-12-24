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
mod fullscreen;
mod link_urls;
mod links;
mod lock_text;
mod lost_signatures;
mod loupe;
mod markup;
mod native_window;
mod opening;
mod organize;
mod page_copy;
mod placesync;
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
mod selection;
mod shapebar;
mod share;
mod sidepane;
mod signed_tab;
mod snapshot;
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
    /// Full screen / presentation (#116); never saved. Dropping the `App` drops its guard that
    /// keeps the screen awake.
    full_screen: Option<fullscreen::FullScreen>,
    /// A minimised ribbon shows the content of this tab over the document until a command runs (#117).
    ribbon_popup: Option<commands::Tab>,
    stamps: stamps::StampState,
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
    /// The main window, for a PIN prompt (0 = not known).
    window_handle: isize,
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
    quick: quicklaunch::QuickLaunch,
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
    /// The document tabs and the index of the active one.
    tabs: Vec<DocTab>,
    active: usize,
    /// This instance owns the session file (the only one that writes it) and the listener of
    /// the other processes that open files.
    owns_session: bool,
    session_saved: Session,
    /// The remembered positions of the documents (#175).
    places: placesync::PlacesState,
    session_written: Instant,
    /// Tabs were reordered / closed: write the session at once.
    session_structure_changed: bool,
    /// Bring the active tab into view in the tab strip (many tabs scroll).
    scroll_to_active_tab: bool,
    /// Text typed into the Show Sorted Tabs list to narrow it down.
    tab_filter: String,
    /// The tab being dragged in the strip, and where the tabs were when the drag began (#86).
    tab_drag: Option<tabs::TabDrag>,
    /// Where the tabs were drawn in the last frame.
    tab_rects: Vec<egui::Rect>,
    /// Text typed into the filter of the Recent Files list (cleared when the list closes).
    recent_filter: String,
    /// Which recent files are gone, and the last frame the list was shown in.
    recent_check: crate::recent::ExistCheck,
    recent_shown: u64,
    /// Whether the files of the restored session still exist, while that is being found out.
    session_check: Option<crate::recent::ExistCheck>,
    /// Text of the page number box in the status bar.
    page_input: String,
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
    crop_win: native_window::ToolWindow,
    marks_win: native_window::ToolWindow,
    number_dlg: dialogs::NumberDialog,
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
    /// The mouse tools of the page canvas; `Config::tool` names the active one.
    tools: Vec<Box<dyn crate::tools::Tool>>,
    /// The side panes (Bookmarks, Thumbnails, ...); what they keep per document is in `DocView`.
    panes: Vec<Box<dyn crate::panes::SidePane>>,
    /// The find bar: shown, the focus goes to its box, its text, and the id of the last search.
    find_open: bool,
    find_focus: bool,
    find_input: String,
    /// The last compiled find query: text, options and the matcher or the error of a pattern.
    find_compiled: Option<(String, SearchOptions, Result<Arc<Matcher>, String>)>,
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
    /// The window title last sent.
    title: String,
    /// Running as administrator: drag and drop from a normal Explorer window does not work.
    elevated: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, startup: crate::Startup) -> Self {
        let (cfg, _first_run) = Config::load();
        crate::shortcuts::install(&cfg.shortcuts);
        let repaint = cc.egui_ctx.clone();
        let mut pdf = PdfService::start_engine(move || repaint.request_repaint(), None);
        // A file on a server that does not answer must not hold up the worker for ~20 s (#58).
        pdf.check_before_open(std::path::Path::try_exists);
        let mut app = Self {
            lang_code: i18n::set_language(startup.lang.as_deref().unwrap_or(&cfg.language)),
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
            full_screen: None,
            ribbon_popup: None,
            stamps: Default::default(),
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
            window_handle: 0,
            split_dlg: dialogs::SplitDialog::default(),
            merge_win: native_window::ToolWindow::new("merge"),
            merge_dlg: dialogs::MergeDialog::default(),
            page_copy: page_copy::PageCopyState::default(),
            replace_win: native_window::ToolWindow::new("replace"),
            replace_dlg: dialogs::ReplaceDialog::default(),
            number_win: native_window::ToolWindow::new("number"),
            crop_win: native_window::ToolWindow::new("crop"),
            marks_win: native_window::ToolWindow::new("marks"),
            number_dlg: dialogs::NumberDialog::default(),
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
            active: 0,
            owns_session: false,
            session_saved: Session::default(),
            places: placesync::PlacesState::new(),
            session_written: Instant::now(),
            session_structure_changed: false,
            scroll_to_active_tab: true,
            tab_filter: String::new(),
            tab_drag: None,
            tab_rects: Vec::new(),
            recent_filter: String::new(),
            recent_check: crate::recent::ExistCheck::default(),
            recent_shown: 0,
            session_check: None,
            page_input: String::new(),
            instance: None,
            typing: Default::default(),
            saving: Default::default(),
            share: share::ShareState::new(&cc.egui_ctx),
            cutting: None,
            lost_signatures: Default::default(),
            recovery: Default::default(),
            recovery_win: native_window::ToolWindow::new("recovery"),
            unsaved_win: native_window::ToolWindow::new("unsaved"),
            tools: crate::tools::all(),
            panes: crate::panes::all(),
            find_open: false,
            find_focus: false,
            find_input: String::new(),
            find_compiled: None,
            next_search: 0,
            copy_job: None,
            mark_job: None,
            next_copy: 0,
            find_all: findall::FindAll::default(),
            folder_find: folderfind::FolderFind::default(),
            find_results: native_window::ToolWindow::new("find_results"),
            quick: Default::default(),
            title: String::new(),
            elevated: crate::elevation::is_elevated(),
        };
        egui_extras::install_image_loaders(&cc.egui_ctx);
        app.apply_theme(&cc.egui_ctx);
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = cc.window_handle()
                && let RawWindowHandle::Win32(h) = handle.as_raw()
            {
                app.window_handle = h.hwnd.get();
                crate::endsession::install(
                    h.hwnd.get(),
                    cc.egui_ctx.clone(),
                    &t!("recovery.block_reason"),
                );
            }
        }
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
        app.clean_signed_versions();
        let session = app.current_session(true);
        app.write_session(session);
        if !startup.after_update {
            app.auto_update_check(&cc.egui_ctx);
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
        for handover in batches {
            let files: Vec<PathBuf> = handover.paths.into_iter().filter(|p| p.is_file()).collect();
            self.open_files_at(files, handover.page.map(|p| p.saturating_sub(1)));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    /// eframe runs no `ui` for a minimized window, but the answers of the worker, saving, the
    /// recovery copies and the end of the Windows session are handled there: while one of them
    /// waits, a frame is asked for anyway. Every condition has to end by itself (a job only
    /// counts while something asks for a repaint), or a minimized window would paint all the
    /// time.
    fn work_while_hidden(&mut self, ctx: &egui::Context) {
        // While any window of the program is shown, eframe runs `ui` itself (the same rule).
        let shown = |v: &egui::ViewportInfo| v.visible().unwrap_or(true);
        if ctx.input(|i| i.raw.viewports.values().any(shown)) {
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
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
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

    /// The window title names the active document.
    fn update_title(&mut self, ctx: &egui::Context) {
        let title = window_title(self.tabs.get(self.active).map(|t| t.marked_name(t.name())));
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
    /// Runs before every `ui`, and alone while the window is hidden (minimized): eframe calls no
    /// `ui` then, so what must not wait for the window to be shown belongs here.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.guard_window_close(ctx);
        self.handle_other_instances(ctx);
        self.work_while_hidden(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_pdf(&ctx);
        self.poll_saves();
        self.poll_share();
        self.close_missing_session_tabs();
        self.handle_dropped_files(&ctx);
        // Before everything that reads keys: those of the Quick Launch box are its own (#209).
        self.quick.keys(&ctx, self.full_screen.is_some());
        self.presentation_keys(&ctx);
        self.handle_shortcuts(&ctx);
        self.route_zoom(&ctx);
        self.typewriter_frame(&ctx);
        self.comments_frame(&ctx);
        self.form_design_frame(&ctx);
        self.bookmarks_frame();
        self.link_urls_frame();
        self.redact_frame();
        self.clipboard_frame(&ctx);
        self.open_active_tab();
        self.prepare_for_tool();
        self.update_title(&ctx);

        if self.full_screen.is_none() {
            egui::Panel::top("ribbon").show(ui, |ui| in_interface(ui, |ui| self.ribbon(ui)));
            egui::Panel::top("tabs").show(ui, |ui| in_interface(ui, |ui| self.tab_strip(ui)));
            if self.find_open {
                egui::Panel::top("find").show(ui, |ui| in_interface(ui, |ui| self.find_bar(ui)));
            }
            if self.style_bar_shown() {
                egui::Panel::top("style").show(ui, |ui| in_interface(ui, |ui| self.style_bar(ui)));
            } else if let Some(kind) = self.shape_bar_kind() {
                egui::Panel::top("shape_bar")
                    .show(ui, |ui| in_interface(ui, |ui| self.shape_bar(ui, kind)));
            } else if self.cfg.tool == "calibrate" && self.doc().is_some() {
                egui::Panel::top("calibrate_bar")
                    .show(ui, |ui| in_interface(ui, |ui| self.calibrate_bar(ui)));
            } else if self.cfg.tool == "stamp" && self.doc().is_some() {
                egui::Panel::top("stamp_bar")
                    .show(ui, |ui| in_interface(ui, |ui| self.stamp_bar(ui)));
            } else if self.cfg.tool == "attach" && self.doc().is_some() {
                egui::Panel::top("attach_bar")
                    .show(ui, |ui| in_interface(ui, |ui| self.attach_bar(ui)));
            } else if self.cfg.tool == "redact" && self.doc().is_some() {
                egui::Panel::top("redact_bar")
                    .show(ui, |ui| in_interface(ui, |ui| self.redact_bar(ui)));
            } else if let Some(tool) = self.color_tool() {
                egui::Panel::top("color_bar")
                    .show(ui, |ui| in_interface(ui, |ui| self.color_bar(ui, tool)));
            }
            egui::Panel::bottom("status").show(ui, |ui| in_interface(ui, |ui| self.status_bar(ui)));
            self.side_panes(ui);
        }
        egui::CentralPanel::default()
            .frame(self.central_frame(ui))
            .show(ui, |ui| self.central_panel(ui));
        self.full_screen_frame(&ctx);
        // A click of the Attach File tool is answered in the same frame: none may follow it.
        self.attach_frame(&ctx);
        self.import_frame(&ctx);
        self.form_frame(&ctx);
        // What the pointer did on the page goes to the worker.
        self.send_edits(&ctx);
        self.advance_closing(&ctx);
        self.unsaved_window(&ctx);
        self.recovery_tick(&ctx);
        self.recovery_window(&ctx);

        self.about_window(&ctx);
        self.report_window(&ctx);
        self.shortcuts_window(&ctx);
        self.snapshot_frame(&ctx);
        self.loupe_window(&ctx);
        self.stamp_frame(&ctx);
        self.preferences_window(&ctx);
        self.print_window(&ctx);
        self.insert_window(&ctx);
        self.split_window(&ctx);
        self.signatures_window(&ctx);
        self.signed_version_frame();
        self.lost_signatures_frame();
        self.sign_window(&ctx);
        self.merge_window(&ctx);
        self.replace_window(&ctx);
        self.number_window(&ctx);
        self.calibrate_window(&ctx);
        self.crop_window(&ctx);
        self.marks_window(&ctx);
        self.redact_search_window(&ctx);
        self.redact_apply_window(&ctx);
        self.poll_page_copy(&ctx);
        self.security_window(&ctx);
        self.optimise_window(&ctx);
        self.compare_window(&ctx);
        self.word_window(&ctx);
        self.sanitize_window(&ctx);
        self.unlock_window(&ctx);
        self.export_window(&ctx);
        self.ocr_window(&ctx);
        self.scan_window(&ctx);
        self.create_pdf_window(&ctx);
        self.enhance_window(&ctx);
        self.assoc_window(&ctx);
        self.rename_window(&ctx);
        self.properties_window(&ctx);
        self.bookmark_import_window(&ctx);
        self.bookmark_gen_window(&ctx);
        self.link_window(&ctx);
        self.field_window(&ctx);
        self.find_results_window(&ctx);
        self.update_window(&ctx);
        self.poll_update(&ctx);
        self.poll_folder_find();
        self.save_config(false);
        let session_pending = self.sync_session() | self.sync_places();
        self.full_screen_end(&ctx);
        // The last word about the pointer: the bitmaps of the page tools (#141).
        crate::cursors::apply(&ctx, self.cfg.pointer_size_percent);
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
