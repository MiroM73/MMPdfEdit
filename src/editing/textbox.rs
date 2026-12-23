//! The pointer and the keys on text boxes (#12): selecting, moving, resizing and typing them.

use super::DocEdit;
use crate::pdf::PageSize;
use crate::pdf::annot::Border;
use crate::pdf::annot::{Access, FreeText, PADDING};
use crate::pdf::appearance::Font;
use crate::pdf::callout::{BOX_WIDTH, Callout, LINE};
use crate::pdf::edit::AnnotKey;
use crate::pdf::text::TextRect;

/// A box is never made smaller than this (points).
pub(super) const MIN_WIDTH: f32 = 16.0;
const MIN_HEIGHT: f32 = 8.0;

/// The style of new boxes.
#[derive(Clone, Debug)]
pub struct Style {
    pub font: Font,
    pub size: f32,
    pub color: [u8; 3],
}

/// A change of the style chosen in the style bar.
#[derive(Clone, Debug)]
pub enum Restyle {
    Font(Font),
    Size(f32),
    Color([u8; 3]),
}

/// What of a box is dragged: the whole box, or its edges (-1 = left / top, 1 = right / bottom).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle {
    pub x: i8,
    pub y: i8,
}

impl Handle {
    pub const MOVE: Handle = Handle { x: 0, y: 0 };
    /// The eight resize handles.
    pub const RESIZE: [Handle; 8] = [
        Handle { x: -1, y: -1 },
        Handle { x: 0, y: -1 },
        Handle { x: 1, y: -1 },
        Handle { x: -1, y: 0 },
        Handle { x: 1, y: 0 },
        Handle { x: -1, y: 1 },
        Handle { x: 0, y: 1 },
        Handle { x: 1, y: 1 },
    ];

    /// Where the handle sits on a box.
    pub fn at(self, r: TextRect) -> (f32, f32) {
        let pick = |side: i8, a: f32, b: f32| match side {
            -1 => a,
            1 => b,
            _ => (a + b) / 2.0,
        };
        (pick(self.x, r.x0, r.x1), pick(self.y, r.y0, r.y1))
    }

    /// The box after the handle was dragged by (`dx`, `dy`), kept on the page.
    pub fn drag(self, r: TextRect, dx: f32, dy: f32, page: PageSize) -> TextRect {
        if self == Self::MOVE {
            let dx = dx.clamp(-r.x0, (page.width - r.x1).max(-r.x0));
            let dy = dy.clamp(-r.y0, (page.height - r.y1).max(-r.y0));
            return TextRect {
                x0: r.x0 + dx,
                y0: r.y0 + dy,
                x1: r.x1 + dx,
                y1: r.y1 + dy,
            };
        }
        let mut new = r;
        match self.x {
            -1 => new.x0 = (r.x0 + dx).max(0.0).min(r.x1 - MIN_WIDTH),
            1 => new.x1 = (r.x1 + dx).min(page.width).max(r.x0 + MIN_WIDTH),
            _ => {}
        }
        match self.y {
            -1 => new.y0 = (r.y0 + dy).max(0.0).min(r.y1 - MIN_HEIGHT),
            1 => new.y1 = (r.y1 + dy).min(page.height).max(r.y0 + MIN_HEIGHT),
            _ => {}
        }
        new
    }
}

/// A text box being typed.
#[derive(Clone, Debug)]
pub struct Draft {
    /// `None` for a new box.
    pub key: Option<AnnotKey>,
    pub note: FreeText,
    /// The value when typing began.
    pub(super) before: FreeText,
    /// The font of the text, set by the UI once it is loaded.
    pub font: Option<Font>,
    /// A new box that is cut to the width of its text when it is finished.
    auto_width: bool,
}

