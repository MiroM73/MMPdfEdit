//! The Zoom tool (#115): drag a rectangle to zoom to it, click to zoom in one step, Alt+click to
//! zoom out. A right click still opens the page menu. The arithmetic ([`fit_percent`],
//! [`top_left_centred`], [`top_left_keeping`]) is pure and tested here; the application applies
//! it with the zoom mode and a [`GotoPlace`](crate::app) in `app/zoomtool.rs`.

use eframe::egui::{self, CursorIcon, Painter, Stroke, Vec2};

use crate::cursors::CursorKind;
use crate::editing::DocEdit;
use crate::pageview::Turn;
use crate::pdf::text::TextRect;
use crate::tools::{
    CursorContext, PagePos, PageToScreen, PointerEvent, PointerKind, Tool, ToolAction, ToolContext,
};
use crate::view::{PAGE_GAP, ZOOM_MAX, ZOOM_MIN, scale};

/// A drag shorter than this (screen points) on both axes is no rectangle.
const SMALLEST: f32 = 6.0;

/// The zoom (percent) at which a rectangle of `width` x `height` points fills a view of `view`
/// logical pixels, leaving the gap of the pages around it.
pub fn fit_percent(width: f32, height: f32, view: Vec2) -> f32 {
    let fit = |avail: f32, size: f32| (avail - 2.0 * PAGE_GAP).max(1.0) / size.max(0.01);
    let screen_per_point = fit(view.x, width).min(fit(view.y, height));
    (screen_per_point / scale(1.0)).clamp(ZOOM_MIN, ZOOM_MAX)
}

/// The point of the page that goes to the top left of a view of `view` logical pixels so that
/// `centre` (page points) is in the middle of it at `percent`. In a view turned by `turn` (#113)
/// the top left of the view is another side of the page.
pub fn top_left_centred(centre: (f32, f32), view: Vec2, percent: f32, turn: Turn) -> (f32, f32) {
    top_left_keeping(centre, view / 2.0, percent, turn)
}

/// The point of the page for the top left of the view so that `point` (page points) stays
/// `offset` logical pixels from the top left of the view at `percent`.
pub fn top_left_keeping(point: (f32, f32), offset: Vec2, percent: f32, turn: Turn) -> (f32, f32) {
    let back = turn.unrotate_vec(-offset) / scale(percent);
    (point.0 + back.x, point.1 + back.y)
}

/// Alt+click zooms out (the same test as the click: `PointerEvent::alt` is the Alt modifier).
fn zooms_out(modifiers: egui::Modifiers) -> bool {
    modifiers.alt
}

#[derive(Default)]
pub struct ZoomTool {
    /// Where the drag began and where it is.
    drag: Option<(PagePos, PagePos)>,
}

impl ZoomTool {
    fn shown(&self) -> Option<(usize, TextRect)> {
        let (start, now) = self.drag?;
        Some((
            start.page,
            TextRect {
                x0: start.x.min(now.x),
                y0: start.y.min(now.y),
                x1: start.x.max(now.x),
                y1: start.y.max(now.y),
            },
        ))
    }
}

