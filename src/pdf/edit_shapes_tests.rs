//! Shape drawing tests (moved out of `markup_tests.rs`, #171).
use super::*;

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
                Geometry::PolyLine(_) | Geometry::Polygon(_) => unreachable!("not in this list"),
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
