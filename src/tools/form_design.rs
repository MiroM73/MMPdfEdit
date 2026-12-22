//! Edit Form (#122): the tools that make and arrange form fields. One tool per kind of field draws a
//! rectangle (a click gives the usual size); *Select Fields* selects, moves and resizes them. What
//! the pointer does is in `editing/form_design.rs`; these only turn events into calls, show the
//! fields while a form tool is on, and offer the menu of a field.

use eframe::egui::{self, Color32, CursorIcon, FontId, Painter, Rect, Stroke, StrokeKind, Vec2};

use super::shapes::cursor_of;
use super::{
    CursorContext, PagePos, PageToScreen, PointerEvent, PointerKind, Tool, ToolAction, ToolContext,
};
use crate::editing::{DocEdit, NewField};
use crate::pdf::edit::AnnotKey;
use crate::pdf::text::TextRect;
use crate::t;

/// The id of the tool that selects, moves and resizes fields.
pub const EDIT_TOOL: &str = "form_edit";

/// Half the size of a handle on the screen (points).
const HANDLE: f32 = 4.0;
/// How close (screen points) the pointer must be to a handle.
const REACH: f32 = 6.0;
const ACCENT: Color32 = Color32::from_rgb(0, 120, 215);
const OUTLINE: Color32 = Color32::from_rgb(120, 120, 120);

/// The id of a form tool as a static string, None for any other tool.
pub fn form_tool_id(id: &str) -> Option<&'static str> {
    if id == EDIT_TOOL {
        return Some(EDIT_TOOL);
    }
    NewField::of_tool(id).map(NewField::tool_id)
}

/// Whether a tool id is one of the form tools (they never fill a field).
pub fn is_form_tool(id: &str) -> bool {
    form_tool_id(id).is_some()
}

/// The screen rectangle of a rectangle of a page, `None` when the page is not in view.
fn on_screen(to_screen: PageToScreen<'_>, page: usize, r: &TextRect) -> Option<Rect> {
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
    Some(Rect::from_two_pos(a, b))
}

/// Every field with its name, the selected ones stronger with their handles, and the gesture.
fn paint(painter: &Painter, to_screen: PageToScreen<'_>, edit: &DocEdit) {
    let selected = edit.form_selection();
    let one = selected.len() == 1;
    for (key, field) in edit.form_fields() {
        let Some(rect) = on_screen(to_screen, field.page, &field.rect) else {
            continue;
        };
        let on = selected.contains(&key);
        let (color, width) = if on { (ACCENT, 2.0) } else { (OUTLINE, 1.0) };
        if on {
            painter.rect_filled(rect, 0.0, ACCENT.gamma_multiply(0.12));
        }
        painter.rect_stroke(rect, 0.0, Stroke::new(width, color), StrokeKind::Outside);
        let name = painter.layout_no_wrap(field.name.clone(), FontId::proportional(9.0), color);
        // The name sits above the field when there is room, else inside.
        let above = rect.min - Vec2::new(0.0, name.size().y + 1.0);
        let at = if above.y > painter.clip_rect().min.y {
            above
        } else {
            rect.min + Vec2::new(2.0, 1.0)
        };
        painter.galley(at, name, color);
        if on && one {
            for (_, (x, y)) in crate::editing::handles_of(&field.rect) {
                let Some(at) = to_screen(PagePos {
                    page: field.page,
                    x,
                    y,
                }) else {
                    continue;
                };
                let square = Rect::from_center_size(at, Vec2::splat(2.0 * HANDLE));
                painter.rect_filled(square, 0.0, Color32::WHITE);
                painter.rect_stroke(square, 0.0, Stroke::new(1.0, ACCENT), StrokeKind::Middle);
            }
        }
    }
    if let Some(gesture) = edit.form_gesture() {
        for r in &gesture.rects {
            let Some(rect) = on_screen(to_screen, gesture.page, r) else {
                continue;
            };
            painter.rect_filled(rect, 0.0, ACCENT.gamma_multiply(0.15));
            let stroke = Stroke::new(1.5, ACCENT);
            if gesture.band {
                let points = [
                    rect.left_top(),
                    rect.right_top(),
                    rect.right_bottom(),
                    rect.left_bottom(),
                    rect.left_top(),
                ];
                painter.extend(egui::Shape::dashed_line(&points, stroke, 4.0, 3.0));
            } else {
                painter.rect_stroke(rect, 0.0, stroke, StrokeKind::Inside);
            }
        }
    }
}

