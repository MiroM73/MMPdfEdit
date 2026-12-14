//! Tests of writing marked text and notes (#13 step 3): what may be changed, and how PDFium shows
//! what was written. The tests that render are skipped without `pdfium.dll`.

use super::*;
use crate::pdf::PdfBackend;
use crate::pdf::annot::{Markup, StickyNote};
use crate::pdf::shape::{Geometry, Shape, ShapeStyle};
use crate::pdf::text::{TextDir, TextLine};

/// The geometry of a page of [`document`].
fn geometry(rotate: i64) -> PageGeometry {
    PageGeometry::new(
        UserRect::new(0.0, 0.0, 300.0, 200.0),
        Some(UserRect::new(10.0, 10.0, 290.0, 190.0)),
        Rotation::from_degrees(rotate),
    )
}

fn marked(kind: MarkupKind, quads: Vec<TextLine>, color: [u8; 3]) -> Annot {
    Annot::Markup(Markup {
        page: 0,
        kind,
        quads,
        color,
        comment: "marked".into(),
    })
}

fn sticky(rect: TextRect) -> Annot {
    Annot::Note(StickyNote {
        page: 0,
        rect,
        color: [255, 220, 0],
        comment: "a note\nof two lines".into(),
        state: String::new(),
        parent: None,
    })
}

fn near(a: TextRect, b: TextRect) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1]
        .iter()
        .all(|d| d.abs() < 0.01)
}

/// The pixels of a page rendered by [`look`]: 600 wide, the scale from view points to pixels.
struct Pixels<'a> {
    rgba: &'a [u8],
    scale: f32,
}

impl<'a> Pixels<'a> {
    fn new(rgba: &'a [u8], view_width: f32) -> Self {
        Self {
            rgba,
            scale: 600.0 / view_width,
        }
    }

    /// The colour at a point of the view.
    fn at(&self, x: f32, y: f32) -> [u8; 3] {
        let (px, py) = ((x * self.scale) as usize, (y * self.scale) as usize);
        let i = (py * 600 + px) * 4;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2]]
    }

    /// The bounds, in view points, of the pixels for which `wanted` (view point, colour) holds.
    fn bounds(&self, wanted: impl Fn(f32, f32, [u8; 3]) -> bool) -> Option<TextRect> {
        let mut found: Option<TextRect> = None;
        for (i, p) in self.rgba.chunks(4).enumerate() {
            let (x, y) = ((i % 600) as f32 / self.scale, (i / 600) as f32 / self.scale);
            if wanted(x, y, [p[0], p[1], p[2]]) {
                let r = rect(x, y, x + 1.0 / self.scale, y + 1.0 / self.scale);
                found = Some(found.map_or(r, |f| f.union(&r)));
            }
        }
        found
    }
}

fn red(_: f32, _: f32, p: [u8; 3]) -> bool {
    p[0] > 150 && p[1] < 100 && p[2] < 100
}

