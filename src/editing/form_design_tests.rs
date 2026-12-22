//! Tests of the geometry helpers of Edit Form (#122).

use super::*;
#[test]
fn a_click_gives_the_usual_size_on_the_page() {
    let page = (300.0, 200.0);
    let r = usual_rect(NewField::Text, (10.0, 20.0), page);
    assert_eq!((r.x0, r.y0, r.x1, r.y1), (10.0, 20.0, 160.0, 40.0));
    // Too near the edge: moved in.
    let r = usual_rect(NewField::List, (290.0, 190.0), page);
    assert_eq!((r.x0, r.y0, r.x1, r.y1), (150.0, 140.0, 300.0, 200.0));
    // A page smaller than the field.
    let r = usual_rect(NewField::Text, (5.0, 5.0), (100.0, 10.0));
    assert_eq!((r.x0, r.x1, r.y1), (0.0, 100.0, 10.0));
}

#[test]
fn the_tools_name_their_kinds() {
    for kind in NewField::ALL {
        assert_eq!(NewField::of_tool(kind.tool_id()), Some(kind));
    }
    assert_eq!(NewField::of_tool("form_edit"), None);
}

#[test]
fn eight_handles() {
    let r = TextRect {
        x0: 0.0,
        y0: 0.0,
        x1: 10.0,
        y1: 20.0,
    };
    let handles = handles_of(&r);
    assert_eq!(handles.len(), 8);
    assert!(handles.contains(&(Grab::Side { x: 1, y: 0 }, (10.0, 10.0))));
}

fn at(x0: f32, y0: f32, x1: f32, y1: f32) -> TextRect {
    TextRect { x0, y0, x1, y1 }
}

const PAGE_SIZE: Point = (300.0, 200.0);

/// The fields a, b, c (keys 1, 2, 3).
fn three() -> Vec<(u32, TextRect)> {
    vec![
        (1, at(10.0, 10.0, 50.0, 30.0)),
        (2, at(100.0, 50.0, 160.0, 90.0)),
        (3, at(200.0, 100.0, 230.0, 120.0)),
    ]
}

fn result(op: Arrange, items: &[(u32, TextRect)], primary: u32) -> Vec<(u32, TextRect)> {
    arrange::arranged(op, items, primary, PAGE_SIZE)
}

#[test]
fn fields_are_aligned_with_the_primary_one_and_only_those_that_move_are_returned() {
    let items = three();
    let left = result(Arrange::AlignLeft, &items, 2);
    assert_eq!(
        left,
        vec![
            (1, at(100.0, 10.0, 140.0, 30.0)),
            (3, at(100.0, 100.0, 130.0, 120.0))
        ]
    );
    let right = result(Arrange::AlignRight, &items, 3);
    assert_eq!(right[0], (1, at(190.0, 10.0, 230.0, 30.0)));
    assert_eq!(right[1], (2, at(170.0, 50.0, 230.0, 90.0)));
    let top = result(Arrange::AlignTop, &items, 1);
    assert_eq!(top[0], (2, at(100.0, 10.0, 160.0, 50.0)));
    let bottom = result(Arrange::AlignBottom, &items, 3);
    assert_eq!(bottom[0], (1, at(10.0, 100.0, 50.0, 120.0)));
    // The centres get the x (y) of the centre of the primary one.
    let column = result(Arrange::CentreHorizontally, &items, 2);
    assert_eq!(column[0], (1, at(110.0, 10.0, 150.0, 30.0)));
    assert_eq!(column[1], (3, at(115.0, 100.0, 145.0, 120.0)));
    let row = result(Arrange::CentreVertically, &items, 2);
    assert_eq!(row[0], (1, at(10.0, 60.0, 50.0, 80.0)));
    // Already aligned: nothing to do.
    assert!(result(Arrange::AlignLeft, &[items[0], items[0]], 1).is_empty());
    // A primary that is not there changes nothing.
    assert!(result(Arrange::AlignLeft, &items, 9).is_empty());
}

#[test]
fn a_result_stays_on_the_page() {
    let items = three();
    // Aligned to the right edge of a field at the left: the wide one would leave the page.
    let right = result(Arrange::AlignRight, &items, 1);
    assert_eq!(right[0], (2, at(0.0, 50.0, 60.0, 90.0)));
    // The same size as a wide field: the right edge is pushed back in.
    let wide = [
        (1, at(10.0, 10.0, 290.0, 30.0)),
        (2, at(250.0, 50.0, 280.0, 70.0)),
    ];
    let same = result(Arrange::SameWidth, &wide, 1);
    assert_eq!(same, vec![(2, at(20.0, 50.0, 300.0, 70.0))]);
}

#[test]
fn sizes_are_taken_from_the_primary_field_keeping_the_corner() {
    let items = three();
    let width = result(Arrange::SameWidth, &items, 2);
    assert_eq!(width[0], (1, at(10.0, 10.0, 70.0, 30.0)));
    assert_eq!(width[1], (3, at(200.0, 100.0, 260.0, 120.0)));
    let height = result(Arrange::SameHeight, &items, 2);
    assert_eq!(height[0], (1, at(10.0, 10.0, 50.0, 50.0)));
    let size = result(Arrange::SameSize, &items, 2);
    assert_eq!(size[0], (1, at(10.0, 10.0, 70.0, 50.0)));
    assert_eq!(size[1], (3, at(200.0, 100.0, 260.0, 140.0)));
}

