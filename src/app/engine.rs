//! The command registry as seen from the UI: running commands, keyboard shortcuts and the
//! command state (the answers of the PDF worker are handled in `document.rs`).

use crate::app::comment_files::CopyOutput;
use crate::app::*;
use crate::pdf::annot::MarkupKind;
use crate::pdf::edit::Flatten;
use crate::pdf::marks::MarkKind;
use crate::presentation::ViewCommand;
use crate::view::{ViewMode, ZoomMode};

impl App {
    /// What the enabled predicates of the commands may look at.
    pub(in crate::app) fn command_state(&self) -> CommandState {
        let [can_cut, can_copy, can_paste, can_delete] = self.clipboard_state();
        CommandState {
            read_only: self.read_only_active(),
            has_document: self.doc().is_some(),
            has_file: self.has_shareable_file(),
            view: self.view_mode(),
            two_page_cover: self.cfg.two_page_cover,
            right_to_left: self.right_to_left(),
            view_turned: self.view_turn() != Turn::R0,
            split: self.doc().and_then(|d| d.split_dir()),
            page: self.doc().map_or(0, |d| d.view.current),
            page_count: self.doc().map_or(0, |d| d.pages.len()),
            tab_count: self.own_tabs().len(),
            new_window: self.windows.native,
            side_pane_visible: self.cfg.side_pane_visible,
            ribbon_minimized: self.cfg.ribbon_collapsed,
            full_screen: self.win.full_screen.is_some(),
            presenting: self.presenting(),
            select_text: self.cfg.tool == "select_text",
            typewriter: self.cfg.tool == "typewriter",
            highlight: self.cfg.tool == "highlight",
            underline: self.cfg.tool == "underline",
            strikeout: self.cfg.tool == "strikeout",
            sticky_note: self.cfg.tool == "sticky_note",
            callout: self.cfg.tool == "callout",
            attach: self.cfg.tool == "attach",
            shape: ShapeKind::from_id(&self.cfg.tool),
            eraser: self.cfg.tool == "eraser",
            calibrate: self.cfg.tool == "calibrate",
            stamp: self.cfg.tool == "stamp",
            form_tool: crate::tools::form_design::form_tool_id(&self.cfg.tool),
            design_denied: self.redact_denied() || self.printing_active(),
            form_selected: self
                .doc()
                .is_some_and(|d| !d.edit.form_selection().is_empty()),
            form_arrangeable: self.doc().map_or(0, |d| d.edit.arrangeable()),
            redact_tool: self.cfg.tool == "redact",
            redact_denied: self.redact_denied(),
            redactions: self.has_redactions(),
            has_selection: self.doc().is_some_and(|d| d.selection.is_some()),
            link_tool: self.cfg.tool == "link",
            link_borders: self.cfg.link_borders,
            snapshot_tool: self.cfg.tool == "snapshot",
            zoom_tool: self.cfg.tool == "zoom",
            loupe: self.loupe.is_open(),
            can_save: self
                .doc()
                .is_some_and(|d| d.edit.unsaved() && !self.saving.busy(d.id)),
            unsaved: self.doc().is_some_and(|d| d.edit.unsaved()),
            print_denied: self.doc().is_some_and(|d| d.print_denied),
            copy_denied: self.doc().is_some_and(|d| d.copy_denied),
            can_cut,
            can_copy,
            can_paste,
            can_delete,
            pages_allowed: self.doc().is_some_and(|d| d.edit.pages_allowed),
            can_go_back: self.doc().is_some_and(|d| d.view.history.can_go_back()),
            can_go_forward: self.doc().is_some_and(|d| d.view.history.can_go_forward()),
            can_undo: self.doc().is_some_and(|d| d.edit.can_undo()),
            can_redo: self.doc().is_some_and(|d| d.edit.can_redo()),
            dark_pages: self.active_tab().is_some_and(|t| t.dark.is_on()),
            highlight_fields: self.cfg.highlight_fields,
            highlight_required: self.cfg.highlight_required,
            has_form: self.doc().is_some_and(|d| d.is_form()),
            fill_denied: self.doc().is_some_and(|d| !d.rights.may_fill),
            restricted: self.doc().is_some_and(|d| !d.rights.all()),
            dark_keep_images: self
                .active_tab()
                .is_some_and(|t| t.dark == Dark::KeepImages),
        }
    }

