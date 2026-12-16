//! The annotations the program writes (#12): their data, the geometry of a page and the line breaks
//! of a text. Pure: no PDF library.
//!
//! Two coordinate spaces meet here. The viewer works in **view** coordinates: points with the origin
//! at the top left of the page as it is shown (after `/Rotate`), y down ([`TextRect`]). A PDF file
//! uses **user space**: y up, before the rotation, with the visible part given by the page boxes
//! ([`UserRect`]). [`PageGeometry`] converts between them.
use super::attach::Attachment;
use super::callout::Callout;
use super::stamp::{Stamp, StampLook};
use crate::pdf::shape::{Geometry, Shape};
use crate::pdf::text::{TextLine, TextRect};

/// Space between the edge of a text box (inside its border) and the text, in points.
pub const PADDING: f32 = 2.0;

/// A rectangle in the user space of a page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UserRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl UserRect {
    /// From the four numbers of a PDF rectangle: any two opposite corners.
    pub fn new(a: f32, b: f32, c: f32, d: f32) -> Self {
        Self {
            x0: a.min(c),
            y0: b.min(d),
            x1: a.max(c),
            y1: b.max(d),
        }
    }

    pub fn width(&self) -> f32 {
        self.x1 - self.x0
    }

    pub fn height(&self) -> f32 {
        self.y1 - self.y0
    }
}

/// `/Rotate` of a page: how far it is turned clockwise for showing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rotation {
    #[default]
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

impl Rotation {
    /// Anything that is not a multiple of 90 counts as no rotation.
    pub fn from_degrees(degrees: i64) -> Self {
        match degrees.rem_euclid(360) {
            90 => Self::Quarter,
            180 => Self::Half,
            270 => Self::ThreeQuarters,
            _ => Self::None,
        }
    }

    /// `/Rotate` as a number.
    pub fn degrees(self) -> i64 {
        match self {
            Self::None => 0,
            Self::Quarter => 90,
            Self::Half => 180,
            Self::ThreeQuarters => 270,
        }
    }

    /// Turned further by `degrees` (a multiple of 90) clockwise.
    pub fn plus(self, degrees: u16) -> Self {
        Self::from_degrees(self.degrees() + i64::from(degrees))
    }

    /// The `/Matrix` of an appearance stream that keeps its content upright on a page turned this
    /// way: the content is turned the other way round in user space. The translation is left to the
    /// reader, which fits the turned bounding box into the annotation rectangle.
    pub fn matrix(self) -> [i64; 6] {
        match self {
            Self::None => [1, 0, 0, 1, 0, 0],
            Self::Quarter => [0, 1, -1, 0, 0, 0],
            Self::Half => [-1, 0, 0, -1, 0, 0],
            Self::ThreeQuarters => [0, -1, 1, 0, 0, 0],
        }
    }
}

/// The visible part of a page and its rotation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageGeometry {
    pub visible: UserRect,
    pub rotate: Rotation,
}

impl PageGeometry {
    /// The visible part is the crop box cut to the media box; a crop box outside of it is ignored.
    pub fn new(media: UserRect, crop: Option<UserRect>, rotate: Rotation) -> Self {
        let visible = crop
            .map(|c| UserRect {
                x0: c.x0.max(media.x0),
                y0: c.y0.max(media.y0),
                x1: c.x1.min(media.x1),
                y1: c.y1.min(media.y1),
            })
            .filter(|c| c.width() > 0.0 && c.height() > 0.0)
            .unwrap_or(media);
        Self { visible, rotate }
    }

    /// Width and height of the page as it is shown.
    pub fn view_size(&self) -> (f32, f32) {
        let (w, h) = (self.visible.width(), self.visible.height());
        match self.rotate {
            Rotation::None | Rotation::Half => (w, h),
            Rotation::Quarter | Rotation::ThreeQuarters => (h, w),
        }
    }

