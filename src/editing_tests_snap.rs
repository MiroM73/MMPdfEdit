//! Snapping of the measuring tools (#200): a click near a point of the page content gives
//! exactly that point, Shift and Alt switch it off, and the points of a page that changed are
//! not kept.

use super::*;
use crate::pdf::shape::{Geometry, Shape, ShapeKind, ShapeStyle};

fn points() -> Vec<(f32, f32)> {
    vec![(100.0, 100.0), (180.0, 100.0), (180.0, 140.0)]
}

/// A document whose page 0 has the points, snapping on with a reach of 8 points.
fn snapping() -> (DocEdit, crate::pdf::edit::EditSession) {
    let (mut edit, session) = ready();
    edit.set_measure_snap(true);
    edit.set_snap_aim(false, 8.0);
    edit.snap_asked(0);
    edit.snap_received(0, Some(points()));
    (edit, session)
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

#[test]
fn the_nearest_point_within_reach_wins() {
    let list = points();
    assert_eq!(
        crate::editing::snap::snap(&list, (103.0, 98.0), 8.0),
        Some((100.0, 100.0))
    );
    assert_eq!(
        crate::editing::snap::snap(&list, (178.0, 125.0), 25.0),
        Some((180.0, 140.0))
    );
    assert_eq!(crate::editing::snap::snap(&list, (140.0, 100.0), 8.0), None);
    assert_eq!(crate::editing::snap::snap(&[], (1.0, 1.0), 8.0), None);
}

#[test]
fn a_click_near_a_corner_gives_the_corner_and_with_shift_it_does_not() {
    let (mut edit, mut session) = snapping();
    let kind = ShapeKind::Perimeter;
    let style = ShapeStyle::default();
    edit.measure_click(kind, (0, 103.0, 96.0), PAGE, style, 3.0, false);
    edit.measure_hover(0, 183.0, 103.0, false);
    // The marker shows where a click would go.
    assert_eq!(edit.snap_marker(), Some((0, (180.0, 100.0))));
    edit.measure_click(kind, (0, 183.0, 103.0), PAGE, style, 3.0, false);
    // Shift: the pointer is used as it is (turned to 45 degrees), and the marker goes.
    edit.set_snap_aim(true, 8.0);
    edit.measure_click(kind, (0, 181.0, 138.0), PAGE, style, 3.0, true);
    assert_eq!(edit.snap_marker(), None);
    assert!(edit.measure_finish());
    super::run(&mut edit, &mut session);
    let made = shapes(&edit);
    let Geometry::PolyLine(p) = &made[0].geometry else {
        panic!()
    };
    assert_eq!(p[0], (100.0, 100.0));
    assert_eq!(p[1], (180.0, 100.0));
    assert_ne!(p[2], (180.0, 140.0));
}

#[test]
fn alt_and_the_setting_switch_snapping_off() {
    let (mut edit, _session) = snapping();
    edit.set_snap_aim(true, 8.0);
    edit.calibrate_press(0, 102.0, 101.0);
    assert_eq!(edit.calibration_line().unwrap().from, (102.0, 101.0));
    edit.cancel_measure();
    edit.set_snap_aim(false, 8.0);
    edit.set_measure_snap(false);
    edit.calibrate_press(0, 102.0, 101.0);
    assert_eq!(edit.calibration_line().unwrap().from, (102.0, 101.0));
    edit.set_measure_snap(true);
    edit.calibrate_press(0, 102.0, 101.0);
    assert_eq!(edit.calibration_line().unwrap().from, (100.0, 100.0));
    edit.calibrate_drag(0, 183.0, 138.0, PAGE, false);
    assert_eq!(edit.calibration_line().unwrap().to, (180.0, 140.0));
}

#[test]
fn a_distance_and_its_handle_snap_but_moving_it_does_not() {
    let (mut edit, mut session) = snapping();
    let style = ShapeStyle::default();
    edit.shape_press(0, 103.0, 99.0, 3.0, ShapeKind::Distance, style);
    edit.shape_drag(0, 177.0, 103.0, PAGE, false);
    edit.shape_release();
    super::run(&mut edit, &mut session);
    let Geometry::Line { from, to, .. } = shapes(&edit)[0].geometry else {
        panic!()
    };
    assert_eq!((from, to), ((100.0, 100.0), (180.0, 100.0)));
    // The end handle dragged to near the other corner.
    let key = *edit.current().notes.keys().next().unwrap();
    edit.pick(Some(key));
    edit.shape_press(0, 180.0, 100.0, 3.0, ShapeKind::Distance, style);
    edit.shape_drag(0, 178.0, 137.0, PAGE, false);
    edit.shape_release();
    super::run(&mut edit, &mut session);
    let Geometry::Line { to, .. } = shapes(&edit)[0].geometry else {
        panic!()
    };
    assert_eq!(to, (180.0, 140.0));
    // The whole shape moved: no snapping, the move is the pointer's.
    edit.shape_press(0, 140.0, 120.0, 3.0, ShapeKind::Distance, style);
    edit.shape_drag(0, 150.0, 120.0, PAGE, false);
    edit.shape_release();
    super::run(&mut edit, &mut session);
    let Geometry::Line { from, to, .. } = shapes(&edit)[0].geometry else {
        panic!()
    };
    assert_eq!((from, to), ((110.0, 100.0), (190.0, 140.0)));
}

#[test]
fn the_points_are_asked_for_once_and_forgotten_with_the_pages() {
    let (mut edit, _session) = ready();
    edit.set_measure_snap(true);
    edit.set_snap_aim(false, 8.0);
    assert_eq!(edit.snap_wanted(), None);
    edit.measure_hover(0, 5.0, 5.0, false);
    assert_eq!(edit.snap_wanted(), Some(0));
    edit.snap_asked(0);
    edit.measure_hover(0, 6.0, 5.0, false);
    assert_eq!(edit.snap_wanted(), None, "asked, not asked again");
    // The pages are changed while the answer is on its way: it is thrown away.
    edit.snap_reset();
    edit.measure_hover(0, 6.0, 5.0, false);
    assert_eq!(edit.snap_wanted(), Some(0));
    edit.snap_received(0, Some(points()));
    edit.measure_hover(0, 101.0, 100.0, false);
    assert_eq!(edit.snap_marker(), None);
    edit.snap_asked(0);
    edit.snap_received(0, Some(points()));
    edit.measure_hover(0, 101.0, 100.0, false);
    assert_eq!(edit.snap_marker(), Some((0, (100.0, 100.0))));
    // A page that could not be read is not asked for again.
    edit.snap_page_changed(0);
    edit.measure_hover(0, 101.0, 100.0, false);
    edit.snap_asked(0);
    edit.snap_received(0, None);
    edit.measure_hover(0, 101.0, 100.0, false);
    assert_eq!(edit.snap_wanted(), None);
    assert_eq!(edit.snap_marker(), None);
}