    /// Executes what a command stands for.
    pub(in crate::app) fn run_action(&mut self, ctx: &egui::Context, action: Action) {
        // Wherever it was asked for: a signed version is not changed (#173).
        if action.changes_document() && self.refuse_read_only() {
            return;
        }
        // A command works on the fields where the arrow keys show them.
        if let Some(doc) = self.doc_mut() {
            doc.edit.finish_form_nudge();
        }
        match action {
            Action::Open => self.open_dialog(),
            Action::Print => {
                // What is being typed belongs on the paper.
                self.finish_typing();
                self.open_print_dialog();
            }
            Action::Save => {
                if let Some(id) = self.doc().map(|d| d.id) {
                    self.save(id);
                }
            }
            Action::SaveAs => self.save_as(ctx),
            Action::Undo => self.history_step(false),
            Action::Redo => self.history_step(true),
            Action::TypewriterTool => self.set_tool("typewriter"),
            Action::HighlightTool => self.markup_command(MarkupKind::Highlight),
            Action::UnderlineTool => self.markup_command(MarkupKind::Underline),
            Action::StrikeoutTool => self.markup_command(MarkupKind::StrikeOut),
            Action::StickyNoteTool => self.set_tool("sticky_note"),
            Action::CalloutTool => self.set_tool("callout"),
            Action::AttachTool => self.set_tool("attach"),
            Action::ImportComments => self.import_comments(ctx),
            Action::ExportComments => self.comment_copy(CopyOutput::Xfdf),
            Action::SummariseComments => self.comment_copy(CopyOutput::Summary),
            Action::PrintSummary => self.print_comment_summary(),
            Action::FlattenComments => self.comment_copy(CopyOutput::Pdf {
                flatten: Flatten::COMMENTS,
            }),
            Action::ExportFormData => self.export_form_data(),
            Action::ImportFormData => self.import_form_data(ctx),
            Action::ResetForm => self.reset_form(),
            Action::FlattenForm => self.flatten_form(),
            Action::HighlightRequired => {
                self.cfg.highlight_required = !self.cfg.highlight_required;
                self.cfg_dirty = true;
            }
            Action::EditForm => self.edit_form_mode(),
            Action::FormTool(kind) => self.form_tool(kind),
            Action::FieldProperties => self.open_field_window(),
            Action::FormArrange(op) => self.form_arrange(op),
            Action::FormOrderTool => self.form_order_tool(),
            Action::FormDuplicate => self.form_duplicate(),
            Action::ShapeTool(kind) => self.set_tool(kind.id()),
            Action::EraserTool => self.set_tool("eraser"),
            Action::CalibrateTool => self.set_tool("calibrate"),
            Action::Stamps => self.open_stamps(),
            Action::AddImage => self.add_image(ctx),
            Action::Handwriting => self.open_handwriting(ctx),
            Action::Cut => self.clip_cut(ctx),
            Action::Copy => self.clip_copy(ctx),
            Action::Paste => self.paste_clip(None),
            Action::Delete => self.clip_delete(),
            Action::CloseTab => {
                if let Some(index) = self.active() {
                    self.request_close_tab(index);
                }
            }
            Action::Exit => self.request_exit(ctx),
            Action::About => self.about.open(),
            Action::Shortcuts => self.shortcuts_win.open(),
            Action::QuickLaunch => {
                self.win.quick.activate();
                ctx.request_repaint();
            }
            Action::CheckUpdates => self.show_updates(ctx),
            Action::DefaultApp => self.open_assoc_dialog(),
            Action::OpenLogFolder => self.open_log_folder(),
            Action::ReportProblem => self.open_report(ctx),
            Action::Preferences => self.preferences.open(),
            // A drop-down list of the ribbon (`ribbon.rs`), nothing to run.
            Action::RecentFiles => {}
            Action::ZoomIn => self.step_zoom(true),
            Action::ZoomOut => self.step_zoom(false),
            Action::SnapshotTool => self.set_tool("snapshot"),
            Action::ZoomTool => self.set_tool("zoom"),
            Action::Loupe => self.toggle_loupe(),
            Action::ActualSize => {
                self.set_zoom_command(ViewCommand::ActualSize, ZoomMode::Percent(100.0))
            }
            Action::FitPage => self.set_zoom_command(ViewCommand::FitPage, ZoomMode::FitPage),
            Action::FitWidth => self.set_zoom_command(ViewCommand::FitWidth, ZoomMode::FitWidth),
            Action::SinglePage => self.set_view_mode(ViewMode::Single),
            Action::ContinuousScroll => self.set_view_mode(ViewMode::Continuous),
            Action::TwoPages => self.set_view_mode(ViewMode::TwoPages),
            Action::TwoPagesContinuous => self.set_view_mode(ViewMode::TwoPagesContinuous),
            Action::CoverPage => self.toggle_two_page_cover(),
            Action::RightToLeft => self.toggle_right_to_left(),
            Action::RotateViewCw => self.set_view_turn(self.view_turn().cw()),
            Action::RotateViewCcw => self.set_view_turn(self.view_turn().ccw()),
            Action::RotateViewReset => self.set_view_turn(Turn::R0),
            Action::SplitHorizontal if self.view_command_allowed(ViewCommand::Split) => {
                self.choose_split(crate::splitview::SplitDir::Horizontal)
            }
            Action::SplitVertical if self.view_command_allowed(ViewCommand::Split) => {
                self.choose_split(crate::splitview::SplitDir::Vertical)
            }
            Action::RemoveSplit if self.view_command_allowed(ViewCommand::Split) => {
                self.remove_split()
            }
            // A presentation shows one page: the split commands do nothing there (#164).
            Action::SplitHorizontal | Action::SplitVertical | Action::RemoveSplit => {}
            Action::DarkPages => self.toggle_dark_pages(),
            Action::DarkKeepImages => self.toggle_dark_keep_images(),
            Action::HighlightFields => {
                self.cfg.highlight_fields = !self.cfg.highlight_fields;
                self.cfg_dirty = true;
            }
            Action::NextPage => self.go_relative(1),
            Action::PrevPage => self.go_relative(-1),
            Action::FirstPage => self.jump_to_page(0),
            Action::LastPage => self.jump_to_page(usize::MAX),
            Action::NavBack => self.nav_back(),
            Action::NavForward => self.nav_forward(),
            Action::AddBookmark => self.add_bookmark(ctx),
            Action::LinkTool => {
                self.set_tool("link");
                // The links of the file are known once it is prepared for editing.
                if let Some(id) = self.doc().map(|d| d.id) {
                    self.prepare_session(id);
                }
            }
            Action::LinkUrls => self.start_link_urls(),
            Action::LinkBorders => {
                self.cfg.link_borders = !self.cfg.link_borders;
                self.cfg_dirty = true;
            }
            Action::ImportBookmarks => self.open_bookmark_import(),
            Action::GenerateBookmarks => self.open_bookmark_gen(),
            Action::CopyBookmarks => self.copy_bookmarks(ctx),
            Action::ExportBookmarks => self.export_bookmarks(),
            Action::DeleteAllBookmarks => self.bookmark_request(
                ctx,
                crate::panes::bookmarks_edit::BookmarkRequest::DeleteAll,
            ),
            Action::NextTab => self.switch_tab(true),
            Action::PrevTab => self.switch_tab(false),
            Action::TabToNewWindow => {
                if let Some(index) = self.active() {
                    self.move_tab_to_window(index, None);
                }
            }
            Action::NewWindow => {
                if let Some(index) = self.active() {
                    self.show_in_new_window(index);
                }
            }
            Action::HandTool => self.set_tool("hand"),
            Action::SelectTextTool => self.set_tool("select_text"),
            Action::SelectAll => self.select_all(),
            Action::SelectPage => self.select_page(),
            Action::RotateLeft => self.rotate_pages(-1),
            Action::RotateRight => self.rotate_pages(1),
            Action::DeletePages => self.delete_pages(),
            Action::InsertPages => self.open_insert_dialog(),
            Action::ReplacePages => self.open_replace_dialog(),
            Action::DuplicatePages => self.duplicate_pages(),
            Action::NumberPages => self.open_number_dialog(),
            Action::CropPages => self.open_crop_dialog(),
            Action::HeaderFooter => self.open_marks_dialog(MarkKind::HeaderFooter),
            Action::Watermark => self.open_marks_dialog(MarkKind::Watermark),
            Action::Bates => self.open_marks_dialog(MarkKind::Bates),
            Action::BlankPage => self.blank_page(),
            Action::ExtractPages => self.extract_pages(),
            Action::SplitDocument => self.open_split_dialog(),
            Action::MergeFiles => self.open_merge_dialog(),
            Action::CleanCopy => self.save_cleaned_copy(),
            Action::ShareEmail => self.share_email(),
            Action::ShareCopyFile => self.share_tab_command(ctx, tabmenu::TabCmd::CopyFile),
            Action::ShareOpenDefault => self.share_open_default(),
            Action::ShareOpenWith => self.share_open_with(),
            Action::ShareShowInFolder => self.share_tab_command(ctx, tabmenu::TabCmd::OpenFolder),
            Action::Security => self.open_security_dialog(),
            Action::Sanitize => self.open_sanitize_dialog(),
            Action::Optimise => self.open_optimise_dialog(),
            Action::CompareDocuments => self.open_compare_dialog(),
            Action::ExportWord => self.open_word_dialog(),
            Action::ExportTables => self.open_tables_dialog(),
            Action::EnterOwnerPassword => self.open_unlock_dialog(),
            Action::Signatures => self.open_signatures_dialog(),
            Action::SignDocument => self.open_sign_dialog(None),
            Action::RedactArea => self.redact_tool(),
            Action::RedactText => self.redact_selection(ctx),
            Action::RedactSearch => self.open_redact_search(),
            Action::RedactApply => self.open_redact_apply(),
            Action::RedactRemove => self.remove_redactions(),
            Action::ExportImages => self.open_export_dialog(),
            Action::Ocr => self.open_ocr_dialog(),
            Action::Scan => self.open_scan_dialog(),
            Action::CreatePdf => self.open_create_pdf_dialog(),
            Action::Enhance => self.open_enhance_dialog(),
            Action::Find => self.open_find(),
            Action::FindNext => self.find_step(true),
            Action::FindPrev => self.find_step(false),
            Action::ToggleRibbon => self.toggle_ribbon(),
            Action::ToggleFullScreen => self.toggle_full_screen(ctx),
            Action::Presentation => self.toggle_presentation(ctx),
            Action::ToggleSidePane => {
                self.cfg.side_pane_visible = !self.cfg.side_pane_visible;
                self.cfg_dirty = true;
            }
        }
    }

