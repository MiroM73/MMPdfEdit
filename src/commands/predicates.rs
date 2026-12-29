//! The `enabled` / `checked` predicates of the commands, and why a command is disabled.

use super::*;

pub(super) fn always(_: &CommandState) -> bool {
    true
}

/// The file association is a Windows registry matter.
pub(super) fn windows_only(_: &CommandState) -> bool {
    cfg!(windows)
}

pub(super) fn has_document(s: &CommandState) -> bool {
    s.has_document
}

/// Compare Documents needs two documents to compare (#124).
pub(super) fn two_tabs(s: &CommandState) -> bool {
    s.has_document && s.tab_count >= 2
}

/// Signing uses the certificates of Windows (#110).
pub fn can_sign(s: &CommandState) -> bool {
    s.has_file && s.has_document && cfg!(windows)
}

/// Marking for redaction (#108).
pub(super) fn can_redact(s: &CommandState) -> bool {
    s.has_document && !s.redact_denied
}

pub(super) fn can_redact_text(s: &CommandState) -> bool {
    can_redact(s) && s.has_selection
}

/// Applying or removing marks: there are some, or it is not known yet.
pub(super) fn has_redactions(s: &CommandState) -> bool {
    can_redact(s) && s.redactions != Some(false)
}

pub(super) fn is_redact_tool(s: &CommandState) -> bool {
    s.redact_tool
}

/// The owner password helps a document whose permissions forbid something (#172).
pub(super) fn can_enter_owner_password(s: &CommandState) -> bool {
    s.has_document && s.restricted
}

pub(super) fn has_document_or_full_screen(s: &CommandState) -> bool {
    s.has_document || s.full_screen
}

/// Printing needs a document and the Windows print system.
pub(super) fn can_print(s: &CommandState) -> bool {
    s.has_document && cfg!(windows) && !s.print_denied
}

/// Pictures of the pages are "copying text and graphics" (#81); so is the Snapshot tool (#169).
pub(super) fn can_export(s: &CommandState) -> bool {
    s.has_document && !s.copy_denied
}

/// Scanning needs a scanner backend: WIA, so Windows.
pub(super) fn can_scan(_: &CommandState) -> bool {
    cfg!(windows)
}

/// The Share commands act on the file of the document (#118).
pub(super) fn has_file(s: &CommandState) -> bool {
    s.has_file
}

/// The file goes on the clipboard through the Windows shell, and only as it is saved: with
/// unsaved changes the command is off, like the entry of the tab menu (#160).
pub(super) fn can_copy_file(s: &CommandState) -> bool {
    copy_file_why(
        crate::shellfile::SUPPORTED,
        s.has_document,
        s.has_file,
        s.unsaved,
    )
    .is_none()
}

/// Why *Copy File* is not possible (`None`: it is), as a translation key. The one rule of the
/// Share tab, the quick access toolbar and the tab menu (#160). `has_file`: the document has a
/// file of its own to copy.
pub fn copy_file_why(
    supported: bool,
    has_document: bool,
    has_file: bool,
    unsaved: bool,
) -> Option<&'static str> {
    if !supported {
        Some("tabmenu.windows_only")
    } else if !has_document {
        Some("command.no_document")
    } else if unsaved {
        Some("tabmenu.save_first")
    } else if !has_file {
        Some("share.no_file")
    } else {
        None
    }
}

