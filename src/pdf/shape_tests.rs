use super::*;

const PAGE: (f32, f32) = (200.0, 100.0);

fn shape(geometry: Geometry) -> Shape {
    Shape {
        page: 0,
        geometry,
        style: ShapeStyle::default(),
        comment: String::new(),
        measure: None,
    }
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> TextRect {
    TextRect { x0, y0, x1, y1 }
}

#[test]
fn a_drawn_box_is_the_same_from_any_corner() {
    let kind = ShapeKind::Rectangle;
    let want = Geometry::Rectangle(rect(10.0, 20.0, 50.0, 60.0));
    assert_eq!(drawn(kind, (10.0, 20.0), (50.0, 60.0), PAGE, false), want);
    assert_eq!(drawn(kind, (50.0, 60.0), (10.0, 20.0), PAGE, false), want);
    // Kept on the page.
    assert_eq!(
        drawn(ShapeKind::Oval, (190.0, 90.0), (500.0, 500.0), PAGE, false),
        Geometry::Oval(rect(190.0, 90.0, 200.0, 100.0))
    );
}

#[test]
fn shift_draws_squares_and_angles_of_45_degrees() {
    // The longer side wins, limited by the page.
    assert_eq!(
        drawn(ShapeKind::Rectangle, (10.0, 10.0), (50.0, 20.0), PAGE, true),
        Geometry::Rectangle(rect(10.0, 10.0, 50.0, 50.0))
    );
    assert_eq!(
        drawn(ShapeKind::Oval, (10.0, 80.0), (90.0, 90.0), PAGE, true),
        Geometry::Oval(rect(10.0, 80.0, 30.0, 100.0))
    );
    let Geometry::Line { to, arrow, .. } =
        drawn(ShapeKind::Arrow, (10.0, 10.0), (60.0, 14.0), PAGE, true)
    else {
        panic!("not a line");
    };
    assert!(arrow);
    assert_eq!(to, (60.0, 10.0));
}

#[test]
fn a_click_is_no_shape() {
    let dot = shape(drawn(
        ShapeKind::Line,
        (10.0, 10.0),
        (11.0, 11.0),
        PAGE,
        false,
    ));
    assert!(!dot.worth_keeping());
    let flat = shape(Geometry::Rectangle(rect(10.0, 10.0, 90.0, 11.0)));
    assert!(!flat.worth_keeping() && !flat.is_empty());
}

#[test]
fn a_level_line_still_has_an_area() {
    let line = shape(Geometry::Line {
        from: (10.0, 10.0),
        to: (50.0, 10.0),
        arrow: false,
    });
    assert!(!line.bounds().is_empty() && !line.is_empty());
}

#[test]
fn a_frame_is_hit_on_its_outline_only_unless_filled() {
    let mut frame = shape(Geometry::Rectangle(rect(10.0, 10.0, 100.0, 80.0)));
    assert!(frame.hit(10.0, 40.0) && frame.hit(97.0, 40.0) && frame.hit(8.0, 40.0));
    assert!(!frame.hit(50.0, 40.0) && !frame.hit(200.0, 40.0));
    frame.style.fill = Some([0; 3]);
    assert!(frame.hit(50.0, 40.0));
    let mut oval = shape(Geometry::Oval(rect(10.0, 10.0, 110.0, 70.0)));
    // The corner of the box is outside the oval.
    assert!(oval.hit(10.0, 40.0) && !oval.hit(12.0, 12.0) && !oval.hit(60.0, 40.0));
    oval.style.fill = Some([0; 3]);
    assert!(oval.hit(60.0, 40.0));
    let line = shape(Geometry::Line {
        from: (0.0, 0.0),
        to: (100.0, 100.0),
        arrow: true,
    });
    assert!(line.hit(50.0, 52.0) && !line.hit(50.0, 70.0) && !line.hit(120.0, 120.0));
}

#[test]
fn a_stroke_is_sampled_simplified_and_hit() {
    let start = drawn(ShapeKind::Pencil, (10.0, 10.0), (10.0, 10.0), PAGE, false);
    let mut ink = shape(start);
    assert!(!ink.worth_keeping(), "a single point");
    for i in 1..=40 {
        ink.extend_stroke((10.0 + i as f32, 10.0), PAGE);
        // Nearer than a sample step: not kept.
        ink.extend_stroke((10.1 + i as f32, 10.0), PAGE);
    }
    ink.extend_stroke((50.0, 500.0), PAGE);
    let Geometry::Ink(strokes) = &ink.geometry else {
        panic!("not ink");
    };
    assert_eq!(strokes[0].len(), 42);
    ink.simplify_strokes();
    assert_eq!(
        ink.geometry,
        Geometry::Ink(vec![vec![(10.0, 10.0), (50.0, 10.0), (50.0, 100.0)]])
    );
    assert!(ink.hit(30.0, 11.0) && ink.hit(50.0, 60.0) && !ink.hit(30.0, 40.0));
    assert_eq!(ink.bounds(), rect(8.0, 8.0, 52.0, 102.0));
    assert!(simplify(&[], 1.0).is_empty());
}

#[test]
fn a_drawing_is_moved_and_stretched_by_its_box() {
    let ink = shape(Geometry::Ink(vec![vec![(10.0, 10.0), (30.0, 20.0)]]));
    assert_eq!(ink.handles().len(), 8);
    let moved = ink.dragged(Grab::Move, 5.0, 0.0, PAGE, false);
    assert_eq!(
        moved.geometry,
        Geometry::Ink(vec![vec![(15.0, 10.0), (35.0, 20.0)]])
    );
    // The bounds are 8..32 by 8..22: twice as wide inside them.
    let wide = ink.dragged(Grab::Side { x: 1, y: 0 }, 20.0, 0.0, PAGE, false);
    assert_eq!(
        wide.geometry,
        Geometry::Ink(vec![vec![(10.0, 10.0), (50.0, 20.0)]])
    );
    // A level stroke has no height to scale.
    let level = shape(Geometry::Ink(vec![vec![(10.0, 10.0), (30.0, 10.0)]]));
    let tall = level.dragged(Grab::Side { x: 0, y: 1 }, 0.0, 30.0, PAGE, false);
    assert_eq!(tall.geometry, level.geometry);
}

#[test]
fn handles_resize_and_move_within_the_page() {
    let square = shape(Geometry::Rectangle(rect(10.0, 10.0, 50.0, 50.0)));
    assert_eq!(square.handles().len(), 8);
    let corner = square.handle_at(51.0, 49.0, 3.0);
    assert_eq!(corner, Some(Grab::Side { x: 1, y: 1 }));
    let bigger = square.dragged(Grab::Side { x: 1, y: 1 }, 10.0, 500.0, PAGE, false);
    assert_eq!(
        bigger.geometry,
        Geometry::Rectangle(rect(10.0, 10.0, 60.0, 100.0))
    );
    // Never turned inside out.
    let thin = square.dragged(Grab::Side { x: -1, y: 0 }, 500.0, 0.0, PAGE, false);
    assert_eq!(
        thin.geometry,
        Geometry::Rectangle(rect(46.0, 10.0, 50.0, 50.0))
    );
    let moved = square.dragged(Grab::Move, -100.0, 5.0, PAGE, false);
    assert_eq!(
        moved.geometry,
        Geometry::Rectangle(rect(0.0, 15.0, 40.0, 55.0))
    );
    let line = shape(Geometry::Line {
        from: (10.0, 10.0),
        to: (50.0, 30.0),
        arrow: false,
    });
    let turned = line.dragged(Grab::To, 0.0, -18.0, PAGE, true);
    assert_eq!(
        turned.geometry,
        Geometry::Line {
            from: (10.0, 10.0),
            to: (50.0, 10.0),
            arrow: false
        }
    );
    let moved = line.dragged(Grab::Move, 500.0, 0.0, PAGE, false);
    assert_eq!(
        moved.geometry,
        Geometry::Line {
            from: (160.0, 10.0),
            to: (200.0, 30.0),
            arrow: false
        }
    );
}

fn measured(geometry: Geometry) -> Shape {
    Shape {
        measure: Some(crate::pdf::measure::Scale::paper(
            crate::pdf::measure::Unit::Mm,
        )),
        ..shape(geometry)
    }
}

#[test]
fn the_kinds_of_measurements_are_told_apart() {
    let line = measured(Geometry::Line {
        from: (0.0, 0.0),
        to: (50.0, 0.0),
        arrow: false,
    });
    assert_eq!(line.kind(), ShapeKind::Distance);
    assert_eq!(
        measured(Geometry::PolyLine(vec![(0.0, 0.0), (9.0, 9.0)])).kind(),
        ShapeKind::Perimeter
    );
    assert_eq!(
        measured(Geometry::Polygon(vec![(0.0, 0.0), (9.0, 0.0), (9.0, 9.0)])).kind(),
        ShapeKind::Area
    );
    // A line without a scale is a plain line.
    let plain = Shape {
        measure: None,
        ..line
    };
    assert_eq!(plain.kind(), ShapeKind::Line);
    for kind in [ShapeKind::Distance, ShapeKind::Perimeter, ShapeKind::Area] {
        assert!(kind.is_measure());
        assert_eq!(ShapeKind::from_id(kind.id()), Some(kind));
    }
    assert!(ShapeKind::Area.fills() && !ShapeKind::Perimeter.fills());
    assert!(ShapeKind::Perimeter.is_placed() && ShapeKind::Area.is_placed());
    assert!(!ShapeKind::Distance.is_placed());
}

#[test]
fn a_polygon_is_hit_on_its_edges_and_inside_when_it_is_filled() {
    let mut area = measured(Geometry::Polygon(vec![
        (20.0, 20.0),
        (180.0, 20.0),
        (100.0, 90.0),
    ]));
    assert!(area.hit(100.0, 20.0), "an edge");
    assert!(!area.hit(50.0, 26.0), "inside, not filled");
    area.style.fill = Some([0, 0, 255]);
    assert!(area.hit(50.0, 26.0), "inside, filled");
    assert!(!area.hit(5.0, 5.0));
    let perimeter = measured(Geometry::PolyLine(vec![(20.0, 20.0), (180.0, 20.0)]));
    assert!(perimeter.hit(100.0, 20.0));
    assert!(!perimeter.hit(100.0, 60.0));
}

#[test]
fn every_vertex_is_a_handle_and_dragging_one_moves_only_it() {
    let points = vec![(20.0, 20.0), (80.0, 20.0), (80.0, 70.0)];
    let s = measured(Geometry::PolyLine(points.clone()));
    let handles = s.handles();
    for (i, p) in points.iter().enumerate() {
        assert!(handles.contains(&(Grab::Vertex(i), *p)), "{i}");
    }
    assert_eq!(s.handle_at(80.5, 20.5, 3.0), Some(Grab::Vertex(1)));
    let moved = s.dragged(Grab::Vertex(1), 10.0, 5.0, PAGE, false);
    assert_eq!(
        moved.geometry,
        Geometry::PolyLine(vec![(20.0, 20.0), (90.0, 25.0), (80.0, 70.0)])
    );
    // The whole shape moves with Grab::Move and stays on the page.
    let all = s.dragged(Grab::Move, 1000.0, 0.0, PAGE, false);
    let Geometry::PolyLine(p) = all.geometry else {
        panic!()
    };
    assert!(p.iter().all(|q| q.0 <= PAGE.0));
    assert!(
        (p[1].0 - p[0].0 - 60.0).abs() < 0.01,
        "the shape keeps its form"
    );
}

#[test]
fn the_bounds_hold_the_vertices_and_the_caption() {
    let s = measured(Geometry::PolyLine(vec![(20.0, 20.0), (40.0, 20.0)]));
    let b = s.bounds();
    let c = crate::pdf::shape_measure::caption(&s).unwrap().rect;
    assert!(b.x0 <= 20.0 && b.x1 >= 40.0);
    assert!(b.x0 <= c.x0 && b.x1 >= c.x1 && b.y0 <= c.y0 && b.y1 >= c.y1);
    // A polyline with one vertex is nothing.
    assert!(measured(Geometry::PolyLine(vec![(1.0, 1.0)])).is_empty());
    assert!(!measured(Geometry::PolyLine(vec![(1.0, 1.0), (50.0, 50.0)])).is_empty());
}
