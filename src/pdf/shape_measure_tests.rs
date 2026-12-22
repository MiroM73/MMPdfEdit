use super::*;
use crate::pdf::measure::{Scale, Unit};
use crate::pdf::shape::ShapeStyle;

fn shape(geometry: Geometry) -> Shape {
    Shape {
        page: 0,
        geometry,
        style: ShapeStyle {
            width: 1.0,
            ..ShapeStyle::default()
        },
        comment: String::new(),
        measure: Some(Scale::paper(Unit::Mm)),
    }
}

fn line(a: Point, b: Point) -> Shape {
    shape(Geometry::Line {
        from: a,
        to: b,
        arrow: false,
    })
}

#[test]
fn the_readout_is_computed_from_geometry_and_scale() {
    let l = line((0.0, 0.0), (72.0, 0.0));
    assert_eq!(readout(&l).unwrap(), "25.4 mm");
    let mut poly = shape(Geometry::PolyLine(vec![
        (0.0, 0.0),
        (72.0, 0.0),
        (72.0, 72.0),
    ]));
    assert_eq!(readout(&poly).unwrap(), "50.8 mm");
    let area = shape(Geometry::Polygon(vec![
        (0.0, 0.0),
        (72.0, 0.0),
        (72.0, 72.0),
        (0.0, 72.0),
    ]));
    assert_eq!(readout(&area).unwrap(), "645.2 mm²");
    // No scale, no measurement.
    poly.measure = None;
    assert!(readout(&poly).is_none());
    assert!(caption(&poly).is_none());
    let rect = Shape {
        measure: Some(Scale::paper(Unit::Mm)),
        ..shape(Geometry::Rectangle(TextRect {
            x0: 0.0,
            y0: 0.0,
            x1: 1.0,
            y1: 1.0,
        }))
    };
    assert!(readout(&rect).is_none());
}

#[test]
fn the_superscript_two_is_one_byte_in_an_octal_escape() {
    assert_eq!(winansi("12.5 m²"), b"12.5 m\xB2".to_vec());
    let literal = literal(&winansi("m²"));
    assert_eq!(literal, "(m\\262)");
    assert!(literal.is_ascii());
    // Parentheses and backslashes are escaped, odd characters do not break the string.
    assert_eq!(literal_of("a(b)\\"), "(a\\(b\\)\\\\)");
    let odd = literal_of("é\u{1F600}");
    assert!(odd.is_ascii() && odd.starts_with('(') && odd.ends_with(')'));
}

fn literal_of(text: &str) -> String {
    literal(&winansi(text))
}

#[test]
fn a_caption_sits_in_the_middle_of_a_long_line() {
    let l = line((10.0, 50.0), (210.0, 50.0));
    let c = caption(&l).unwrap();
    let mid = ((c.rect.x0 + c.rect.x1) / 2.0, (c.rect.y0 + c.rect.y1) / 2.0);
    assert!((mid.0 - 110.0).abs() < 0.01 && (mid.1 - 50.0).abs() < 0.01);
    assert_eq!(c.size, 10.0);
    assert!(c.rect.x0 < c.origin.0 && c.origin.0 < c.rect.x1);
}

#[test]
fn a_caption_goes_beside_a_short_line_and_clears_it() {
    for (a, b) in [
        ((100.0, 100.0), (110.0, 100.0)),
        ((100.0, 100.0), (100.0, 110.0)),
        ((100.0, 100.0), (108.0, 108.0)),
        ((100.0, 100.0), (100.0, 100.0)),
    ] {
        let l = line(a, b);
        let c = caption(&l).unwrap();
        // The box does not hold the middle of the line.
        let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        let inside =
            mid.0 > c.rect.x0 && mid.0 < c.rect.x1 && mid.1 > c.rect.y0 && mid.1 < c.rect.y1;
        assert!(!inside, "{a:?}-{b:?}: {:?}", c.rect);
        // And it is not far away.
        assert!((c.rect.y0 - mid.1).abs() < 40.0 && (c.rect.x0 - mid.0).abs() < 60.0);
    }
}

#[test]
fn a_perimeter_caption_is_on_the_longest_segment_and_an_area_one_in_the_middle() {
    let p = shape(Geometry::PolyLine(vec![
        (10.0, 10.0),
        (30.0, 10.0),
        (230.0, 10.0),
        (230.0, 40.0),
    ]));
    let c = caption(&p).unwrap();
    let mid = (c.rect.x0 + c.rect.x1) / 2.0;
    assert!((mid - 130.0).abs() < 0.01);
    let a = shape(Geometry::Polygon(vec![
        (0.0, 0.0),
        (200.0, 0.0),
        (200.0, 100.0),
        (0.0, 100.0),
    ]));
    let c = caption(&a).unwrap();
    let centre = ((c.rect.x0 + c.rect.x1) / 2.0, (c.rect.y0 + c.rect.y1) / 2.0);
    assert!((centre.0 - 100.0).abs() < 0.01 && (centre.1 - 50.0).abs() < 0.01);
    // No area: the middle of the box of the points, no panic.
    let flat = shape(Geometry::Polygon(vec![
        (0.0, 0.0),
        (100.0, 0.0),
        (50.0, 0.0),
    ]));
    let c = caption(&flat).unwrap();
    assert!(c.rect.x0.is_finite() && ((c.rect.x0 + c.rect.x1) / 2.0 - 50.0).abs() < 0.01);
    // One point, nothing at all.
    assert!(caption(&shape(Geometry::Polygon(vec![(5.0, 5.0)]))).is_some());
    assert!(caption(&shape(Geometry::Polygon(vec![]))).is_none());
    assert!(caption(&shape(Geometry::PolyLine(vec![(1.0, 1.0)]))).is_none());
}

#[test]
fn the_text_grows_with_the_line() {
    assert_eq!(font_size(1.0), 10.0);
    assert_eq!(font_size(4.0), 16.0);
    let mut thick = line((0.0, 0.0), (300.0, 0.0));
    thick.style.width = 4.0;
    assert_eq!(caption(&thick).unwrap().size, 16.0);
}

#[test]
fn the_content_draws_a_box_and_the_text() {
    let page = PageGeometry::new(
        crate::pdf::annot::UserRect::new(0.0, 0.0, 300.0, 200.0),
        None,
        crate::pdf::annot::Rotation::Quarter,
    );
    let c = caption(&line((10.0, 50.0), (110.0, 50.0))).unwrap();
    let text = content(&c, page, [0, 0, 255]);
    assert!(text.contains("BT") && text.contains("Tj") && text.contains(" re f"));
    assert!(text.contains(&format!("/{FONT} ")));
    let mut res = Dictionary::new();
    resources(&mut res);
    assert!(res.get(b"Font").is_ok());
}

#[test]
fn the_group_separator_is_a_no_break_space_of_the_width_of_a_space() {
    let bytes = winansi("12\u{a0}433.0 mm");
    assert_eq!(bytes[2], 0xA0);
    assert_eq!(literal(&bytes[2..3]), "(\\240)");
    assert_eq!(width_of(0xA0), width_of(b' '));
    assert!(is_readout("12433.0 mm", "12\u{a0}433.0 mm"));
    assert!(is_readout("12\u{a0}433.0 mm", "12\u{a0}433.0 mm"));
    assert!(!is_readout("the wall", "12\u{a0}433.0 mm"));
}
