//! The Typewriter and Callout tools: text boxes written on the page.

use super::*;

/// Writes text boxes: click on an empty place and type; click a box to select, move or resize it;
/// double click to change its text. As the Callout tool (#100) the click is the point the new box
/// speaks of.
#[derive(Default)]
pub struct TypewriterTool {
    pub callout: bool,
}

impl Tool for TypewriterTool {
    fn id(&self) -> &'static str {
        if self.callout {
            "callout"
        } else {
            "typewriter"
        }
    }
    fn edits_text_boxes(&self) -> bool {
        true
    }
    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Text)
    }

    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        let (p, scale, edit) = (cx.at?, cx.scale, cx.edit);
        if edit
            .leader_at(p.page, p.x, p.y, HANDLE_REACH / scale)
            .is_some()
        {
            return Some(CursorIcon::Grab);
        }
        if let Some(handle) = edit.handle_at(p.page, p.x, p.y, HANDLE_REACH / scale) {
            return Some(match (handle.x, handle.y) {
                (0, _) => CursorIcon::ResizeVertical,
                (_, 0) => CursorIcon::ResizeHorizontal,
                (x, y) if x == y => CursorIcon::ResizeNwSe,
                _ => CursorIcon::ResizeNeSw,
            });
        }
        match edit.hit(p.page, p.x, p.y) {
            Some(_) => Some(CursorIcon::Move),
            None if self.callout => Some(CursorIcon::Crosshair),
            None => Some(CursorIcon::Text),
        }
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        ctx.edit.callout_next = self.callout;
        if event.kind == PointerKind::Release {
            ctx.edit.release();
            return;
        }
        let Some(p) = event.at else {
            // A press beside the pages ends what was going on.
            if event.kind == PointerKind::Press {
                ctx.edit.finish_typing();
                ctx.edit.deselect();
            }
            return;
        };
        // The file is read on the first use; the click is done when that is finished.
        if ctx.edit.phase != Phase::Ready {
            if matches!(event.kind, PointerKind::Click | PointerKind::DoubleClick) {
                ctx.edit.queue(p.page, p.x, p.y);
            }
            return;
        }
        let Some(&size) = ctx.pages.get(p.page) else {
            return;
        };
        match event.kind {
            PointerKind::Press => ctx.edit.press(p.page, p.x, p.y, HANDLE_REACH / event.scale),
            PointerKind::Drag => ctx.edit.drag(p.page, p.x, p.y, size),
            PointerKind::Click => {
                if let Some(style) = ctx.style {
                    ctx.edit.click(p.page, p.x, p.y, style, size);
                }
            }
            PointerKind::DoubleClick => ctx.edit.double_click(p.page, p.x, p.y),
            PointerKind::Release => {}
        }
    }

    fn paint_overlay(&self, painter: &Painter, to_screen: PageToScreen<'_>, edit: &DocEdit) {
        let (key, rect, handles) = match edit.active {
            Active::Selected(key) => (key, None, edit.editable(key)),
            Active::Dragging { key, now, .. } => (key, Some(now), false),
            Active::Leader { key, .. } => (key, None, false),
            Active::Idle | Active::Typing(_) => return,
        };
        let Some(note) = edit.note(key) else {
            return;
        };
        let rect = rect.unwrap_or(note.rect);
        let corner = |x, y| {
            to_screen(PagePos {
                page: note.page,
                x,
                y,
            })
        };
        let (Some(min), Some(max)) = (corner(rect.x0, rect.y0), corner(rect.x1, rect.y1)) else {
            return;
        };
        let accent = Color32::from_rgb(0, 120, 215);
        // Corners of the page: other corners of the screen in a turned view (#113).
        painter.rect_stroke(
            Rect::from_two_pos(min, max),
            0.0,
            Stroke::new(1.0, accent),
            StrokeKind::Middle,
        );
        // The points of a callout's line, where they are being dragged to.
        let leader = match edit.active {
            Active::Leader { now, .. } => Some(now),
            _ => note.callout,
        };
        if let Some(leader) = leader
            && (handles || matches!(edit.active, Active::Leader { .. }))
        {
            let points = [leader.start(rect), leader.knee, leader.end];
            let shown: Vec<_> = points.iter().filter_map(|&(x, y)| corner(x, y)).collect();
            if matches!(edit.active, Active::Leader { .. }) {
                painter.add(egui::Shape::line(shown.clone(), Stroke::new(1.0, accent)));
            }
            for &at in shown.iter().skip(1) {
                painter.circle(at, HANDLE, Color32::WHITE, Stroke::new(1.0, accent));
            }
        }
        if !handles {
            return;
        }
        for handle in Handle::RESIZE {
            let (x, y) = handle.at(rect);
            if let Some(at) = corner(x, y) {
                let square = Rect::from_center_size(at, Vec2::splat(2.0 * HANDLE));
                painter.rect_filled(square, 0.0, Color32::WHITE);
                painter.rect_stroke(square, 0.0, Stroke::new(1.0, accent), StrokeKind::Middle);
            }
        }
    }
}
