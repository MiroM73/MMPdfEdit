use super::*;
use crate::pdf::annot::PageGeometry;
use lopdf::dictionary;

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6 * b.abs().max(1.0)
}

fn doc_with(measure: Dictionary) -> (Document, Object) {
    (Document::with_version("1.7"), Object::Dictionary(measure))
}

fn format(unit: &str, c: Object) -> Object {
    Object::Dictionary(dictionary! {
        "Type" => "NumberFormat",
        "U" => Object::string_literal(unit),
        "C" => c,
    })
}

fn rl(x: Vec<Object>, d: Vec<Object>) -> Dictionary {
    let mut dict = dictionary! { "Type" => "Measure", "Subtype" => "RL", "X" => x };
    if !d.is_empty() {
        dict.set("D", d);
    }
    dict
}

#[test]
fn a_line_calibrated_to_100_mm_measures_100_mm() {
    let scale = Scale::calibrated(200.0, 100.0, Unit::Mm).unwrap();
    let line = [(10.0, 10.0), (210.0, 10.0)];
    assert!(near(scale.length(&line), 100.0));
    assert_eq!(scale.length_text(&line), "100.0 mm");
    // The same scale shown in another unit.
    assert_eq!(scale.with_unit(Unit::Cm).length_text(&line), "10.00 cm");
    // A line of no length, or no value, calibrates nothing.
    assert!(Scale::calibrated(0.0, 5.0, Unit::M).is_none());
    assert!(Scale::calibrated(10.0, 0.0, Unit::M).is_none());
    assert!(Scale::calibrated(10.0, -1.0, Unit::M).is_none());
    assert!(Scale::calibrated(f64::NAN, 1.0, Unit::M).is_none());
    assert!(Scale::calibrated(1.0, f64::INFINITY, Unit::M).is_none());
}

#[test]
fn the_paper_scale_is_one_to_one() {
    let scale = Scale::paper(Unit::In);
    // 72 points are an inch.
    assert!(near(scale.length(&[(0.0, 0.0), (72.0, 0.0)]), 1.0));
    assert!(near(
        Scale::paper(Unit::Mm).length(&[(0.0, 0.0), (0.0, 72.0)]),
        25.4
    ));
}

#[test]
fn the_area_of_a_rectangle_and_of_a_triangle() {
    let scale = Scale::calibrated(100.0, 1.0, Unit::M).unwrap(); // 100 points = 1 m
    let rect = [(0.0, 0.0), (200.0, 0.0), (200.0, 100.0), (0.0, 100.0)];
    assert!(near(scale.area(&rect), 2.0));
    assert_eq!(scale.area_text(&rect), "2.00 m²");
    let triangle = [(0.0, 0.0), (100.0, 0.0), (0.0, 100.0)];
    assert!(near(scale.area(&triangle), 0.5));
    // The order of the corners does not change the sign.
    let mut back = rect;
    back.reverse();
    assert!(near(scale.area(&back), 2.0));
    assert_eq!(scale.area(&[]), 0.0);
    assert_eq!(scale.area(&[(1.0, 1.0)]), 0.0);
}

#[test]
fn units_convert_and_are_labelled() {
    let line = [(0.0, 0.0), (72.0, 0.0)];
    let mm = Scale::paper(Unit::Mm).length(&line);
    for unit in Unit::ALL {
        let there = Scale::paper(unit).length(&line);
        assert!(near(there * unit.mm(), mm), "{unit:?}");
        assert_eq!(Unit::of_label(unit.label()), Some(unit));
    }
    assert_eq!(Unit::Ft.area_label(), "ft²");
    assert_eq!(Unit::Mm.area_label(), "mm²");
    assert_eq!(Scale::paper(Unit::Ft).area_text(&[]), "0.00 ft²");
}

#[test]
fn the_ratio_text_names_the_scale() {
    let scale = Scale::calibrated(72.0, 25.4 * 100.0, Unit::Mm).unwrap();
    assert_eq!(scale.ratio_text(), "1 mm = 100 mm");
    assert_eq!(Scale::paper(Unit::Mm).ratio_text(), "1 mm = 1 mm");
    assert_eq!(Scale::paper(Unit::Cm).ratio_text(), "1 mm = 0.1 cm");
}

