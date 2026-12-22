//! Tests of the measuring tools of `DocEdit` (#125): the scale that applies, placing a perimeter
//! or an area point by point, Distance, and the comment text rule.

use super::*;
use crate::pdf::measure::{Scale, Unit};
use crate::pdf::shape::{Geometry, Shape, ShapeKind, ShapeStyle};

fn click(edit: &mut DocEdit, kind: ShapeKind, page: usize, x: f32, y: f32) {
    edit.measure_click(kind, (page, x, y), PAGE, ShapeStyle::default(), 3.0, false);
}

fn shapes(edit: &DocEdit) -> Vec<Shape> {
    edit.current()
        .notes
        .values()
        .filter_map(|a| match a {
            Annot::Shape(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

fn hundred() -> Scale {
    // 10 points are a metre.
    Scale::calibrated(10.0, 1.0, Unit::M).unwrap()
}

#[test]
fn a_perimeter_is_placed_vertex_by_vertex() {
    let (mut edit, mut session) = ready();
    let kind = ShapeKind::Perimeter;
    click(&mut edit, kind, 0, 10.0, 10.0);
    assert!(edit.measuring());
    // Too near to the last vertex: dropped.
    click(&mut edit, kind, 0, 11.0, 10.0);
    click(&mut edit, kind, 0, 110.0, 10.0);
    edit.measure_hover(0, 110.0, 60.0, false);
    // The live shape has the pointer as its end.
    let live = edit.placing_shape().unwrap();
    assert_eq!(
        live.geometry,
        Geometry::PolyLine(vec![(10.0, 10.0), (110.0, 10.0), (110.0, 60.0)])
    );
    // A click on another page does nothing.
    click(&mut edit, kind, 1, 50.0, 50.0);
    click(&mut edit, kind, 0, 110.0, 60.0);
    // Backspace takes the last vertex back.
    edit.measure_back();
    click(&mut edit, kind, 0, 110.0, 60.0);
    assert!(edit.measure_finish());
    run(&mut edit, &mut session);
    assert!(!edit.measuring());
    let made = shapes(&edit);
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].kind(), ShapeKind::Perimeter);
    let Geometry::PolyLine(points) = &made[0].geometry else {
        panic!()
    };
    assert_eq!(points.len(), 3);
    // 150 points at 1:1 in mm.
    assert_eq!(made[0].comment, Scale::paper(Unit::Mm).length_text(points));
    // One step to undo.
    edit.undo();
    run(&mut edit, &mut session);
    assert!(shapes(&edit).is_empty());
}

#[test]
fn escape_drops_what_is_placed_and_an_area_needs_three_vertices() {
    let (mut edit, mut session) = ready();
    let kind = ShapeKind::Area;
    click(&mut edit, kind, 0, 10.0, 10.0);
    click(&mut edit, kind, 0, 110.0, 10.0);
    // Two vertices are no area: finishing changes nothing and the placing goes on.
    assert!(!edit.measure_finish());
    assert!(edit.measuring());
    assert!(edit.cancel_measure());
    assert!(!edit.measuring());
    run(&mut edit, &mut session);
    assert!(shapes(&edit).is_empty());
    for (x, y) in [(10.0, 10.0), (110.0, 10.0), (110.0, 60.0)] {
        click(&mut edit, kind, 0, x, y);
    }
    // The live caption of an area shows from three points only.
    assert!(edit.placing_shape().unwrap().measure.is_some());
    assert!(edit.measure_finish());
    run(&mut edit, &mut session);
    let made = shapes(&edit);
    assert_eq!(made[0].kind(), ShapeKind::Area);
    assert_eq!(
        made[0].comment,
        "2500.0 mm²".replace("2500.0", &{
            let Geometry::Polygon(p) = &made[0].geometry else {
                panic!()
            };
            format!("{:.1}", Scale::paper(Unit::Mm).area(p))
        })
    );
}

#[test]
fn shift_keeps_a_vertex_at_45_degrees() {
    let (mut edit, _session) = ready();
    click(&mut edit, ShapeKind::Perimeter, 0, 10.0, 10.0);
    edit.measure_click(
        ShapeKind::Perimeter,
        (0, 100.0, 40.0),
        PAGE,
        ShapeStyle::default(),
        3.0,
        true,
    );
    let live = edit.placing_shape().unwrap();
    let Geometry::PolyLine(p) = live.geometry else {
        panic!()
    };
    let (dx, dy) = (p[1].0 - p[0].0, p[1].1 - p[0].1);
    assert!(dx.abs() < 0.01 || dy.abs() < 0.01 || (dx.abs() - dy.abs()).abs() < 0.01);
}

#[test]
fn nothing_is_started_before_the_session_is_there() {
    let mut edit = DocEdit {
        phase: Phase::Preparing,
        ..DocEdit::default()
    };
    click(&mut edit, ShapeKind::Perimeter, 0, 10.0, 10.0);
    assert!(!edit.measuring());
    edit.shape_press(
        0,
        10.0,
        10.0,
        3.0,
        ShapeKind::Distance,
        ShapeStyle::default(),
    );
    assert!(edit.shaping().is_none());
    assert!(!edit.take_measure_denied());
    // A file that cannot be edited is told about once.
    let mut edit = DocEdit::default();
    edit.failure = Some(crate::pdf::edit::EditError::Damaged);
    assert!(!edit.measure_may_start());
    assert!(edit.take_measure_denied());
    assert!(!edit.take_measure_denied());
}

#[test]
fn the_scale_comes_from_the_most_specific_place() {
    let (mut edit, mut session) = ready();
    edit.set_measure_unit(Unit::Cm);
    // Nothing known: the paper, in the unit chosen.
    let s = edit.scale_at(0, 5.0, 5.0);
    assert_eq!(s.unit, Unit::Cm);
    assert!((s.mm_per_point - crate::pdf::measure::MM_PER_POINT).abs() < 1e-12);
    // The scale of an earlier measurement of the document.
    let mut other = Shape {
        page: 0,
        geometry: Geometry::Line {
            from: (0.0, 0.0),
            to: (50.0, 0.0),
            arrow: false,
        },
        style: ShapeStyle::default(),
        comment: String::new(),
        measure: Some(hundred()),
    };
    other.comment = "x".into();
    edit.add(vec![Annot::Shape(other)]);
    run(&mut edit, &mut session);
    assert!((edit.scale_at(0, 5.0, 5.0).mm_per_point - hundred().mm_per_point).abs() < 1e-9);
    // The calibration of the document wins over it, that of the page over both.
    let doc = Scale::calibrated(10.0, 2.0, Unit::M).unwrap();
    edit.calibrate(None, doc);
    assert!((edit.scale_at(0, 5.0, 5.0).mm_per_point - doc.mm_per_point).abs() < 1e-9);
    let page = Scale::calibrated(10.0, 3.0, Unit::M).unwrap();
    edit.calibrate(Some(0), page);
    assert!((edit.scale_at(0, 5.0, 5.0).mm_per_point - page.mm_per_point).abs() < 1e-9);
    // Another page still has the document's.
    assert!((edit.scale_at(1, 5.0, 5.0).mm_per_point - doc.mm_per_point).abs() < 1e-9);
    // Calibrating the whole document forgets the pages.
    edit.calibrate(None, doc);
    assert!((edit.scale_at(0, 5.0, 5.0).mm_per_point - doc.mm_per_point).abs() < 1e-9);
    // Existing measurements are not touched.
    assert_eq!(shapes(&edit)[0].measure, Some(hundred()));
}

#[test]
fn a_viewport_of_the_file_is_used_below_a_calibration() {
    use crate::pdf::measure::Viewport;
    use crate::pdf::text::TextRect;
    let (mut edit, _session) = ready();
    let vp = Viewport {
        bbox: TextRect {
            x0: 0.0,
            y0: 0.0,
            x1: 100.0,
            y1: 100.0,
        },
        scale: hundred(),
    };
    let mut info = EditInfo::default();
    info.viewports.insert(0, vec![vp]);
    let mut fresh = DocEdit::default();
    fresh.ready(info);
    assert!((fresh.scale_at(0, 50.0, 50.0).mm_per_point - hundred().mm_per_point).abs() < 1e-9);
    // Outside the viewport: the paper.
    assert!(
        (fresh.scale_at(0, 150.0, 50.0).mm_per_point - crate::pdf::measure::MM_PER_POINT).abs()
            < 1e-9
    );
    fresh.calibrate(Some(0), Scale::paper(Unit::In));
    assert!(
        (fresh.scale_at(0, 50.0, 50.0).mm_per_point - crate::pdf::measure::MM_PER_POINT).abs()
            < 1e-9
    );
    let _ = &mut edit;
}

#[test]
fn a_distance_is_drawn_like_a_line_and_its_text_follows_its_value() {
    let (mut edit, mut session) = ready();
    edit.set_measure_unit(Unit::M);
    edit.calibrate(None, hundred());
    edit.shape_press(
        0,
        10.0,
        10.0,
        3.0,
        ShapeKind::Distance,
        ShapeStyle::default(),
    );
    edit.shape_drag(0, 110.0, 10.0, PAGE, false);
    edit.shape_release();
    run(&mut edit, &mut session);
    let made = shapes(&edit);
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].kind(), ShapeKind::Distance);
    assert_eq!(made[0].comment, "10.00 m");
    // Dragging an end changes the value and the text with it (it still was the read-out).
    let key = *edit.current().notes.keys().next().unwrap();
    edit.pick(Some(key));
    edit.shape_press(
        0,
        110.0,
        10.0,
        3.0,
        ShapeKind::Distance,
        ShapeStyle::default(),
    );
    edit.shape_drag(0, 60.0, 10.0, PAGE, false);
    edit.shape_release();
    run(&mut edit, &mut session);
    assert_eq!(shapes(&edit)[0].comment, "5.00 m");
    // A text the user wrote stays.
    let mut written = shapes(&edit)[0].clone();
    written.comment = "the wall".into();
    edit.change(Some(key), Some(Annot::Shape(written)));
    run(&mut edit, &mut session);
    edit.shape_press(
        0,
        60.0,
        10.0,
        3.0,
        ShapeKind::Distance,
        ShapeStyle::default(),
    );
    edit.shape_drag(0, 90.0, 10.0, PAGE, false);
    edit.shape_release();
    run(&mut edit, &mut session);
    assert_eq!(shapes(&edit)[0].comment, "the wall");
}