#[test]
fn what_may_be_changed_depends_on_the_access() {
    let base = comments();
    let mut s = session(&base, None);
    let listed = s.annotations();
    let (highlight, strikeout, note, ink, locked, square) = (
        &listed[0], &listed[2], &listed[3], &listed[5], &listed[6], &listed[7],
    );
    let commented = |l: &Listed, text: &str| {
        let mut annot = l.annot.clone();
        match &mut annot {
            Annot::Markup(m) => m.comment = text.into(),
            Annot::Note(n) => n.comment = text.into(),
            Annot::Other(o) => o.comment = text.into(),
            Annot::Shape(s) => s.comment = text.into(),
            Annot::Stamp(s) => s.comment = text.into(),
            Annot::Attachment(a) => a.comment = text.into(),
            Annot::Text(t) => t.text = text.into(),
            Annot::Field(_) | Annot::Link(_) => {}
        }
        annot
    };
    // Kinds we do not draw: the comment only.
    s.apply(Some(ink.key), Some(commented(ink, "new\ncomment")))
        .unwrap();
    s.apply(Some(strikeout.key), Some(commented(strikeout, "skewed")))
        .unwrap();
    let Annot::Markup(mut recoloured) = strikeout.annot.clone() else {
        panic!("{strikeout:?}");
    };
    recoloured.color = [0, 0, 255];
    assert_eq!(
        s.apply(Some(strikeout.key), Some(Annot::Markup(recoloured))),
        Err(EditError::NotEditable)
    );
    let Annot::Other(mut moved) = ink.annot.clone() else {
        panic!("{ink:?}");
    };
    moved.rect = rect(0.0, 0.0, 5.0, 5.0);
    assert_eq!(
        s.apply(Some(ink.key), Some(Annot::Other(moved.clone()))),
        Err(EditError::NotEditable)
    );
    assert_eq!(
        s.apply(None, Some(Annot::Other(moved))),
        Err(EditError::NotEditable)
    );
    // Locked contents, read only.
    assert_eq!(
        s.apply(Some(square.key), Some(commented(square, "x"))),
        Err(EditError::NotEditable)
    );
    assert_eq!(s.apply(Some(locked.key), None), Err(EditError::NotEditable));
    // A kind does not turn into another one, and marked text needs a line.
    assert_eq!(
        s.apply(Some(note.key), Some(highlight.annot.clone())),
        Err(EditError::NotEditable)
    );
    assert_eq!(
        s.apply(
            None,
            Some(marked(MarkupKind::Highlight, vec![], [255, 0, 0]))
        ),
        Err(EditError::NoSuchTarget)
    );
    assert_eq!(
        s.apply(None, Some(sticky(rect(10.0, 10.0, 10.0, 28.0)))),
        Err(EditError::NoSuchTarget)
    );
    let flat = rect(10.0, 10.0, 50.0, 10.0);
    assert_eq!(
        s.apply(
            None,
            Some(marked(
                MarkupKind::Underline,
                vec![flat.into()],
                [255, 0, 0]
            ))
        ),
        Err(EditError::NoSuchTarget)
    );
    // Our own kinds: anything.
    let Annot::Markup(mut underline) = highlight.annot.clone() else {
        panic!("{highlight:?}");
    };
    underline.kind = MarkupKind::Underline;
    underline.color = [0, 128, 0];
    s.apply(Some(highlight.key), Some(Annot::Markup(underline.clone())))
        .unwrap();

    let tail = s.tail().unwrap();
    let mut bytes = base.clone();
    bytes.extend(&tail.bytes);
    let doc = lopdf::Document::load_mem(&bytes).unwrap();
    let dict = |key: AnnotKey| doc.get_dictionary(tail.ids[&key]).unwrap();
    // Only the comment: the other program's drawing and look stay, no appearance is added.
    let ink_dict = dict(ink.key);
    assert!(ink_dict.has(b"Vertices") && !ink_dict.has(b"AP"));
    // Redrawn: the old rich text and author stay while the comment does.
    let changed = dict(highlight.key);
    assert_eq!(
        changed.get(b"Subtype").unwrap().as_name().unwrap(),
        b"Underline"
    );
    assert!(changed.has(b"AP") && changed.has(b"T"));

    let again = session(&bytes, None);
    let read = again.annotations();
    assert_eq!(read[5].annot.comment(), "new\ncomment");
    assert_eq!(read[2].annot.comment(), "skewed");
    assert_eq!(read[0].annot, Annot::Markup(underline));
    assert_eq!(read[0].meta.author, "Reviewer");
}

/// A comment of another program with rich text: changing the comment drops `/RC`, which readers
/// would show instead; a change of colour alone keeps it.
#[test]
fn rich_text_goes_only_when_the_comment_changes() {
    let highlight = "<</Type/Annot/Subtype/Highlight/Rect[10 150 110 180]/C[1 1 0]\
                     /Contents(old)/RC(<body><p>old</p></body>)\
                     /QuadPoints[10 180 110 180 10 168 110 168]>>";
    let base = by_hand("/Annots[4 0 R]", &[highlight], 0);
    for (comment, kept) in [("old", true), ("new", false)] {
        let mut s = session(&base, None);
        let old = s.annotations()[0].clone();
        let Annot::Markup(mut markup) = old.annot else {
            panic!();
        };
        markup.color = [0, 255, 0];
        markup.comment = comment.into();
        s.apply(Some(old.key), Some(Annot::Markup(markup))).unwrap();
        let tail = s.tail().unwrap();
        let mut bytes = base.clone();
        bytes.extend(&tail.bytes);
        let doc = lopdf::Document::load_mem(&bytes).unwrap();
        let dict = doc.get_dictionary(tail.ids[&old.key]).unwrap();
        assert_eq!(dict.has(b"RC"), kept, "{comment}");
    }
}