    /// A point of user space in view coordinates.
    pub fn to_view(self, x: f32, y: f32) -> (f32, f32) {
        let b = self.visible;
        match self.rotate {
            Rotation::None => (x - b.x0, b.y1 - y),
            Rotation::Quarter => (y - b.y0, x - b.x0),
            Rotation::Half => (b.x1 - x, y - b.y0),
            Rotation::ThreeQuarters => (b.y1 - y, b.x1 - x),
        }
    }

    /// The opposite of [`to_view`](Self::to_view).
    pub fn to_user(self, x: f32, y: f32) -> (f32, f32) {
        let b = self.visible;
        match self.rotate {
            Rotation::None => (b.x0 + x, b.y1 - y),
            Rotation::Quarter => (b.x0 + y, b.y0 + x),
            Rotation::Half => (b.x1 - x, b.y0 + y),
            Rotation::ThreeQuarters => (b.x1 - y, b.y1 - x),
        }
    }

    pub fn rect_to_view(&self, r: UserRect) -> TextRect {
        let (ax, ay) = self.to_view(r.x0, r.y0);
        let (bx, by) = self.to_view(r.x1, r.y1);
        TextRect {
            x0: ax.min(bx),
            y0: ay.min(by),
            x1: ax.max(bx),
            y1: ay.max(by),
        }
    }

    pub fn rect_to_user(&self, r: TextRect) -> UserRect {
        let (ax, ay) = self.to_user(r.x0, r.y0);
        let (bx, by) = self.to_user(r.x1, r.y1);
        UserRect::new(ax, ay, bx, by)
    }
}

/// A border around a text box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Border {
    pub width: f32,
    pub color: [u8; 3],
}

/// An annotation of a page, as the program understands it (the comments of #13). It holds what the
/// user can change; who made it and when is not part of the value.
#[derive(Clone, Debug, PartialEq)]
pub enum Annot {
    Text(FreeText),
    Markup(Markup),
    Note(StickyNote),
    /// A rectangle, oval, line or arrow (#97).
    Shape(Shape),
    /// A picture or a framed text (#99).
    Stamp(Stamp),
    /// A file attached to a page (#100).
    Attachment(Attachment),
    Other(Other),
    /// A widget of a form field (#15). Not a comment: the Comments pane does not list it.
    Field(Field),
    /// A link (#96). Not a comment either.
    Link(LinkAnnot),
}

/// A link on a page: its area (view coordinates) and where it leads.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkAnnot {
    pub page: usize,
    pub rect: TextRect,
    pub target: LinkDest,
}

/// Where a link leads, as the session keeps it.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkDest {
    /// A page of the document (its slot in the session) and the view on it, as the file has it.
    Page {
        slot: usize,
        view: crate::pdf::edit::outline::DestView,
    },
    /// A new target: a place of the page as shown (`y` in view points), settled by the session
    /// into `Page` (`/XYZ`, zoom inherited).
    At { slot: usize, y: f32 },
    /// A web or mail address (`/URI`).
    Uri(String),
    /// Another PDF file (`/GoToR`), as written: relative to the folder of the document.
    File(String),
    /// An action this program does not change (JavaScript, launch, named …): kept as it is.
    Kept,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkupKind {
    Highlight,
    Underline,
    StrikeOut,
}

/// Marked text.
#[derive(Clone, Debug, PartialEq)]
pub struct Markup {
    pub page: usize,
    pub kind: MarkupKind,
    /// One per line of marked text, in view coordinates, with the way its text runs.
    pub quads: Vec<TextLine>,
    pub color: [u8; 3],
    pub comment: String,
}

/// A note shown as a small icon (`/Text`). A reply to another annotation is one too.
#[derive(Clone, Debug, PartialEq)]
pub struct StickyNote {
    pub page: usize,
    pub rect: TextRect,
    pub color: [u8; 3],
    pub comment: String,
    /// The review state a reply sets (`/State` of the `Review` model, e.g. "Accepted"); empty for
    /// a note and a plain reply.
    pub state: String,
    /// The annotation a **new** note replies to (#69). Only read when the note is added: of one
    /// that exists, the session knows its parent (`Meta::parent`).
    pub parent: Option<u64>,
}

