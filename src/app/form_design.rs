//! Edit Form (#122) in the application: the commands that switch to its tools, the keys of the
//! selected fields (Delete, Escape, Enter) and the font new fields are drawn with. What the
//! pointer does is in `tools/form_design.rs`, the state in `editing/form_design.rs`, the window of
//! the properties in `dialogs/field_props.rs`.

use crate::app::*;
use crate::editing::NewField;
use crate::tools::form_design::{EDIT_TOOL, is_form_tool};

impl App {
    /// Form → Edit Form: the mode is on while a form tool is the tool; choosing it again leaves it.
    pub(in crate::app) fn edit_form_mode(&mut self) {
        if is_form_tool(&self.cfg.tool) {
            self.set_tool("hand");
        } else {
            self.form_tool_start(EDIT_TOOL);
        }
    }

    /// The tool that draws a field of `kind`.
    pub(in crate::app) fn form_tool(&mut self, kind: NewField) {
        self.form_tool_start(kind.tool_id());
    }

    fn form_tool_start(&mut self, id: &str) {
        self.set_tool(id);
        // The fields of the file are known once it is prepared for editing.
        if let Some(doc) = self.doc().map(|d| d.id) {
            self.prepare_session(doc);
        }
    }

    /// A push button of the active document was clicked: a web address goes through the checked path
    /// of the web links, Reset Form resets (when filling is allowed); the rest does nothing.
    fn push_button_pressed(&mut self) {
        use crate::pdf::field_design::ButtonAction;
        let Some(doc) = self.doc_mut() else {
            return;
        };
        let Some(action) = doc.pressed_button.take() else {
            return;
        };
        let may_fill = doc.rights.may_fill;
        match action {
            ButtonAction::Uri(uri) => self.open_web_link(&uri),
            ButtonAction::Reset if !may_fill => self.info(t!("form.error.fill_denied")),
            ButtonAction::Reset if self.printing_active() => self.info(t!("edit.error.printing")),
            ButtonAction::Reset => self.reset_form(),
            ButtonAction::None | ButtonAction::Kept => {}
        }
    }

    /// Every frame: the font of Preferences goes to the documents (new fields are drawn with it),
    /// and the keys of the selected fields work while a form tool is the tool.
    pub(in crate::app) fn form_design_frame(&mut self, ctx: &egui::Context) {
        let font = self.cfg.type_font.clone();
        for doc in self.tabs.iter_mut().filter_map(|t| t.doc.as_mut()) {
            doc.edit.set_form_font(&font);
        }
        self.push_button_pressed();
        // A text field of a window keeps its keys (Backspace, Enter ...).
        if !is_form_tool(&self.cfg.tool) || self.printing_active() || ctx.text_edit_focused() {
            return;
        }
        let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) else {
            return;
        };
        let (busy, selected) = (doc.edit.form_busy(), !doc.edit.form_selection().is_empty());
        let (delete, escape, enter) = ctx.input_mut(|i| {
            let none = egui::Modifiers::NONE;
            let delete = selected
                && (i.consume_key(none, egui::Key::Delete)
                    | i.consume_key(none, egui::Key::Backspace));
            (
                delete,
                busy && i.consume_key(none, egui::Key::Escape),
                selected && i.consume_key(none, egui::Key::Enter),
            )
        });
        if delete {
            doc.edit.delete_form_selection();
        } else if escape {
            if !doc.edit.cancel_form_gesture() {
                doc.edit.form_clear();
            }
        } else if enter {
            self.open_field_window();
        }
    }
}