/// Writes `annot` on page 0 of a cropped page turned by `rotate` and returns the file before and
/// after, with what PDFium sees of both (`None` without PDFium). The session reads it back as it was.
fn write_and_look(rotate: i64, annot: Annot) -> Option<(Seen, Seen)> {
    let base = saved(document(1, rotate));
    let mut s = session(&base, None);
    s.apply(None, Some(annot.clone())).unwrap();
    let count = s.annot_count(0);
    let bytes = whole(&mut s);
    let again = session(&bytes, None);
    let read = again.annotations();
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].access, Access::Full);
    match (&read[0].annot, &annot) {
        (Annot::Markup(r), Annot::Markup(a)) => {
            assert_eq!((r.kind, r.color, &r.comment), (a.kind, a.color, &a.comment));
            assert!(
                r.quads
                    .iter()
                    .zip(&a.quads)
                    .all(|(r, a)| r.dir == a.dir && near(r.rect, a.rect)),
                "{rotate}: {:?} != {:?}",
                r.quads,
                a.quads
            );
        }
        (Annot::Note(r), Annot::Note(a)) => {
            assert_eq!((r.color, &r.comment), (a.color, &a.comment));
            assert!(
                near(r.rect, a.rect),
                "{rotate}: {:?} != {:?}",
                r.rect,
                a.rect
            );
        }
        (Annot::Shape(r), Annot::Shape(a)) => {
            assert_eq!(
                (r.kind(), r.style, &r.comment),
                (a.kind(), a.style, &a.comment)
            );
            assert!(
                near(r.bounds(), a.bounds()),
                "{rotate}: {:?} != {:?}",
                r.geometry,
                a.geometry
            );
        }
        (Annot::Stamp(r), Annot::Stamp(a)) => {
            assert!(matches!(r.look, crate::pdf::stamp::StampLook::Kept(_)));
            assert!(
                near(r.rect, a.rect),
                "{rotate}: {:?} != {:?}",
                r.rect,
                a.rect
            );
        }
        // Their own tests look at what is read back (#100).
        (Annot::Text(_), Annot::Text(_)) => {}
        (Annot::Attachment(r), Annot::Attachment(a)) => {
            assert!(
                near(r.rect, a.rect),
                "{rotate}: {:?} != {:?}",
                r.rect,
                a.rect
            );
        }
        (r, a) => panic!("{r:?} != {a:?}"),
    }
    let before = look(&base, None, 0)?;
    let after = look(&bytes, None, 0)?;
    assert_eq!(after.annots, count, "PDFium and the session count alike");
    assert!(after.bare == before.bare, "the page itself changed");
    Some((before, after))
}

/// The highlight is multiplied with the page: the black square under it stays black, white paper
/// turns yellow, the rest stays white.
#[test]
fn a_highlight_keeps_the_page_under_it_visible() {
    for rotate in [0, 90, 180, 270] {
        let g = geometry(rotate);
        // Over the left edge of the square (x 40 - 100, y 30 - 70 in user space).
        let quad = g.rect_to_view(UserRect::new(20.0, 40.0, 80.0, 60.0));
        let annot = marked(MarkupKind::Highlight, vec![quad.into()], [255, 255, 0]);
        let Some((_, after)) = write_and_look(rotate, annot) else {
            return;
        };
        let pixels = Pixels::new(&after.drawn, g.view_size().0);
        let at = |x, y| {
            let (vx, vy) = g.to_view(x, y);
            pixels.at(vx, vy)
        };
        let [r, gr, b] = at(30.0, 50.0);
        assert!(
            r > 200 && gr > 200 && b < 80,
            "{rotate}: paper {:?}",
            [r, gr, b]
        );
        let square = at(60.0, 50.0);
        assert!(
            square.iter().all(|&v| v < 60),
            "{rotate}: square {square:?}"
        );
        assert_eq!(at(150.0, 150.0), [255, 255, 255], "{rotate}");
        assert_eq!(at(30.0, 65.0), [255, 255, 255], "{rotate}: above the quad");
    }
}

