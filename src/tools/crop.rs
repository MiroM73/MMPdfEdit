//! The Crop tool (#104): drag a rectangle on a page, the Crop Pages window takes it as the part to
//! keep (and shows it on the pages it will be applied to).

use eframe::egui::{self, CursorIcon, Painter, Stroke};

use crate::editing::DocEdit;
use crate::pdf::text::TextRect;
use crate::tools::{
    PagePos, PageToScreen, PointerEvent, PointerKind, Tool, ToolAction, ToolContext,
};

/// The smallest rectangle (points) a drag makes.
const SMALLEST: f32 = 8.0;

#[derive(Default)]
pub struct CropTool {
    /// Where the drag began and where it is.
    drag: Option<(PagePos, PagePos)>,
}

impl CropTool {
    fn shown(&self, ctx_size: Option<(f32, f32)>) -> Option<(usize, TextRect)> {
        let (start, now) = self.drag?;
        let (width, height) = ctx_size.unwrap_or((f32::MAX, f32::MAX));
        Some((
            start.page,
            TextRect {
                x0: start.x.min(now.x).max(0.0),
                y0: start.y.min(now.y).max(0.0),
                x1: start.x.max(now.x).min(width),
                y1: start.y.max(now.y).min(height),
            },
        ))
    }
}

impl Tool for CropTool {
    fn id(&self) -> &'static str {
        "crop"
    }

    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Crosshair)
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        match event.kind {
            PointerKind::Press => self.drag = event.at.map(|p| (p, p)),
            PointerKind::Drag => {
                if let (Some((start, now)), Some(p)) = (&mut self.drag, event.at)
                    && p.page == start.page
                {
                    *now = p;
                }
            }
            PointerKind::Release => {
                let size = self
                    .drag
                    .and_then(|(start, _)| ctx.pages.get(start.page))
                    .map(|p| (p.width, p.height));
                let shown = self.shown(size);
                self.drag = None;
                if let Some((page, rect)) = shown
                    && rect.x1 - rect.x0 >= SMALLEST
                    && rect.y1 - rect.y0 >= SMALLEST
                {
                    ctx.action = Some(ToolAction::CropDrawn { page, rect });
                }
            }
            PointerKind::Click | PointerKind::DoubleClick => self.drag = None,
        }
    }

    fn paint_overlay(&self, painter: &Painter, to_screen: PageToScreen<'_>, _edit: &DocEdit) {
        let Some((page, rect)) = self.shown(None) else {
            return;
        };
        let at = |x, y| to_screen(PagePos { page, x, y });
        if let (Some(a), Some(b)) = (at(rect.x0, rect.y0), at(rect.x1, rect.y1)) {
            let blue = egui::Color32::from_rgb(40, 110, 230);
            let r = egui::Rect::from_two_pos(a, b);
            painter.rect_stroke(r, 0.0, Stroke::new(1.5, blue), egui::StrokeKind::Inside);
        }
    }
}
