//! Measurements through the edit session (#125): written, read back on pages of every turn and a
//! crop box, undone, drawn by PDFium; foreign ones are only comments.
use super::*;
use crate::pdf::measure::{Scale, Unit};
use crate::pdf::shape::Point;
use crate::pdf::shape_measure::{caption, readout};
use lopdf::{Object, dictionary};

fn scale() -> Scale {
    Scale::calibrated(100.0, 50.0, Unit::Cm).unwrap()
}

fn measured(geometry: Geometry) -> Shape {
    let mut shape = Shape {
        page: 0,
        geometry,
        style: ShapeStyle {
            color: [230, 0, 0],
            fill: None,
            width: 2.0,
            dashed: false,
            opacity: 1.0,
        },
        comment: String::new(),
        measure: Some(scale()),
    };
    shape.comment = readout(&shape).unwrap();
    shape
}

fn three(rotate: i64) -> Vec<Shape> {
    let (w, h) = geometry(rotate).view_size();
    vec![
        measured(Geometry::Line {
            from: (20.0, 30.0),
            to: (w - 30.0, 30.0),
            arrow: false,
        }),
        measured(Geometry::PolyLine(vec![
            (20.0, 60.0),
            (w - 40.0, 60.0),
            (w - 40.0, h - 40.0),
        ])),
        measured(Geometry::Polygon(vec![
            (30.0, 80.0),
            (w - 60.0, 90.0),
            (60.0, h - 30.0),
        ])),
    ]
}

#[test]
fn measurements_come_back_with_their_scale_on_every_turn() {
    for rotate in [0, 90, 180, 270] {
        for shape in three(rotate) {
            let kind = shape.kind();
            assert!(kind.is_measure());
            let base = saved(document(1, rotate));
            let mut s = session(&base, None);
            s.apply(None, Some(Annot::Shape(shape.clone()))).unwrap();
            let bytes = whole(&mut s);
            let again = session(&bytes, None);
            let read = again.annotations();
            assert_eq!(read.len(), 1, "{rotate} {kind:?}");
            assert_eq!(read[0].access, Access::Full, "{rotate} {kind:?}");
            let Annot::Shape(r) = &read[0].annot else {
                panic!("{rotate} {kind:?}: {:?}", read[0].annot);
            };
            assert_eq!(r.kind(), kind, "{rotate}");
            assert_eq!(r.comment, shape.comment, "{rotate} {kind:?}");
            let got = r.measure.expect("the scale");
            assert_eq!(got.unit, Unit::Cm);
            assert!((got.mm_per_point - scale().mm_per_point).abs() < 1e-9);
            assert_eq!(r.style, shape.style, "{rotate} {kind:?}");
            // The points are those that were placed (to the precision of the file).
            let close = |a: &[Point], b: &[Point]| {
                a.len() == b.len()
                    && a.iter()
                        .zip(b)
                        .all(|(p, q)| (p.0 - q.0).abs() < 0.01 && (p.1 - q.1).abs() < 0.01)
            };
            match (&r.geometry, &shape.geometry) {
                (Geometry::Line { from, to, arrow }, Geometry::Line { from: f, to: t, .. }) => {
                    assert!(!arrow, "{rotate}: a distance has its own heads");
                    assert!(close(&[*from, *to], &[*f, *t]), "{rotate}");
                }
                (Geometry::PolyLine(a), Geometry::PolyLine(b))
                | (Geometry::Polygon(a), Geometry::Polygon(b)) => {
                    assert!(close(a, b), "{rotate}: {a:?} != {b:?}");
                }
                (a, b) => panic!("{a:?} != {b:?}"),
            }
        }
    }
}

