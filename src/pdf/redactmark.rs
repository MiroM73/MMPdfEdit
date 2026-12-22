//! A mark for redaction (#108): a `/Redact` annotation says which areas of a page are to be
//! removed. It removes nothing itself. Its data, its geometry on the page, what it looks like in
//! the file, and the areas that mark text. Pure: `lopdf` objects in and out.

use std::fmt::Write as _;

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use crate::pdf::annot::{PageGeometry, UserRect};
use crate::pdf::appearance::{colour, compressed, number};
use crate::pdf::markup;
use crate::pdf::shape::{Geometry, Grab, Point, Shape, ShapeStyle, drag_box};
use crate::pdf::text::{PageText, TextLine, TextRect};

/// The outline of a mark, and the colour laid over the page (multiplied, the text stays dark).
pub const OUTLINE: [u8; 3] = [215, 25, 25];
pub const FILL: [u8; 3] = [255, 214, 214];
const LINE_WIDTH: f32 = 1.0;

/// How much of the height of a line its mark leaves out above and below. A glyph goes when its
/// cell meets the area, so a band is enough for the line.
const BAND: f32 = 0.1;
/// The most that is left out to stay clear of text that is not marked: the cells of lines that
/// follow closely reach into each other.
const MOST: f32 = 0.35;
/// How much higher and lower than the engine says the cells next to a line may be for the core,
/// relative to their height (they know the ascent of a font from different sources).
const DOUBT: f32 = 0.25;
/// Left out at both ends of a line (points), so that a rounding does not reach the next glyph.
const ENDS: f32 = 0.05;

#[derive(Clone, Debug, PartialEq)]
pub struct RedactMark {
    /// 0-based.
    pub page: usize,
    /// The areas in view coordinates.
    pub quads: Vec<TextLine>,
    pub comment: String,
    /// The file has an appearance for it, so the engine shows it. Other programs may write none:
    /// then the program paints the mark itself.
    pub drawn: bool,
}