#[test]
fn the_labels_programs_use_are_known() {
    for (label, unit) in [
        ("mm", Unit::Mm),
        (" Millimeters ", Unit::Mm),
        ("CM", Unit::Cm),
        ("m", Unit::M),
        ("metre", Unit::M),
        ("in", Unit::In),
        ("\"", Unit::In),
        ("Inches", Unit::In),
        ("ft", Unit::Ft),
        ("'", Unit::Ft),
        ("Feet", Unit::Ft),
    ] {
        assert_eq!(Unit::of_label(label), Some(unit), "{label}");
    }
    for bad in ["", "km", "pt", "yd", "furlong"] {
        assert_eq!(Unit::of_label(bad), None, "{bad}");
    }
}

#[test]
fn a_written_measure_reads_back() {
    for unit in Unit::ALL {
        let scale = Scale::calibrated(37.0, 12.5, unit).unwrap();
        let (doc, object) = doc_with(scale.measure_dict());
        let back = read(&doc, &object).unwrap_or_else(|| panic!("{unit:?}"));
        assert_eq!(back.unit, unit);
        assert!(near(back.mm_per_point, scale.mm_per_point), "{unit:?}");
    }
}

#[test]
fn a_measure_of_another_program_reads_by_the_formula() {
    // 1 point = 0.5 cm: X factor 0.5 with the unit of D, D factor 1.
    let (doc, object) = doc_with(rl(
        vec![format("cm", Object::Real(0.5))],
        vec![format("cm", Object::Integer(1))],
    ));
    let scale = read(&doc, &object).unwrap();
    assert_eq!(scale.unit, Unit::Cm);
    assert!(near(scale.mm_per_point, 5.0));
    // The factors multiply.
    let (doc, object) = doc_with(rl(
        vec![format("in", Object::Real(0.25))],
        vec![format("in", Object::Real(4.0))],
    ));
    let scale = read(&doc, &object).unwrap();
    assert!(near(scale.mm_per_point, 25.4));
    // Without D the unit of X is used.
    let dict = dictionary! { "X" => vec![format("m", Object::Real(0.01))] };
    let (doc, object) = doc_with(dict);
    let scale = read(&doc, &object).unwrap();
    assert_eq!(scale.unit, Unit::M);
    assert!(near(scale.mm_per_point, 10.0));
}

#[test]
fn hostile_or_foreign_measures_are_refused_and_never_panic() {
    let ok_x = || vec![format("mm", Object::Real(1.0))];
    let doc = Document::with_version("1.7");
    // Not a dictionary, an empty one.
    assert!(read(&doc, &Object::Integer(3)).is_none());
    assert!(read(&doc, &Object::Dictionary(Dictionary::new())).is_none());
    let bad: Vec<Dictionary> = vec![
        // Geospatial.
        dictionary! { "Subtype" => "GEO", "X" => ok_x() },
        // A unit nobody knows.
        rl(vec![format("parsec", Object::Real(1.0))], vec![]),
        rl(ok_x(), vec![format("parsec", Object::Real(1.0))]),
        // Not a number, zero, negative, not finite, too big, too small.
        rl(vec![format("mm", Object::Name(b"x".to_vec()))], vec![]),
        rl(vec![format("mm", Object::Real(0.0))], vec![]),
        rl(vec![format("mm", Object::Real(-1.0))], vec![]),
        rl(vec![format("mm", Object::Real(f64::NAN))], vec![]),
        rl(vec![format("mm", Object::Real(f64::INFINITY))], vec![]),
        rl(vec![format("mm", Object::Real(1e300))], vec![]),
        rl(vec![format("mm", Object::Real(1e-300))], vec![]),
        rl(ok_x(), vec![format("mm", Object::Real(0.0))]),
        // X is not an array, an empty one, or holds rubbish.
        dictionary! { "X" => 5 },
        dictionary! { "X" => Vec::<Object>::new() },
        dictionary! { "X" => vec![Object::Integer(1)] },
        // Y differs from X: the scale is not the same both ways.
        {
            let mut d = rl(ok_x(), vec![]);
            d.set("Y", vec![format("mm", Object::Real(2.0))]);
            d
        },
    ];
    for (i, dict) in bad.into_iter().enumerate() {
        assert!(read(&doc, &Object::Dictionary(dict)).is_none(), "case {i}");
    }
    // The same Y is fine.
    let mut same = rl(ok_x(), vec![]);
    same.set("Y", vec![format("mm", Object::Real(1.0))]);
    assert!(read(&doc, &Object::Dictionary(same)).is_some());
}