#[test]
fn the_calibration_line_needs_a_length_and_waits_for_its_window() {
    let (mut edit, _session) = ready();
    edit.calibrate_press(0, 10.0, 10.0);
    assert!(!edit.calibrate_release(), "no length, no window");
    assert!(edit.calibration_line().is_none());
    edit.calibrate_press(0, 10.0, 10.0);
    edit.calibrate_drag(0, 110.0, 10.0, PAGE, false);
    assert!(edit.calibrate_release());
    let line = edit.calibration_line().unwrap();
    assert!(line.done);
    assert!((edit.calibration_points().unwrap() - 100.0).abs() < 1e-3);
    // Another tool or Escape does not take the line from under the open window.
    edit.cancel_measure();
    assert!(edit.calibration_line().is_some());
    edit.clear_calibration_line();
    assert!(edit.calibration_line().is_none());
}

#[test]
fn an_unfinished_calibration_line_survives_only_what_it_should() {
    let (mut edit, _session) = ready();
    edit.calibrate_press(0, 10.0, 10.0);
    // What the app does every frame while the Calibrate tool is the tool: nothing to the line.
    edit.cancel_placing();
    assert!(edit.calibration_line().is_some());
    edit.calibrate_drag(0, 90.0, 10.0, PAGE, false);
    assert!(edit.calibrate_release());
    // Another tool or document drops a line that is still drawn, not one waiting for its window.
    edit.drop_calibration_drawing();
    assert!(edit.calibration_line().is_some());
    edit.clear_calibration_line();
    edit.calibrate_press(0, 10.0, 10.0);
    edit.drop_calibration_drawing();
    assert!(edit.calibration_line().is_none());
}
