//! Edit Form mode (#122): the fields selected in it, what the pointer does with them – drawing a new
//! one, moving, resizing, the rubber band – and the automatic names of new fields. A field is an
//! entry of the session like an annotation, so every finished gesture is one change (one step of
//! the history) and undo, saving and recovery need nothing of their own.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::field_props::form_font_name;
use super::{DocEdit, Phase};
use crate::pdf::PageSize;
use crate::pdf::annot::{Annot, Field, FieldKind};
use crate::pdf::edit::{AnnotKey, Applied, Change};
use crate::pdf::field_design::{ButtonAction, FieldDesign, FormFont};
use crate::pdf::shape::{Grab, drag_box};
use crate::pdf::text::TextRect;

type Point = (f32, f32);

/// A drag smaller than this (points) is a click.
const CLICK: f32 = 4.0;
/// A move smaller than this (points) is a click.
const SLIP: f32 = 0.5;

/// The kinds of field the tools create.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewField {
    Text,
    Check,
    Radio,
    Combo,
    List,
    Button,
}

impl NewField {
    pub const ALL: [NewField; 6] = [
        Self::Text,
        Self::Check,
        Self::Radio,
        Self::Combo,
        Self::List,
        Self::Button,
    ];

    /// The id of its tool.
    pub fn tool_id(self) -> &'static str {
        match self {
            Self::Text => "form_text",
            Self::Check => "form_check",
            Self::Radio => "form_radio",
            Self::Combo => "form_combo",
            Self::List => "form_list",
            Self::Button => "form_button",
        }
    }

    pub fn of_tool(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.tool_id() == id)
    }

    /// The size a click makes (points).
    pub fn usual_size(self) -> (f32, f32) {
        match self {
            Self::Text | Self::Combo => (150.0, 20.0),
            Self::List => (150.0, 60.0),
            Self::Button => (80.0, 24.0),
            Self::Check | Self::Radio => (14.0, 14.0),
        }
    }

    /// What automatic names start with: like other PDF programs, not translated.
    fn stem(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Check => "Check",
            Self::Radio => "Group",
            Self::Combo => "Combo",
            Self::List => "List",
            Self::Button => "Button",
        }
    }
}

/// The gesture of the pointer, with the pointer's page size where it clamps.
#[derive(Clone, Debug)]
enum Gesture {
    Draw {
        kind: NewField,
        page: usize,
        from: Point,
        now: Point,
        size: Point,
    },
    Band {
        page: usize,
        from: Point,
        now: Point,
        add: bool,
    },
    Move {
        page: usize,
        from: Point,
        now: Point,
        size: Point,
        /// The selected fields of the page as they were.
        start: Vec<(AnnotKey, Field)>,
        /// The field pressed: the only one left selected by a click.
        pressed: AnnotKey,
    },
    Resize {
        key: AnnotKey,
        grab: Grab,
        from: Point,
        now: Point,
        size: Point,
        start: Box<Field>,
    },
    /// The arrow keys move the selected fields; made when the keys are let go.
    Nudge {
        page: usize,
        /// How far they are moved by now, already kept on the page.
        by: Point,
        size: Point,
        start: Vec<(AnnotKey, Field)>,
    },
}

/// `rect` moved by `(dx, dy)`.
fn shifted(rect: TextRect, dx: f32, dy: f32) -> TextRect {
    TextRect {
        x0: rect.x0 + dx,
        y0: rect.y0 + dy,
        x1: rect.x1 + dx,
        y1: rect.y1 + dy,
    }
}

/// What the overlay shows of the gesture: rectangles on a page, drawn live.
#[derive(Clone, Debug, PartialEq)]
pub struct FormGesture {
    pub page: usize,
    pub rects: Vec<TextRect>,
    /// A rubber band (dashed), else fields.
    pub band: bool,
}

/// What Edit Form mode keeps besides the fields (the fields are the document's).
#[derive(Debug, Default)]
pub(super) struct FormDesign {
    selection: BTreeSet<AnnotKey>,
    /// The field clicked last among the selected ones: Arrange lines the others up with it.
    primary: Option<AnnotKey>,
    gesture: Option<Gesture>,
    /// Tab Order tool: the page being numbered and how many fields of it have their place.
    order_page: usize,
    order_next: usize,
    /// The names given to fields that are not answered yet: two quick creations differ.
    handed: BTreeSet<String>,
    /// The next field the worker answers as created is selected.
    select_new: bool,
    /// The font of Preferences, for the fields drawn here.
    font: String,
    /// Escape dropped a move by the arrow keys: the keys still held do nothing.
    nudge_stopped: bool,
}