    /// Highlight / Underline / Strikeout: selected text is marked at once; without a selection the
    /// tool is chosen (it selects like Select Text and marks when the mouse lets go).
    fn markup_command(&mut self, kind: MarkupKind) {
        if self.doc().is_some_and(|d| d.selection.is_some()) {
            self.start_mark(kind);
        } else {
            self.set_tool(crate::tools::markup_tool_id(kind));
        }
    }

    /// Runs the command whose keyboard shortcut was pressed.
    pub(in crate::app) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // A key pressed to become a shortcut is not a command (#117).
        if self.shortcuts_dlg.capturing() {
            return;
        }
        let effective = crate::shortcuts::current();
        // The main-row `+` / `-` keys of layouts that type them without Shift (#162).
        ctx.input_mut(|i| {
            crate::keylayout::rewrite(&mut i.events, crate::keylayout::system_aliases, |key| {
                effective
                    .owner(&egui::KeyboardShortcut::new(
                        crate::keylayout::ctrl_shift(),
                        key,
                    ))
                    .is_some()
            })
        });
        let state = self.command_state();
        // Keys a text field uses itself stay with it (and are not consumed, or it never sees them).
        let typing = ctx.text_edit_focused();
        for action in shortcut_actions(ctx, &effective, &state, typing) {
            self.run_action(ctx, action);
        }
        // The back / forward buttons of the mouse, as in a web browser (#93).
        let (back, forward) = ctx.input(|i| {
            (
                i.pointer.button_pressed(egui::PointerButton::Extra1),
                i.pointer.button_pressed(egui::PointerButton::Extra2),
            )
        });
        if back && state.can_go_back {
            self.nav_back();
        }
        if forward && state.can_go_forward {
            self.nav_forward();
        }
    }
}

/// The commands whose shortcuts were pressed, the pressed keys taken from the frame. While
/// `typing` in a text field the keys it uses itself are left to it.
pub(in crate::app) fn shortcut_actions(
    ctx: &egui::Context,
    effective: &crate::shortcuts::Effective,
    state: &CommandState,
    typing: bool,
) -> Vec<Action> {
    // A shortcut also matches with an extra Shift: those with Shift are asked first, or
    // Ctrl+Shift+S would be taken by Ctrl+S.
    let shifted = |c: &&commands::Command| effective.get(c).is_some_and(|(s, _)| s.modifiers.shift);
    let all = || commands::COMMANDS.iter();
    let mut pressed = Vec::new();
    for c in all().filter(shifted).chain(all().filter(|c| !shifted(c))) {
        let Some((shortcut, scope)) = effective.get(c) else {
            continue;
        };
        // Duplicating fields is no key of a text field, but it waits until the typing is over.
        let waits = scope == commands::ShortcutScope::Viewer || c.action == Action::FormDuplicate;
        if typing && waits {
            continue;
        }
        if c.is_enabled(state) && ctx.input_mut(|i| i.consume_shortcut(&shortcut)) {
            pressed.push(c.action);
        }
    }
    pressed
}
