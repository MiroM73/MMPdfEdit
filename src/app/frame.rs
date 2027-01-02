//! One frame of the program (`eframe::App::ui`): the work of the program, what is drawn in a main
//! window (`window_frame`), and the tool windows. The order of the calls matters: the keys are
//! taken by the first one that wants them, and what the pointer did on the page goes to the worker
//! in the same frame.

use crate::app::native_window::ToolWindow;
use crate::app::window_state::WinId;
use crate::app::*;

/// A tool window and what draws it (and moves its job on, also while it is closed).
struct Dialog {
    window: Window,
    show: Show,
    /// It goes on when the main window it was opened from closes: it has a list of files of its own.
    stays: bool,
    /// It works with the document shown in its main window, and goes where the tab of it goes.
    follows: bool,
}

type Window = fn(&mut App) -> &mut ToolWindow;
type Show = fn(&mut App, &egui::Context);

const fn dialog(window: Window, show: Show) -> Dialog {
    Dialog {
        window,
        show,
        stays: false,
        follows: true,
    }
}

const fn staying(window: Window, show: Show) -> Dialog {
    Dialog {
        stays: true,
        follows: false,
        ..dialog(window, show)
    }
}

/// In the order they are drawn. Which main window one belongs to is said when it is opened
/// (`ToolWindow::open_from`); About, Preferences and the like belong to none.
const DIALOGS: &[Dialog] = &[
    staying(|a| &mut a.about, App::about_window),
    staying(|a| &mut a.report_win, App::report_window),
    staying(|a| &mut a.shortcuts_win, App::shortcuts_window),
    staying(|a| &mut a.loupe.win, App::loupe_window),
    staying(|a| &mut a.stamps.window, App::stamp_frame),
    staying(|a| &mut a.handwriting.window, App::handwriting_frame),
    staying(|a| &mut a.preferences, App::preferences_window),
    dialog(|a| &mut a.print_win, App::print_window),
    dialog(|a| &mut a.insert_win, App::insert_window),
    dialog(|a| &mut a.split_win, App::split_window),
    dialog(|a| &mut a.signatures_win, App::signatures_window),
    dialog(|a| &mut a.sign_win, App::sign_window),
    staying(|a| &mut a.merge_win, App::merge_window),
    dialog(|a| &mut a.replace_win, App::replace_window),
    dialog(|a| &mut a.number_win, App::number_window),
    dialog(|a| &mut a.delete_win, App::delete_window),
    dialog(|a| &mut a.calibrate_win, App::calibrate_window),
    dialog(|a| &mut a.crop_win, App::crop_window),
    dialog(|a| &mut a.marks_win, App::marks_window),
    dialog(|a| &mut a.redact_search_win, App::redact_search_window),
    dialog(|a| &mut a.redact_apply_win, App::redact_apply_window),
    dialog(|a| &mut a.security_win, App::security_window),
    dialog(|a| &mut a.optimise_win, App::optimise_window),
    staying(|a| &mut a.compare_win, App::compare_window),
    dialog(|a| &mut a.word_win, App::word_window),
    dialog(|a| &mut a.tables_win, App::tables_window),
    dialog(|a| &mut a.sanitize_win, App::sanitize_window),
    dialog(|a| &mut a.unlock_win, App::unlock_window),
    dialog(|a| &mut a.export_win, App::export_window),
    dialog(|a| &mut a.ocr_win, App::ocr_window),
    // Its pages may be for the document.
    Dialog {
        follows: true,
        ..staying(|a| &mut a.scan_win, App::scan_window)
    },
    staying(|a| &mut a.create_pdf_win, App::create_pdf_window),
    dialog(|a| &mut a.enhance_win, App::enhance_window),
    staying(|a| &mut a.assoc_win, App::assoc_window),
    dialog(|a| &mut a.rename_win, App::rename_window),
    dialog(|a| &mut a.properties_win, App::properties_window),
    dialog(|a| &mut a.bookmark_import_win, App::bookmark_import_window),
    dialog(|a| &mut a.bookmark_gen_win, App::bookmark_gen_window),
    dialog(|a| &mut a.link_win, App::link_window),
    dialog(|a| &mut a.field_win, App::field_window),
    // The search is that of a find bar.
    Dialog {
        follows: false,
        ..dialog(|a| &mut a.find_results, App::find_results_window)
    },
    staying(|a| &mut a.update_win, App::update_window),
];

impl App {
    /// The work of the program before anything is drawn: the answers of the worker and of threads.
    pub(in crate::app) fn program_frame(&mut self, ctx: &egui::Context) {
        self.poll_pdf(ctx);
        self.waiting_frame();
        self.poll_saves();
        self.poll_share();
        self.close_missing_session_tabs();
    }

    /// Everything of one main window (`App::win`): its keys, its bars and panes, the page.
    pub(in crate::app) fn window_frame(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.handle_dropped_files(&ctx);
        // Before everything that reads keys: those of the Quick Launch box are its own (#209).
        self.win.quick.keys(&ctx, self.win.full_screen.is_some());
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

        if self.win.full_screen.is_none() {
            self.window_bars(ui);
            self.side_panes(ui);
        }
        egui::CentralPanel::default()
            .frame(self.central_frame(ui))
            .show(ui, |ui| self.central_panel(ui));
        self.full_screen_frame(&ctx);
        // A click of the Attach File tool is answered in the same frame: none may follow it.
        self.attach_frame(&ctx);
        self.win.enter =
            !ctx.egui_wants_keyboard_input() && ctx.input(|i| i.key_pressed(egui::Key::Enter));
    }