/// An underline runs along the bottom of the marked line as it is seen, a strikeout through its
/// middle, on every turn of the page.
#[test]
fn lines_are_drawn_where_the_text_is_seen() {
    for rotate in [0, 90, 180, 270] {
        let g = geometry(rotate);
        // A line of text as it is seen, inside the page in every turn.
        let quad = rect(40.0, 60.0, 160.0, 90.0);
        for (kind, at) in [(MarkupKind::Underline, 0.14), (MarkupKind::StrikeOut, 0.43)] {
            let annot = marked(kind, vec![quad.into()], [255, 0, 0]);
            let Some((_, after)) = write_and_look(rotate, annot) else {
                return;
            };
            let pixels = Pixels::new(&after.drawn, g.view_size().0);
            let line = pixels.bounds(red).expect("a red line");
            let height = quad.y1 - quad.y0;
            let middle = (line.y0 + line.y1) / 2.0;
            let wanted = quad.y1 - at * height;
            assert!(
                (middle - wanted).abs() < 1.5,
                "{rotate} {kind:?}: line at {middle}, wanted {wanted}"
            );
            assert!(
                line.y1 - line.y0 < height * 0.2,
                "{rotate} {kind:?}: {line:?}"
            );
            assert!(
                (line.x0 - quad.x0).abs() < 1.5 && (line.x1 - quad.x1).abs() < 1.5,
                "{rotate} {kind:?}: {line:?} along {quad:?}"
            );
        }
    }
}

/// #66: on text that runs up or down the screen (or upside down) the line runs along the text, on
/// the side of the feet of the glyphs (left for text running down, right for text running up, top
/// for text running to the left), on every turn.
#[test]
fn lines_run_along_turned_text() {
    for rotate in [0, 90, 180, 270] {
        let g = geometry(rotate);
        // A column of text as it is seen, inside the page in every turn.
        let quad = rect(60.0, 40.0, 90.0, 160.0);
        for dir in [TextDir::Down, TextDir::Up] {
            for (kind, at) in [(MarkupKind::Underline, 0.14), (MarkupKind::StrikeOut, 0.43)] {
                let line = TextLine { rect: quad, dir };
                let Some((_, after)) =
                    write_and_look(rotate, marked(kind, vec![line], [255, 0, 0]))
                else {
                    return;
                };
                let pixels = Pixels::new(&after.drawn, g.view_size().0);
                let drawn = pixels.bounds(red).expect("a red line");
                let width = quad.x1 - quad.x0;
                let wanted = match dir {
                    TextDir::Down => quad.x0 + at * width,
                    _ => quad.x1 - at * width,
                };
                let middle = (drawn.x0 + drawn.x1) / 2.0;
                let what = format!("{rotate} {dir:?} {kind:?}: {drawn:?}");
                assert!((middle - wanted).abs() < 1.5, "{what}, wanted x {wanted}");
                assert!(drawn.x1 - drawn.x0 < width * 0.2, "{what}: one thin line");
                assert!(
                    (drawn.y0 - quad.y0).abs() < 1.5 && (drawn.y1 - quad.y1).abs() < 1.5,
                    "{what}: along {quad:?}"
                );
            }
        }
        // Upside-down text: the feet of the glyphs are at the top as seen.
        let quad = rect(40.0, 60.0, 160.0, 90.0);
        for (kind, at) in [(MarkupKind::Underline, 0.14), (MarkupKind::StrikeOut, 0.43)] {
            let line = TextLine {
                rect: quad,
                dir: TextDir::Left,
            };
            let Some((_, after)) = write_and_look(rotate, marked(kind, vec![line], [255, 0, 0]))
            else {
                return;
            };
            let drawn = Pixels::new(&after.drawn, g.view_size().0)
                .bounds(red)
                .expect("a red line");
            let height = quad.y1 - quad.y0;
            let wanted = quad.y0 + at * height;
            let middle = (drawn.y0 + drawn.y1) / 2.0;
            let what = format!("{rotate} Left {kind:?}: {drawn:?}");
            assert!((middle - wanted).abs() < 1.5, "{what}, wanted y {wanted}");
            assert!(drawn.y1 - drawn.y0 < height * 0.2, "{what}: one thin line");
            assert!(
                (drawn.x0 - quad.x0).abs() < 1.5 && (drawn.x1 - quad.x1).abs() < 1.5,
                "{what}: along {quad:?}"
            );
        }
    }
}