impl Draft {
    /// The part of the box the editor takes on the page: a new box reaches to the edge of the
    /// page (that is where its lines wrap), but only the text and some room after it count.
    pub fn visible_rect(&self) -> TextRect {
        let mut r = self.note.rect;
        if let Some(font) = self.font.as_ref().filter(|_| self.auto_width) {
            let note = &self.note;
            let widest = font.widest_line(&note.text, note.size, note.text_width());
            r.x1 =
                r.x1.min(r.x0 + widest + 2.0 * note.inset() + 2.0 * note.size);
        }
        r
    }
}

#[derive(Debug, Default)]
pub enum Active {
    #[default]
    Idle,
    Selected(AnnotKey),
    Dragging {
        key: AnnotKey,
        handle: Handle,
        from: (f32, f32),
        start: TextRect,
        now: TextRect,
    },
    Typing(Box<Draft>),
    /// The end or the knee of the leader line of a callout is being dragged (#100).
    Leader {
        key: AnnotKey,
        tip: bool,
        start: Callout,
        now: Callout,
    },
}

/// A new callout speaking of `at`: its box up and to the right of the point (down or left where
/// the page ends there).
fn callout_box(page: usize, at: (f32, f32), style: &Style, size: PageSize) -> FreeText {
    let height = style.font.line_height(style.size) + 2.0 * PADDING;
    let width = BOX_WIDTH.min(size.width);
    let left = if at.0 + 60.0 + width <= size.width {
        at.0 + 60.0
    } else {
        (at.0 - 60.0 - width).max(0.0)
    };
    let top = if at.1 - 50.0 - height >= 0.0 {
        at.1 - 50.0 - height
    } else {
        (at.1 + 50.0).min(size.height - height)
    };
    let rect = TextRect {
        x0: left,
        y0: top,
        x1: left + width,
        y1: top + height,
    };
    FreeText {
        page,
        rect,
        text: String::new(),
        font: style.font.name().to_owned(),
        size: style.size,
        color: style.color,
        fill: Some([255, 255, 255]),
        border: Some(Border {
            width: LINE,
            color: style.color,
        }),
        callout: Some(Callout::new(rect, at)),
    }
}

fn contains(r: TextRect, x: f32, y: f32) -> bool {
    (r.x0..=r.x1).contains(&x) && (r.y0..=r.y1).contains(&y)
}

impl DocEdit {
    /// The box on top at a point.
    pub fn hit(&self, page: usize, x: f32, y: f32) -> Option<AnnotKey> {
        self.notes
            .iter()
            .rev()
            .find(|(_, n)| {
                // A read-only box is part of the page: a click there starts a new one.
                n.access != Access::View
                    && n.annot
                        .as_text()
                        .is_some_and(|t| t.page == page && contains(t.rect, x, y))
            })
            .map(|(&key, _)| key)
    }

    /// The selected box and the resize handle of it within `reach` of a point.
    pub fn handle_at(&self, page: usize, x: f32, y: f32, reach: f32) -> Option<Handle> {
        let Active::Selected(key) = self.active else {
            return None;
        };
        let note = self.note(key).filter(|n| n.page == page)?;
        if !self.editable(key) {
            return None;
        }
        Handle::RESIZE.into_iter().find(|h| {
            let (hx, hy) = h.at(note.rect);
            (hx - x).abs() <= reach && (hy - y).abs() <= reach
        })
    }

    /// The point of the leader line of the selected callout within `reach`: `true` = its end,
    /// `false` = its knee.
    pub fn leader_at(&self, page: usize, x: f32, y: f32, reach: f32) -> Option<bool> {
        let Active::Selected(key) = self.active else {
            return None;
        };
        let note = self.note(key).filter(|n| n.page == page)?;
        let callout = note.callout?;
        if !self.editable(key) {
            return None;
        }
        [(true, callout.end), (false, callout.knee)]
            .into_iter()
            .find(|(_, p)| (p.0 - x).abs() <= reach && (p.1 - y).abs() <= reach)
            .map(|(tip, _)| tip)
    }