    /// The bars above and below the document.
    fn window_bars(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("ribbon").show(ui, |ui| in_interface(ui, |ui| self.ribbon(ui)));
        egui::Panel::top("tabs").show(ui, |ui| in_interface(ui, |ui| self.tab_strip(ui)));
        if self.win.find_open {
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
            egui::Panel::top("stamp_bar").show(ui, |ui| in_interface(ui, |ui| self.stamp_bar(ui)));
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
    }

    /// The work of the program after the document was drawn: files read by threads, the changes for
    /// the worker, closing and the recovery copies.
    pub(in crate::app) fn program_work(&mut self, ctx: &egui::Context) {
        self.import_frame(ctx);
        self.form_frame(ctx);
        // What the pointer did on the page goes to the worker.
        self.send_edits(ctx);
        self.advance_closing(ctx);
        self.unsaved_window(ctx);
        self.recovery_tick(ctx);
        self.recovery_window(ctx);
    }

    /// The rest of the work of the program that is no window: once in a frame.
    pub(in crate::app) fn program_polls(&mut self, ctx: &egui::Context) {
        self.snapshot_frame(ctx);
        self.signed_version_frame();
        self.lost_signatures_frame();
        self.poll_page_copy(ctx);
        self.poll_update(ctx);
        self.poll_folder_find();
    }

    /// The tool windows and dialogs, with the polls of their jobs. Each runs with the main window
    /// it belongs to as the current one. `inside`: only those of this main window (they are drawn
    /// inside it).
    pub(in crate::app) fn tool_windows(&mut self, ctx: &egui::Context, inside: Option<WinId>) {
        for dialog in DIALOGS {
            let window = (dialog.window)(self);
            let host = window.owner();
            let host = host.unwrap_or(self.windows.focused);
            if inside.is_none_or(|id| id == host) {
                self.in_window(host, |app| (dialog.show)(app, ctx));
            }
        }
    }

    /// Whether the tool window is drawn inside the current main window: that one gets what is
    /// dropped or pasted for it too.
    pub(in crate::app) fn hosts(&self, ctx: &egui::Context, window: &ToolWindow) -> bool {
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let host = window.owner().unwrap_or(self.windows.focused);
        !native && host == self.win.id
    }

    /// The main window `id` closes: its dialogs end, as if closed by the user. Those that work with
    /// no document of it go on in another main window.
    pub(in crate::app) fn end_dialogs_of(&mut self, id: WinId) {
        if self.crop_win.owner() == Some(id) && self.crop_win.is_open() {
            self.close_crop();
        }
        for dialog in DIALOGS {
            let window = (dialog.window)(self);
            if window.owner() == Some(id) {
                window.set_owner(None);
                if !dialog.stays {
                    window.close();
                }
            }
        }
    }

    /// The tab of the document `doc` goes from a main window to another one, and with it the dialogs
    /// that work with it. `shown`: it was the active one, so those that name no document work with
    /// it too.
    pub(in crate::app) fn dialogs_follow(
        &mut self,
        (from, to): (WinId, WinId),
        doc: Option<DocId>,
        shown: bool,
    ) {
        for dialog in DIALOGS.iter().filter(|d| d.follows) {
            let window = (dialog.window)(self);
            let its = match window.doc() {
                Some(id) => doc == Some(id),
                None => shown,
            };
            if its && window.owner() == Some(from) {
                window.set_owner(Some(to));
            }
        }
    }

    /// The current main window and its document: what a dialog is opened for.
    pub(in crate::app) fn here(&self) -> (WinId, Option<DocId>) {
        (self.win.id, self.doc().map(|d| d.id))
    }

    /// Why the button of a dialog does nothing: another document is shown than the one its fields
    /// were filled in for.
    pub(in crate::app) fn other_document(&self, window: &ToolWindow) -> Option<String> {
        let meant = window.doc()?;
        (self.doc().map(|d| d.id) != Some(meant)).then(|| t!("dialog.err.other_document"))
    }

    /// The main window `from` is called `to` now (`take_over`).
    pub(in crate::app) fn dialogs_renamed(&mut self, from: WinId, to: WinId) {
        for dialog in DIALOGS {
            let window = (dialog.window)(self);
            if window.owner() == Some(from) {
                window.set_owner(Some(to));
            }
        }
    }

    /// The end of the frame of a main window, after everything that may be drawn inside it.
    pub(in crate::app) fn window_end(&mut self, ctx: &egui::Context) {
        self.full_screen_end(ctx);
        self.wake_other_views(ctx);
        // The last word about the pointer: the bitmaps of the page tools (#141).
        crate::cursors::apply(ctx, self.cfg.pointer_size_percent);
    }

    /// The window title names the active document.
    fn update_title(&mut self, ctx: &egui::Context) {
        let name = |i: usize| self.tabs[i].marked_name(self.numbered(i, self.tabs[i].name()));
        let title = window_title(self.active().map(name));
        if title != self.win.title {
            let command = egui::ViewportCommand::Title(title.clone());
            ctx.send_viewport_cmd_to(self.win.id.viewport(), command);
            self.win.title = title;
        }
    }
}
