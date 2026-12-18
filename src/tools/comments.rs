//! The tools that work with comments (#13): Highlight, Underline and Strikeout, which mark the
//! selected text, and Sticky Note; the menu of a comment on the page they share.

use eframe::egui::{self, Color32, CursorIcon, Vec2};

use super::{
    ClipOp, CursorContext, PagePos, PointerEvent, PointerKind, SelectTextTool, Tool, ToolAction,
    ToolContext,
};
use crate::editing::clipboard::copyable;
use crate::editing::{COLORS, CommentOp, NoteClick, commentable, recolorable};
use crate::pdf::annot::{Access, Annot, MarkupKind};
use crate::pdf::edit::AnnotKey;
use crate::t;

/// The id of the tool that marks text of a kind.
pub fn markup_tool_id(kind: MarkupKind) -> &'static str {
    match kind {
        MarkupKind::Highlight => "highlight",
        MarkupKind::Underline => "underline",
        MarkupKind::StrikeOut => "strikeout",
    }
}

/// The menu of a comment on the page (markup, Sticky Note and Hand tools): its colours, Edit
/// comment, Delete. Nothing that changes the document while it is printed. Without an edit session
/// the comment comes from the pane's list and its actions wait for the session (#68).
pub(super) fn comment_menu(
    ui: &mut egui::Ui,
    ctx: &mut ToolContext,
    key: AnnotKey,
) -> Option<ToolAction> {
    let (annot, access, stamp) = ctx.edit.access_listed(ctx.listed, key)?;
    let (recolor, comment) = (recolorable(annot, access), commentable(annot, access));
    let current = annot.color();
    let copy = copyable(annot, access, true);
    let attached = matches!(annot, Annot::Attachment(_));
    let has_look =
        access == Access::Full && annot.color().is_some() || matches!(annot, Annot::Stamp(_));
    let mut action = None;
    // Taking a file out reads the document only: offered while it is locked too.
    if attached {
        if ui.button(t!("attach.save_as")).clicked() {
            action = Some(ToolAction::SaveAttachment(key));
            ui.close();
        }
        if ui.button(t!("attach.open")).clicked() {
            action = Some(ToolAction::OpenAttachment(key));
            ui.close();
        }
        ui.separator();
    }
    ui.add_enabled_ui(!ctx.locked, |ui| {
        if recolor {
            ui.horizontal(|ui| {
                for color in COLORS {
                    let [r, g, b] = color;
                    let button = egui::Button::new("")
                        .fill(Color32::from_rgb(r, g, b))
                        .stroke(if current == Some(color) {
                            ui.visuals().selection.stroke
                        } else {
                            ui.visuals().widgets.noninteractive.bg_stroke
                        })
                        .min_size(Vec2::splat(18.0));
                    if ui.add(button).clicked() {
                        ctx.edit.request(CommentOp::Recolor(key, color), stamp);
                        ui.close();
                    }
                }
            });
        }
        if comment && ui.button(t!("comments.edit")).clicked() {
            action = Some(ToolAction::EditComment(key));
            ui.close();
        }
        let entry = |ui: &mut egui::Ui, label: String, op| {
            let clicked = ui.button(label).clicked();
            if clicked {
                ui.close();
            }
            clicked.then_some(ToolAction::Clip(key, op))
        };
        if copy {
            action = entry(ui, t!("menu.cut"), ClipOp::Cut)
                .or_else(|| entry(ui, t!("menu.copy"), ClipOp::Copy))
                .or_else(|| entry(ui, t!("menu.duplicate"), ClipOp::Duplicate))
                .or(action);
        }
        if has_look {
            action = entry(ui, t!("menu.set_default"), ClipOp::SetDefault).or(action);
        }
        if access != Access::View && ui.button(t!("comments.delete")).clicked() {
            ctx.edit.request(CommentOp::Delete(key), stamp);
            ui.close();
        }
    });
    if access == Access::View {
        ui.weak(t!("comments.read_only"));
    }
    action
}

/// Highlight, Underline, Strikeout: selects like Select Text and marks the text when the mouse
/// lets go of a drag (or a double click selected a word). A click that selects nothing picks the
/// comment under the pointer.
pub struct MarkupTool {
    kind: MarkupKind,
    select: SelectTextTool,
    /// The comment whose menu is open.
    menu_key: Option<AnnotKey>,
}

impl MarkupTool {
    pub fn new(kind: MarkupKind) -> Self {
        Self {
            kind,
            select: SelectTextTool,
            menu_key: None,
        }
    }
}