impl FormDesign {
    pub(super) fn reset(&mut self) {
        self.selection.clear();
        self.primary = None;
        self.gesture = None;
        self.nudge_stopped = false;
        self.order_next = 0;
        self.handed.clear();
        self.select_new = false;
    }

    /// A field is gone (deleted, or undone): it is not selected any more.
    pub(super) fn forget(&mut self, key: AnnotKey) {
        self.selection.remove(&key);
    }

    /// The worker refused a request.
    pub(super) fn refused(&mut self) {
        self.handed.clear();
        self.select_new = false;
    }

    /// An answer: the fields it created are selected, if the user asked for a new one.
    pub(super) fn created(&mut self, applied: &[Applied]) {
        let new: Vec<(AnnotKey, &Field)> = applied
            .iter()
            .filter(|a| a.before.is_none())
            .filter_map(|a| match &a.after {
                Some(Annot::Field(field)) => Some((a.key, field)),
                _ => None,
            })
            .collect();
        for (_, field) in &new {
            self.handed.remove(&field.name);
        }
        if self.select_new && !new.is_empty() {
            self.select_new = false;
            self.selection = new.iter().map(|(key, _)| *key).collect();
            self.primary = new.last().map(|(key, _)| *key);
        }
    }
}

fn contains(r: &TextRect, x: f32, y: f32, slack: f32) -> bool {
    x >= r.x0 - slack && x <= r.x1 + slack && y >= r.y0 - slack && y <= r.y1 + slack
}

fn area(r: &TextRect) -> f32 {
    (r.x1 - r.x0) * (r.y1 - r.y0)
}

fn corners(a: Point, b: Point) -> TextRect {
    TextRect {
        x0: a.0.min(b.0),
        y0: a.1.min(b.1),
        x1: a.0.max(b.0),
        y1: a.1.max(b.1),
    }
}

/// The eight handles of a field's rectangle.
pub fn handles_of(r: &TextRect) -> Vec<(Grab, Point)> {
    let pick = |side: i8, a: f32, b: f32| match side {
        -1 => a,
        1 => b,
        _ => (a + b) / 2.0,
    };
    let mut handles = Vec::with_capacity(8);
    for y in [-1i8, 0, 1] {
        for x in [-1i8, 0, 1] {
            if (x, y) != (0, 0) {
                let at = (pick(x, r.x0, r.x1), pick(y, r.y0, r.y1));
                handles.push((Grab::Side { x, y }, at));
            }
        }
    }
    handles
}

/// The rectangle of a click: the usual size of the kind with its top left corner at the point,
/// moved so that it lies on the page.
fn usual_rect(kind: NewField, at: Point, size: Point) -> TextRect {
    let (w, h) = kind.usual_size();
    let (w, h) = (w.min(size.0), h.min(size.1));
    let x0 = at.0.clamp(0.0, (size.0 - w).max(0.0));
    let y0 = at.1.clamp(0.0, (size.1 - h).max(0.0));
    TextRect {
        x0,
        y0,
        x1: x0 + w,
        y1: y0 + h,
    }
}

/// How a new field looks until the user changes it: a thin black border, white background for what
/// is typed into, light grey for a button.
fn usual_design(kind: NewField) -> FieldDesign {
    let mut design = FieldDesign {
        border: Some([0, 0, 0]),
        ..FieldDesign::default()
    };
    match kind {
        NewField::Text | NewField::Combo | NewField::List => design.background = Some([255; 3]),
        NewField::Button => {
            design.background = Some([225; 3]);
            design.caption = "Button".to_owned();
            design.action = ButtonAction::None;
        }
        NewField::Check | NewField::Radio => {}
    }
    design
}

impl DocEdit {
    /// The font new fields are drawn with (the typewriter font of Preferences).
    pub fn set_form_font(&mut self, name: &str) {
        if self.form.font != name {
            name.clone_into(&mut self.form.font);
        }
    }

    /// The font a field of this family is drawn with (see [`form_font_name`]).
    pub fn form_font(&self, family: &FormFont) -> String {
        form_font_name(family, &self.form.font)
    }

    /// Every field of the document with the value last asked for, whatever may be done with it.
    pub fn form_fields(&self) -> Vec<(AnnotKey, &Field)> {
        self.notes
            .keys()
            .filter_map(|&key| match self.latest(key)? {
                Annot::Field(field) => Some((key, field)),
                _ => None,
            })
            .collect()
    }

