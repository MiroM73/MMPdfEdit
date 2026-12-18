//! The Link tool (#96): drag on an empty place to draw a new link (its target is chosen in a
//! window), click a link to select it, drag it to move it, drag a corner to resize it, double click
//! it to change its target. Delete removes the selected link (handled with the comments).

use eframe::egui::{self, CursorIcon, Painter, Stroke};

use crate::editing::DocEdit;
use crate::pdf::annot::Access;
use crate::pdf::edit::AnnotKey;
use crate::pdf::text::TextRect;
use crate::tools::{
    CursorContext, PagePos, PageToScreen, PointerEvent, PointerKind, Tool, ToolAction, ToolContext,
};

/// How close (screen points) the pointer must be to a corner to resize.
const CORNER: f32 = 6.0;
/// The smallest link (points) a drag makes.
const SMALLEST: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    /// A new link from `start`.
    Draw { start: PagePos, now: PagePos },
    /// A link moved by the pointer.
    Move {
        key: AnnotKey,
        start: PagePos,
        now: PagePos,
    },
    /// A corner of a link dragged: `fixed` is the opposite corner.
    Resize {
        key: AnnotKey,
        page: usize,
        fixed: (f32, f32),
        now: (f32, f32),
    },
}

#[derive(Default)]
pub struct LinkTool {
    drag: Option<Drag>,
}

fn normal(page: usize, a: (f32, f32), b: (f32, f32)) -> (usize, TextRect) {
    (
        page,
        TextRect {
            x0: a.0.min(b.0),
            y0: a.1.min(b.1),
            x1: a.0.max(b.0),
            y1: a.1.max(b.1),
        },
    )
}

/// The corner of `r` near a point (within `reach`): the opposite corner, which stays.
fn corner_at(r: &TextRect, x: f32, y: f32, reach: f32) -> Option<(f32, f32)> {
    [
        ((r.x0, r.y0), (r.x1, r.y1)),
        ((r.x1, r.y0), (r.x0, r.y1)),
        ((r.x0, r.y1), (r.x1, r.y0)),
        ((r.x1, r.y1), (r.x0, r.y0)),
    ]
    .into_iter()
    .find(|((cx, cy), _)| (cx - x).abs() <= reach && (cy - y).abs() <= reach)
    .map(|(_, opposite)| opposite)
}

impl LinkTool {
    /// The rectangle being drawn, moved or resized, for the overlay.
    fn shown(&self, edit: &DocEdit) -> Option<(usize, TextRect)> {
        match self.drag? {
            Drag::Draw { start, now } => {
                Some(normal(start.page, (start.x, start.y), (now.x, now.y)))
            }
            Drag::Move { key, start, now } => {
                let link = edit
                    .links_on(start.page)
                    .into_iter()
                    .find(|l| l.0 == key)?
                    .1;
                let (dx, dy) = (now.x - start.x, now.y - start.y);
                Some((
                    start.page,
                    TextRect {
                        x0: link.rect.x0 + dx,
                        y0: link.rect.y0 + dy,
                        x1: link.rect.x1 + dx,
                        y1: link.rect.y1 + dy,
                    },
                ))
            }
            Drag::Resize {
                page, fixed, now, ..
            } => Some(normal(page, fixed, now)),
        }
    }
}