impl Tool for ZoomTool {
    fn id(&self) -> &'static str {
        "zoom"
    }

    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::ZoomIn)
    }

    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        Some(if zooms_out(cx.modifiers) {
            CursorIcon::ZoomOut
        } else {
            CursorIcon::ZoomIn
        })
    }

    /// Winit shows both as the plain arrow on Windows: the magnifiers are drawn in code.
    fn cursor_picture(&self, cx: &CursorContext) -> Option<CursorKind> {
        Some(if zooms_out(cx.modifiers) {
            CursorKind::ZoomOut
        } else {
            CursorKind::ZoomIn
        })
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
                let shown = self.shown();
                self.drag = None;
                if let Some((page, rect)) = shown
                    && (rect.x1 - rect.x0) * event.scale >= SMALLEST
                    && (rect.y1 - rect.y0) * event.scale >= SMALLEST
                {
                    ctx.action = Some(ToolAction::ZoomToRect { page, rect });
                }
            }
            PointerKind::Click | PointerKind::DoubleClick => {
                self.drag = None;
                if let Some(at) = event.at {
                    ctx.action = Some(ToolAction::ZoomStep { at, up: !event.alt });
                }
            }
        }
    }

    fn paint_overlay(&self, painter: &Painter, to_screen: PageToScreen<'_>, _edit: &DocEdit) {
        let Some((page, rect)) = self.shown() else {
            return;
        };
        let at = |x, y| to_screen(PagePos { page, x, y });
        if let (Some(a), Some(b)) = (at(rect.x0, rect.y0), at(rect.x1, rect.y1)) {
            let r = egui::Rect::from_two_pos(a, b);
            let blue = egui::Color32::from_rgb(40, 110, 230);
            painter.rect_stroke(r, 0.0, Stroke::new(1.5, blue), egui::StrokeKind::Inside);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    #[test]
    fn a_rectangle_fits_the_view() {
        // 200 x 100 points in a view of 1000 x 800: width decides, 980 px / 200 pt = 4.9 px/pt.
        let p = fit_percent(200.0, 100.0, vec2(1000.0, 800.0));
        assert!((scale(p) - 4.9).abs() < 0.01, "{p}");
        // A tall one: the height decides.
        let p = fit_percent(100.0, 400.0, vec2(1000.0, 820.0));
        assert!((scale(p) - 2.0).abs() < 0.01, "{p}");
    }

    #[test]
    fn the_zoom_stays_within_the_limits() {
        assert_eq!(fit_percent(0.5, 0.5, vec2(1000.0, 800.0)), ZOOM_MAX);
        assert_eq!(
            fit_percent(50_000.0, 50_000.0, vec2(100.0, 100.0)),
            ZOOM_MIN
        );
    }

    #[test]
    fn the_rectangle_ends_up_in_the_middle() {
        let view = vec2(960.0, 720.0);
        let percent = 150.0;
        let (x, y) = top_left_centred((300.0, 400.0), view, percent, Turn::R0);
        // The middle of the view is at the top left plus half the view.
        let s = scale(percent);
        assert!((x + view.x / 2.0 / s - 300.0).abs() < 0.001);
        assert!((y + view.y / 2.0 / s - 400.0).abs() < 0.001);
    }

    #[test]
    fn a_clicked_point_keeps_its_place_in_the_view() {
        let (x, y) = top_left_keeping((300.0, 400.0), vec2(200.0, 100.0), 200.0, Turn::R0);
        let s = scale(200.0);
        assert!((x + 200.0 / s - 300.0).abs() < 0.001);
        assert!((y + 100.0 / s - 400.0).abs() < 0.001);
    }

    #[test]
    fn a_turned_view_keeps_the_point_where_it_is_seen() {
        use crate::pageview::PageTransform;
        use crate::pdf::PageSize;
        let size = PageSize {
            width: 600.0,
            height: 800.0,
        };
        let offset = vec2(200.0, 100.0);
        let percent = 150.0;
        for turn in [Turn::R0, Turn::R90, Turn::R180, Turn::R270] {
            let (x, y) = top_left_keeping((300.0, 400.0), offset, percent, turn);
            // With the top left of the view at (x, y), the point is `offset` away from it.
            let at = PageTransform::new(size, turn, scale(percent), egui::Pos2::ZERO);
            let seen = at.to_screen(300.0, 400.0) - at.to_screen(x, y);
            assert!((seen - offset).length() < 0.01, "{turn:?}: {seen:?}");
        }
    }

    #[test]
    fn alt_turns_the_pointer_to_zoom_out() {
        let edit = DocEdit::default();
        let text = std::collections::HashMap::new();
        let cx = |modifiers| CursorContext {
            at: None,
            scale: 1.0,
            edit: &edit,
            text: &text,
            pressed: false,
            modifiers,
        };
        let tool = ZoomTool::default();
        let plain = cx(egui::Modifiers::NONE);
        assert_eq!(tool.cursor_at(&plain), Some(CursorIcon::ZoomIn));
        assert_eq!(tool.cursor_picture(&plain), Some(CursorKind::ZoomIn));
        let alt = cx(egui::Modifiers::ALT);
        assert_eq!(tool.cursor_at(&alt), Some(CursorIcon::ZoomOut));
        assert_eq!(tool.cursor_picture(&alt), Some(CursorKind::ZoomOut));
        // Other modifiers do not change it (Ctrl+click is no zoom out).
        let ctrl = cx(egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
        assert_eq!(tool.cursor_at(&ctrl), Some(CursorIcon::ZoomIn));
    }
}
