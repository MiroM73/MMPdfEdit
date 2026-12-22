//! Rectangle, Oval, Line, Arrow (#97) and Pencil (#98): drag on the page to draw one; a shape
//! that is there is picked, moved by dragging it and resized by its handles. One tool type for the
//! five kinds. The Eraser (#98) removes drawings.

use eframe::egui::{self, Color32, CursorIcon, Painter, Pos2, Rect, Shape as Paint, Stroke};

use super::{
    CursorContext, Hover, PagePos, PageToScreen, PointerEvent, PointerKind, Tool, ToolAction,
    ToolContext, comments,
};
use crate::editing::DocEdit;
use crate::pdf::edit::AnnotKey;
use crate::pdf::shape::{Geometry, Grab, Shape, ShapeKind, arrow_head};

/// Half the size of a handle on the screen (points).
const HANDLE: f32 = 4.0;
/// How close (screen points) the pointer must be to a handle.
const REACH: f32 = 6.0;

pub struct ShapeTool {
    kind: ShapeKind,
    /// The comment whose menu is open.
    menu_key: Option<AnnotKey>,
}

impl ShapeTool {
    pub fn new(kind: ShapeKind) -> Self {
        Self {
            kind,
            menu_key: None,
        }
    }
}

pub(super) fn cursor_of(grab: Grab) -> CursorIcon {
    match grab {
        Grab::Move => CursorIcon::Move,
        Grab::From | Grab::To | Grab::Vertex(_) => CursorIcon::Grab,
        Grab::Side { x: 0, .. } => CursorIcon::ResizeVertical,
        Grab::Side { y: 0, .. } => CursorIcon::ResizeHorizontal,
        Grab::Side { x, y } if x == y => CursorIcon::ResizeNwSe,
        Grab::Side { .. } => CursorIcon::ResizeNeSw,
    }
}