impl RedactMark {
    pub fn new(page: usize, quads: Vec<TextLine>) -> Self {
        Self {
            page,
            quads,
            comment: String::new(),
            drawn: true,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.quads.is_empty() || self.quads.iter().any(|q| q.rect.is_empty())
    }

    /// The box around all areas.
    pub fn bounds(&self) -> TextRect {
        let mut quads = self.quads.iter().map(|q| q.rect);
        let first = quads.next().unwrap_or_default();
        quads.fold(first, |a, b| a.union(&b))
    }

    /// The one rectangle of a mark that can be resized.
    pub fn single(&self) -> Option<TextRect> {
        match &self.quads[..] {
            [one] => Some(one.rect),
            _ => None,
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> bool {
        self.quads.iter().any(|q| q.rect.distance(x, y) == 0.0)
    }

    /// The handles of a picked mark: those of a rectangle, none for several areas.
    pub fn handles(&self) -> Vec<(Grab, Point)> {
        self.single().map_or_else(Vec::new, |rect| {
            Shape {
                page: self.page,
                geometry: Geometry::Rectangle(rect),
                style: ShapeStyle::default(),
                comment: String::new(),
                measure: None,
            }
            .handles()
        })
    }

    /// What of the mark is at a point: a handle within `reach`, or all of it.
    pub fn grab_at(&self, x: f32, y: f32, reach: f32) -> Option<Grab> {
        self.handles()
            .into_iter()
            .find(|(_, (hx, hy))| (hx - x).abs() <= reach && (hy - y).abs() <= reach)
            .map(|(grab, _)| grab)
            .or_else(|| self.hit(x, y).then_some(Grab::Move))
    }

    /// The mark after `grab` was dragged by (`dx`, `dy`), kept on a page of `size`.
    pub fn dragged(&self, grab: Grab, dx: f32, dy: f32, size: (f32, f32)) -> Self {
        let mut after = self.clone();
        after.drawn = true;
        let old = self.bounds();
        if let (Some(_), Grab::Side { .. }) = (self.single(), grab) {
            after.quads[0].rect = drag_box(old, grab, dx, dy, size);
        } else {
            let new = drag_box(old, Grab::Move, dx, dy, size);
            after.translate(new.x0 - old.x0, new.y0 - old.y0);
        }
        after
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        for quad in &mut self.quads {
            quad.rect.x0 += dx;
            quad.rect.x1 += dx;
            quad.rect.y0 += dy;
            quad.rect.y1 += dy;
        }
    }
}

/// Sets the entries of the dictionary that say where the mark is; what another program wrote
/// besides (the colour after redaction, a text to put there …) stays. `rect` is the
/// `markup::markup_rect` of its areas, `new`: the mark was made here.
pub fn set_entries(
    dict: &mut Dictionary,
    geometry: PageGeometry,
    mark: &RedactMark,
    rect: UserRect,
    new: bool,
) {
    dict.remove(b"AS");
    dict.set("Type", "Annot");
    dict.set("Subtype", "Redact");
    let corners = [rect.x0, rect.y0, rect.x1, rect.y1];
    dict.set("Rect", corners.map(Object::from).to_vec());
    dict.set("QuadPoints", markup::quad_points(geometry, &mark.quads));
    if new {
        let outline = OUTLINE.map(|v| Object::Real(f64::from(v) / 255.0));
        dict.set("C", outline.to_vec());
        // What a program that applies the mark paints there.
        dict.set("IC", vec![Object::from(0), 0.into(), 0.into()]);
    }
}

/// Adds the appearance of a mark to `doc`, in the user space of the page (no `/Matrix`): an
/// outline and a light colour that lets the text be read.
pub fn appearance(
    doc: &mut Document,
    geometry: PageGeometry,
    mark: &RedactMark,
    rect: UserRect,
) -> ObjectId {
    let mut content = format!(
        "q\n/GS0 gs\n{} rg {} RG {} w\n",
        colour(FILL),
        colour(OUTLINE),
        number(LINE_WIDTH)
    );
    for quad in &mark.quads {
        let r = geometry.rect_to_user(quad.rect);
        // The line runs inside, the box of the drawing is the mark.
        let inset = (LINE_WIDTH / 2.0)
            .min(r.width() / 2.0)
            .min(r.height() / 2.0);
        let _ = writeln!(
            content,
            "{} {} {} {} re B",
            number(r.x0 + inset),
            number(r.y0 + inset),
            number(r.width() - 2.0 * inset),
            number(r.height() - 2.0 * inset),
        );
    }
    content.push_str("Q\n");
    let corners = [rect.x0, rect.y0, rect.x1, rect.y1];
    let dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Form",
        "BBox" => corners.map(Object::from).to_vec(),
        "Resources" => dictionary! {
            "ExtGState" => dictionary! { "GS0" => dictionary! { "BM" => "Multiply" } },
        },
        "Group" => dictionary! { "S" => "Transparency" },
    };
    doc.add_object(compressed(dict, content.into_bytes()))
}

/// The areas that mark the characters `from..=to` of a page: one per line, lower than the line
/// (see [`BAND`]) and cut back where the cells of other text reach into it. Every marked glyph
/// still meets its area.
pub fn text_areas(text: &PageText, from: usize, to: usize) -> Vec<TextLine> {
    let Some(last) = text.chars.len().checked_sub(1) else {
        return Vec::new();
    };
    let (from, to) = (from.min(to), from.max(to).min(last));
    let seen = |c: &crate::pdf::text::TextChar| !c.rect.is_empty() && !c.ch.is_whitespace();
    let marked = text.chars.get(from..=to).unwrap_or_default();
    let others: Vec<TextRect> = text.chars[..from.min(text.chars.len())]
        .iter()
        .chain(&text.chars[to + 1..])
        .filter(|c| seen(c))
        .map(|c| c.rect)
        .collect();
    text.lines(from, to)
        .into_iter()
        .filter_map(|line| {
            // The spaces at the ends of a line say nothing.
            let glyphs: Vec<TextRect> = marked
                .iter()
                .filter(|c| seen(c) && c.dir == line.dir && holds(&line.rect, &c.rect))
                .map(|c| c.rect)
                .collect();
            let whole = glyphs.iter().copied().reduce(|a, b| a.union(&b))?;
            Some(TextLine {
                rect: area_of(whole, line.dir.is_vertical(), &glyphs, &others),
                dir: line.dir,
            })
        })
        .collect()
}

fn holds(line: &TextRect, glyph: &TextRect) -> bool {
    let (x, y) = ((glyph.x0 + glyph.x1) / 2.0, (glyph.y0 + glyph.y1) / 2.0);
    line.distance(x, y) == 0.0
}

/// The extent of a box along the text and across it.
fn spans(r: &TextRect, vertical: bool) -> ((f32, f32), (f32, f32)) {
    if vertical {
        ((r.y0, r.y1), (r.x0, r.x1))
    } else {
        ((r.x0, r.x1), (r.y0, r.y1))
    }
}

fn area_of(line: TextRect, vertical: bool, glyphs: &[TextRect], others: &[TextRect]) -> TextRect {
    let ((b0, b1), (a0, a1)) = spans(&line, vertical);
    let height = a1 - a0;
    let (mut low, mut high) = (a0 + BAND * height, a1 - BAND * height);
    let (mut start, mut end) = (b0 + ENDS, b1 - ENDS);
    // Half of the first and of the last glyph stays marked whatever is next to them.
    let width = |at: f32, first: bool| {
        glyphs
            .iter()
            .map(|g| spans(g, vertical).0)
            .filter(|g| if first { g.0 <= at } else { g.1 >= at })
            .map(|g| g.1 - g.0)
            .fold(0.0, f32::max)
    };
    let (start_most, end_most) = (b0 + width(b0, true) / 2.0, b1 - width(b1, false) / 2.0);
    for other in others {
        let ((o0, o1), (c0, c1)) = spans(other, vertical);
        let doubt = DOUBT * (c1 - c0);
        let (c0, c1) = (c0 - doubt, c1 + doubt);
        if o1 <= b0 || o0 >= b1 || c1 <= a0 || c0 >= a1 {
            continue;
        }
        let (along, across) = ((o0 + o1) / 2.0, (c0 + c1) / 2.0);
        if along <= b0 {
            start = start.max((o1 + ENDS).min(start_most));
        } else if along >= b1 {
            end = end.min((o0 - ENDS).max(end_most));
        } else if across < a0 + 0.25 * height {
            low = low.max((c1 + ENDS).min(a0 + MOST * height));
        } else if across > a1 - 0.25 * height {
            high = high.min((c0 - ENDS).max(a1 - MOST * height));
        }
        // Anything else lies on the marked text: it goes with it.
    }
    if end <= start {
        (start, end) = (b0, b1);
    }
    let (x, y) = if vertical {
        ((low, high), (start, end))
    } else {
        ((start, end), (low, high))
    };
    TextRect {
        x0: x.0,
        y0: y.0,
        x1: x.1,
        y1: y.1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::text::{TextChar, TextDir};

    /// Lines of text in cells of 6 x `height`, `leading` apart, running to `dir`.
    fn page(lines: &[&str], height: f32, leading: f32, dir: TextDir) -> PageText {
        let mut chars = Vec::new();
        for (row, line) in lines.iter().enumerate() {
            let y = 50.0 + row as f32 * leading;
            for (i, ch) in line.chars().enumerate() {
                let x = 20.0 + 6.0 * i as f32;
                let (a, b) = ((x, x + 6.0), (y, y + height));
                let ((x0, x1), (y0, y1)) = if dir.is_vertical() { (b, a) } else { (a, b) };
                let rect = TextRect { x0, y0, x1, y1 };
                chars.push(TextChar { ch, rect, dir });
            }
        }
        PageText {
            chars,
            ..PageText::default()
        }
    }

    /// The characters whose cell meets an area.
    fn met(text: &PageText, areas: &[TextLine]) -> String {
        let meets = |a: &TextRect, b: &TextRect| {
            a.x0 < b.x1 - 0.01 && b.x0 < a.x1 - 0.01 && a.y0 < b.y1 - 0.01 && b.y0 < a.y1 - 0.01
        };
        let hit = |c: &&TextChar| areas.iter().any(|a| meets(&a.rect, &c.rect));
        text.chars.iter().filter(hit).map(|c| c.ch).collect()
    }

    #[test]
    fn the_marked_words_go_and_the_lines_around_stay() {
        // From loose lines to lines that reach a fifth into each other.
        for dir in [TextDir::Right, TextDir::Down] {
            for leading in [14.0, 12.0, 11.0, 10.0, 9.5] {
                let text = page(
                    &["aaaaaaaaaa", "bb SECRET b", "cccccccccc"],
                    12.0,
                    leading,
                    dir,
                );
                let areas = text_areas(&text, 13, 18);
                assert_eq!(areas.len(), 1);
                assert_eq!(met(&text, &areas), "SECRET", "{dir:?} {leading}");
            }
        }
    }

    #[test]
    fn a_kerned_neighbour_stays_and_the_glyph_still_goes() {
        let mut text = page(&["AVA"], 12.0, 14.0, TextDir::Right);
        // The second V reaches two points into the letters beside it.
        text.chars[1].rect.x0 -= 2.0;
        text.chars[1].rect.x1 += 2.0;
        assert_eq!(met(&text, &text_areas(&text, 0, 0)), "A");
        assert_eq!(met(&text, &text_areas(&text, 1, 1)), "V");
    }

    #[test]
    fn a_selection_over_lines_has_an_area_for_each() {
        let text = page(&["one two", "three  ", "   "], 12.0, 14.0, TextDir::Right);
        let areas = text_areas(&text, 4, usize::MAX);
        assert_eq!(areas.len(), 2, "a line of spaces has none");
        assert_eq!(met(&text, &areas), "twothree");
        assert!(text_areas(&PageText::default(), 0, 5).is_empty());
    }

    #[test]
    fn one_area_is_resized_and_several_are_only_moved() {
        let quad = |x0: f32, y0: f32| {
            TextLine::from(TextRect {
                x0,
                y0,
                x1: x0 + 20.0,
                y1: y0 + 10.0,
            })
        };
        let one = RedactMark::new(0, vec![quad(10.0, 10.0)]);
        assert_eq!(one.handles().len(), 8);
        let corner = one.grab_at(30.0, 20.0, 2.0).unwrap();
        assert_eq!(corner, Grab::Side { x: 1, y: 1 });
        let larger = one.dragged(corner, 5.0, 7.0, (100.0, 100.0)).bounds();
        assert_eq!((larger.x0, larger.x1, larger.y1), (10.0, 35.0, 27.0));
        let two = RedactMark::new(0, vec![quad(10.0, 10.0), quad(50.0, 40.0)]);
        assert!(two.handles().is_empty());
        assert_eq!(two.grab_at(40.0, 30.0, 2.0), None, "between the areas");
        let moved = two.dragged(Grab::Move, 500.0, 5.0, (100.0, 100.0));
        assert_eq!(moved.quads[0].rect.x0, 40.0);
        assert_eq!(moved.quads[1].rect.x1, 100.0, "kept on the page");
        assert_eq!(moved.quads[1].rect.y0, 45.0);
    }
}
