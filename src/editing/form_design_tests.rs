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
