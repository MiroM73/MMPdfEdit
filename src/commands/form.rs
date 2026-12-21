//! The Form tab (#123): the data of the form as a file, Reset Form, Flatten Form and the outline of
//! the required fields. (Highlight Fields is in the View tab.)

use super::*;

pub(super) const FORM: &[Command] = &[
    cmd(
        "form.export",
        "form.export",
        "export_comments",
        Tab::Form,
        "group.form_data",
        None,
        can_export_form,
        None,
        Action::ExportFormData,
    ),
    cmd(
        "form.import",
        "form.import",
        "import_comments",
        Tab::Form,
        "group.form_data",
        None,
        can_fill_form,
        None,
        Action::ImportFormData,
    ),
    cmd(
        "form.reset",
        "form.reset",
        "undo",
        Tab::Form,
        "group.form_fields",
        None,
        can_fill_form,
        None,
        Action::ResetForm,
    ),
    cmd(
        "form.flatten",
        "form.flatten",
        "flatten",
        Tab::Form,
        "group.form_fields",
        None,
        has_form,
        None,
        Action::FlattenForm,
    ),
    cmd(
        "form.highlight_required",
        "form.highlight_required",
        "forms",
        Tab::Form,
        "group.form_fields",
        None,
        has_form,
        Some(is_highlight_required),
        Action::HighlightRequired,
    ),
];
