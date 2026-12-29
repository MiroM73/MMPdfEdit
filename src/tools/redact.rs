//! Mark Area (#108): a drag on the page marks a rectangle for redaction; a mark that is there is
//! picked, moved by dragging it and resized by its handles.

use eframe::egui::{self, Color32, CursorIcon, Painter, Rect, Stroke, StrokeKind, Vec2};

use super::shapes::cursor_of;
use super::{
    CursorContext, PagePos, PageToScreen, PointerEvent, PointerKind, Tool, ToolAction, ToolContext,
    comments,
};
use crate::editing::DocEdit;
use crate::pdf::edit::AnnotKey;
use crate::pdf::redactmark::{OUTLINE, RedactMark};

/// Half the size of a handle on the screen (points).
const HANDLE: f32 = 4.0;
/// How close (screen points) the pointer must be to a handle.
const REACH: f32 = 6.0;

#[derive(Default)]
pub struct RedactTool {
    /// The comment whose menu is open.
    menu_key: Option<AnnotKey>,
}

impl Tool for RedactTool {
    fn id(&self) -> &'static str {
        "redact"
    }

    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Crosshair)
    }

    fn changes_document(&self) -> bool {
        true
    }

    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        let reach = REACH / cx.scale;
        let grab = cx
            .at
            .and_then(|p| cx.edit.redaction_at(p.page, p.x, p.y, reach));
        match grab {
            Some((_, grab)) if cx.edit.redacting().is_none() => Some(cursor_of(grab)),
            _ => self.cursor(),
        }
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        if event.kind == PointerKind::Release {
            ctx.edit.redact_release();
            return;
        }
        let Some(p) = event.at else {
            return;
        };
        match event.kind {
            PointerKind::Press => ctx.edit.redact_press(p.page, p.x, p.y, REACH / event.scale),
            PointerKind::Drag => {
                if let Some(&size) = ctx.pages.get(p.page) {
                    ctx.edit.redact_drag(p.page, p.x, p.y, size);
                }
            }
            // A click without a drag marks nothing: it picks what is there.
            PointerKind::Click | PointerKind::DoubleClick => {
                ctx.edit.cancel_redact();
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
        if let Some(mark) = edit.redacting() {
            paint_mark(painter, to_screen, mark);
        }
        let picked = edit.picked_redaction().map(|(_, mark)| mark);
        let Some(mark) = edit.redacting().or(picked) else {
            return;
        };
        let accent = Color32::from_rgb(0, 120, 215);
        for (_, (x, y)) in mark.handles() {
            let page = mark.page;
            if let Some(at) = to_screen(PagePos { page, x, y }) {
                let square = Rect::from_center_size(at, Vec2::splat(2.0 * HANDLE));
                painter.rect_filled(square, 0.0, Color32::WHITE);
                painter.rect_stroke(square, 0.0, Stroke::new(1.0, accent), StrokeKind::Middle);
            }
        }
    }
}

