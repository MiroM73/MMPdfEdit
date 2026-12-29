//! One frame of the program (`eframe::App::ui`): the work of the program, what is drawn in a main
//! window (`window_frame`), and the tool windows. The order of the calls matters: the keys are
//! taken by the first one that wants them, and what the pointer did on the page goes to the worker
//! in the same frame.

use crate::app::*;

impl App {
    /// The work of the program before anything is drawn: the answers of the worker and of threads.
    pub(in crate::app) fn program_frame(&mut self, ctx: &egui::Context) {
        self.poll_pdf(ctx);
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

    /// The tool windows and dialogs, with the polls of their jobs.
    pub(in crate::app) fn tool_windows(&mut self, ctx: &egui::Context) {
        self.about_window(ctx);
        self.report_window(ctx);
        self.shortcuts_window(ctx);
        self.snapshot_frame(ctx);
        self.loupe_window(ctx);
        self.stamp_frame(ctx);
        self.preferences_window(ctx);
        self.print_window(ctx);
        self.insert_window(ctx);
        self.split_window(ctx);
        self.signatures_window(ctx);
        self.signed_version_frame();
        self.lost_signatures_frame();
        self.sign_window(ctx);
        self.merge_window(ctx);
        self.replace_window(ctx);
        self.number_window(ctx);
        self.calibrate_window(ctx);
        self.crop_window(ctx);
        self.marks_window(ctx);
        self.redact_search_window(ctx);
        self.redact_apply_window(ctx);
        self.poll_page_copy(ctx);
        self.security_window(ctx);
        self.optimise_window(ctx);
        self.compare_window(ctx);
        self.word_window(ctx);
        self.sanitize_window(ctx);
        self.unlock_window(ctx);
        self.export_window(ctx);
        self.ocr_window(ctx);
        self.scan_window(ctx);
        self.create_pdf_window(ctx);
        self.enhance_window(ctx);
        self.assoc_window(ctx);
        self.rename_window(ctx);
        self.properties_window(ctx);
        self.bookmark_import_window(ctx);
        self.bookmark_gen_window(ctx);
        self.link_window(ctx);
        self.field_window(ctx);
        self.find_results_window(ctx);
        self.update_window(ctx);
        self.poll_update(ctx);
        self.poll_folder_find();
    }

    /// The end of the frame of a main window, after everything that may be drawn inside it.
    pub(in crate::app) fn window_end(&mut self, ctx: &egui::Context) {
        self.full_screen_end(ctx);
        // The last word about the pointer: the bitmaps of the page tools (#141).
        crate::cursors::apply(ctx, self.cfg.pointer_size_percent);
    }

    /// The window title names the active document.
    fn update_title(&mut self, ctx: &egui::Context) {
        let title = window_title(self.active_tab().map(|t| t.marked_name(t.name())));
        if title != self.win.title {
            let command = egui::ViewportCommand::Title(title.clone());
            ctx.send_viewport_cmd_to(self.win.id.viewport(), command);
            self.win.title = title;
        }
    }
}