/// The review states of a reply (`/StateModel /Review`).
pub const REVIEW_STATES: [&str; 4] = ["Accepted", "Rejected", "Cancelled", "Completed"];

/// A comment of a kind the program does not draw: ink, stamps, polygons ...
#[derive(Clone, Debug, PartialEq)]
pub struct Other {
    pub page: usize,
    pub rect: TextRect,
    /// `/Subtype`, e.g. "Ink".
    pub subtype: String,
    pub comment: String,
}

/// One choice of a combo box or list box.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// What `/V` holds.
    pub export: String,
    /// What is shown.
    pub label: String,
}

/// What a form field is and how it behaves (#15).
#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    Text {
        multiline: bool,
        password: bool,
        /// Comb: one character per cell of `/MaxLen` equal cells.
        comb: bool,
        max_len: Option<usize>,
    },
    /// `on` is the name of its on-state in `/AP /N`.
    Check { on: String },
    /// `clear`: the checked button can be turned off (no *NoToggleToOff*).
    Radio { on: String, clear: bool },
    Combo {
        choices: Vec<Choice>,
        editable: bool,
    },
    /// `multi`: several choices can be selected (`Field::selected`).
    List { choices: Vec<Choice>, multi: bool },
}

/// A widget of a form field. Widgets of one field share `name`, `group` and their value.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// 0-based.
    pub page: usize,
    /// In view coordinates.
    pub rect: TextRect,
    /// The fully qualified name, e.g. `form.address.street`.
    pub name: String,
    /// The field it belongs to: widgets that share it are one field.
    pub group: u64,
    pub kind: FieldKind,
    /// Text of a text field, export value of a choice; unused for buttons.
    pub value: String,
    /// List box that allows several choices (#75): the indexes of the selected choices, sorted;
    /// empty for every other field.
    pub selected: Vec<usize>,
    /// Check box and radio button: this widget is on.
    pub checked: bool,
    /// PostScript name of the font the value is drawn with when it is written. Not part of
    /// what the file says, so only a new value sets it.
    pub font: String,
}

impl Field {
    /// The text a combo box shows for its value (its label), or the value itself.
    pub fn shown_text(&self) -> &str {
        match &self.kind {
            FieldKind::Combo { choices, .. } | FieldKind::List { choices, .. } => choices
                .iter()
                .find(|c| c.export == self.value)
                .map_or(self.value.as_str(), |c| c.label.as_str()),
            _ => &self.value,
        }
    }

    /// A text or choice field: its value is drawn with a font of ours.
    pub fn draws_text(&self) -> bool {
        !matches!(self.kind, FieldKind::Check { .. } | FieldKind::Radio { .. })
    }

    /// Whether `other` is the same widget with at most another value.
    pub fn same_widget(&self, other: &Field) -> bool {
        self.page == other.page
            && self.rect == other.rect
            && self.name == other.name
            && self.group == other.group
            && self.kind == other.kind
    }
}

impl Annot {
    /// 0-based.
    pub fn page(&self) -> usize {
        match self {
            Self::Text(text) => text.page,
            Self::Markup(markup) => markup.page,
            Self::Note(note) => note.page,
            Self::Shape(shape) => shape.page,
            Self::Stamp(stamp) => stamp.page,
            Self::Attachment(file) => file.page,
            Self::Other(other) => other.page,
            Self::Field(field) => field.page,
            Self::Link(link) => link.page,
        }
    }

    /// Moves the annotation to another page (0-based).
    pub fn set_page(&mut self, page: usize) {
        match self {
            Self::Text(text) => text.page = page,
            Self::Markup(markup) => markup.page = page,
            Self::Note(note) => note.page = page,
            Self::Shape(shape) => shape.page = page,
            Self::Stamp(stamp) => stamp.page = page,
            Self::Attachment(file) => file.page = page,
            Self::Other(other) => other.page = page,
            Self::Field(field) => field.page = page,
            Self::Link(link) => link.page = page,
        }
    }