#[test]
fn measurements_are_drawn_with_their_line_and_caption() {
    for rotate in [0, 90, 180, 270] {
        for shape in three(rotate) {
            let Some((_, after)) = write_and_look(rotate, Annot::Shape(shape.clone())) else {
                return;
            };
            let (w, _) = geometry(rotate).view_size();
            let drawn = Pixels::new(&after.drawn, w);
            let cap = caption(&shape).unwrap().rect;
            // Ink of the caption: red text on its white box, inside the box.
            let ink = drawn.bounds(|x, y, p| {
                red(x, y, p) && x >= cap.x0 && x <= cap.x1 && y >= cap.y0 && y <= cap.y1
            });
            assert!(
                ink.is_some(),
                "{rotate} {:?}: no ink in the caption",
                shape.kind()
            );
            // The outline is there: red somewhere along the first segment, away from the caption.
            let points: Vec<Point> = match &shape.geometry {
                Geometry::Line { from, to, .. } => vec![*from, *to],
                Geometry::PolyLine(p) | Geometry::Polygon(p) => p.clone(),
                _ => unreachable!(),
            };
            let found = (1..20).any(|i| {
                let f = i as f32 / 20.0;
                let (x, y) = (
                    points[0].0 + (points[1].0 - points[0].0) * f,
                    points[0].1 + (points[1].1 - points[0].1) * f,
                );
                let outside =
                    x < cap.x0 - 2.0 || x > cap.x1 + 2.0 || y < cap.y0 - 2.0 || y > cap.y1 + 2.0;
                outside
                    && (-1..=1).any(|d| {
                        (-1..=1).any(|e| red(0.0, 0.0, drawn.at(x + d as f32, y + e as f32)))
                    })
            });
            assert!(found, "{rotate} {:?}: no line", shape.kind());
        }
    }
}

#[test]
fn a_measurement_can_be_undone_and_changed() {
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let shape = three(0).remove(1);
    s.apply(None, Some(Annot::Shape(shape.clone()))).unwrap();
    assert_eq!(s.annotations().len(), 1);
    let key = s.annotations()[0].key;
    // A moved vertex is a change.
    let mut moved = shape.clone();
    if let Geometry::PolyLine(p) = &mut moved.geometry {
        p[1].0 -= 20.0;
    }
    s.apply(Some(key), Some(Annot::Shape(moved.clone())))
        .unwrap();
    let Annot::Shape(now) = &s.annotations()[0].annot else {
        panic!()
    };
    assert_eq!(now.geometry, moved.geometry);
    // Removing it takes it away.
    s.apply(Some(key), None).unwrap();
    assert!(s.annotations().is_empty());
}

#[test]
fn a_measurement_of_another_program_is_only_a_comment() {
    // A dimension line and a polygon of another program: `/Measure`, no `/MMMeasure`.
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    for shape in three(0) {
        s.apply(None, Some(Annot::Shape(shape))).unwrap();
    }
    let bytes = whole(&mut s);
    let mut doc = lopdf::Document::load_mem(&bytes).unwrap();
    let mut stripped = 0;
    for object in doc.objects.values_mut() {
        if let Object::Dictionary(d) = object
            && d.has(b"MMMeasure")
        {
            d.remove(b"MMMeasure");
            stripped += 1;
        }
    }
    assert_eq!(stripped, 3);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    let again = session(&out, None);
    let read = again.annotations();
    assert_eq!(read.len(), 3);
    for note in &read {
        assert_eq!(note.access, Access::Comment, "{:?}", note.annot);
    }
}

#[test]
fn a_polygon_without_a_readable_measure_stays_other() {
    let mut doc = lopdf::Document::load_mem(&saved(document(1, 0))).unwrap();
    let page = doc.get_pages()[&1];
    let annot = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Polygon",
        "Rect" => vec![10.into(), 10.into(), 60.into(), 60.into()],
        "Vertices" => vec![10.into(), 10.into(), 60.into(), 10.into(), 30.into(), 60.into()],
    });
    if let Ok(Object::Dictionary(p)) = doc.get_object_mut(page) {
        p.set("Annots", vec![Object::Reference(annot)]);
    }
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    let again = session(&out, None);
    let read = again.annotations();
    assert_eq!(read.len(), 1);
    assert!(
        matches!(read[0].annot, Annot::Other(_)),
        "{:?}",
        read[0].annot
    );
}