    fn design_field(&self, key: AnnotKey) -> Option<&Field> {
        match self.latest(key)? {
            Annot::Field(field) => Some(field),
            _ => None,
        }
    }

    /// The selected fields, in the order of their keys.
    pub fn form_selection(&self) -> &BTreeSet<AnnotKey> {
        &self.form.selection
    }

    pub fn selected_fields(&self) -> Vec<(AnnotKey, Field)> {
        let keys = self.form.selection.iter();
        keys.filter_map(|&k| Some((k, self.design_field(k)?.clone())))
            .collect()
    }

    /// Every field of the document with its key (what the properties window works on).
    pub fn form_all(&self) -> Vec<(AnnotKey, Field)> {
        let fields = self.form_fields();
        fields.into_iter().map(|(k, f)| (k, f.clone())).collect()
    }

    pub fn form_select(&mut self, keys: impl IntoIterator<Item = AnnotKey>) {
        self.finish_form_nudge();
        self.form.selection = keys.into_iter().collect();
        self.form.primary = None;
    }

    /// Whether there is anything the Escape key would let go of.
    pub fn form_busy(&self) -> bool {
        self.form.gesture.is_some() || !self.form.selection.is_empty() || self.form.order_next > 0
    }

    /// The smallest field at a point (a thin one can still be hit).
    pub fn form_hit(&self, page: usize, x: f32, y: f32) -> Option<AnnotKey> {
        self.form_fields()
            .into_iter()
            .filter(|(_, f)| f.page == page && contains(&f.rect, x, y, 1.0))
            .min_by(|a, b| {
                area(&a.1.rect)
                    .partial_cmp(&area(&b.1.rect))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(key, _)| key)
    }

    /// The handle of the one selected field near a point, within `reach`.
    pub fn form_handle_at(
        &self,
        page: usize,
        x: f32,
        y: f32,
        reach: f32,
    ) -> Option<(AnnotKey, Grab)> {
        let [key] = self.form.selection.iter().copied().collect::<Vec<_>>()[..] else {
            return None;
        };
        let field = self.design_field(key)?;
        if field.page != page {
            return None;
        }
        handles_of(&field.rect)
            .into_iter()
            .find(|(_, (hx, hy))| (hx - x).abs() <= reach && (hy - y).abs() <= reach)
            .map(|(grab, _)| (key, grab))
    }

    /// The button went down with a tool that draws a new field.
    pub fn form_create_press(
        &mut self,
        kind: NewField,
        page: usize,
        x: f32,
        y: f32,
        size: PageSize,
    ) {
        self.finish_form_nudge();
        self.form.gesture = None;
        if self.phase != Phase::Ready {
            return;
        }
        self.form.gesture = Some(Gesture::Draw {
            kind,
            page,
            from: (x, y),
            now: (x, y),
            size: (size.width, size.height),
        });
    }

    /// The button went down in Edit Form mode: a handle, a field (selected, moved) or nothing (a
    /// rubber band). With `ctrl` a field is added to the selection or taken out of it.
    pub fn form_edit_press(
        &mut self,
        page: usize,
        x: f32,
        y: f32,
        size: PageSize,
        reach: f32,
        ctrl: bool,
    ) {
        self.finish_form_nudge();
        self.form.gesture = None;
        if self.phase != Phase::Ready {
            return;
        }
        let size = (size.width, size.height);
        if !ctrl && let Some((key, grab)) = self.form_handle_at(page, x, y, reach) {
            let Some(start) = self.design_field(key).cloned() else {
                return;
            };
            self.form.gesture = Some(Gesture::Resize {
                key,
                grab,
                from: (x, y),
                now: (x, y),
                size,
                start: Box::new(start),
            });
            return;
        }
        let Some(hit) = self.form_hit(page, x, y) else {
            if !ctrl {
                self.form.selection.clear();
            }
            self.form.gesture = Some(Gesture::Band {
                page,
                from: (x, y),
                now: (x, y),
                add: ctrl,
            });
            return;
        };
        if ctrl {
            if self.form.selection.remove(&hit) {
                self.form.primary = self.form.primary.filter(|&k| k != hit);
            } else {
                self.form.selection.insert(hit);
                self.form.primary = Some(hit);
            }
            return;
        }
        if !self.form.selection.contains(&hit) {
            self.form.selection = BTreeSet::from([hit]);
        }
        self.form.primary = Some(hit);
        let start: Vec<(AnnotKey, Field)> = self
            .selected_fields()
            .into_iter()
            .filter(|(_, f)| f.page == page)
            .collect();
        self.form.gesture = Some(Gesture::Move {
            page,
            from: (x, y),
            now: (x, y),
            size,
            start,
            pressed: hit,
        });
    }

    /// The pointer moved with the button down (over `page`; another page is ignored).
    pub fn form_drag(&mut self, page: usize, x: f32, y: f32) {
        match &mut self.form.gesture {
            Some(Gesture::Draw { page: p, now, .. } | Gesture::Band { page: p, now, .. })
                if *p == page =>
            {
                *now = (x, y);
            }
            Some(Gesture::Move { page: p, now, .. }) if *p == page => *now = (x, y),
            Some(Gesture::Resize { start, now, .. }) if start.page == page => *now = (x, y),
            _ => {}
        }
    }

    /// The field being moved by `start`, all of them kept on the page as one block.
    fn moved(start: &[(AnnotKey, Field)], from: Point, now: Point, size: Point) -> (f32, f32) {
        let block = start.iter().fold(None::<TextRect>, |all, (_, f)| {
            Some(all.map_or(f.rect, |a| TextRect {
                x0: a.x0.min(f.rect.x0),
                y0: a.y0.min(f.rect.y0),
                x1: a.x1.max(f.rect.x1),
                y1: a.y1.max(f.rect.y1),
            }))
        });
        let Some(block) = block else {
            return (0.0, 0.0);
        };
        let moved = drag_box(block, Grab::Move, now.0 - from.0, now.1 - from.1, size);
        (moved.x0 - block.x0, moved.y0 - block.y0)
    }

    /// The rectangle a resize leads to.
    fn resized(start: &Field, grab: Grab, from: Point, now: Point, size: Point) -> TextRect {
        drag_box(start.rect, grab, now.0 - from.0, now.1 - from.1, size)
    }

    /// What the overlay draws of the gesture.
    pub fn form_gesture(&self) -> Option<FormGesture> {
        match self.form.gesture.as_ref()? {
            Gesture::Draw {
                kind,
                page,
                from,
                now,
                size,
            } => {
                let r = corners(*from, *now);
                let small = r.x1 - r.x0 < CLICK && r.y1 - r.y0 < CLICK;
                let rect = if small {
                    usual_rect(*kind, *from, *size)
                } else {
                    r
                };
                Some(FormGesture {
                    page: *page,
                    rects: vec![rect],
                    band: false,
                })
            }
            Gesture::Band {
                page, from, now, ..
            } => Some(FormGesture {
                page: *page,
                rects: vec![corners(*from, *now)],
                band: true,
            }),
            Gesture::Move {
                page,
                from,
                now,
                size,
                start,
                ..
            } => {
                let (dx, dy) = Self::moved(start, *from, *now, *size);
                if dx.abs() < SLIP && dy.abs() < SLIP {
                    return None;
                }
                let rects = start.iter().map(|(_, f)| shifted(f.rect, dx, dy));
                Some(FormGesture {
                    page: *page,
                    rects: rects.collect(),
                    band: false,
                })
            }
            Gesture::Nudge {
                page, by, start, ..
            } => {
                let rects = start.iter().map(|(_, f)| shifted(f.rect, by.0, by.1));
                Some(FormGesture {
                    page: *page,
                    rects: rects.collect(),
                    band: false,
                })
            }
            Gesture::Resize {
                grab,
                from,
                now,
                size,
                start,
                ..
            } => Some(FormGesture {
                page: start.page,
                rects: vec![Self::resized(start, *grab, *from, *now, *size)],
                band: false,
            }),
        }
    }

    /// The button went up, or the press ended as a click: the gesture is made. `true`: a new field
    /// was asked for.
    pub fn form_release(&mut self) -> bool {
        let Some(gesture) = self.form.gesture.take() else {
            return false;
        };
        match gesture {
            Gesture::Draw {
                kind,
                page,
                from,
                now,
                size,
            } => {
                let r = corners(from, now);
                // A slip of the hand is a click: the usual size.
                let rect = if r.x1 - r.x0 < CLICK && r.y1 - r.y0 < CLICK {
                    usual_rect(kind, from, size)
                } else {
                    r
                };
                self.create_field(kind, page, rect)
            }
            Gesture::Band {
                page,
                from,
                now,
                add,
            } => {
                let band = corners(from, now);
                if band.x1 - band.x0 < SLIP && band.y1 - band.y0 < SLIP {
                    return false;
                }
                let inside: Vec<AnnotKey> = self
                    .form_fields()
                    .into_iter()
                    .filter(|(_, f)| {
                        let r = f.rect;
                        f.page == page
                            && r.x0 < band.x1
                            && r.x1 > band.x0
                            && r.y0 < band.y1
                            && r.y1 > band.y0
                    })
                    .map(|(key, _)| key)
                    .collect();
                if !add {
                    self.form.selection.clear();
                    self.form.primary = None;
                }
                self.form.selection.extend(inside);
                false
            }
            Gesture::Move {
                from,
                now,
                size,
                start,
                pressed,
                ..
            } => {
                let (dx, dy) = Self::moved(&start, from, now, size);
                if dx.abs() < SLIP && dy.abs() < SLIP {
                    // Only pressed: the field pressed is the selection.
                    if self.form.selection.len() > 1 {
                        self.form.selection = BTreeSet::from([pressed]);
                    }
                    return false;
                }
                self.move_fields(start, dx, dy);
                false
            }
            Gesture::Nudge { by, start, .. } => {
                // Moved there and back: nothing to do.
                if by.0.abs() >= SLIP || by.1.abs() >= SLIP {
                    self.move_fields(start, by.0, by.1);
                }
                false
            }
            Gesture::Resize {
                key,
                grab,
                from,
                now,
                size,
                start,
            } => {
                let rect = Self::resized(&start, grab, from, now, size);
                if rect != start.rect {
                    let mut field = *start;
                    field.rect = rect;
                    let change = self.design_change(key, field);
                    self.apply_form_changes(vec![change]);
                }
                false
            }
        }
    }

    /// The fields of `start` moved by `(dx, dy)`, as one step.
    fn move_fields(&mut self, start: Vec<(AnnotKey, Field)>, dx: f32, dy: f32) {
        let changes = start
            .into_iter()
            .map(|(key, mut field)| {
                field.rect = shifted(field.rect, dx, dy);
                self.design_change(key, field)
            })
            .collect();
        self.apply_form_changes(changes);
    }

    /// A press that is only a click: the field pressed alone stays selected when several were.
    pub fn form_click(&mut self) {
        self.form_release();
    }

    /// Escape, or a gesture that cannot go on: nothing is drawn or moved. `true`: there was one.
    pub fn cancel_form_gesture(&mut self) -> bool {
        let gesture = self.form.gesture.take();
        self.form.nudge_stopped |= matches!(gesture, Some(Gesture::Nudge { .. }));
        gesture.is_some()
    }

    /// A double click: the field there is the selection (the window opens for it).
    pub fn form_double(&mut self, page: usize, x: f32, y: f32) -> bool {
        self.finish_form_nudge();
        self.form.gesture = None;
        let Some(hit) = self.form_hit(page, x, y) else {
            return false;
        };
        if !self.form.selection.contains(&hit) {
            self.form.selection = BTreeSet::from([hit]);
        }
        self.form.primary = Some(hit);
        true
    }

    /// Lets the selection go.
    pub fn form_clear(&mut self) {
        self.finish_form_nudge();
        self.form.selection.clear();
        self.form.primary = None;
        self.form.gesture = None;
        self.form.order_next = 0;
    }

    /// A change of a field's place or size: it names a font when the field draws text, so that
    /// the picture can be drawn again, also for an empty value.
    fn design_change(&self, key: AnnotKey, mut field: Field) -> Change {
        if field.draws_text() && field.font.is_empty() {
            field.font = self.form_font(&field.design.font);
        }
        Change {
            key: Some(key),
            after: Some(Annot::Field(field)),
        }
    }

    /// Sends changes of fields made by the user as one step of the history.
    pub fn apply_form_changes(&mut self, changes: Vec<Change>) {
        if self.phase != Phase::Ready || changes.is_empty() {
            return;
        }
        self.finish_typing();
        self.change_group(changes);
    }

    /// Deletes the selected fields as one step. `true`: something was asked for.
    pub fn delete_form_selection(&mut self) -> bool {
        self.finish_form_nudge();
        if self.phase != Phase::Ready {
            return false;
        }
        let changes: Vec<Change> = self
            .form
            .selection
            .iter()
            .filter(|&&key| self.design_field(key).is_some())
            .map(|&key| Change {
                key: Some(key),
                after: None,
            })
            .collect();
        let any = !changes.is_empty();
        self.apply_form_changes(changes);
        any
    }
}

mod arrange;
mod copies;
mod new_field;
mod nudge;
mod tab_order;
pub use arrange::Arrange;
pub use copies::FieldClip;
#[cfg(test)]
#[path = "form_design_tests.rs"]
mod tests;
