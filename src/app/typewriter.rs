//! The typewriter in the program (#12): the installed fonts, the way of the changes to the PDF
//! worker and back, and undo / redo. Saving is in `saving.rs`. What the pointer does is in `editing.rs`, the
//! editor on the page in `texteditor.rs`, the style bar in `typebar.rs`.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};

use crate::app::*;
use crate::editing::{Active, Out, Phase, Style};
use crate::fonts::{self, FontEntry};
use crate::pdf::appearance::Font;
use crate::pdf::edit::{EditError, EditInfo, EditOp, Edited};

/// The installed fonts: read once, on a thread of their own.
#[derive(Default)]
pub(in crate::app) enum Fonts {
    #[default]
    Unknown,
    Scanning(Receiver<Vec<FontEntry>>),
    Known(Vec<FontEntry>),
}

/// What the typewriter keeps for the whole program.
#[derive(Default)]
pub(in crate::app) struct TypeState {
    pub fonts: Fonts,
    /// The fonts read so far, by their PostScript name (`None`: it cannot be read).
    loaded: HashMap<String, Option<Font>>,
    /// The style of new text boxes, once the fonts are known.
    pub style: Option<Style>,
    pub editor: texteditor::PageEditor,
    /// The search box of the font list.
    pub filter: String,
    /// A colour being picked, applied when the pointer lets go.
    pub picking: Option<[u8; 3]>,
}

impl TypeState {
    pub fn list(&self) -> &[FontEntry] {
        match &self.fonts {
            Fonts::Known(list) => list,
            _ => &[],
        }
    }

    /// The font of a PostScript name, read on first use (a local file, a few MB at most).
    pub fn font(&mut self, name: &str) -> Option<Font> {
        if let Some(font) = self.loaded.get(name) {
            return font.clone();
        }
        let entry = fonts::find(self.list(), name)?;
        let font = fonts::load(entry).ok();
        self.loaded.insert(name.to_owned(), font.clone());
        font
    }
}

/// What the status bar says about an edit that was refused.
fn message(error: &EditError) -> String {
    match error {
        EditError::Forbidden => t!("edit.error.forbidden"),
        EditError::Changed => t!("edit.error.changed"),
        EditError::Damaged | EditError::Unreadable(_) => t!("edit.error.damaged"),
        EditError::Encrypted => t!("edit.error.encrypted"),
        EditError::Mismatch => t!("edit.error.mismatch"),
        EditError::Printing => t!("edit.error.printing"),
        other => t!("edit.error.other", error = other),
    }
}

impl App {
    /// The document of the active tab is being printed: it must not change.
    fn printing_active(&self) -> bool {
        let job = self.print_job.as_ref();
        self.doc()
            .is_some_and(|d| job.is_some_and(|j| j.doc() == d.id))
    }

    /// Everything of the typewriter that is not a window: called every frame, before the panels.
    pub(in crate::app) fn typewriter_frame(&mut self, ctx: &egui::Context) {
        let active_tool = self.cfg.tool == "typewriter";
        self.read_fonts(ctx, active_tool);
        self.refresh_style();

        // Typing ends when its document or the tool is left.
        let active = self.active;
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            if let Some(doc) = tab.doc.as_mut()
                && (index != active || !active_tool)
            {
                doc.edit.finish_typing();
                doc.edit.deselect();
            }
        }
        if !active_tool {
            return;
        }
        let blocked = self.printing_active();
        let budget = self.cfg.undo_budget_mb as usize * 1024 * 1024;
        let style = self.typing.style.clone();
        let Some(doc) = self.tabs.get_mut(active).and_then(|t| t.doc.as_mut()) else {
            return;
        };

        // The first click on a document reads its file; the click is done afterwards.
        if doc.edit.phase == Phase::Off && doc.edit.has_queued() {
            // A file that could not be prepared is not read again on every click.
            if let Some(error) = &doc.edit.failure {
                let text = message(error);
                doc.edit.take_queued();
                self.info(text);
                return;
            }
            doc.edit.phase = Phase::Preparing;
            doc.edit.set_history_budget(budget);
            self.pdf.prepare_edit(doc.id);
            self.info(t!("edit.preparing"));
            return;
        }
        if doc.edit.phase == Phase::Ready
            && let Some(style) = &style
            && let Some((page, x, y)) = doc.edit.take_queued()
            && let Some(&size) = doc.pages.get(page)
            && !blocked
        {
            doc.edit.press(page, x, y, 0.0);
            doc.edit.click(page, x, y, style, size);
        }

        // The editor draws with the font of the box, or with the one of new boxes.
        if let Active::Typing(draft) = &mut doc.edit.active {
            let wanted = fonts::find(self.typing.list(), &draft.note.font)
                .map(|f| f.name.clone())
                .or_else(|| style.map(|s| s.font.name().to_owned()));
            if let Some(wanted) = wanted
                && draft.font.as_ref().is_none_or(|f| f.name() != wanted)
            {
                draft.font = self.typing.font(&wanted);
            }
        }