/// Why a command is disabled now, as a translation key (`None`: it is enabled, or there is
/// nothing more to say than its label). Shown under the label in the tooltip of the ribbon and
/// the quick access toolbar (#160). Keyed by the action where the reason is special; the rest
/// get "open a document" when a document is all they miss.
pub fn disabled_reason(c: &Command, s: &CommandState) -> Option<&'static str> {
    if c.is_enabled(s) {
        return None;
    }
    if s.read_only && c.action.changes_document() {
        return Some("signed.read_only");
    }
    let windows = cfg!(windows);
    match c.action {
        Action::ShareCopyFile if s.has_document && s.read_only => Some("signed.no_file"),
        Action::ShareCopyFile => copy_file_why(
            crate::shellfile::SUPPORTED,
            s.has_document,
            s.has_file,
            s.unsaved,
        ),
        Action::ShareOpenWith if !windows => Some("tabmenu.windows_only"),
        Action::ShareEmail
        | Action::ShareOpenDefault
        | Action::ShareOpenWith
        | Action::ShareShowInFolder => {
            if !s.has_document {
                Some("command.no_document")
            } else if s.read_only {
                Some("signed.no_file")
            } else if !s.has_file {
                Some("share.no_file")
            } else {
                None
            }
        }
        Action::TabToNewWindow => Some(if s.tab_count == 0 {
            "command.no_document"
        } else if s.new_window {
            "tabmenu.only_tab"
        } else {
            "tabmenu.no_windows"
        }),
        Action::NewWindow => Some(if s.has_document {
            "tabmenu.no_windows"
        } else {
            "command.no_document"
        }),
        Action::Print | Action::PrintSummary if !windows => Some("tabmenu.windows_only"),
        Action::Print | Action::PrintSummary if s.has_document && s.print_denied => {
            Some("print.err.denied")
        }
        Action::ExportImages | Action::SnapshotTool if s.has_document && s.copy_denied => {
            Some("convert.err.denied")
        }
        Action::ExportFormData
        | Action::ImportFormData
        | Action::ResetForm
        | Action::FlattenForm
        | Action::HighlightRequired => Some(if !s.has_document {
            "command.no_document"
        } else if !s.has_form {
            "form.none"
        } else if c.action == Action::ExportFormData && s.copy_denied {
            "convert.err.denied"
        } else {
            "form.error.fill_denied"
        }),
        Action::EditForm
        | Action::FormTool(_)
        | Action::FormOrderTool
        | Action::FieldProperties
        | Action::FormDuplicate
        | Action::FormArrange(_)
            if !s.has_document =>
        {
            Some("command.no_document")
        }
        Action::EditForm
        | Action::FormTool(_)
        | Action::FormOrderTool
        | Action::FieldProperties
        | Action::FormDuplicate
        | Action::FormArrange(_)
            if s.design_denied =>
        {
            Some("field.err.denied")
        }
        Action::FieldProperties | Action::FormDuplicate => Some("field.none_selected"),
        Action::FormArrange(op) if op.needs() > 2 => Some("field.arrange_need3"),
        Action::FormArrange(_) => Some("field.arrange_need2"),
        Action::Scan if !windows => Some("tabmenu.windows_only"),
        Action::SignDocument if !windows => Some("tabmenu.windows_only"),
        Action::EnterOwnerPassword if !s.has_document => Some("command.no_document"),
        Action::EnterOwnerPassword if !s.restricted => Some("unlock.none"),
        Action::Signatures if !s.has_document => Some("command.no_document"),
        Action::RedactArea
        | Action::RedactText
        | Action::RedactSearch
        | Action::RedactApply
        | Action::RedactRemove => Some(if !s.has_document {
            "command.no_document"
        } else if s.redact_denied {
            "redact.err.denied"
        } else if c.action == Action::RedactText {
            "redact.no_selection"
        } else {
            "redact.none"
        }),
        _ if !s.has_document => {
            // Only when a document is what the command misses.
            let with_document = CommandState {
                has_document: true,
                ..*s
            };
            c.is_enabled(&with_document)
                .then_some("command.no_document")
        }
        _ => None,
    }
}

/// The "Open with" dialog is a Windows one.
pub(super) fn can_open_with(s: &CommandState) -> bool {
    s.has_file && cfg!(windows)
}

pub(super) fn has_tab(s: &CommandState) -> bool {
    s.tab_count > 0
}

pub(super) fn has_tabs_to_switch(s: &CommandState) -> bool {
    s.tab_count > 1
}

/// The active tab can go to a window of its own: it is not the only one of this window.
pub(super) fn can_move_tab(s: &CommandState) -> bool {
    s.new_window && s.tab_count > 1
}

/// The document can be shown in one more window.
pub(super) fn can_show_twice(s: &CommandState) -> bool {
    s.new_window && s.has_document
}

/// The page (or spread, in the two-page modes) `delta` away is another one.
pub(super) fn can_step(s: &CommandState, delta: isize) -> bool {
    let two = s.view.two_pages();
    s.has_document
        && view::step_spread(s.page, delta, s.page_count, two, s.two_page_cover) != s.page
}

pub(super) fn has_prev_page(s: &CommandState) -> bool {
    can_step(s, -1)
}

pub(super) fn can_add_bookmark(s: &CommandState) -> bool {
    s.has_document && s.pages_allowed
}

pub(super) fn can_go_back(s: &CommandState) -> bool {
    s.can_go_back
}

