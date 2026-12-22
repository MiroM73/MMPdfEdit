//! The clipboard commands (#101): Cut, Copy, Paste and Delete from the keyboard, the ribbon and
//! the menus, Duplicate and "use as default style". One comment is kept by the program; a short
//! text goes to the system clipboard with it, so that Ctrl+V can tell whether what is there now is
//! still that copy. Other text is pasted as a new text box, a picture as an image stamp.

use crate::app::document::DocView;
use crate::app::*;
use crate::editing::clipboard::{copyable, duplicate, placed_at};
use crate::editing::{CommentOp, Phase};
use crate::panes::CommentList;
use crate::pdf::annot::{Access, Annot, FreeText, MarkupKind};
use crate::pdf::edit::{AnnotKey, Listing};
use crate::pdf::text::TextRect;
use crate::tools::{ClipOp, PagePos};

/// The comment that was copied.
pub(in crate::app) struct Clip {
    annot: Annot,
    /// What was put on the system clipboard.
    text: String,
    from: DocId,
}

/// Text from the system clipboard that waits for the font of the typewriter.
pub(in crate::app) struct PendingText {
    doc: DocId,
    text: String,
    at: PagePos,
}

/// The comments of the Comments pane while the document has no edit session.
pub(in crate::app) fn listed(doc: &DocView) -> Option<&Listing> {
    match &doc.pane.comments {
        CommentList::Loaded(listing) if doc.edit.phase != Phase::Ready => Some(listing),
        _ => None,
    }
}

impl App {
    /// The keys (they arrive as events, not as key presses) and a text still to be pasted.
    pub(in crate::app) fn clipboard_frame(&mut self, ctx: &egui::Context) {
        self.paste_pending_text();
        // A text field and the editor on the page keep their own clipboard.
        if ctx.text_edit_focused() || self.doc().is_some_and(|d| d.edit.is_typing()) {
            return;
        }
        let events: Vec<egui::Event> = ctx.input(|i| {
            i.events
                .iter()
                .filter(|e| {
                    matches!(
                        e,
                        egui::Event::Copy
                            | egui::Event::Cut
                            | egui::Event::Paste(_)
                            | egui::Event::PasteImage(_)
                    )
                })
                .cloned()
                .collect()
        });
        for event in events {
            match event {
                egui::Event::Copy => self.clip_copy(ctx),
                egui::Event::Cut => self.clip_cut(ctx),
                egui::Event::Paste(text) => {
                    if self.clip.as_ref().is_some_and(|c| c.text == text) {
                        self.paste_clip(None);
                    } else {
                        self.paste_text(text, None);
                    }
                }
                // Inside the main window the Create PDF window gets a pasted picture.
                egui::Event::PasteImage(image)
                    if self.create_pdf_win.is_open()
                        && !(self.cfg.separate_windows && !ctx.embed_viewports()) =>
                {
                    self.create_pdf_dlg.pasted.push(image);
                }
                egui::Event::PasteImage(image) if !self.printing_active() => {
                    self.paste_picture(ctx, image);
                }
                _ => {}
            }
        }
    }

    /// The picked comment, when it can be copied.
    fn copyable_target(&self) -> Option<(AnnotKey, Annot, Access, DocId)> {
        let doc = self.doc()?;
        let (key, annot, access) = doc.edit.clipboard_annot(listed(doc))?;
        copyable(annot, access, true).then(|| (key, annot.clone(), access, doc.id))
    }

    /// Selected text wins while a tool that works with text is chosen.
    fn selection_wins(&self) -> bool {
        let uses_text = self
            .tools
            .iter()
            .any(|t| t.id() == self.cfg.tool && t.uses_text());
        uses_text && self.doc().is_some_and(|d| d.selection.is_some())
    }