    /// Moves everything it has on its page by `(dx, dy)` view points. A field stays: its place is
    /// never written, it is read from the file.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        let rect = |r: &mut TextRect| {
            r.x0 += dx;
            r.x1 += dx;
            r.y0 += dy;
            r.y1 += dy;
        };
        let point = |p: &mut (f32, f32)| {
            p.0 += dx;
            p.1 += dy;
        };
        match self {
            Self::Text(text) => {
                rect(&mut text.rect);
                if let Some(callout) = &mut text.callout {
                    point(&mut callout.end);
                    point(&mut callout.knee);
                }
            }
            Self::Attachment(file) => rect(&mut file.rect),
            Self::Note(note) => rect(&mut note.rect),
            Self::Markup(markup) => markup.quads.iter_mut().for_each(|q| rect(&mut q.rect)),
            Self::Shape(shape) => match &mut shape.geometry {
                Geometry::Rectangle(r) | Geometry::Oval(r) => rect(r),
                Geometry::Line { from, to, .. } => {
                    point(from);
                    point(to);
                }
                Geometry::Ink(strokes) => strokes.iter_mut().flatten().for_each(point),
            },
            Self::Stamp(stamp) => rect(&mut stamp.rect),
            Self::Other(other) => rect(&mut other.rect),
            Self::Link(link) => rect(&mut link.rect),
            Self::Field(_) => {}
        }
    }

    /// The comment: for a text box its visible text.
    pub fn comment(&self) -> &str {
        match self {
            Self::Text(text) => &text.text,
            Self::Markup(markup) => &markup.comment,
            Self::Note(note) => &note.comment,
            Self::Shape(shape) => &shape.comment,
            Self::Stamp(stamp) => &stamp.comment,
            Self::Attachment(file) => &file.comment,
            Self::Other(other) => &other.comment,
            Self::Field(_) | Self::Link(_) => "",
        }
    }

    /// Replaces the comment (for a text box its text); fields and links have none.
    pub fn set_comment(&mut self, comment: String) {
        match self {
            Self::Text(text) => text.text = comment,
            Self::Markup(markup) => markup.comment = comment,
            Self::Note(note) => note.comment = comment,
            Self::Shape(shape) => shape.comment = comment,
            Self::Stamp(stamp) => stamp.comment = comment,
            Self::Attachment(file) => file.comment = comment,
            Self::Other(other) => other.comment = comment,
            Self::Field(_) | Self::Link(_) => {}
        }
    }

    /// Whether both look the same on the page: they differ in the comment at most. A text box shows
    /// its comment, so for it this is equality.
    pub fn same_look(&self, other: &Annot) -> bool {
        let without = |annot: &Annot| {
            let mut annot = annot.clone();
            match &mut annot {
                Self::Text(_) => {}
                Self::Markup(markup) => markup.comment.clear(),
                Self::Note(note) => note.comment.clear(),
                Self::Shape(shape) => shape.comment.clear(),
                Self::Stamp(stamp) => stamp.comment.clear(),
                Self::Attachment(file) => file.comment.clear(),
                Self::Other(other) => other.comment.clear(),
                Self::Field(_) | Self::Link(_) => {}
            }
            annot
        };
        without(self) == without(other)
    }

    /// Where it is on its page (view coordinates): the union of the lines of marked text.
    pub fn bounds(&self) -> TextRect {
        match self {
            Self::Text(text) => match text.callout {
                Some(callout) => callout.bounds(text.rect),
                None => text.rect,
            },
            Self::Attachment(file) => file.rect,
            Self::Note(note) => note.rect,
            Self::Shape(shape) => shape.bounds(),
            Self::Stamp(stamp) => stamp.rect,
            Self::Other(other) => other.rect,
            Self::Field(field) => field.rect,
            Self::Link(link) => link.rect,
            Self::Markup(markup) => {
                let mut quads = markup.quads.iter();
                let first = quads.next().map(|q| q.rect).unwrap_or_default();
                quads.map(|q| q.rect).fold(first, |a, q| TextRect {
                    x0: a.x0.min(q.x0),
                    y0: a.y0.min(q.y0),
                    x1: a.x1.max(q.x1),
                    y1: a.y1.max(q.y1),
                })
            }
        }
    }

    /// Its colour; `None` for the kinds we do not draw.
    pub fn color(&self) -> Option<[u8; 3]> {
        match self {
            Self::Text(text) => Some(text.color),
            Self::Markup(markup) => Some(markup.color),
            Self::Note(note) => Some(note.color),
            Self::Shape(shape) => Some(shape.style.color),
            Self::Stamp(Stamp {
                look: StampLook::Text { color, .. },
                ..
            }) => Some(*color),
            Self::Stamp(_) => None,
            Self::Attachment(file) => Some(file.color),
            Self::Other(_) | Self::Field(_) | Self::Link(_) => None,
        }
    }

    /// The font its value is drawn with: a text box or a field that shows text.
    pub fn font(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(&text.font),
            Self::Stamp(Stamp {
                look: StampLook::Text { font, .. },
                ..
            }) => Some(font),
            Self::Field(field) if field.draws_text() => Some(&field.font),
            _ => None,
        }
    }

    pub fn font_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::Text(text) => Some(&mut text.font),
            Self::Stamp(Stamp {
                look: StampLook::Text { font, .. },
                ..
            }) => Some(font),
            Self::Field(field) if field.draws_text() => Some(&mut field.font),
            _ => None,
        }
    }

    /// The text box, if it is one.
    pub fn as_text(&self) -> Option<&FreeText> {
        match self {
            Self::Text(text) => Some(text),
            Self::Markup(_)
            | Self::Note(_)
            | Self::Shape(_)
            | Self::Stamp(_)
            | Self::Attachment(_)
            | Self::Other(_)
            | Self::Field(_)
            | Self::Link(_) => None,
        }
    }

    /// Whether it is a comment (the Comments pane lists it, the Hand tool picks it): not a form
    /// field, not a link.
    pub fn is_comment(&self) -> bool {
        !matches!(self, Self::Field(_) | Self::Link(_))
    }
}