#[test]
fn the_last_viewport_that_holds_the_point_wins() {
    let rect = |x0, y0, x1, y1| TextRect { x0, y0, x1, y1 };
    let a = Scale::paper(Unit::Mm);
    let b = Scale::calibrated(10.0, 1.0, Unit::M).unwrap();
    let list = [
        Viewport {
            bbox: rect(0.0, 0.0, 100.0, 100.0),
            scale: a,
        },
        Viewport {
            bbox: rect(50.0, 50.0, 80.0, 80.0),
            scale: b,
        },
    ];
    assert_eq!(viewport_scale(&list, 10.0, 10.0), Some(a));
    assert_eq!(viewport_scale(&list, 60.0, 60.0), Some(b));
    assert_eq!(viewport_scale(&list, 150.0, 10.0), None);
    assert_eq!(viewport_scale(&[], 1.0, 1.0), None);
}

#[test]
fn the_viewports_of_a_page_come_in_view_coordinates() {
    let mut doc = Document::with_version("1.7");
    let measure = rl(
        vec![format("m", Object::Real(1.0))],
        vec![format("m", Object::Real(1.0))],
    );
    let vp = dictionary! {
        "Type" => "Viewport",
        "BBox" => vec![10.into(), 20.into(), 110.into(), 70.into()],
        "Measure" => Object::Dictionary(measure),
    };
    let broken = dictionary! { "BBox" => vec![1.into()] };
    let page = dictionary! {
        "VP" => vec![Object::Dictionary(broken), Object::Dictionary(vp), Object::Integer(7)],
    };
    // 200 x 100 page, not turned: the view y is the user y turned over.
    let geometry = PageGeometry::new(
        crate::pdf::annot::UserRect::new(0.0, 0.0, 200.0, 100.0),
        None,
        crate::pdf::annot::Rotation::None,
    );
    let list = viewports(&doc, &page, geometry);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].scale.unit, Unit::M);
    let b = list[0].bbox;
    assert!((b.x0 - 10.0).abs() < 1e-3 && (b.x1 - 110.0).abs() < 1e-3);
    assert!(
        (b.y0 - 30.0).abs() < 1e-3 && (b.y1 - 80.0).abs() < 1e-3,
        "{b:?}"
    );
    // No /VP, a /VP that is no array.
    assert!(viewports(&doc, &Dictionary::new(), geometry).is_empty());
    let odd = dictionary! { "VP" => 3 };
    assert!(viewports(&doc, &odd, geometry).is_empty());
    let _ = &mut doc;
}

#[test]
fn large_values_are_grouped_by_thousands() {
    let mm = Scale::paper(Unit::Mm);
    // 5 digits from the decimal mark on get groups of a no-break space.
    assert_eq!(mm.text(12433862.0, "mm²"), "12\u{a0}433\u{a0}862.0 mm²");
    assert_eq!(mm.text(1234.0, "mm"), "1234.0 mm");
    assert_eq!(mm.text(99999.0, "mm"), "99\u{a0}999.0 mm");
    assert_eq!(mm.text(9999.96, "mm"), "10\u{a0}000.0 mm");
    assert_eq!(
        Scale::paper(Unit::M).text(123456.789, "m"),
        "123\u{a0}456.79 m"
    );
    assert_eq!(ungrouped("12\u{a0}433.0 mm"), "12433.0 mm");
}

#[test]
fn a_ratio_is_typed_as_a_number_or_two() {
    for (text, want) in [
        ("100", 100.0),
        ("1:100", 100.0),
        ("1 : 2,5", 2.5),
        (" 1 :  2.5 ", 2.5),
        ("2:1", 0.5),
        ("0,5", 0.5),
    ] {
        assert_eq!(parse_ratio(text), Some(want), "{text}");
    }
    for bad in [
        "", ":", "1:", ":5", "0", "1:0", "0:5", "-1", "1:-5", "abc", "1:2:3", "inf", "NaN", "1e3",
        "1.2.3", "1,2,3",
    ] {
        assert_eq!(parse_ratio(bad), None, "{bad:?}");
    }
    let scale = Scale::from_ratio(100.0, Unit::M).unwrap();
    assert!((scale.mm_per_point - 100.0 * MM_PER_POINT).abs() < 1e-9);
    assert_eq!(scale.ratio_text(), "1 mm = 0.1 m");
    assert!(Scale::from_ratio(1e30, Unit::Mm).is_none());
    assert!(Scale::from_ratio(0.0, Unit::Mm).is_none());
    assert_eq!(scale.ratio_field().as_deref(), Some("100"));
    assert_eq!(
        Scale::calibrated(100.0, 333.333, Unit::Mm)
            .unwrap()
            .ratio_field(),
        None
    );
}

#[test]
fn the_attribute_of_a_scale_keeps_every_digit() {
    let scale = Scale::calibrated(77.0, 123.456, Unit::Ft).unwrap();
    assert_eq!(Scale::from_attr(&scale.to_attr()), Some(scale));
}
