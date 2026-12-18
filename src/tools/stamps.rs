//! The Stamp tool (#99): a click places the chosen stamp; a stamp that is there is moved by
//! dragging it and resized by its corners.

use eframe::egui::{self, Color32, CursorIcon, Painter, Rect, Stroke};

use super::*;
use crate::editing::DocEdit;
use crate::pdf::edit::AnnotKey;
use crate::pdf::stamp::StampLook;

/// The half side of a handle and how far from its middle it is taken hold of (screen points).
const HANDLE: f32 = 4.0;
const REACH: f32 = 6.0;

/// The stamp a click places.
pub struct StampChoice {
    pub look: StampLook,
    /// The size it has on paper when not resized.
    pub natural: (f32, f32),
    pub opacity: f32,
}

#[derive(Default)]
pub struct StampTool {
    /// The comment whose menu is open.
    menu_key: Option<AnnotKey>,
}

impl Tool for StampTool {
    fn id(&self) -> &'static str {
        "stamp"
    }

    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Crosshair)
    }

    fn changes_document(&self) -> bool {
        true
    }

    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        let (at, scale, edit) = (cx.at, cx.scale, cx.edit);
        match at.and_then(|p| edit.stamp_grab_at(p.page, p.x, p.y, REACH / scale)) {
            Some((_, grab)) => Some(shapes::cursor_of(grab)),
            None => self.cursor(),
        }
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        if event.kind == PointerKind::Release {
            ctx.edit.stamp_release();
            return;
        }
        let Some(p) = event.at else {
            return;
        };
        match event.kind {
            PointerKind::Press => ctx.edit.stamp_press(p.page, p.x, p.y, REACH / event.scale),
            PointerKind::Drag => {
                if let Some(&size) = ctx.pages.get(p.page) {
                    ctx.edit.stamp_drag(p.page, p.x, p.y, size);
                }
            }
            // A click on a comment picks it; on an empty place it stamps.
            PointerKind::Click => {
                ctx.edit.cancel_stamp();
                if ctx.edit.hit_comment(p.page, p.x, p.y).is_some() {
                    ctx.edit.pick_at(p.page, p.x, p.y);
                } else if let (Some(choice), Some(&size)) = (ctx.stamp, ctx.pages.get(p.page)) {
                    ctx.edit.place_stamp(
                        p.page,
                        (p.x, p.y),
                        size,
                        choice.natural,
                        choice.look.clone(),
                        choice.opacity,
                    );
                }
            }
            PointerKind::DoubleClick => {
                ctx.edit.cancel_stamp();
                ctx.edit.pick_at(p.page, p.x, p.y);
            }
            PointerKind::Release => {}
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
        comments::comment_menu(ui, ctx, key)
    }

    fn paint_overlay(&self, painter: &Painter, to_screen: PageToScreen<'_>, edit: &DocEdit) {
        let accent = Color32::from_rgb(0, 120, 215);
        let Some(stamp) = edit
            .stamping()
            .or_else(|| edit.picked_stamp().map(|(_, stamp)| stamp))
        else {
            return;
        };
        let page = stamp.page;
        let corner = |x, y| to_screen(PagePos { page, x, y });
        let r = stamp.rect;
        if let (Some(min), Some(max)) = (corner(r.x0, r.y0), corner(r.x1, r.y1)) {
            painter.rect_stroke(
                Rect::from_two_pos(min, max),
                0.0,
                Stroke::new(1.0, accent),
                egui::StrokeKind::Middle,
            );
        }
        for (_, (x, y)) in stamp.handles() {
            if let Some(at) = corner(x, y) {
                let square = Rect::from_center_size(at, egui::Vec2::splat(2.0 * HANDLE));
                painter.rect_filled(square, 0.0, Color32::WHITE);
                painter.rect_stroke(
                    square,
                    0.0,
                    Stroke::new(1.0, accent),
                    egui::StrokeKind::Middle,
                );
            }
        }
    }
}