impl From<FreeText> for Annot {
    fn from(text: FreeText) -> Self {
        Self::Text(text)
    }
}

/// What may be done with an annotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Everything: it is drawn by us when it changes.
    Full,
    /// Its comment can be changed and it can be deleted, but we do not draw it.
    Comment,
    /// It can only be deleted: a text box with something we cannot draw (its comment is the drawn
    /// text), or locked contents.
    Delete,
    /// It is only shown: read-only or locked.
    View,
}

/// A text written on a page (a FreeText annotation).
#[derive(Clone, Debug, PartialEq)]
pub struct FreeText {
    /// 0-based.
    pub page: usize,
    /// In view coordinates.
    pub rect: TextRect,
    /// Lines are separated by `\n`.
    pub text: String,
    /// PostScript name of the font.
    pub font: String,
    /// In points.
    pub size: f32,
    pub color: [u8; 3],
    pub fill: Option<[u8; 3]>,
    pub border: Option<Border>,
    /// The leader line of a callout (#100); `rect` is the box alone.
    pub callout: Option<Callout>,
}

impl FreeText {
    /// Distance from the edge of the box to the text.
    pub fn inset(&self) -> f32 {
        PADDING + self.border.map_or(0.0, |b| b.width.max(0.0))
    }

    /// The width a line of text may take.
    pub fn text_width(&self) -> f32 {
        (self.rect.x1 - self.rect.x0 - 2.0 * self.inset()).max(0.0)
    }

    /// The box made tall enough for `lines` lines (it grows downwards and never shrinks).
    pub fn grown_to(&self, lines: usize, line_height: f32) -> TextRect {
        let needed = lines.max(1) as f32 * line_height + 2.0 * self.inset();
        TextRect {
            y1: self.rect.y1.max(self.rect.y0 + needed),
            ..self.rect
        }
    }
}

/// One line of a laid out text: the bytes `start..end` of the source. The line break and the spaces
/// where a line was wrapped belong to no line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    pub start: usize,
    pub end: usize,
}