#[test]
fn an_edited_measurement_keeps_the_text_the_user_wrote() {
    // The rule lives in the editing layer; here the read-out is what the file keeps.
    let mut shape = three(0).remove(0);
    shape.comment = "my note".into();
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    s.apply(None, Some(Annot::Shape(shape))).unwrap();
    let again = session(&whole(&mut s), None);
    let Annot::Shape(r) = &again.annotations()[0].annot else {
        panic!()
    };
    assert_eq!(r.comment, "my note");
}

#[test]
fn measurements_keep_their_scale_through_xfdf() {
    use crate::pdf::edit::comments_of;
    use crate::pdf::xfdf;
    for rotate in [0, 90, 270] {
        for shape in three(rotate) {
            let kind = shape.kind();
            let base = saved(document(1, rotate));
            let mut s = session(&base, None);
            s.apply(None, Some(Annot::Shape(shape.clone()))).unwrap();
            let items = comments_of(&whole(&mut s), None).unwrap();
            assert_eq!(items.len(), 1);
            let text = xfdf::write(&items);
            let own = text.contains("mm-measure-own=\"1\"");
            assert!(own && text.contains("mm-measure=\""), "{kind:?}: {text}");
            assert!(text.contains(&scale().to_attr()), "{text}");
            let read = xfdf::read(text.as_bytes()).unwrap();
            let mut fresh = session(&base, None);
            let (applied, report) = fresh.import(&read.items, "");
            assert_eq!((applied.len(), report.unsupported), (1, 0), "{kind:?}");
            let shown = fresh.annotations();
            assert_eq!(shown[0].access, Access::Full, "{kind:?}");
            let Annot::Shape(back) = &shown[0].annot else {
                panic!("{kind:?}");
            };
            assert_eq!(back.kind(), kind);
            assert_eq!(back.measure, shape.measure, "{kind:?} {rotate}");
            assert_eq!(back.comment, shape.comment);
            assert!(caption(back).is_some());
        }
    }
    // A foreign file is not trusted: a scale out of range or with an unknown unit is dropped.
    for bad in ["0 mm", "1e30 mm", "NaN mm", "35.2 parsec", "35.2", "-4 mm"] {
        assert!(
            crate::pdf::measure::Scale::from_attr(bad).is_none(),
            "{bad}"
        );
    }
}

#[test]
fn the_viewports_follow_the_turn_and_the_crop_of_the_page() {
    use crate::pdf::edit::PageOp;
    let measure = Scale::calibrated(10.0, 1.0, Unit::M)
        .unwrap()
        .measure_dict();
    let vp = dictionary! {
        "Type" => "Viewport",
        "BBox" => vec![20.into(), 30.into(), 120.into(), 80.into()],
        "Measure" => Object::Dictionary(measure),
    };
    let mut doc = document(1, 0);
    let page = doc.page_iter().next().unwrap();
    doc.get_object_mut(page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("VP", vec![Object::Dictionary(vp)]);
    let base = saved(doc);
    let mut s = session(&base, None);
    // The crop box of the page is 10 10 290 190: the box is at 10, 110 of the view.
    let at = |s: &crate::pdf::edit::EditSession| s.viewports()[&0][0].bbox;
    let b = at(&s);
    assert!(
        (b.x0 - 10.0).abs() < 1e-3 && (b.y0 - 110.0).abs() < 1e-3,
        "{b:?}"
    );
    // Turned by a quarter: the box is where the page has it now.
    let change = s
        .apply_pages(&PageOp::Rotate {
            pages: vec![0],
            quarters: 1,
        })
        .unwrap();
    let b = at(&s);
    assert!(
        (b.x0 - 20.0).abs() < 1e-3 && (b.y0 - 10.0).abs() < 1e-3,
        "{b:?}"
    );
    assert!(
        (b.x1 - 70.0).abs() < 1e-3 && (b.y1 - 110.0).abs() < 1e-3,
        "{b:?}"
    );
    // What the UI gets with the operation, and with its undo.
    let done = s.reorganised(change.clone());
    assert_eq!(done.viewports[&0][0].bbox, b);
    s.apply_pages(&PageOp::Set(change.before)).unwrap();
    assert!((at(&s).x0 - 10.0).abs() < 1e-3);
}