pub(super) fn can_go_forward(s: &CommandState) -> bool {
    s.can_go_forward
}

pub(super) fn has_next_page(s: &CommandState) -> bool {
    can_step(s, 1)
}

pub(super) fn is_continuous(s: &CommandState) -> bool {
    s.view == ViewMode::Continuous
}

pub(super) fn is_single(s: &CommandState) -> bool {
    s.view == ViewMode::Single
}

pub(super) fn is_two_pages(s: &CommandState) -> bool {
    s.view == ViewMode::TwoPages
}

pub(super) fn is_two_pages_continuous(s: &CommandState) -> bool {
    s.view == ViewMode::TwoPagesContinuous
}

/// The cover page option matters only in the two-page modes.
pub(super) fn has_two_pages(s: &CommandState) -> bool {
    s.has_document && s.view.two_pages()
}

pub(super) fn is_cover_page(s: &CommandState) -> bool {
    s.two_page_cover
}

pub(super) fn is_right_to_left(s: &CommandState) -> bool {
    s.right_to_left
}

/// Reset View Rotation: only when the view is turned.
pub(super) fn is_view_turned(s: &CommandState) -> bool {
    s.has_document && s.view_turned
}

pub(super) fn is_split_horizontal(s: &CommandState) -> bool {
    s.split == Some(SplitDir::Horizontal)
}

pub(super) fn is_split_vertical(s: &CommandState) -> bool {
    s.split == Some(SplitDir::Vertical)
}

/// Remove Split: only when the view is split.
pub(super) fn is_split(s: &CommandState) -> bool {
    s.has_document && s.split.is_some()
}

pub(super) fn is_select_text(s: &CommandState) -> bool {
    s.select_text
}

pub(super) fn is_hand(s: &CommandState) -> bool {
    !(s.select_text
        || s.typewriter
        || s.highlight
        || s.underline
        || s.strikeout
        || s.sticky_note
        || s.callout
        || s.attach
        || s.shape.is_some()
        || s.link_tool
        || s.eraser
        || s.calibrate
        || s.snapshot_tool
        || s.zoom_tool
        || s.redact_tool
        || s.form_tool.is_some()
        || s.stamp)
}

/// Making form fields: any open document (one without a form is the main use) that may be changed.
pub(super) fn can_design_form(s: &CommandState) -> bool {
    s.has_document && !s.design_denied
}

/// Edit Form is on while any of the form tools is.
pub(super) fn is_form_mode(s: &CommandState) -> bool {
    s.form_tool.is_some()
}

pub(super) fn is_form_text(s: &CommandState) -> bool {
    s.form_tool == Some("form_text")
}
pub(super) fn is_form_check(s: &CommandState) -> bool {
    s.form_tool == Some("form_check")
}
pub(super) fn is_form_radio(s: &CommandState) -> bool {
    s.form_tool == Some("form_radio")
}
pub(super) fn is_form_combo(s: &CommandState) -> bool {
    s.form_tool == Some("form_combo")
}
pub(super) fn is_form_list(s: &CommandState) -> bool {
    s.form_tool == Some("form_list")
}
pub(super) fn is_form_button(s: &CommandState) -> bool {
    s.form_tool == Some("form_button")
}

/// Field Properties needs a field to be selected.
pub(super) fn has_form_selection(s: &CommandState) -> bool {
    can_design_form(s) && s.form_selected
}

/// Duplicate: selected fields, and a form tool is the tool (Ctrl+D is free otherwise).
pub(super) fn can_duplicate_field(s: &CommandState) -> bool {
    has_form_selection(s) && s.form_tool.is_some()
}

/// Align and size: two or more selected fields on one page.
pub(super) fn can_arrange(s: &CommandState) -> bool {
    can_design_form(s) && s.form_arrangeable >= 2
}

/// Distribute: three or more.
pub(super) fn can_distribute(s: &CommandState) -> bool {
    can_design_form(s) && s.form_arrangeable >= 3
}

pub(super) fn is_form_order(s: &CommandState) -> bool {
    s.form_tool == Some("form_order")
}

pub(super) fn is_rectangle(s: &CommandState) -> bool {
    s.shape == Some(ShapeKind::Rectangle)
}

pub(super) fn is_oval(s: &CommandState) -> bool {
    s.shape == Some(ShapeKind::Oval)
}

pub(super) fn is_line(s: &CommandState) -> bool {
    s.shape == Some(ShapeKind::Line)
}