/// Rounding in the sums of widths must not wrap a line that fits exactly.
const TOLERANCE: f32 = 0.01;

/// Breaks `text` into lines at most `max_width` wide: at `\n`, then between words, and inside a word
/// only when the word alone is too wide (every line takes at least one character). `width_of` gives
/// the advance of a character in the unit of `max_width`.
pub fn layout(text: &str, max_width: f32, width_of: impl Fn(char) -> f32) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut offset = 0;
    for paragraph in text.split('\n') {
        let next = offset + paragraph.len() + 1;
        let paragraph = paragraph.strip_suffix('\r').unwrap_or(paragraph);
        wrap(paragraph, offset, max_width, &width_of, &mut lines);
        offset = next;
    }
    lines
}

fn wrap(
    text: &str,
    offset: usize,
    max_width: f32,
    width_of: &impl Fn(char) -> f32,
    lines: &mut Vec<Line>,
) {
    let mut push = |start: usize, end: usize| {
        lines.push(Line {
            start: offset + start,
            end: offset + end,
        });
    };
    let mut start = 0;
    // Width of `text[start..i]`.
    let mut width = 0.0;
    // Where the current run of spaces began.
    let mut spaces: Option<usize> = None;
    // The last place to wrap at: end of the line, start of the next one.
    let mut word_break: Option<(usize, usize)> = None;
    for (i, c) in text.char_indices() {
        let w = width_of(c);
        if c == ' ' || c == '\t' {
            // Spaces never wrap by themselves: they may hang over the edge.
            spaces.get_or_insert(i);
            width += w;
            continue;
        }
        if let Some(from) = spaces.take()
            && from > start
        {
            word_break = Some((from, i));
        }
        if width + w > max_width + TOLERANCE && i > start {
            if let Some((end, next)) = word_break.take() {
                push(start, end);
                start = next;
                width = text[start..i].chars().map(width_of).sum();
            }
            if width + w > max_width + TOLERANCE && i > start {
                push(start, i);
                start = i;
                width = 0.0;
            }
        }
        width += w;
    }
    push(start, text.len());
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROTATIONS: [Rotation; 4] = [
        Rotation::None,
        Rotation::Quarter,
        Rotation::Half,
        Rotation::ThreeQuarters,
    ];

    fn geometry(rotate: Rotation) -> PageGeometry {
        PageGeometry::new(
            UserRect::new(0.0, 0.0, 300.0, 200.0),
            Some(UserRect::new(20.0, 10.0, 220.0, 110.0)),
            rotate,
        )
    }

    #[test]
    fn the_corners_of_the_visible_box_follow_the_rotation() {
        // The corner of user space (left, bottom) that is shown at the top left.
        let top_left = [(20.0, 110.0), (20.0, 10.0), (220.0, 10.0), (220.0, 110.0)];
        for (rotate, (x, y)) in ROTATIONS.into_iter().zip(top_left) {
            assert_eq!(geometry(rotate).to_view(x, y), (0.0, 0.0), "{rotate:?}");
        }
        assert_eq!(geometry(Rotation::None).view_size(), (200.0, 100.0));
        assert_eq!(geometry(Rotation::Quarter).view_size(), (100.0, 200.0));
    }

    #[test]
    fn view_and_user_coordinates_are_opposites() {
        let view = TextRect {
            x0: 5.0,
            y0: 7.0,
            x1: 65.0,
            y1: 27.0,
        };
        for rotate in ROTATIONS {
            let g = geometry(rotate);
            assert_eq!(g.rect_to_view(g.rect_to_user(view)), view, "{rotate:?}");
        }
    }

    /// The reader maps the bounding box through `/Matrix` and fits the result into `/Rect`: its
    /// top left (as shown) must land on the top left of the box in view coordinates.
    #[test]
    fn the_appearance_matrix_keeps_the_content_upright() {
        let view = TextRect {
            x0: 5.0,
            y0: 7.0,
            x1: 65.0,
            y1: 27.0,
        };
        let (w, h) = (view.x1 - view.x0, view.y1 - view.y0);
        for rotate in ROTATIONS {
            let g = geometry(rotate);
            let rect = g.rect_to_user(view);
            let [a, b, c, d, ..] = rotate.matrix().map(|v| v as f32);
            let turn = |x: f32, y: f32| (a * x + c * y, b * x + d * y);
            let corners = [turn(0.0, 0.0), turn(w, 0.0), turn(0.0, h), turn(w, h)];
            let min_x = corners.iter().map(|p| p.0).fold(f32::MAX, f32::min);
            let min_y = corners.iter().map(|p| p.1).fold(f32::MAX, f32::min);
            let max_x = corners.iter().map(|p| p.0).fold(f32::MIN, f32::max);
            let max_y = corners.iter().map(|p| p.1).fold(f32::MIN, f32::max);
            assert_eq!(
                (max_x - min_x, max_y - min_y),
                (rect.width(), rect.height()),
                "{rotate:?}"
            );
            let place = |x: f32, y: f32| {
                let (tx, ty) = turn(x, y);
                g.to_view(rect.x0 + tx - min_x, rect.y0 + ty - min_y)
            };
            // Form space is y up: (0, h) is the top left of the content.
            assert_eq!(place(0.0, h), (view.x0, view.y0), "{rotate:?}");
            assert_eq!(place(w, 0.0), (view.x1, view.y1), "{rotate:?}");
        }
    }

    #[test]
    fn a_crop_box_outside_the_page_is_ignored() {
        let media = UserRect::new(0.0, 0.0, 100.0, 100.0);
        let outside = Some(UserRect::new(200.0, 200.0, 300.0, 300.0));
        assert_eq!(
            PageGeometry::new(media, outside, Rotation::None).visible,
            media
        );
        assert_eq!(Rotation::from_degrees(-90), Rotation::ThreeQuarters);
        assert_eq!(Rotation::from_degrees(450), Rotation::Quarter);
        assert_eq!(Rotation::from_degrees(45), Rotation::None);
    }

    /// Every character is 1 wide.
    fn lines(text: &str, width: f32) -> Vec<&str> {
        layout(text, width, |_| 1.0)
            .into_iter()
            .map(|l| &text[l.start..l.end])
            .collect()
    }

    #[test]
    fn text_wraps_between_words() {
        assert_eq!(lines("one two three", 7.0), ["one two", "three"]);
        assert_eq!(lines("one   two", 3.0), ["one", "two"]);
        assert_eq!(lines("ab cd ef", 5.0), ["ab cd", "ef"]);
    }

    #[test]
    fn explicit_breaks_and_empty_lines_stay() {
        assert_eq!(lines("a\r\n\nb\n", 10.0), ["a", "", "b", ""]);
        assert_eq!(lines("", 10.0), [""]);
        assert_eq!(lines("  indented", 20.0), ["  indented"]);
    }

    #[test]
    fn a_word_wider_than_the_box_is_cut() {
        assert_eq!(lines("abcdefg", 3.0), ["abc", "def", "g"]);
        assert_eq!(lines("x abcdefg", 3.0), ["x", "abc", "def", "g"]);
        // Even a box narrower than a character makes progress.
        assert_eq!(lines("ab", 0.5), ["a", "b"]);
        // Multi-byte characters are never split.
        assert_eq!(lines("žťčď", 2.0), ["žť", "čď"]);
    }

    #[test]
    fn the_box_grows_downwards_only() {
        let note = FreeText {
            page: 0,
            rect: TextRect {
                x0: 10.0,
                y0: 10.0,
                x1: 114.0,
                y1: 30.0,
            },
            text: String::new(),
            font: String::new(),
            size: 12.0,
            color: [0; 3],
            fill: None,
            border: Some(Border {
                width: 1.0,
                color: [0; 3],
            }),
            callout: None,
        };
        assert_eq!(note.text_width(), 98.0);
        assert_eq!(note.grown_to(1, 14.0).y1, 30.0);
        assert_eq!(note.grown_to(3, 14.0).y1, 58.0);
    }
}