/// A note hangs upright from the point where it was placed, also on a turned page.
#[test]
fn a_note_is_drawn_where_it_was_placed() {
    for rotate in [0, 90, 180, 270] {
        let g = geometry(rotate);
        let (width, height) = g.view_size();
        let (x, y) = (width - 60.0, height - 50.0);
        let placed = rect(x, y, x + 20.0, y + 18.0);
        let Some((before, after)) = write_and_look(rotate, sticky(placed)) else {
            return;
        };
        let drawn = Pixels::new(&after.drawn, width);
        let changed: Vec<u8> = after
            .drawn
            .chunks(4)
            .zip(before.drawn.chunks(4))
            .flat_map(|(a, b)| if a == b { [255; 4] } else { [0, 0, 0, 255] })
            .collect();
        let icon = Pixels::new(&changed, width)
            .bounds(|_, _, p| p[0] == 0)
            .expect("the icon is drawn");
        assert!(
            icon.x0 >= placed.x0 - 1.0
                && icon.y0 >= placed.y0 - 1.0
                && icon.x1 <= placed.x1 + 1.0
                && icon.y1 <= placed.y1 + 1.0
                && icon.x1 - icon.x0 > 15.0
                && icon.y1 - icon.y0 > 12.0,
            "{rotate}: icon at {icon:?}, placed at {placed:?}"
        );
        // Upright: the tail of the bubble is at the bottom left as seen.
        // Between the top edge of the bubble and its first line.
        let [r, gr, _] = drawn.at(x + 10.0, y + 3.0);
        assert!(r > 200 && gr > 180, "{rotate}: the inside is filled");
    }
}

fn shape(geometry: Geometry, fill: Option<[u8; 3]>) -> Annot {
    Annot::Shape(Shape {
        page: 0,
        geometry,
        style: ShapeStyle {
            color: [230, 0, 0],
            fill,
            width: 4.0,
            dashed: false,
            opacity: 1.0,
        },
        comment: "a shape".into(),
    })
}

/// Rectangles, ovals, lines and arrows are where they were drawn on turned and cropped pages.
#[test]
fn shapes_are_drawn_where_they_were_placed() {
    for rotate in [0, 90, 180, 270] {
        let (width, height) = geometry(rotate).view_size();
        let area = rect(width - 90.0, height - 60.0, width - 20.0, height - 20.0);
        let (from, to) = ((area.x0, area.y0), (area.x1, area.y1));
        let kinds = [
            (Geometry::Rectangle(area), None),
            (Geometry::Oval(area), Some([0, 0, 230])),
            (
                Geometry::Line {
                    from,
                    to,
                    arrow: false,
                },
                None,
            ),
            (
                Geometry::Line {
                    from,
                    to,
                    arrow: true,
                },
                None,
            ),
            // A free-hand V.
            (
                Geometry::Ink(vec![vec![
                    from,
                    ((area.x0 + area.x1) / 2.0, area.y1),
                    (area.x1, area.y0),
                ]]),
                None,
            ),
        ];
        for (place, fill) in kinds {
            let Some((_, after)) = write_and_look(rotate, shape(place.clone(), fill)) else {
                return;
            };
            let drawn = Pixels::new(&after.drawn, width);
            let mid = ((area.x0 + area.x1) / 2.0, (area.y0 + area.y1) / 2.0);
            match place {
                Geometry::Rectangle(_) => {
                    for (x, y) in [(area.x0 + 2.0, mid.1), (mid.0, area.y1 - 2.0)] {
                        assert!(red(0.0, 0.0, drawn.at(x, y)), "{rotate}: the frame");
                    }
                    assert!(!red(0.0, 0.0, drawn.at(mid.0, mid.1)), "{rotate}: hollow");
                }
                Geometry::Oval(_) => {
                    assert!(red(0.0, 0.0, drawn.at(area.x0 + 2.0, mid.1)), "{rotate}");
                    let [r, _, b] = drawn.at(mid.0, mid.1);
                    assert!(b > 150 && r < 100, "{rotate}: filled");
                    assert!(
                        !red(0.0, 0.0, drawn.at(area.x0 + 3.0, area.y0 + 3.0)),
                        "{rotate}: the corner of the box is outside the oval"
                    );
                }
                Geometry::Ink(_) => {
                    assert!(red(0.0, 0.0, drawn.at(mid.0, area.y1)), "{rotate}: the tip");
                    assert!(
                        red(0.0, 0.0, drawn.at(area.x1, area.y0)),
                        "{rotate}: the end"
                    );
                    assert!(!red(0.0, 0.0, drawn.at(mid.0, area.y0 + 5.0)), "{rotate}");
                }
                Geometry::Line { arrow, .. } => {
                    assert!(red(0.0, 0.0, drawn.at(mid.0, mid.1)), "{rotate}: the line");
                    // The stroke of the head below the tip, level to the left of it: only an
                    // arrow has something there (the line runs down to the right).
                    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
                    let back = (-dy).atan2(-dx);
                    for side in [-1.0f32, 1.0] {
                        let angle = back + side * std::f32::consts::FRAC_PI_6;
                        let at = (to.0 + 10.0 * angle.cos(), to.1 + 10.0 * angle.sin());
                        assert_eq!(
                            red(0.0, 0.0, drawn.at(at.0, at.1)),
                            arrow,
                            "{rotate}: the head at {at:?}"
                        );
                    }
                }
            }
        }
    }
}