/// A tool that draws a new field of one kind.
pub struct FormCreateTool {
    kind: NewField,
}

impl FormCreateTool {
    pub fn new(kind: NewField) -> Self {
        Self { kind }
    }
}

impl Tool for FormCreateTool {
    fn id(&self) -> &'static str {
        self.kind.tool_id()
    }

    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Crosshair)
    }

    fn changes_document(&self) -> bool {
        true
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        let Some(p) = event.at else {
            // Released outside the pages: nothing is made.
            if event.kind == PointerKind::Release {
                ctx.edit.cancel_form_gesture();
            }
            return;
        };
        match event.kind {
            PointerKind::Press => {
                if let Some(&size) = ctx.pages.get(p.page) {
                    ctx.edit
                        .form_create_press(self.kind, p.page, p.x, p.y, size);
                }
            }
            PointerKind::Drag => ctx.edit.form_drag(p.page, p.x, p.y),
            // A click, or the end of a drag: the field is made. With Shift the tool stays.
            PointerKind::Click | PointerKind::Release => {
                if ctx.edit.form_release() && !event.shift {
                    ctx.action = Some(ToolAction::FormEdit);
                }
            }
            PointerKind::DoubleClick => {
                ctx.edit.cancel_form_gesture();
            }
        }
    }

    fn paint_overlay(&self, painter: &Painter, to_screen: PageToScreen<'_>, edit: &DocEdit) {
        paint(painter, to_screen, edit);
    }
}

/// Select Fields: click, Ctrl+click, a rubber band, drag to move, handles to resize.
#[derive(Default)]
pub struct FormEditTool {
    /// The field whose menu is open.
    menu_key: Option<AnnotKey>,
}

impl Tool for FormEditTool {
    fn id(&self) -> &'static str {
        EDIT_TOOL
    }

    fn changes_document(&self) -> bool {
        true
    }

    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        let p = cx.at?;
        if cx.edit.form_gesture().is_some() {
            return None;
        }
        if let Some((_, grab)) = cx.edit.form_handle_at(p.page, p.x, p.y, REACH / cx.scale) {
            return Some(cursor_of(grab));
        }
        Some(match cx.edit.form_hit(p.page, p.x, p.y) {
            Some(key) if cx.edit.form_selection().contains(&key) => CursorIcon::Move,
            Some(_) => CursorIcon::PointingHand,
            None => CursorIcon::Default,
        })
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        let Some(p) = event.at else {
            if event.kind == PointerKind::Release {
                ctx.edit.form_release();
            }
            return;
        };
        match event.kind {
            PointerKind::Press => {
                if let Some(&size) = ctx.pages.get(p.page) {
                    let reach = REACH / event.scale;
                    ctx.edit
                        .form_edit_press(p.page, p.x, p.y, size, reach, event.ctrl);
                }
            }
            PointerKind::Drag => ctx.edit.form_drag(p.page, p.x, p.y),
            PointerKind::Release => {
                ctx.edit.form_release();
            }
            PointerKind::Click => ctx.edit.form_click(),
            PointerKind::DoubleClick => {
                if ctx.edit.form_double(p.page, p.x, p.y) {
                    ctx.action = Some(ToolAction::FieldWindow);
                }
            }
        }
    }

    fn has_menu(&self, _ctx: &ToolContext) -> bool {
        self.menu_key.is_some()
    }

    fn menu_at(&mut self, at: PagePos, ctx: &ToolContext) -> bool {
        self.menu_key = ctx.edit.form_hit(at.page, at.x, at.y);
        self.menu_key.is_some()
    }

    fn menu(&mut self, ui: &mut egui::Ui, ctx: &mut ToolContext) -> Option<ToolAction> {
        let key = self.menu_key?;
        // The field under the click is what the menu is about, unless it is one of the selected.
        if !ctx.edit.form_selection().contains(&key) {
            ctx.edit.form_select([key]);
        }
        let mut chosen = None;
        if ui.button(t!("field.menu_props")).clicked() {
            chosen = Some(ToolAction::FieldWindow);
            ui.close();
        }
        if ui.button(t!("menu.delete")).clicked() {
            chosen = Some(ToolAction::Command(crate::commands::Action::Delete));
            ui.close();
        }
        chosen
    }

    fn paint_overlay(&self, painter: &Painter, to_screen: PageToScreen<'_>, edit: &DocEdit) {
        paint(painter, to_screen, edit);
    }
}