#[test]
fn a_distribution_has_equal_gaps_and_keeps_the_outer_fields() {
    // Widths 20, 20, 20 between 0 and 220: the gap is 80.
    let items = [
        (1, at(0.0, 0.0, 20.0, 10.0)),
        (2, at(30.0, 20.0, 50.0, 30.0)),
        (3, at(200.0, 40.0, 220.0, 50.0)),
    ];
    let moved = result(Arrange::DistributeHorizontally, &items, 1);
    assert_eq!(moved, vec![(2, at(100.0, 20.0, 120.0, 30.0))]);
    // The order is that of the centres, whatever the order of the list.
    let shuffled = [items[2], items[0], items[1]];
    assert_eq!(result(Arrange::DistributeHorizontally, &shuffled, 1), moved);
    let tall = [
        (1, at(0.0, 0.0, 10.0, 20.0)),
        (2, at(5.0, 25.0, 15.0, 45.0)),
        (3, at(0.0, 180.0, 10.0, 200.0)),
    ];
    let down = result(Arrange::DistributeVertically, &tall, 1);
    assert_eq!(down, vec![(2, at(5.0, 90.0, 15.0, 110.0))]);
}

#[test]
fn fields_that_overlap_are_spread_by_the_distance_of_their_centres() {
    let items = [
        (1, at(0.0, 0.0, 100.0, 10.0)),
        (2, at(5.0, 20.0, 105.0, 30.0)),
        (3, at(20.0, 40.0, 120.0, 50.0)),
    ];
    // Centres 50, 55, 70 become 50, 60, 70.
    let moved = result(Arrange::DistributeHorizontally, &items, 1);
    assert_eq!(moved, vec![(2, at(10.0, 20.0, 110.0, 30.0))]);
    // Two fields are not enough, the command needs three.
    assert_eq!(Arrange::DistributeVertically.needs(), 3);
    assert_eq!(Arrange::AlignLeft.needs(), 2);
    assert!(
        result(Arrange::DistributeHorizontally, &items[..2], 1).is_empty(),
        "two fields have no gap to even out"
    );
}

#[test]
fn a_copy_takes_the_number_after_its_own() {
    assert_eq!(copies::copy_name("Name", &["Name"]), "Name2");
    assert_eq!(copies::copy_name("Text1", &["Text1"]), "Text2");
    assert_eq!(
        copies::copy_name("Text1", &["Text1", "Text2", "Text3"]),
        "Text4"
    );
    // Only the last part counts, and a name inside another one is taken.
    assert_eq!(copies::copy_name("form.row.Text7", &[]), "Text8");
    assert_eq!(copies::copy_name("Text1", &["Text2.part"]), "Text3");
    assert_eq!(copies::copy_name("12", &[]), "13");
    assert_eq!(copies::copy_name("", &[]), "2");
}

fn text_field(rect: TextRect) -> Field {
    Field {
        page: 0,
        rect,
        name: "Text1".into(),
        group: 0,
        kind: FieldKind::Text {
            multiline: false,
            password: false,
            comb: false,
            max_len: None,
        },
        value: String::new(),
        selected: Vec::new(),
        checked: false,
        font: String::new(),
        default: Vec::new(),
        required: false,
        export: None,
        design: Default::default(),
        tab: None,
    }
}

#[test]
fn a_paste_moves_by_ten_points_while_an_equal_field_is_there() {
    let copy = [text_field(at(20.0, 20.0, 120.0, 40.0))];
    let nothing: [&Field; 0] = [];
    assert_eq!(
        copies::copy_shift(&copy, &nothing, PAGE_SIZE, false),
        (0.0, 0.0)
    );
    let first = text_field(at(20.0, 20.0, 120.0, 40.0));
    assert_eq!(
        copies::copy_shift(&copy, &[&first], PAGE_SIZE, false),
        (10.0, 10.0)
    );
    let second = text_field(at(30.0, 30.0, 130.0, 50.0));
    assert_eq!(
        copies::copy_shift(&copy, &[&first, &second], PAGE_SIZE, false),
        (20.0, 20.0)
    );
    // Another kind of field at the place does not count.
    let mut button = text_field(at(20.0, 20.0, 120.0, 40.0));
    button.kind = FieldKind::Button;
    assert_eq!(
        copies::copy_shift(&copy, &[&button], PAGE_SIZE, false),
        (0.0, 0.0)
    );
    // A duplicate is moved once, with no check.
    assert_eq!(
        copies::copy_shift(&copy, &[], PAGE_SIZE, true),
        (10.0, 10.0)
    );
    // At the right and bottom edge it goes the other way.
    let corner = [text_field(at(190.0, 175.0, 295.0, 195.0))];
    assert_eq!(
        copies::copy_shift(&corner, &[], PAGE_SIZE, true),
        (-10.0, -10.0)
    );
}