/// Shapes of other programs: a plain one can be moved, one with something our appearance cannot
/// draw keeps its look and only its comment changes.
#[test]
fn a_shape_with_an_unknown_look_keeps_it() {
    let shapes = [
        "<</Type/Annot/Subtype/Square/Rect[20 20 120 80]/C[1 0 0]>>",
        "<</Type/Annot/Subtype/Square/Rect[20 20 120 80]/C[1 0 0]/BE<</S/C/I 2>>>>",
        "<</Type/Annot/Subtype/Line/Rect[20 20 120 80]/C[1 0 0]/L[20 20 120 80]\
         /LE[/OpenArrow/None]>>",
        "<</Type/Annot/Subtype/Line/Rect[20 20 120 80]/C[1 0 0]/L[20 20 120 80]\
         /LE[/None/ClosedArrow]>>",
    ];
    let list: String = (4..4 + shapes.len()).map(|n| format!("{n} 0 R ")).collect();
    let base = by_hand(&format!("/Annots[{list}]"), &shapes, 0);
    let mut s = session(&base, None);
    let listed = s.annotations();
    let access: Vec<Access> = listed.iter().map(|l| l.access).collect();
    assert_eq!(
        access,
        [Access::Full, Access::Comment, Access::Full, Access::Comment]
    );
    // An arrow that points the other way round is read with its ends exchanged.
    let Annot::Shape(arrow) = &listed[2].annot else {
        panic!("{:?}", listed[2]);
    };
    let Geometry::Line {
        from,
        to,
        arrow: true,
    } = arrow.geometry
    else {
        panic!("{:?}", arrow.geometry);
    };
    assert!(from.0 > to.0);
    let Annot::Shape(cloudy) = listed[1].annot.clone() else {
        panic!("{:?}", listed[1]);
    };
    let mut moved = cloudy.clone();
    moved.geometry = Geometry::Rectangle(rect(5.0, 5.0, 50.0, 50.0));
    assert_eq!(
        s.apply(Some(listed[1].key), Some(Annot::Shape(moved))),
        Err(EditError::NotEditable)
    );
    let mut commented = cloudy;
    commented.comment = "clouds".into();
    s.apply(Some(listed[1].key), Some(Annot::Shape(commented)))
        .unwrap();
    let bytes = whole(&mut s);
    let again = session(&bytes, None).annotations();
    assert_eq!(again[1].annot.comment(), "clouds");
    assert_eq!(
        again[1].access,
        Access::Comment,
        "its border effect is kept"
    );
}

