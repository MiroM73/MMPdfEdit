//! Place Signature (#110): a drag on the page draws the rectangle of a visible signature. It is
//! only shown; the Sign Document window uses it.

use eframe::egui::{Color32, CursorIcon, Painter, Rect, Stroke, StrokeKind};

use crate::editing::DocEdit;
use crate::pdf::text::TextRect;
use crate::tools::{PagePos, PageToScreen, PointerEvent, PointerKind, Tool, ToolContext};

/// The smallest side (points) of a rectangle that counts.
const SMALLEST: f32 = 10.0;

#[derive(Default)]
pub struct SignTool {
    /// Where the drag began.
    start: Option<PagePos>,
}

impl Tool for SignTool {
    fn id(&self) -> &'static str {
        "sign"
    }

    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Crosshair)
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        match event.kind {
            PointerKind::Press => self.start = event.at,
            PointerKind::Drag => {
                if let (Some(start), Some(p)) = (self.start, event.at)
                    && p.page == start.page
                    && let Some(&size) = ctx.pages.get(p.page)
                {
                    let ax = start.x.clamp(0.0, size.width);
                    let ay = start.y.clamp(0.0, size.height);
                    let bx = p.x.clamp(0.0, size.width);
                    let by = p.y.clamp(0.0, size.height);
                    let rect = TextRect {
                        x0: ax.min(bx),
                        y0: ay.min(by),
                        x1: ax.max(bx),
                        y1: ay.max(by),
                    };
                    ctx.edit.sign_area = Some((p.page, rect));
                }
            }
            PointerKind::Release => {
                self.start = None;
                if let Some((_, r)) = ctx.edit.sign_area
                    && (r.x1 - r.x0 < SMALLEST || r.y1 - r.y0 < SMALLEST)
                {
                    ctx.edit.sign_area = None;
                }
            }
            _ => {}
        }
    }

    fn paint_overlay(&self, painter: &Painter, to_screen: PageToScreen<'_>, edit: &DocEdit) {
        let Some((page, r)) = edit.sign_area else {
            return;
        };
        let corner = |x, y| to_screen(PagePos { page, x, y });
        if let (Some(a), Some(b)) = (corner(r.x0, r.y0), corner(r.x1, r.y1)) {
            let rect = Rect::from_two_pos(a, b);
            let accent = Color32::from_rgb(0, 120, 215);
            painter.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(0, 120, 215, 30));
            painter.rect_stroke(rect, 0.0, Stroke::new(1.5, accent), StrokeKind::Inside);
        }
    }
}