impl Tool for MarkupTool {
    fn id(&self) -> &'static str {
        markup_tool_id(self.kind)
    }
    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Text)
    }
    fn uses_text(&self) -> bool {
        true
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        self.select.pointer(event, ctx);
        let done = match event.kind {
            PointerKind::Release => true,
            PointerKind::DoubleClick => !event.shift,
            _ => false,
        };
        if done && ctx.selection.is_some() {
            ctx.action = Some(ToolAction::Mark(self.kind));
        }
        // A click without a selection: the comment there is picked (or none).
        if event.kind == PointerKind::Click
            && !event.shift
            && ctx.selection.is_none()
            && let Some(p) = event.at
        {
            ctx.edit.pick_at(p.page, p.x, p.y);
        }
    }

    fn has_menu(&self, ctx: &ToolContext) -> bool {
        self.menu_key.is_some() || self.select.has_menu(ctx)
    }

    fn menu_at(&mut self, at: PagePos, ctx: &ToolContext) -> bool {
        self.menu_key = None;
        if self.select.menu_at(at, ctx) {
            return true;
        }
        self.menu_key = ctx.edit.hit_comment(at.page, at.x, at.y);
        self.menu_key.is_some()
    }

    fn menu(&mut self, ui: &mut egui::Ui, ctx: &mut ToolContext) -> Option<ToolAction> {
        match self.menu_key {
            Some(key) => {
                ctx.edit.pick(Some(key));
                comment_menu(ui, ctx, key)
            }
            None => self.select.menu(ui, ctx),
        }
    }
}

/// Sticky Note: a click places a note with its top left corner at the pointer and opens its comment
/// in the Comments pane; a click on a comment picks it; a note is moved by dragging it.
#[derive(Default)]
pub struct NoteTool {
    /// The Attach File tool (#100): a click on an empty place asks for a file.
    pub attach: bool,
    /// The comment whose menu is open.
    menu_key: Option<AnnotKey>,
}

impl NoteTool {
    /// The Attach File tool.
    pub fn attach_file() -> Self {
        Self {
            attach: true,
            menu_key: None,
        }
    }
}

impl Tool for NoteTool {
    fn id(&self) -> &'static str {
        if self.attach { "attach" } else { "sticky_note" }
    }
    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Crosshair)
    }
    fn changes_document(&self) -> bool {
        true
    }

    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        let (at, edit) = (cx.at, cx.edit);
        let on_comment = at.is_some_and(|p| edit.hit_comment(p.page, p.x, p.y).is_some());
        Some(if edit.moving().is_some() {
            CursorIcon::Grabbing
        } else if on_comment {
            CursorIcon::PointingHand
        } else {
            CursorIcon::Crosshair
        })
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        let Some(p) = event.at else {
            if event.kind == PointerKind::Release {
                ctx.edit.end_move();
            }
            return;
        };
        match event.kind {
            PointerKind::Press => ctx.edit.note_press(p.page, p.x, p.y),
            PointerKind::Drag => {
                if let Some(&size) = ctx.pages.get(p.page) {
                    ctx.edit.move_to(p.x, p.y, size);
                }
            }
            PointerKind::Release => ctx.edit.end_move(),
            PointerKind::Click => {
                // A press without a drag moved nothing.
                ctx.edit.end_move();
                if self.attach {
                    if ctx.edit.hit_comment(p.page, p.x, p.y).is_some() {
                        ctx.edit.pick_at(p.page, p.x, p.y);
                    } else {
                        ctx.edit.attach_at = Some(p);
                    }
                    return;
                }
                if let Some(&size) = ctx.pages.get(p.page) {
                    ctx.edit.note_click(NoteClick {
                        page: p.page,
                        x: p.x,
                        y: p.y,
                        size,
                        color: ctx.note_color,
                    });
                }
            }
            PointerKind::DoubleClick => ctx.edit.end_move(),
        }
    }

    fn has_menu(&self, _ctx: &ToolContext) -> bool {
        self.menu_key.is_some()
    }

    fn menu_at(&mut self, at: PagePos, ctx: &ToolContext) -> bool {
        self.menu_key = ctx.edit.hit_comment(at.page, at.x, at.y);
        self.menu_key.is_some()
    }

    fn menu(&mut self, ui: &mut egui::Ui, ctx: &mut ToolContext) -> Option<ToolAction> {
        let key = self.menu_key?;
        ctx.edit.pick(Some(key));
        comment_menu(ui, ctx, key)
    }
}