/// A page with a line of real text on a cropped page turned by `rotate`.
fn text_document(rotate: i64) -> Vec<u8> {
    let mut doc = document(1, rotate);
    let font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let content = doc.add_object(Stream::new(
        Dictionary::new(),
        b"BT /F1 24 Tf 60 120 Td (Marked words) Tj ET".to_vec(),
    ));
    let page = doc.page_iter().next().unwrap();
    let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    dict.set("Contents", content);
    dict.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    saved(doc)
}

/// The rectangles PDFium gives for selected text are in the view coordinates of the session: a
/// highlight made from them covers the text and is read back with the same rectangles.
#[test]
fn text_rectangles_of_pdfium_are_view_coordinates() {
    for rotate in [0, 90, 180, 270] {
        let base = text_document(rotate);
        let path = std::env::temp_dir().join(format!(
            "mmpdfedit-markup-{rotate}-{}.pdf",
            std::process::id()
        ));
        std::fs::write(&path, &base).unwrap();
        let quads = {
            let _engine = lock_engine();
            let Ok(mut backend) = PdfiumBackend::load() else {
                eprintln!("skipped, no PDFium");
                let _ = std::fs::remove_file(&path);
                return;
            };
            backend.open(1, &path, None).unwrap();
            let text = backend.page_text(1, 0).unwrap();
            backend.close(1);
            text.lines(0, text.chars.len() - 1)
        };
        let _ = std::fs::remove_file(&path);
        // One line however the page is turned, with the way it runs as seen (#66: text that
        // runs down the screen was a box per character).
        let dir = match rotate {
            90 => TextDir::Down,
            180 => TextDir::Left,
            270 => TextDir::Up,
            _ => TextDir::Right,
        };
        assert_eq!(quads.len(), 1, "{rotate}: {quads:?}");
        assert_eq!(quads[0].dir, dir, "{rotate}");

        let mut s = session(&base, None);
        let annot = marked(MarkupKind::Highlight, quads.clone(), [255, 255, 0]);
        s.apply(None, Some(annot)).unwrap();
        let bytes = whole(&mut s);
        let Annot::Markup(read) = &session(&bytes, None).annotations()[0].annot else {
            panic!();
        };
        assert_eq!(read.quads.len(), quads.len());
        assert!(
            read.quads
                .iter()
                .zip(&quads)
                .all(|(r, q)| r.dir == q.dir && near(r.rect, q.rect)),
            "{rotate}: {:?}",
            read.quads
        );

        // The glyphs of the text, dark before, are inside the yellow and stay dark.
        let g = geometry(rotate);
        let Some(before) = look(&base, None, 0) else {
            return;
        };
        let after = look(&bytes, None, 0).unwrap();
        // The black square of the page is not text.
        let square = g.rect_to_view(UserRect::new(40.0, 30.0, 100.0, 70.0));
        let off_square = |x: f32, y: f32| {
            x < square.x0 - 2.0 || x > square.x1 + 2.0 || y < square.y0 - 2.0 || y > square.y1 + 2.0
        };
        let glyphs = Pixels::new(&before.drawn, g.view_size().0)
            .bounds(|x, y, p| p[0] < 100 && off_square(x, y))
            .expect("text is drawn");
        let yellow = Pixels::new(&after.drawn, g.view_size().0)
            .bounds(|_, _, p| p[0] > 200 && p[1] > 200 && p[2] < 80)
            .expect("a highlight is drawn");
        let q = quads[1..]
            .iter()
            .fold(quads[0].rect, |a, b| a.union(&b.rect));
        assert!(
            (yellow.x0 - q.x0).abs() < 1.5
                && (yellow.y0 - q.y0).abs() < 1.5
                && (yellow.x1 - q.x1).abs() < 1.5
                && (yellow.y1 - q.y1).abs() < 1.5,
            "{rotate}: yellow {yellow:?}, quad {q:?}"
        );
        assert!(
            glyphs.x0 >= q.x0 - 1.0
                && glyphs.y0 >= q.y0 - 1.0
                && glyphs.x1 <= q.x1 + 1.0
                && glyphs.y1 <= q.y1 + 1.0,
            "{rotate}: text {glyphs:?} outside the quad {q:?}"
        );
        assert!(
            dark(&after.drawn) + 50 >= dark(&before.drawn),
            "{rotate}: the text stays dark"
        );
    }
}

