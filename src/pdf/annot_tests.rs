use super::*;

const ROTATIONS: [Rotation; 4] = [
    Rotation::None,
    Rotation::Quarter,
    Rotation::Half,
    Rotation::ThreeQuarters,
];

fn geometry(rotate: Rotation) -> PageGeometry {
    PageGeometry::new(
        UserRect::new(0.0, 0.0, 300.0, 200.0),
        Some(UserRect::new(20.0, 10.0, 220.0, 110.0)),
        rotate,
    )
}

#[test]
fn the_corners_of_the_visible_box_follow_the_rotation() {
    // The corner of user space (left, bottom) that is shown at the top left.
    let top_left = [(20.0, 110.0), (20.0, 10.0), (220.0, 10.0), (220.0, 110.0)];
    for (rotate, (x, y)) in ROTATIONS.into_iter().zip(top_left) {
        assert_eq!(geometry(rotate).to_view(x, y), (0.0, 0.0), "{rotate:?}");
    }
    assert_eq!(geometry(Rotation::None).view_size(), (200.0, 100.0));
    assert_eq!(geometry(Rotation::Quarter).view_size(), (100.0, 200.0));
}

#[test]
fn view_and_user_coordinates_are_opposites() {
    let view = TextRect {
        x0: 5.0,
        y0: 7.0,
        x1: 65.0,
        y1: 27.0,
    };
    for rotate in ROTATIONS {
        let g = geometry(rotate);
        assert_eq!(g.rect_to_view(g.rect_to_user(view)), view, "{rotate:?}");
    }
}

/// The reader maps the bounding box through `/Matrix` and fits the result into `/Rect`: its
/// top left (as shown) must land on the top left of the box in view coordinates.
#[test]
fn the_appearance_matrix_keeps_the_content_upright() {
    let view = TextRect {
        x0: 5.0,
        y0: 7.0,
        x1: 65.0,
        y1: 27.0,
    };
    let (w, h) = (view.x1 - view.x0, view.y1 - view.y0);
    for rotate in ROTATIONS {
        let g = geometry(rotate);
        let rect = g.rect_to_user(view);
        let [a, b, c, d, ..] = rotate.matrix().map(|v| v as f32);
        let turn = |x: f32, y: f32| (a * x + c * y, b * x + d * y);
        let corners = [turn(0.0, 0.0), turn(w, 0.0), turn(0.0, h), turn(w, h)];
        let min_x = corners.iter().map(|p| p.0).fold(f32::MAX, f32::min);
        let min_y = corners.iter().map(|p| p.1).fold(f32::MAX, f32::min);
        let max_x = corners.iter().map(|p| p.0).fold(f32::MIN, f32::max);
        let max_y = corners.iter().map(|p| p.1).fold(f32::MIN, f32::max);
        assert_eq!(
            (max_x - min_x, max_y - min_y),
            (rect.width(), rect.height()),
            "{rotate:?}"
        );
        let place = |x: f32, y: f32| {
            let (tx, ty) = turn(x, y);
            g.to_view(rect.x0 + tx - min_x, rect.y0 + ty - min_y)
        };
        // Form space is y up: (0, h) is the top left of the content.
        assert_eq!(place(0.0, h), (view.x0, view.y0), "{rotate:?}");
        assert_eq!(place(w, 0.0), (view.x1, view.y1), "{rotate:?}");
    }
}

#[test]
fn a_crop_box_outside_the_page_is_ignored() {
    let media = UserRect::new(0.0, 0.0, 100.0, 100.0);
    let outside = Some(UserRect::new(200.0, 200.0, 300.0, 300.0));
    assert_eq!(
        PageGeometry::new(media, outside, Rotation::None).visible,
        media
    );
    assert_eq!(Rotation::from_degrees(-90), Rotation::ThreeQuarters);
    assert_eq!(Rotation::from_degrees(450), Rotation::Quarter);
    assert_eq!(Rotation::from_degrees(45), Rotation::None);
}

/// Every character is 1 wide.
fn lines(text: &str, width: f32) -> Vec<&str> {
    layout(text, width, |_| 1.0)
        .into_iter()
        .map(|l| &text[l.start..l.end])
        .collect()
}

#[test]
fn text_wraps_between_words() {
    assert_eq!(lines("one two three", 7.0), ["one two", "three"]);
    assert_eq!(lines("one   two", 3.0), ["one", "two"]);
    assert_eq!(lines("ab cd ef", 5.0), ["ab cd", "ef"]);
}

#[test]
fn explicit_breaks_and_empty_lines_stay() {
    assert_eq!(lines("a\r\n\nb\n", 10.0), ["a", "", "b", ""]);
    assert_eq!(lines("", 10.0), [""]);
    assert_eq!(lines("  indented", 20.0), ["  indented"]);
}

#[test]
fn a_word_wider_than_the_box_is_cut() {
    assert_eq!(lines("abcdefg", 3.0), ["abc", "def", "g"]);
    assert_eq!(lines("x abcdefg", 3.0), ["x", "abc", "def", "g"]);
    // Even a box narrower than a character makes progress.
    assert_eq!(lines("ab", 0.5), ["a", "b"]);
    // Multi-byte characters are never split.
    assert_eq!(lines("žťčď", 2.0), ["žť", "čď"]);
}

#[test]
fn the_box_grows_downwards_only() {
    let note = FreeText {
        page: 0,
        rect: TextRect {
            x0: 10.0,
            y0: 10.0,
            x1: 114.0,
            y1: 30.0,
        },
        text: String::new(),
        font: String::new(),
        size: 12.0,
        color: [0; 3],
        fill: None,
        border: Some(Border {
            width: 1.0,
            color: [0; 3],
        }),
        callout: None,
    };
    assert_eq!(note.text_width(), 98.0);
    assert_eq!(note.grown_to(1, 14.0).y1, 30.0);
    assert_eq!(note.grown_to(3, 14.0).y1, 58.0);
}
