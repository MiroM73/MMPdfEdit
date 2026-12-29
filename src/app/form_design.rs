//! Edit Form (#122) in the application: the commands that switch to its tools, the keys of the
//! selected fields (Delete, Escape, Enter, arrows) and the font new fields are drawn with. What the
//! pointer does is in `tools/form_design.rs`, the state in `editing/form_design.rs`, the window of
//! the properties in `dialogs/field_props.rs`.

use crate::app::*;
use crate::editing::{Arrange, NewField};
use crate::tools::PagePos;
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
        let Some(doc) = self.doc_mut() else {
            return;
        };
        let id = doc.id;
        let Some(clip) = doc.edit.copy_form_fields() else {
            return;
        };
        // What was copied last is what is pasted.
        self.clip = clipboard::Kept::Fields(clip.taken_from(id));
    }

    /// Cut: copy, then delete the selected fields (one step).
    pub(in crate::app) fn form_cut(&mut self) {
        if !self.form_design_free() {
            return;
        }
        // Deletes what was kept, not every selected field (those of another page stay).
        let Some(doc) = self.doc_mut() else {
            return;
        };
        let id = doc.id;
        let Some(clip) = doc.edit.cut_form_fields() else {
            return;
        };
        self.clip = clipboard::Kept::Fields(clip.taken_from(id));
    }

    /// Paste. With `at` (the menu) there; without, on the page in view at the place the fields
    /// were (10 points further where an equal field is). `true`: there were fields to paste.
    pub(in crate::app) fn form_paste(&mut self, at: Option<PagePos>) -> bool {
        if !self.form_design_free() {
            return self.clip.fields().is_some();
        }
        let Some(clip) = self.clip.fields().cloned() else {
            return false;
        };
        let Some(doc) = self.win.doc_mut(&mut self.tabs) else {
            return true;
        };
        // A document that was not prepared for editing yet (another tab): prepare it, say so.
        if doc.edit.phase != crate::editing::Phase::Ready {
            let id = doc.id;
            self.prepare_session(id);
            self.info(t!("field.not_ready"));
            return true;
        }
        let page = at.map_or(doc.view.current, |at| at.page);
        if let Some(&size) = doc.pages.get(page) {
            let same = clip.is_from(doc.id);
            doc.edit
                .paste_form_fields(&clip, page, size, at.map(|at| (at.x, at.y)), same);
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

    /// A field that a signature locks was clicked: the status line says why it stays as it is (#188).
    fn locked_field_pressed(&mut self) {
        let blocked = self.doc_mut().and_then(|doc| doc.locked_field.take());
        if let Some(blocked) = blocked {
            self.info(crate::app::lock_text::blocked_text(&blocked));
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
        let (window, active) = (self.win.id, self.win.active);
        for tab in self.tabs.iter_mut().filter(|t| t.window == window) {
            let Some(doc) = tab.doc.as_mut() else {
                continue;
            };
            doc.edit.set_form_font(&font);
            // Fields moved by the arrow keys when the tab was left.
            if Some(tab.key) != active {
                doc.edit.finish_form_nudge();
            }
        }
        // Buttons and keys belong to the window that is worked with, when several show the document.
        if !self.types_here() {
            return;
        }
        self.push_button_pressed();
        self.locked_field_pressed();
        // A text field of a window keeps its keys (Backspace, Enter ...).
        if !is_form_tool(&self.cfg.tool) || self.printing_active() || ctx.text_edit_focused() {
            if let Some(doc) = self.doc_mut() {
                doc.edit.finish_form_nudge();
            }
            return;
        }
        let Some(doc) = self.win.doc_mut(&mut self.tabs) else {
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
            doc.edit.finish_form_nudge();
            self.open_field_window();
        }
        self.form_arrow_keys(ctx);
    }

    /// The arrow keys move the selected fields (1 point, 10 with Shift); they are taken here,
    /// before the view would scroll by them.
    fn form_arrow_keys(&mut self, ctx: &egui::Context) {
        let elsewhere = self.presenting() || self.shortcuts_dlg.capturing();
        let turn = self.view_turn();
        let Some(doc) = self.win.doc_mut(&mut self.tabs) else {
            return;
        };
        // A pointer at work, a key of a command or a window left (no release arrives then) end it.
        let free = !elsewhere
            && !doc.edit.form_selection().is_empty()
            && ctx.input(|i| {
                let pointer = &i.pointer;
                i.focused
                    && !(pointer.any_down() || pointer.any_pressed() || pointer.any_released())
                    && !(i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt)
            });
        if !free {
            doc.edit.finish_form_nudge();
            return;
        }
        let (step, held) = ctx.input_mut(|i| {
            let step = take_arrows(&mut i.events);
            (
                step,
                ARROWS.iter().any(|(key, _)| i.keys_down.contains(key)),
            )
        });
        // The arrows point on the screen, the view may be turned.
        let step = turn.unrotate_vec(step);
        doc.edit.form_nudge((step.x, step.y), held, &doc.pages);
    }
}

/// The arrow keys with the way they move on the screen.
const ARROWS: [(egui::Key, egui::Vec2); 4] = [
    (egui::Key::ArrowLeft, egui::vec2(-1.0, 0.0)),
    (egui::Key::ArrowRight, egui::vec2(1.0, 0.0)),
    (egui::Key::ArrowUp, egui::vec2(0.0, -1.0)),
    (egui::Key::ArrowDown, egui::vec2(0.0, 1.0)),
];

/// Takes the presses (and repeats) of the arrow keys out of `events` and returns how far they move:
/// 1 point each, 10 with Shift. With Ctrl or Alt they stay (they are commands).
fn take_arrows(events: &mut Vec<egui::Event>) -> egui::Vec2 {
    let mut moved = egui::Vec2::ZERO;
    events.retain(|event| {
        let egui::Event::Key {
            key,
            pressed: true,
            modifiers: m,
            ..
        } = event
        else {
            return true;
        };
        let Some((_, way)) = ARROWS.iter().find(|(arrow, _)| arrow == key) else {
            return true;
        };
        if m.alt || m.ctrl || m.command {
            return true;
        }
        moved += *way * if m.shift { 10.0 } else { 1.0 };
        false
    });
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrows_are_taken_from_the_events_and_add_up() {
        let press = |key, modifiers, pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        let none = egui::Modifiers::NONE;
        let shift = egui::Modifiers::SHIFT;
        let kept = [
            press(egui::Key::ArrowLeft, egui::Modifiers::ALT, true),
            press(egui::Key::ArrowUp, egui::Modifiers::COMMAND, true),
            press(egui::Key::ArrowDown, none, false),
            press(egui::Key::A, none, true),
        ];
        let mut events = vec![
            press(egui::Key::ArrowRight, none, true),
            press(egui::Key::ArrowDown, shift, true),
            press(egui::Key::ArrowRight, none, true),
        ];
        events.extend(kept.iter().cloned());
        // Two arrows move diagonally.
        assert_eq!(take_arrows(&mut events), egui::vec2(2.0, 10.0));
        assert_eq!(events, kept);
    }
}