    pub fn press(&mut self, page: usize, x: f32, y: f32, reach: f32) {
        self.swallow_click = false;
        if let Active::Typing(draft) = &self.active {
            if draft.note.page == page && contains(draft.visible_rect(), x, y) {
                return;
            }
            self.finish_typing();
            self.swallow_click = true;
        }
        if let Some(tip) = self.leader_at(page, x, y, reach)
            && let Active::Selected(key) = self.active
            && let Some(start) = self.note(key).and_then(|n| n.callout)
        {
            self.swallow_click = true;
            self.active = Active::Leader {
                key,
                tip,
                start,
                now: start,
            };
            return;
        }
        let handle = self.handle_at(page, x, y, reach);
        let selected = match self.active {
            Active::Selected(key) => Some(key),
            _ => None,
        };
        let target = match (handle, selected) {
            (Some(handle), Some(key)) => Some((key, handle)),
            _ => self.hit(page, x, y).map(|key| (key, Handle::MOVE)),
        };
        match target {
            Some((key, handle)) => {
                let Some(rect) = self.note(key).map(|n| n.rect) else {
                    return;
                };
                self.swallow_click = true;
                self.active = Active::Dragging {
                    key,
                    handle,
                    from: (x, y),
                    start: rect,
                    now: rect,
                };
            }
            None => {
                if selected.is_some() {
                    self.swallow_click = true;
                }
                self.active = Active::Idle;
            }
        }
    }

    pub fn drag(&mut self, page: usize, x: f32, y: f32, size: PageSize) {
        if let Active::Leader { key, tip, now, .. } = &mut self.active {
            if self.notes.get(key).is_some_and(|n| n.annot.page() == page) {
                let at = (x.clamp(0.0, size.width), y.clamp(0.0, size.height));
                if *tip {
                    now.end = at;
                } else {
                    now.knee = at;
                }
            }
            return;
        }
        let Active::Dragging {
            key,
            handle,
            from,
            start,
            now,
        } = &mut self.active
        else {
            return;
        };
        let same_page = self.notes.get(key).is_some_and(|n| n.annot.page() == page);
        if same_page && !self.restricted.contains_key(key) {
            *now = handle.drag(*start, x - from.0, y - from.1, size);
        }
    }

    /// The button went up after a drag or a click.
    pub fn release(&mut self) {
        if let Active::Leader {
            key, start, now, ..
        } = self.active
        {
            self.active = Active::Selected(key);
            if now != start
                && let Some(note) = self.note(key)
            {
                let after = FreeText {
                    callout: Some(now),
                    ..note.clone()
                };
                self.change(Some(key), Some(after.into()));
            }
            return;
        }
        let Active::Dragging {
            key, start, now, ..
        } = self.active
        else {
            return;
        };
        self.active = Active::Selected(key);
        if now != start
            && let Some(note) = self.note(key)
        {
            let after = FreeText {
                rect: now,
                ..note.clone()
            };
            self.change(Some(key), Some(after.into()));
        }
    }

    /// A click (press and release without a drag): on an empty place it starts a new box.
    pub fn click(&mut self, page: usize, x: f32, y: f32, style: &Style, size: PageSize) {
        self.release();
        if self.swallow_click || !matches!(self.active, Active::Idle) {
            return;
        }
        let line = style.font.line_height(style.size);
        let note = if self.callout_next {
            callout_box(page, (x, y), style, size)
        } else {
            let left = (x - PADDING).clamp(0.0, (size.width - MIN_WIDTH).max(0.0));
            let top = (y - line / 2.0 - PADDING).max(0.0);
            FreeText {
                page,
                rect: TextRect {
                    x0: left,
                    y0: top,
                    x1: size.width.max(left + MIN_WIDTH),
                    y1: top + line + 2.0 * PADDING,
                },
                text: String::new(),
                font: style.font.name().to_owned(),
                size: style.size,
                color: style.color,
                fill: None,
                border: None,
                callout: None,
            }
        };
        let auto_width = note.callout.is_none();
        self.active = Active::Typing(Box::new(Draft {
            key: None,
            before: note.clone(),
            note,
            font: Some(style.font.clone()),
            auto_width,
        }));
    }