        // Keys of the selected box (a text field keeps its own).
        if !ctx.text_edit_focused() && matches!(doc.edit.active, Active::Selected(_)) {
            let (delete, escape) = ctx.input_mut(|i| {
                let none = egui::Modifiers::NONE;
                (
                    i.consume_key(none, egui::Key::Delete),
                    i.consume_key(none, egui::Key::Escape),
                )
            });
            if delete && !blocked {
                doc.edit.delete_selected();
            } else if escape {
                doc.edit.deselect();
            }
        }
    }

    /// Starts reading the installed fonts when the typewriter is first chosen, and takes the list.
    fn read_fonts(&mut self, ctx: &egui::Context, wanted: bool) {
        match &self.typing.fonts {
            Fonts::Unknown if wanted => {
                let (tx, rx) = channel();
                let repaint = ctx.clone();
                let spawned =
                    std::thread::Builder::new()
                        .name("font-scan".into())
                        .spawn(move || {
                            let _ = tx.send(fonts::scan(&fonts::font_dirs()));
                            repaint.request_repaint();
                        });
                self.typing.fonts = match spawned {
                    Ok(_) => Fonts::Scanning(rx),
                    Err(_) => Fonts::Known(Vec::new()),
                };
            }
            Fonts::Scanning(rx) => {
                if let Ok(list) = rx.try_recv() {
                    if list.is_empty() {
                        self.info(t!("edit.no_fonts"));
                    }
                    self.typing.fonts = Fonts::Known(list);
                    ctx.request_repaint();
                }
            }
            _ => {}
        }
    }

    /// The style of new boxes follows the settings.
    pub(in crate::app) fn refresh_style(&mut self) {
        let Some(name) = fonts::choose(self.typing.list(), &self.cfg.type_font).map(|f| &f.name)
        else {
            self.typing.style = None;
            return;
        };
        let name = name.clone();
        let (size, color) = (self.cfg.type_size.clamp(4.0, 144.0), self.cfg.type_color);
        let same = self
            .typing
            .style
            .as_ref()
            .is_some_and(|s| s.font.name() == name && s.size == size && s.color == color);
        if !same {
            self.typing.style = self
                .typing
                .font(&name)
                .map(|font| Style { font, size, color });
        }
    }

    /// Sends the changes the pointer and the keys asked for.
    pub(in crate::app) fn send_edits(&mut self, ctx: &egui::Context) {
        let fallback = self.typing.style.as_ref().map(|s| s.font.name().to_owned());
        let mut requests = Vec::new();
        for doc in self.tabs.iter_mut().filter_map(|t| t.doc.as_mut()) {
            if !doc.edit.has_outbox() {
                continue;
            }
            let list = self.typing.list();
            let replace = |name: &str| match fonts::find(list, name) {
                Some(font) if font.name == name => None,
                Some(font) => Some(font.name.clone()),
                None => fallback.clone(),
            };
            for out in doc.edit.take_outbox(replace) {
                requests.push((doc.id, out));
            }
        }
        if !requests.is_empty() {
            ctx.request_repaint();
        }
        for (doc, out) in requests {
            let op = match out {
                Out::Apply { key, after } => {
                    let font = after.as_ref().and_then(|n| self.typing.font(&n.font));
                    EditOp::Apply { key, after, font }
                }
                Out::Hide(key) => EditOp::Hide(key),
            };
            self.pdf.edit(doc, op);
        }
        // Only now: a saved file has to contain everything sent above.
        self.ask_snapshots();
    }

    /// Finishes the box being typed in the active document and sends it.
    pub(in crate::app) fn finish_typing(&mut self) {
        if let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) {
            doc.edit.finish_typing();
        }
    }

    pub(in crate::app) fn history_step(&mut self, redo: bool) {
        if self.printing_active() {
            self.info(t!("edit.error.printing"));
            return;
        }
        if let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) {
            if redo {
                doc.edit.redo();
            } else {
                doc.edit.undo();
            }
        }
    }

    fn doc_by_id(&mut self, id: DocId) -> Option<&mut document::DocView> {
        self.tabs
            .iter_mut()
            .filter_map(|t| t.doc.as_mut())
            .find(|d| d.id == id)
    }

    pub(in crate::app) fn edit_ready(&mut self, id: DocId, result: Result<EditInfo, EditError>) {
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        match result {
            Ok(info) => {
                let certified = info.certified;
                doc.edit.ready(info);
                let preparing = t!("edit.preparing");
                self.status_info.take_if(|(text, _)| *text == preparing);
                if certified {
                    self.info(t!("edit.certified"));
                }
            }
            Err(error) => {
                doc.edit.phase = Phase::Off;
                doc.edit.take_queued();
                let text = message(&error);
                doc.edit.failure = Some(error);
                self.info(text);
            }
        }
    }

    pub(in crate::app) fn edit_answered(
        &mut self,
        ctx: &egui::Context,
        id: DocId,
        result: Result<Edited, EditError>,
    ) {
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        let lost = doc.edit.answered(&result);
        if result.is_err() {
            self.change_refused(id);
        }
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        match result {
            Ok(edited) => {
                for page in edited.pages {
                    doc.page_changed(page);
                }
            }
            Err(error) => match lost.filter(|text| !text.is_empty()) {
                Some(text) => {
                    ctx.copy_text(text);
                    let reason = message(&error);
                    self.info(t!("edit.error.copied", error = reason));
                }
                None => self.info(message(&error)),
            },
        }
        ctx.request_repaint();
    }
}