pub(super) fn is_arrow(s: &CommandState) -> bool {
    s.shape == Some(ShapeKind::Arrow)
}

pub(super) fn is_typewriter(s: &CommandState) -> bool {
    s.typewriter
}

pub(super) fn is_highlight(s: &CommandState) -> bool {
    s.highlight
}

pub(super) fn is_underline(s: &CommandState) -> bool {
    s.underline
}

pub(super) fn is_strikeout(s: &CommandState) -> bool {
    s.strikeout
}

pub(super) fn is_callout(s: &CommandState) -> bool {
    s.callout
}
pub(super) fn is_attach(s: &CommandState) -> bool {
    s.attach
}
pub(super) fn is_sticky_note(s: &CommandState) -> bool {
    s.sticky_note
}

pub(super) fn is_pencil(s: &CommandState) -> bool {
    s.shape == Some(ShapeKind::Pencil)
}

pub(super) fn is_eraser(s: &CommandState) -> bool {
    s.eraser
}

pub(super) fn is_stamp(s: &CommandState) -> bool {
    s.stamp
}

pub(super) fn can_cut(s: &CommandState) -> bool {
    s.can_cut
}

pub(super) fn can_copy(s: &CommandState) -> bool {
    s.can_copy
}

pub(super) fn can_paste(s: &CommandState) -> bool {
    s.can_paste
}

pub(super) fn can_delete(s: &CommandState) -> bool {
    s.can_delete
}

pub(super) fn is_link_tool(s: &CommandState) -> bool {
    s.link_tool
}

pub(super) fn is_snapshot_tool(s: &CommandState) -> bool {
    s.snapshot_tool
}

pub(super) fn is_zoom_tool(s: &CommandState) -> bool {
    s.zoom_tool
}

pub(super) fn has_loupe(s: &CommandState) -> bool {
    s.loupe
}

pub(super) fn has_link_borders(s: &CommandState) -> bool {
    s.link_borders
}

pub(super) fn can_save(s: &CommandState) -> bool {
    s.can_save
}

pub(super) fn can_organize(s: &CommandState) -> bool {
    s.has_document && s.pages_allowed
}

pub(super) fn can_undo(s: &CommandState) -> bool {
    s.can_undo
}

pub(super) fn can_redo(s: &CommandState) -> bool {
    s.can_redo
}

pub(super) fn is_dark_pages(s: &CommandState) -> bool {
    s.dark_pages
}

pub(super) fn is_dark_keep_images(s: &CommandState) -> bool {
    s.dark_keep_images
}

pub(super) fn has_dark_pages(s: &CommandState) -> bool {
    s.has_document && s.dark_pages
}

/// The Form tab needs a document that has form fields (#123).
pub(super) fn has_form(s: &CommandState) -> bool {
    s.has_document && s.has_form
}

/// Exporting the values follows the permission to copy, like the other exports.
pub(super) fn can_export_form(s: &CommandState) -> bool {
    has_form(s) && !s.copy_denied
}

/// Importing and resetting fill in the form.
pub(super) fn can_fill_form(s: &CommandState) -> bool {
    has_form(s) && !s.fill_denied
}

pub(super) fn is_highlight_required(s: &CommandState) -> bool {
    s.highlight_required
}

pub(super) fn is_highlight_fields(s: &CommandState) -> bool {
    s.highlight_fields
}

pub(super) fn is_side_pane_visible(s: &CommandState) -> bool {
    s.side_pane_visible
}

pub(super) fn is_ribbon_minimized(s: &CommandState) -> bool {
    s.ribbon_minimized
}

pub(super) fn is_full_screen(s: &CommandState) -> bool {
    s.full_screen
}

pub(super) fn is_presenting(s: &CommandState) -> bool {
    s.presenting
}

pub(super) fn is_distance(s: &CommandState) -> bool {
    s.shape == Some(ShapeKind::Distance)
}

pub(super) fn is_perimeter(s: &CommandState) -> bool {
    s.shape == Some(ShapeKind::Perimeter)
}

pub(super) fn is_area(s: &CommandState) -> bool {
    s.shape == Some(ShapeKind::Area)
}

pub(super) fn is_calibrate(s: &CommandState) -> bool {
    s.calibrate
}

/// The quick access toolbar is not drawn over a full screen or a presentation (#209).
pub(super) fn not_full_screen(s: &CommandState) -> bool {
    !s.full_screen
}