    /// A double click on a box starts typing in it.
    pub fn double_click(&mut self, page: usize, x: f32, y: f32) {
        self.release();
        if let Some(key) = self.hit(page, x, y) {
            self.start_typing(key);
        }
    }

    pub fn start_typing(&mut self, key: AnnotKey) {
        if !self.editable(key) {
            self.active = Active::Selected(key);
            return;
        }
        let Some(note) = self.note(key).cloned() else {
            return;
        };
        self.hide(Some(key));
        self.active = Active::Typing(Box::new(Draft {
            key: Some(key),
            before: note.clone(),
            note,
            font: None,
            auto_width: false,
        }));
    }

    /// Ends typing: one change with the whole result. An empty new box is dropped, an emptied one
    /// is deleted.
    pub fn finish_typing(&mut self) {
        // Fields being moved by the arrow keys are settled here too: whatever finishes the typing
        // (undo, save, closing, another change) sees them where they are shown.
        self.finish_form_nudge();
        self.end_typing();
    }

    /// The typing alone. The typewriter asks for this in every frame while its tool is not chosen, so
    /// it must leave a move by the arrow keys alone: a held key would become many steps.
    pub fn end_typing(&mut self) {
        if !matches!(self.active, Active::Typing(_)) {
            return;
        }
        let Active::Typing(draft) = std::mem::take(&mut self.active) else {
            return;
        };
        let Draft {
            key,
            mut note,
            before,
            font,
            auto_width,
        } = *draft;
        let empty = note.text.trim().is_empty();
        match key {
            None if empty => {}
            None => {
                if auto_width && let Some(font) = font {
                    let widest = font.widest_line(&note.text, note.size, note.text_width());
                    // A little to spare, or rounding wraps the last word.
                    let width = widest + 2.0 * note.inset() + 1.0;
                    note.rect.x1 = note.rect.x1.min(note.rect.x0 + width.max(MIN_WIDTH));
                }
                self.change(None, Some(note.into()));
            }
            Some(key) if empty => {
                self.change(Some(key), None);
            }
            Some(key) => {
                if note == before {
                    self.hide(None);
                } else {
                    self.change(Some(key), Some(note.into()));
                }
                self.active = Active::Selected(key);
            }
        }
    }

    /// Deletes the selected box (with the replies to it).
    pub fn delete_selected(&mut self) {
        if let Active::Selected(key) = self.active {
            self.delete_comment(key);
        }
    }

    /// The editor on the page is open: the clipboard keys are its own.
    pub fn is_typing(&self) -> bool {
        matches!(self.active, Active::Typing(_))
    }

    pub fn deselect(&mut self) {
        if matches!(self.active, Active::Selected(_) | Active::Dragging { .. }) {
            self.active = Active::Idle;
        }
    }

    /// A choice in the style bar changes the box being typed or the selected one.
    pub fn restyle(&mut self, change: &Restyle) {
        let apply = |note: &mut FreeText| match change {
            Restyle::Font(font) => note.font = font.name().to_owned(),
            Restyle::Size(size) => note.size = *size,
            Restyle::Color(color) => note.color = *color,
        };
        match &mut self.active {
            Active::Typing(draft) => {
                apply(&mut draft.note);
                if let Restyle::Font(font) = change {
                    draft.font = Some(font.clone());
                }
            }
            Active::Selected(key) => {
                let key = *key;
                if let Some(old) = self.note(key).filter(|_| self.editable(key)) {
                    let mut new = old.clone();
                    apply(&mut new);
                    if new != *old {
                        self.change(Some(key), Some(new.into()));
                    }
                }
            }
            _ => {}
        }
    }
}