/// A mark that the engine does not show: one being drawn, or one of a program that gave it no
/// appearance.
pub fn paint_mark(painter: &Painter, to_screen: PageToScreen<'_>, mark: &RedactMark) {
    let page = mark.page;
    let [r, g, b] = OUTLINE;
    for quad in &mark.quads {
        let q = quad.rect;
        let corner = |x, y| to_screen(PagePos { page, x, y });
        if let (Some(a), Some(c)) = (corner(q.x0, q.y0), corner(q.x1, q.y1)) {
            let rect = Rect::from_two_pos(a, c);
            painter.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(r, g, b, 40));
            let stroke = Stroke::new(1.5, Color32::from_rgb(r, g, b));
            painter.rect_stroke(rect, 0.0, stroke, StrokeKind::Inside);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::Out;
    use crate::pdf::PageSize;
    use crate::pdf::annot::{Access, Annot};
    use crate::pdf::edit::{Applied, Change, EditInfo, Edited, Listed, Meta};
    use crate::pdf::text::{TextLine, TextRect};

    const PAGE: PageSize = PageSize {
        width: 300.0,
        height: 200.0,
    };

    fn ready(marks: Vec<RedactMark>) -> DocEdit {
        let mut edit = DocEdit::default();
        let annots = marks
            .into_iter()
            .zip(1..)
            .map(|(mark, key)| Listed {
                key,
                annot: Annot::Redact(mark),
                access: Access::Full,
                meta: Meta::default(),
            })
            .collect();
        edit.ready(EditInfo {
            annots,
            pages_allowed: true,
            ..EditInfo::default()
        });
        edit
    }

    /// The changes asked of the worker, answered as it would.
    fn sent(edit: &mut DocEdit) -> Vec<Change> {
        let mut all = Vec::new();
        for out in edit.take_outbox(|_| None) {
            let Out::Apply { changes } = out else {
                panic!("{out:?}")
            };
            let applied = changes.iter().zip(50..).map(|(c, new)| Applied {
                key: c.key.unwrap_or(new),
                before: c.key.and_then(|k| Some(edit.access_of(k)?.0.clone())),
                after: c.after.clone(),
            });
            let edited = Edited {
                applied: applied.collect(),
                ..Edited::default()
            };
            all.extend(changes);
            edit.answered(&Ok(edited));
        }
        all
    }

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> TextRect {
        TextRect { x0, y0, x1, y1 }
    }

    fn mark(r: TextRect) -> RedactMark {
        RedactMark::new(0, vec![TextLine::from(r)])
    }

    fn bounds(change: &Change) -> TextRect {
        change.after.as_ref().unwrap().bounds()
    }

    #[test]
    fn a_drag_marks_moves_and_resizes() {
        let mut edit = ready(Vec::new());
        edit.redact_press(0, 50.0, 60.0, 3.0);
        edit.redact_drag(0, 20.0, 900.0, PAGE);
        edit.redact_release();
        let new = sent(&mut edit);
        assert_eq!(new[0].key, None);
        assert_eq!(
            bounds(&new[0]),
            rect(20.0, 60.0, 50.0, 200.0),
            "on the page"
        );
        // It stays picked: dragging its edge resizes it, its middle moves it.
        assert_eq!(edit.picked(), Some(50));
        edit.redact_press(0, 50.0, 130.0, 3.0);
        edit.redact_drag(0, 80.0, 130.0, PAGE);
        edit.redact_release();
        assert_eq!(bounds(&sent(&mut edit)[0]), rect(20.0, 60.0, 80.0, 200.0));
        edit.redact_press(0, 40.0, 100.0, 3.0);
        edit.redact_drag(0, 50.0, 80.0, PAGE);
        edit.redact_release();
        assert_eq!(bounds(&sent(&mut edit)[0]), rect(30.0, 40.0, 90.0, 180.0));
        // A slip of the hand and a press without a drag mark nothing.
        edit.redact_press(0, 200.0, 20.0, 3.0);
        edit.redact_drag(0, 201.0, 21.0, PAGE);
        edit.redact_release();
        edit.redact_press(0, 200.0, 20.0, 3.0);
        assert!(edit.cancel_redact());
        assert!(sent(&mut edit).is_empty());
    }

    #[test]
    fn all_marks_go_in_one_step_and_come_back() {
        let marks = vec![
            mark(rect(10.0, 10.0, 30.0, 20.0)),
            mark(rect(10.0, 50.0, 30.0, 60.0)),
        ];
        let mut edit = ready(marks);
        assert_eq!(edit.redactions().count(), 2);
        let before: Vec<Annot> = edit
            .redactions()
            .map(|(_, mark, _)| Annot::Redact(mark.clone()))
            .collect();
        edit.remove_redactions();
        let [Out::Apply { changes }] = &edit.take_outbox(|_| None)[..] else {
            panic!("one step")
        };
        assert!(changes.len() == 2 && changes.iter().all(|c| c.after.is_none()));
        let applied = changes.iter().zip(before).map(|(c, before)| Applied {
            key: c.key.unwrap(),
            before: Some(before),
            after: None,
        });
        let edited = Edited {
            applied: applied.collect(),
            ..Edited::default()
        };
        edit.answered(&Ok(edited));
        assert_eq!(edit.redactions().count(), 0);
        edit.undo();
        assert_eq!(sent(&mut edit).len(), 2);
        assert_eq!(edit.redactions().count(), 2);
    }

    #[test]
    fn before_the_session_is_there_everything_waits() {
        let mut edit = DocEdit::default();
        edit.add_redactions(vec![mark(rect(10.0, 10.0, 30.0, 20.0))]);
        assert!(edit.has_queued() && edit.unsaved());
        assert!(edit.take_outbox(|_| None).is_empty(), "nothing is sent");
        edit.ready(EditInfo::default());
        edit.run_queued_ops();
        assert_eq!(sent(&mut edit).len(), 1);
    }
}