impl Tool for LinkTool {
    fn id(&self) -> &'static str {
        "link"
    }
    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Crosshair)
    }
    fn changes_document(&self) -> bool {
        true
    }

    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        let (p, scale, edit) = (cx.at?, cx.scale, cx.edit);
        Some(match edit.link_at(p.page, p.x, p.y) {
            Some((_, l, Access::Full))
                if corner_at(&l.rect, p.x, p.y, CORNER / scale).is_some() =>
            {
                CursorIcon::ResizeNwSe
            }
            Some((_, _, Access::Full)) => CursorIcon::Move,
            Some(_) => CursorIcon::PointingHand,
            None => CursorIcon::Crosshair,
        })
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        match event.kind {
            PointerKind::Press => {
                let Some(p) = event.at else { return };
                self.drag = match ctx.edit.link_at(p.page, p.x, p.y) {
                    Some((key, link, access)) => {
                        ctx.edit.pick(Some(key));
                        let corner = corner_at(&link.rect, p.x, p.y, CORNER / event.scale);
                        match (access, corner) {
                            (Access::Full, Some(fixed)) => Some(Drag::Resize {
                                key,
                                page: p.page,
                                fixed,
                                now: (p.x, p.y),
                            }),
                            (Access::Full, None) => Some(Drag::Move {
                                key,
                                start: p,
                                now: p,
                            }),
                            _ => None,
                        }
                    }
                    None => {
                        ctx.edit.pick(None);
                        Some(Drag::Draw { start: p, now: p })
                    }
                };
            }
            PointerKind::Drag => {
                let Some(p) = event.at else { return };
                match &mut self.drag {
                    Some(Drag::Draw { start, now } | Drag::Move { start, now, .. })
                        if p.page == start.page =>
                    {
                        *now = p;
                    }
                    Some(Drag::Resize { page, now, .. }) if p.page == *page => *now = (p.x, p.y),
                    _ => {}
                }
            }
            PointerKind::Release => {
                let shown = self.shown(ctx.edit);
                let drag = self.drag.take();
                let Some((page, rect)) = shown else { return };
                let big = rect.x1 - rect.x0 >= SMALLEST && rect.y1 - rect.y0 >= SMALLEST;
                match drag {
                    Some(Drag::Draw { .. }) if big && !ctx.locked => {
                        ctx.action = Some(ToolAction::LinkWindow {
                            key: None,
                            page,
                            rect,
                        });
                    }
                    Some(Drag::Move { key, .. } | Drag::Resize { key, .. }) if big => {
                        if let Some((_, mut link, _)) =
                            ctx.edit.links_on(page).into_iter().find(|l| l.0 == key)
                        {
                            link.rect = rect;
                            ctx.edit.change_link(key, link);
                        }
                    }
                    _ => {}
                }
            }
            PointerKind::Click => self.drag = None,
            PointerKind::DoubleClick => {
                self.drag = None;
                let Some(p) = event.at else { return };
                if let Some((key, link, Access::Full)) = ctx.edit.link_at(p.page, p.x, p.y) {
                    ctx.action = Some(ToolAction::LinkWindow {
                        key: Some(key),
                        page: p.page,
                        rect: link.rect,
                    });
                }
            }
        }
    }

    /// Every link of the pages in view, the selected one stronger, and what is being drawn.
    fn paint_overlay(&self, painter: &Painter, to_screen: PageToScreen<'_>, edit: &DocEdit) {
        let blue = egui::Color32::from_rgb(40, 110, 230);
        let rect_on = |page: usize, r: &TextRect| {
            let a = to_screen(PagePos {
                page,
                x: r.x0,
                y: r.y0,
            })?;
            let b = to_screen(PagePos {
                page,
                x: r.x1,
                y: r.y1,
            })?;
            Some(egui::Rect::from_two_pos(a, b))
        };
        let picked = edit.picked();
        // `to_screen` places only the pages in view.
        for (key, link) in edit.all_links() {
            if let Some(r) = rect_on(link.page, &link.rect) {
                let width = if picked == Some(key) { 2.0 } else { 1.0 };
                painter.rect_stroke(r, 0.0, Stroke::new(width, blue), egui::StrokeKind::Inside);
            }
        }
        if let Some((page, rect)) = self.shown(edit)
            && let Some(r) = rect_on(page, &rect)
        {
            painter.rect_filled(r, 0.0, blue.gamma_multiply(0.15));
            painter.rect_stroke(r, 0.0, Stroke::new(1.5, blue), egui::StrokeKind::Inside);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_corner_gives_the_opposite_one() {
        let r = TextRect {
            x0: 10.0,
            y0: 10.0,
            x1: 50.0,
            y1: 30.0,
        };
        assert_eq!(corner_at(&r, 11.0, 9.0, 3.0), Some((50.0, 30.0)));
        assert_eq!(corner_at(&r, 49.0, 31.0, 3.0), Some((10.0, 10.0)));
        assert_eq!(corner_at(&r, 30.0, 20.0, 3.0), None);
        assert_eq!(
            normal(0, (5.0, 9.0), (1.0, 2.0)).1,
            TextRect {
                x0: 1.0,
                y0: 2.0,
                x1: 5.0,
                y1: 9.0
            }
        );
    }
}
