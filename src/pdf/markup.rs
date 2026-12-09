//! What marked text and notes look like in the file (#13): their appearance streams and the
//! geometry written with them. Pure: it only builds `lopdf` objects.
//!
//! Marked text is drawn in the user space of the page (the stream has no `/Matrix`), so a turned
//! page needs nothing special: every point is a corner of the view converted with
//! [`PageGeometry::to_user`]. A note has NoRotate: the reader draws it upright, hanging from the top
//! left corner of `/Rect`, so its stream is drawn upright in a box of its own size.
use std::fmt::Write as _;

use lopdf::{Document, Object, ObjectId, dictionary};

use crate::pdf::annot::{Markup, MarkupKind, PageGeometry, StickyNote, UserRect};
use crate::pdf::appearance::{colour, compressed, number};
use crate::pdf::text::TextRect;

/// Width of an underline or strikeout line, relative to the height of the marked line (as
/// PDF-XChange Editor writes it).
const LINE_WIDTH: f32 = 1.0 / 16.0;
/// How high above the bottom of the marked line an underline runs, relative to its height.
const UNDERLINE_AT: f32 = 0.14;
/// The same for a strikeout.
const STRIKEOUT_AT: f32 = 0.43;
/// Size of the icon of a note, in points; the reader shows it upright.
#[allow(dead_code)] // for the Sticky Note tool (#13 step 6)
pub const NOTE_SIZE: (f32, f32) = (20.0, 18.0);
/// Annotation flags of a note: Print, NoZoom, NoRotate.
pub const NOTE_FLAGS: i64 = 4 | 8 | 16;

/// The corners of a marked line in user space, in the order readers use: top left, top right,
/// bottom left, bottom right, as the page is seen.
fn corners(geometry: PageGeometry, quad: TextRect) -> [(f32, f32); 4] {
    [
        geometry.to_user(quad.x0, quad.y0),
        geometry.to_user(quad.x1, quad.y0),
        geometry.to_user(quad.x0, quad.y1),
        geometry.to_user(quad.x1, quad.y1),
    ]
}

/// `/QuadPoints` of marked text.
pub fn quad_points(geometry: PageGeometry, quads: &[TextRect]) -> Vec<Object> {
    quads
        .iter()
        .flat_map(|&q| corners(geometry, q))
        .flat_map(|(x, y)| [Object::from(x), Object::from(y)])
        .collect()
}

/// `/Rect` of marked text: the bounds of all its lines.
pub fn markup_rect(geometry: PageGeometry, quads: &[TextRect]) -> UserRect {
    let points = quads.iter().flat_map(|&q| corners(geometry, q));
    let mut rect = UserRect {
        x0: f32::MAX,
        y0: f32::MAX,
        x1: f32::MIN,
        y1: f32::MIN,
    };
    for (x, y) in points {
        rect.x0 = rect.x0.min(x);
        rect.y0 = rect.y0.min(y);
        rect.x1 = rect.x1.max(x);
        rect.y1 = rect.y1.max(y);
    }
    rect
}

/// Adds the appearance stream of marked text to `doc`. `rect` is its [`markup_rect`].
pub fn markup_appearance(
    doc: &mut Document,
    markup: &Markup,
    geometry: PageGeometry,
    rect: UserRect,
) -> ObjectId {
    let point = |(x, y): (f32, f32)| format!("{} {}", number(x), number(y));
    let mut content = String::from("q\n");
    let mut resources = lopdf::Dictionary::new();
    match markup.kind {
        MarkupKind::Highlight => {
            // Multiplied with the page: the text under it stays dark.
            let _ = writeln!(content, "/GS0 gs\n{} rg", colour(markup.color));
            for &quad in &markup.quads {
                let [tl, tr, bl, br] = corners(geometry, quad);
                let _ = writeln!(
                    content,
                    "{} m {} l {} l {} l h f",
                    point(tl),
                    point(tr),
                    point(br),
                    point(bl)
                );
            }
            resources.set(
                "ExtGState",
                dictionary! { "GS0" => dictionary! { "BM" => "Multiply" } },
            );
        }
        MarkupKind::Underline | MarkupKind::StrikeOut => {
            let at = match markup.kind {
                MarkupKind::Underline => UNDERLINE_AT,
                _ => STRIKEOUT_AT,
            };
            let _ = writeln!(content, "{} RG", colour(markup.color));
            for quad in &markup.quads {
                let height = quad.y1 - quad.y0;
                let y = quad.y1 - at * height;
                let _ = writeln!(
                    content,
                    "{} w {} m {} l S",
                    number(height * LINE_WIDTH),
                    point(geometry.to_user(quad.x0, y)),
                    point(geometry.to_user(quad.x1, y)),
                );
            }
        }
    }
    content.push_str("Q\n");
    let bbox: Vec<Object> = [rect.x0, rect.y0, rect.x1, rect.y1]
        .map(Object::from)
        .to_vec();
    let mut dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Form",
        "BBox" => bbox,
        "Resources" => resources,
    };
    if markup.kind == MarkupKind::Highlight {
        dict.set("Group", dictionary! { "S" => "Transparency" });
    }
    doc.add_object(compressed(dict, content.into_bytes()))
}

/// `/Rect` of a note shown at `rect` (view coordinates): with NoRotate its top left corner is the
/// top left corner of the icon as it is seen, and its size is that of the icon.
pub fn note_rect(geometry: PageGeometry, rect: TextRect) -> UserRect {
    let (x, y) = geometry.to_user(rect.x0, rect.y0);
    let (width, height) = (rect.x1 - rect.x0, rect.y1 - rect.y0);
    UserRect::new(x, y - height, x + width, y)
}

/// Adds the appearance stream of a note to `doc`: a speech bubble with three lines of text.
pub fn note_appearance(doc: &mut Document, note: &StickyNote) -> ObjectId {
    let (width, height) = (note.rect.x1 - note.rect.x0, note.rect.y1 - note.rect.y0);
    // The icon is drawn in a 20 x 18 box and scaled to the size of the note.
    let content = format!(
        "q\n{} 0 0 {} 0 0 cm\n\
         {} rg 0.25 0.25 0.25 RG 0.8 w 1 j\n\
         1.5 16.5 m 18.5 16.5 l 18.5 5.5 l 9 5.5 l 4.5 1.5 l 5.5 5.5 l 1.5 5.5 l h B\n\
         0.6 w 4.5 13.5 m 15.5 13.5 l 4.5 11 m 15.5 11 l 4.5 8.5 m 12 8.5 l S\nQ\n",
        number(width / 20.0),
        number(height / 18.0),
        colour(note.color),
    );
    doc.add_object(compressed(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), width.into(), height.into()],
            "Resources" => lopdf::Dictionary::new(),
        },
        content.into_bytes(),
    ))
}
