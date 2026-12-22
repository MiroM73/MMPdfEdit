//! Edit Form (#122) in the application: the commands that switch to its tools, the keys of the
//! selected fields (Delete, Escape, Enter) and the font new fields are drawn with. What the
//! pointer does is in `tools/form_design.rs`, the state in `editing/form_design.rs`, the window of
//! the properties in `dialogs/field_props.rs`.

use crate::app::*;
use crate::editing::{Arrange, NewField};
use crate::tools::form_design::{EDIT_TOOL, ORDER_TOOL, is_form_tool};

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

    /// Form → Tab Order: the tool that numbers the fields by clicking them; chosen again it starts
    /// from 1.
    pub(in crate::app) fn form_order_tool(&mut self) {
        if self.cfg.tool == ORDER_TOOL {
            if let Some(doc) = self.doc_mut() {
                doc.edit.form_order_restart();
            }
        } else {
            self.form_tool_start(ORDER_TOOL);
        }
    }

    fn form_tool_start(&mut self, id: &str) {
        if let Some(doc) = self.doc_mut() {
            doc.edit.form_order_restart();
        }
        self.set_tool(id);
        // The fields of the file are known once it is prepared for editing.
        if let Some(doc) = self.doc().map(|d| d.id) {
            self.prepare_session(doc);
        }
    }

    /// Whether fields may be made, changed or deleted now (the ribbon greys the commands out).
    fn form_design_free(&self) -> bool {
        !self.redact_denied() && !self.printing_active()
    }

    /// Form → Align …, Distribute …, Same …: the selected fields of the primary one's page.
    pub(in crate::app) fn form_arrange(&mut self, op: Arrange) {
        if !self.form_design_free() {
            return;
        }
        let Some(doc) = self.doc_mut() else {
            return;
        };
        let size = doc
            .edit
            .form_primary_page()
            .and_then(|page| doc.pages.get(page).copied());
        if let Some(size) = size {
            doc.edit.arrange_form(op, size);
        }
    }

    /// Copy of the selected fields, kept by the program (not on the system clipboard).
    pub(in crate::app) fn form_copy(&mut self) {
        let Some(clip) = self.doc().and_then(|d| d.edit.copy_form_fields()) else {
            return;
        };
        // What was copied last is what is pasted.
        self.clip = clipboard::Kept::Fields(clip);
    }

    /// Cut: copy, then delete the selected fields (one step).
    pub(in crate::app) fn form_cut(&mut self) {
        if !self.form_design_free() {
            return;
        }
        // Deletes what was kept, not every selected field (those of another page stay).
        let Some(clip) = self.doc_mut().and_then(|d| d.edit.cut_form_fields()) else {
            return;
        };
        self.clip = clipboard::Kept::Fields(clip);
    }

    /// Paste on the page in view, at the place the fields were (10 points further where an equal
    /// field is). `true`: there were fields to paste.
    pub(in crate::app) fn form_paste(&mut self) -> bool {
        if !self.form_design_free() {
            return self.clip.fields().is_some();
        }
        let Some(clip) = self.clip.fields().cloned() else {
            return false;
        };
        let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) else {
            return true;
        };
        // A document that was not prepared for editing yet (another tab): prepare it, say so.
        if doc.edit.phase != crate::editing::Phase::Ready {
            let id = doc.id;
            self.prepare_session(id);
            self.info(t!("field.not_ready"));
            return true;
        }
        let page = doc.view.current;
        if let Some(&size) = doc.pages.get(page) {
            doc.edit.paste_form_fields(&clip, page, size);
        }
        true
    }

    /// Duplicate the selected fields, 10 points away.
    pub(in crate::app) fn form_duplicate(&mut self) {
        if !self.form_design_free() {
            return;
        }
        let Some(doc) = self.doc_mut() else {
            return;
        };
        let size = doc
            .edit
            .form_primary_page()
            .and_then(|page| doc.pages.get(page).copied());
        if let Some(size) = size {
            doc.edit.duplicate_form_fields(size);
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
        let (delete, escape, enter, duplicate) = ctx.input_mut(|i| {
            let none = egui::Modifiers::NONE;
            let duplicate = selected
                && !i.modifiers.shift
                && !i.modifiers.alt
                && i.consume_key(egui::Modifiers::COMMAND, egui::Key::D);
            let delete = selected
                && (i.consume_key(none, egui::Key::Delete)
                    | i.consume_key(none, egui::Key::Backspace));
            (
                delete,
                busy && i.consume_key(none, egui::Key::Escape),
                selected && i.consume_key(none, egui::Key::Enter),
                duplicate,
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
        } else if duplicate {
            self.form_duplicate();
        }
    }
}