    /// Whether Cut, Copy, Paste and Delete have something to work on (the ribbon and the menus).
    pub(in crate::app) fn clipboard_state(&self) -> [bool; 4] {
        let selection = self.selection_wins();
        let free = !self.printing_active();
        let Some(doc) = self.doc() else {
            return [false; 4];
        };
        let target = doc.edit.clipboard_annot(listed(doc));
        let copy_comment = target.is_some_and(|(_, a, access)| copyable(a, access, true));
        let delete = free && target.is_some_and(|(_, _, access)| access != Access::View);
        // A form tool deletes the selected fields (#122).
        let delete = if crate::tools::form_design::is_form_tool(&self.cfg.tool) {
            free && !doc.edit.form_selection().is_empty()
        } else {
            delete
        };
        let has_selection = doc.selection.is_some() && !doc.copy_denied;
        let paste = free
            && self
                .clip
                .as_ref()
                .is_some_and(|c| copyable(&c.annot, Access::Full, c.from == doc.id));
        [
            free && copy_comment && delete && !selection,
            copy_comment || has_selection,
            paste,
            delete,
        ]
    }

    pub(in crate::app) fn clip_copy(&mut self, ctx: &egui::Context) {
        if !self.selection_wins()
            && let Some((_, annot, _, from)) = self.copyable_target()
        {
            self.keep(ctx, annot, from);
            return;
        }
        self.start_copy(ctx);
    }

    fn keep(&mut self, ctx: &egui::Context, annot: Annot, from: DocId) {
        let text = match annot.as_text() {
            Some(note) => note.text.clone(),
            None => annot.comment().to_owned(),
        };
        let text = if text.trim().is_empty() {
            t!("clipboard.comment")
        } else {
            text
        };
        ctx.copy_text(text.clone());
        self.clip = Some(Clip { annot, text, from });
    }

    pub(in crate::app) fn clip_cut(&mut self, ctx: &egui::Context) {
        if self.printing_active() || self.selection_wins() {
            return;
        }
        if let Some((key, annot, _, from)) = self.copyable_target() {
            self.keep(ctx, annot, from);
            self.delete_key(key);
        }
    }

    pub(in crate::app) fn clip_delete(&mut self) {
        if self.printing_active() {
            return;
        }
        if crate::tools::form_design::is_form_tool(&self.cfg.tool) {
            if let Some(doc) = self.doc_mut() {
                doc.edit.delete_form_selection();
            }
            return;
        }
        let target = self.doc().and_then(|d| d.edit.clipboard_target());
        if let Some(key) = target {
            self.delete_key(key);
        }
    }

    fn delete_key(&mut self, key: AnnotKey) {
        if let Some(doc) = self.doc_mut() {
            doc.edit.deselect();
            let stamp = listed(doc).map(|l| l.stamp);
            doc.edit.request(CommentOp::Delete(key), stamp);
        }
    }