impl Tool for ShapeTool {
    fn id(&self) -> &'static str {
        self.kind.id()
    }

    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Crosshair)
    }

    fn changes_document(&self) -> bool {
        true
    }

    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        let (at, scale, edit) = (cx.at, cx.scale, cx.edit);
        let grab = at.and_then(|p| edit.grab_at(p.page, p.x, p.y, REACH / scale, self.kind));
        match grab {
            Some((_, grab)) if edit.shaping().is_none() => Some(cursor_of(grab)),
            _ => self.cursor(),
        }
    }

    /// Only the Distance tool snaps (#200): the marker shows the point before the first click.
    fn wants_hover(&self) -> bool {
        self.kind.is_measure()
    }

    fn hover(&mut self, hover: &Hover, ctx: &mut ToolContext) {
        let at = hover.at;
        super::measure::aim(ctx.edit, hover.alt || hover.shift, hover.scale);
        ctx.edit.measure_hover(at.page, at.x, at.y, hover.shift);
    }

    fn hover_gone(&mut self, ctx: &mut ToolContext) {
        ctx.edit.snap_gone();
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        if self.kind.is_measure() {
            super::measure::aim(ctx.edit, event.alt || event.shift, event.scale);
        } else {
            // The other shape tools never snap, also not when they pick up a measurement.
            ctx.edit.set_snap_aim(true, 1.0);
        }
        if event.kind == PointerKind::Release {
            ctx.edit.shape_release();
            return;
        }
        let Some(p) = event.at else {
            return;
        };
        match event.kind {
            PointerKind::Press => {
                let reach = REACH / event.scale;
                ctx.edit
                    .shape_press(p.page, p.x, p.y, reach, self.kind, ctx.shape_style);
            }
            PointerKind::Drag => {
                if let Some(&size) = ctx.pages.get(p.page) {
                    ctx.edit.shape_drag(p.page, p.x, p.y, size, event.shift);
                }
            }
            // A click without a drag draws nothing: it picks what is there.
            PointerKind::Click | PointerKind::DoubleClick => {
                ctx.edit.cancel_shape();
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
        if self.kind.is_measure() {
            super::measure::paint_snap_marker(painter, to_screen, edit);
        }
        if let Some(shape) = edit.shaping() {
            paint_shape(painter, to_screen, shape);
        }
        let shown = edit
            .shaping()
            .or_else(|| edit.picked_shape().map(|(_, shape)| shape));
        if let Some(shape) = shown {
            paint_handles(painter, to_screen, shape);
        }
    }
}

/// The handles of a shape that is picked or being dragged.
pub(super) fn paint_handles(painter: &Painter, to_screen: PageToScreen<'_>, shape: &Shape) {
    let accent = Color32::from_rgb(0, 120, 215);
    for (_, (x, y)) in shape.handles() {
        let page = shape.page;
        if let Some(at) = to_screen(PagePos { page, x, y }) {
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

/// Wipes away free-hand drawings: a click or a drag over them.
#[derive(Default)]
pub struct EraserTool {
    /// The comment whose menu is open.
    menu_key: Option<AnnotKey>,
}

impl Tool for EraserTool {
    fn id(&self) -> &'static str {
        "eraser"
    }

    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Crosshair)
    }

    fn changes_document(&self) -> bool {
        true
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        if matches!(event.kind, PointerKind::Release | PointerKind::Click) {
            ctx.edit.erase_release();
            return;
        }
        let Some(p) = event.at else {
            return;
        };
        match event.kind {
            PointerKind::Press => ctx.edit.erase_press(p.page, p.x, p.y),
            PointerKind::Drag => ctx.edit.erase_to(p.page, p.x, p.y),
            PointerKind::Click | PointerKind::DoubleClick | PointerKind::Release => {}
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

    /// The drawings that will go are framed in red.
    fn paint_overlay(&self, painter: &Painter, to_screen: PageToScreen<'_>, edit: &DocEdit) {
        for &key in edit.erasing() {
            let Some((page, r)) = edit.bounds_of(key) else {
                continue;
            };
            let corner = |x, y| to_screen(PagePos { page, x, y });
            if let (Some(min), Some(max)) = (corner(r.x0, r.y0), corner(r.x1, r.y1)) {
                painter.rect_stroke(
                    Rect::from_two_pos(min, max),
                    2.0,
                    Stroke::new(1.5, Color32::from_rgb(220, 30, 30)),
                    egui::StrokeKind::Outside,
                );
            }
        }
    }
}

/// A shape as it is being drawn: what the file will show, painted by egui.
pub(super) fn paint_shape(painter: &Painter, to_screen: PageToScreen<'_>, shape: &Shape) {
    let page = shape.page;
    let at = |x: f32, y: f32| to_screen(PagePos { page, x, y });
    let (Some(origin), Some(unit)) = (at(0.0, 0.0), at(1.0, 0.0)) else {
        return;
    };
    // Screen points per point; a turned view (#113) points the unit along another axis.
    let scale = (unit - origin).length();
    let style = shape.style;
    let color = |[r, g, b]: [u8; 3]| {
        Color32::from_rgba_unmultiplied(r, g, b, (style.opacity * 255.0).round() as u8)
    };
    let stroke = Stroke::new((style.width * scale).max(1.0), color(style.color));
    let fill = style.fill.map_or(Color32::TRANSPARENT, color);
    let outline = |points: Vec<Pos2>| {
        if style.dashed {
            let dash = (style.width * 3.0).max(3.0) * scale;
            let gap = (style.width * 2.0).max(2.0) * scale;
            painter.extend(Paint::dashed_line(&points, stroke, dash, gap));
        } else {
            painter.add(Paint::line(points, stroke));
        }
    };
    // As in the file: the line runs inside the box.
    let inner = |r: crate::pdf::text::TextRect| {
        let (Some(min), Some(max)) = (at(r.x0, r.y0), at(r.x1, r.y1)) else {
            return None;
        };
        let r = Rect::from_two_pos(min, max);
        let inset = (style.width * scale / 2.0)
            .min(r.width() / 2.0)
            .min(r.height() / 2.0);
        Some(r.shrink(inset.max(0.0)))
    };
    match shape.geometry {
        Geometry::Ink(ref strokes) => {
            for drawn in strokes {
                let points: Vec<Pos2> = drawn.iter().filter_map(|&(x, y)| at(x, y)).collect();
                painter.add(Paint::line(points, stroke));
            }
        }
        Geometry::Rectangle(r) => {
            let Some(r) = inner(r) else { return };
            painter.rect_filled(r, 0.0, fill);
            outline(vec![
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
                r.left_top(),
            ]);
        }
        Geometry::Oval(r) => {
            let Some(r) = inner(r) else { return };
            let points: Vec<Pos2> = (0..=64)
                .map(|i| {
                    let angle = i as f32 / 64.0 * std::f32::consts::TAU;
                    let (sin, cos) = angle.sin_cos();
                    r.center() + egui::vec2(cos * r.width(), sin * r.height()) / 2.0
                })
                .collect();
            painter.add(Paint::convex_polygon(points.clone(), fill, Stroke::NONE));
            outline(points);
        }
        Geometry::Line { from, to, arrow } => {
            let (Some(a), Some(b)) = (at(from.0, from.1), at(to.0, to.1)) else {
                return;
            };
            outline(vec![a, b]);
            let length = (b - a).length();
            let measured = shape.measure.is_some();
            if (arrow || measured) && length > 0.0 {
                let head = (arrow_head(style.width) * scale).min(length);
                let turn = std::f32::consts::FRAC_PI_6;
                // A distance has an arrow head at both ends.
                let ends = if measured {
                    vec![(a, b), (b, a)]
                } else {
                    vec![(a, b)]
                };
                for (from, tip) in ends {
                    let back = (from - tip).angle();
                    let end = |turn: f32| tip + head * egui::Vec2::angled(back + turn);
                    painter.add(Paint::line(vec![end(turn), tip, end(-turn)], stroke));
                }
            }
        }
        Geometry::PolyLine(ref points) => {
            outline(points.iter().filter_map(|&(x, y)| at(x, y)).collect());
        }
        Geometry::Polygon(ref points) => {
            let mut screen: Vec<Pos2> = points.iter().filter_map(|&(x, y)| at(x, y)).collect();
            if let Some(&first) = screen.first() {
                screen.push(first);
            }
            outline(screen);
        }
    }
    super::measure::paint_caption(painter, to_screen, shape);
}