/// #65: PDFium draws a text box with NoRotate on a turned page where the session finds it.
#[test]
fn an_upright_text_box_is_found_where_pdfium_draws_it() {
    let text_box = "<</Type/Annot/Subtype/FreeText/F 20/Rect[150 60 210 90]/Contents(x)\
                    /DA(/Helv 12 Tf 0 g)/AP<</N 5 0 R>>>>";
    let drawing = "<</Type/XObject/Subtype/Form/BBox[0 0 60 30]/Length 18>>stream\n\
                   0 g 0 0 60 30 re f\nendstream";
    for rotate in [0, 90, 180, 270] {
        let base = by_hand(
            &format!("/Rotate {rotate}/Annots[4 0 R]"),
            &[text_box, drawing],
            0,
        );
        let found = session(&base, None).annotations()[0].clone();
        let Annot::Text(parsed) = &found.annot else {
            panic!("{found:?}");
        };
        let Some(seen) = look(&base, None, 0) else {
            return;
        };
        let changed: Vec<u8> = seen
            .drawn
            .chunks(4)
            .zip(seen.bare.chunks(4))
            .flat_map(|(a, b)| if a == b { [255; 4] } else { [0, 0, 0, 255] })
            .collect();
        let drawn = Pixels::new(&changed, seen.size.0)
            .bounds(|_, _, p| p[0] == 0)
            .expect("the box is drawn");
        let r = parsed.rect;
        assert!(
            (drawn.x0 - r.x0).abs() < 1.0
                && (drawn.y0 - r.y0).abs() < 1.0
                && (drawn.x1 - r.x1).abs() < 1.0
                && (drawn.y1 - r.y1).abs() < 1.0,
            "{rotate}: drawn at {drawn:?}, found at {r:?}"
        );
    }
}

/// The author goes into new annotations only: a comment of the file without `/T` stays without,
/// and an empty author writes none (#13 step 6).
#[test]
fn only_new_annotations_get_the_author() {
    let highlight = "<</Type/Annot/Subtype/Highlight/Rect[10 150 110 180]/C[1 1 0]\
                     /Contents(old)/QuadPoints[10 180 110 180 10 168 110 168]>>";
    let base = by_hand("/Annots[4 0 R]", &[highlight], 0);
    let sticky_note = |comment: &str| {
        Annot::Note(StickyNote {
            page: 0,
            rect: TextRect {
                x0: 50.0,
                y0: 50.0,
                x1: 70.0,
                y1: 68.0,
            },
            color: [255, 238, 88],
            comment: comment.into(),
            state: String::new(),
            parent: None,
        })
    };
    for author in ["Ján Novák", ""] {
        let mut s = session(&base, None);
        s.set_author(author);
        let old = s.annotations()[0].clone();
        let mut changed = old.annot.clone();
        if let Annot::Markup(m) = &mut changed {
            m.comment = "new".into();
        }
        s.apply(Some(old.key), Some(changed)).unwrap();
        let added = s.apply(None, Some(sticky_note("mine"))).unwrap().key;
        let text = s.apply(None, Some(super::note(0, "typed"))).unwrap().key;
        let tail = s.tail().unwrap();
        let mut bytes = base.clone();
        bytes.extend(&tail.bytes);
        let doc = lopdf::Document::load_mem(&bytes).unwrap();
        let has_author = |key| doc.get_dictionary(tail.ids[&key]).unwrap().has(b"T");
        assert!(!has_author(old.key), "the file's comment: {author:?}");
        let subject = |key| doc.get_dictionary(tail.ids[&key]).unwrap().has(b"Subj");
        assert!(
            subject(added) && !subject(old.key),
            "only new ones get /Subj"
        );
        assert_eq!(has_author(added), !author.is_empty(), "note: {author:?}");
        assert_eq!(has_author(text), !author.is_empty(), "text box: {author:?}");
        if !author.is_empty() {
            let again = session(&bytes, None);
            let read = again.annotations();
            assert!(read.iter().any(|l| l.meta.author == author));
        }
    }
}

#[path = "callout_tests.rs"]
mod callout_tests;
#[path = "exchange_tests.rs"]
mod exchange_tests;
#[path = "stamp_tests.rs"]
mod stamps;