    /// Paste from the ribbon or a menu: the copied comment, at `at` or in the middle of the view.
    pub(in crate::app) fn paste_clip(&mut self, at: Option<PagePos>) {
        if self.printing_active() {
            return;
        }
        let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) else {
            return;
        };
        let Some(clip) = &self.clip else {
            return;
        };
        if !copyable(&clip.annot, Access::Full, clip.from == doc.id) {
            self.info(t!("clipboard.not_here"));
            return;
        }
        let at = at.or(doc.view.view_centre).unwrap_or(PagePos {
            page: doc.view.current,
            x: 0.0,
            y: 0.0,
        });
        if let Some(&size) = doc.pages.get(at.page) {
            let annot = placed_at(&clip.annot, at.page, (at.x, at.y), size);
            doc.edit.paste(annot);
        }
    }

    /// Other text on the clipboard becomes a text box (once the font is there).
    fn paste_text(&mut self, text: String, at: Option<PagePos>) {
        let text = text.replace('\t', "    ").trim_end().to_owned();
        if text.is_empty() || self.printing_active() {
            return;
        }
        let Some(doc) = self.doc() else {
            return;
        };
        let at = at.or(doc.view.view_centre).unwrap_or(PagePos {
            page: doc.view.current,
            x: 0.0,
            y: 0.0,
        });
        let doc = doc.id;
        // The typewriter reads the fonts and shows the new box as selected.
        self.set_tool("typewriter");
        self.pending_text = Some(PendingText { doc, text, at });
    }

    fn paste_pending_text(&mut self) {
        let Some(style) = self.typing.style.clone() else {
            return;
        };
        let Some(pending) = self.pending_text.take() else {
            return;
        };
        let Some(doc) = self.doc_mut().filter(|d| d.id == pending.doc) else {
            return;
        };
        let Some(&size) = doc.pages.get(pending.at.page) else {
            return;
        };
        let mut note = FreeText {
            page: pending.at.page,
            rect: TextRect::default(),
            text: pending.text,
            font: style.font.name().to_owned(),
            size: style.size,
            color: style.color,
            fill: None,
            border: None,
            callout: None,
        };
        let inset = note.inset();
        let widest = style.font.widest_line(&note.text, style.size, size.width);
        let width = (widest + 2.0 * inset + 1.0).min(size.width);
        note.rect.x1 = width;
        let lines = style
            .font
            .layout(&note.text, style.size, note.text_width())
            .len();
        let height = lines.max(1) as f32 * style.font.line_height(style.size) + 2.0 * inset;
        note.rect.y1 = height;
        let at = (pending.at.x, pending.at.y);
        doc.edit
            .paste(placed_at(&note.into(), pending.at.page, at, size));
    }

    /// An entry of the menu of a comment on the page.
    pub(in crate::app) fn clip_op(&mut self, ctx: &egui::Context, key: AnnotKey, op: ClipOp) {
        let Some(doc) = self.doc_mut() else {
            return;
        };
        doc.edit.pick(Some(key));
        match op {
            ClipOp::Cut => self.clip_cut(ctx),
            ClipOp::Copy => self.clip_copy(ctx),
            ClipOp::Duplicate => {
                if self.printing_active() {
                    return;
                }
                let target = self.copyable_target();
                if let Some((_, annot, ..)) = target
                    && let Some(doc) = self.doc_mut()
                    && let Some(&size) = doc.pages.get(annot.page())
                {
                    doc.edit.paste(duplicate(&annot, size));
                }
            }
            ClipOp::SetDefault => self.set_default_style(),
        }
    }

    /// New annotations of the kind of the picked one look like it.
    fn set_default_style(&mut self) {
        let Some(doc) = self.doc() else {
            return;
        };
        let Some((_, annot, _)) = doc.edit.clipboard_annot(listed(doc)) else {
            return;
        };
        match annot.clone() {
            Annot::Shape(shape) => *self.cfg.shapes.of_mut(shape.kind()) = shape.style,
            Annot::Note(note) => self.cfg.note_color = note.color,
            Annot::Markup(markup) => {
                let color = match markup.kind {
                    MarkupKind::Highlight => &mut self.cfg.highlight_color,
                    MarkupKind::Underline => &mut self.cfg.underline_color,
                    MarkupKind::StrikeOut => &mut self.cfg.strikeout_color,
                };
                *color = markup.color;
            }
            Annot::Text(note) => {
                self.cfg.type_font = note.font;
                self.cfg.type_size = note.size;
                self.cfg.type_color = note.color;
            }
            Annot::Stamp(stamp) => self.cfg.stamp_opacity = stamp.opacity,
            Annot::Attachment(file) => self.cfg.attach_icon = file.icon.name().to_owned(),
            Annot::Redact(_)
            | Annot::Other(_)
            | Annot::Field(_)
            | Annot::Link(_)
            | Annot::EmptySignature(_) => return,
        }
        self.cfg_dirty = true;
        self.info(t!("clipboard.default_set"));
    }
}
