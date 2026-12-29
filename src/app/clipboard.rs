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

/// What the program keeps for Paste: one comment, or the form fields that were copied (#122) –
/// never both, so what was copied last is what is pasted.
#[derive(Default)]
pub(in crate::app) enum Kept {
    #[default]
    Nothing,
    Comment(Box<Clip>),
    Fields(crate::editing::FieldClip),
}

impl Kept {
    pub(in crate::app) fn comment(&self) -> Option<&Clip> {
        match self {
            Self::Comment(clip) => Some(&**clip),
            _ => None,
        }
    }

    pub(in crate::app) fn fields(&self) -> Option<&crate::editing::FieldClip> {
        match self {
            Self::Fields(clip) => Some(clip),
            _ => None,
        }
    }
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
                // Fields are kept by the program, not as text: a form tool pastes them whatever
                // the system clipboard has.
                egui::Event::Paste(_)
                    if crate::tools::form_design::is_form_tool(&self.cfg.tool)
                        && self.clip.fields().is_some() =>
                {
                    self.form_paste(None);
                }
                egui::Event::Paste(text) => {
                    if self.clip.comment().is_some_and(|c| c.text == text) {
                        self.paste_clip(None);
                    } else {
                        self.paste_text(text, None);
                    }
                }
                // A picture on the system clipboard does not hide the fields that were copied.
                egui::Event::PasteImage(_)
                    if crate::tools::form_design::is_form_tool(&self.cfg.tool)
                        && self.clip.fields().is_some() =>
                {
                    self.form_paste(None);
                }
                // Inside the main window the Create PDF window gets a pasted picture.
                egui::Event::PasteImage(image)
                    if self.create_pdf_win.is_open() && self.hosts(ctx, &self.create_pdf_win) =>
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
            .win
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
        // A form tool cuts, copies and pastes fields (#122).
        if crate::tools::form_design::is_form_tool(&self.cfg.tool) {
            let some = !doc.edit.form_selection().is_empty();
            let may = free && !self.redact_denied();
            return [
                may && some,
                some,
                may && self.clip.fields().is_some(),
                free && some,
            ];
        }
        let paste = free
            && self
                .clip
                .comment()
                .is_some_and(|c| copyable(&c.annot, Access::Full, c.from == doc.id));
        [
            free && copy_comment && delete && !selection,
            copy_comment || has_selection,
            paste,
            delete,
        ]
    }

    pub(in crate::app) fn clip_copy(&mut self, ctx: &egui::Context) {
        if crate::tools::form_design::is_form_tool(&self.cfg.tool) {
            self.form_copy();
            return;
        }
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
        self.clip = Kept::Comment(Box::new(Clip { annot, text, from }));
    }

    pub(in crate::app) fn clip_cut(&mut self, ctx: &egui::Context) {
        if self.printing_active() {
            return;
        }
        if crate::tools::form_design::is_form_tool(&self.cfg.tool) {
            self.form_cut();
            return;
        }
        if self.selection_wins() {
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

    /// Paste from the ribbon or a menu: the copied comment or fields, at `at` when the menu says where.
    pub(in crate::app) fn paste_clip(&mut self, at: Option<PagePos>) {
        if self.printing_active() {
            return;
        }
        if crate::tools::form_design::is_form_tool(&self.cfg.tool) && self.form_paste(at) {
            return;
        }
        let Some(doc) = self.win.doc_mut(&mut self.tabs) else {
            return;
        };
        let Some(clip) = self.clip.comment() else {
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
        if self.window_showing(pending.doc).is_none() {
            return; // Its tab was left.
        }
        let Some(doc) = self.doc_by_id(pending.doc) else {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_and_a_comment_are_never_kept_together() {
        let fields = Kept::Fields(crate::editing::FieldClip::default());
        assert!(fields.fields().is_some() && fields.comment().is_none());
        let comment = Kept::Comment(Box::new(Clip {
            annot: Annot::Note(crate::pdf::annot::StickyNote {
                page: 0,
                rect: TextRect::default(),
                color: [0; 3],
                comment: String::new(),
                parent: None,
                state: String::new(),
            }),
            text: String::new(),
            from: 1,
        }));
        assert!(comment.fields().is_none() && comment.comment().is_some());
        assert!(Kept::default().fields().is_none() && Kept::default().comment().is_none());
    }
}
