use super::*;
use crate::print::devmode::Sides;
use crate::print::{Paper, parse_range, print_sequence};

const A4: (f32, f32) = (595.0, 842.0);
const A4_LAND: (f32, f32) = (842.0, 595.0);

fn booklet(part: Part) -> Layout {
    Layout::Booklet { part }
}

fn grid(count: u8) -> Layout {
    Layout::Grid {
        count,
        order: Order::Across,
        border: false,
    }
}

/// The sides as 1-based page numbers, `-` = an empty cell.
fn shown(pages: &[usize], layout: Layout) -> Vec<String> {
    sides(pages, layout)
        .iter()
        .map(|side| {
            side.pages
                .iter()
                .map(|p| p.map_or("-".to_owned(), |p| (p + 1).to_string()))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

fn first(n: usize) -> Vec<usize> {
    (0..n).collect()
}

#[test]
fn a_booklet_of_eight_pages() {
    let both = booklet(Part::Both);
    assert_eq!(shown(&first(8), both), ["8 1", "2 7", "6 3", "4 5"]);
    assert_eq!(shown(&first(8), booklet(Part::Front)), ["8 1", "6 3"]);
    assert_eq!(shown(&first(8), booklet(Part::Back)), ["2 7", "4 5"]);
    let backs: Vec<bool> = sides(&first(8), both).iter().map(|s| s.back).collect();
    assert_eq!(backs, [false, true, false, true]);
}

#[test]
fn a_booklet_is_filled_up_to_a_multiple_of_four() {
    let both = booklet(Part::Both);
    assert!(shown(&[], both).is_empty());
    assert_eq!(shown(&first(1), both), ["- 1", "- -"]);
    assert_eq!(shown(&first(2), both), ["- 1", "2 -"]);
    assert_eq!(shown(&first(3), both), ["- 1", "2 3"]);
    assert_eq!(shown(&first(4), both), ["4 1", "2 3"]);
    assert_eq!(shown(&first(5), both), ["- 1", "2 -", "- 3", "4 5"]);
    assert_eq!(shown(&first(6), both), ["- 1", "2 -", "6 3", "4 5"]);
    assert_eq!(shown(&first(7), both), ["- 1", "2 7", "6 3", "4 5"]);
    assert_eq!(shown(&first(9), both).len(), 6);
    // A blank back side stays a side of the Back job, or the sheets would not match.
    let back = sides(&first(1), booklet(Part::Back));
    assert_eq!(back.len(), 1);
    assert!(back[0].is_blank() && back[0].back);
    // A range of its own, with a page twice.
    let pages = parse_range("5, 1-2, 5", 9).unwrap();
    assert_eq!(shown(&pages, both), ["5 5", "1 2"]);
}

#[test]
fn a_grid_takes_the_pages_in_their_order() {
    assert_eq!(shown(&first(5), grid(4)), ["1 2 3 4", "5"]);
    assert_eq!(shown(&[4, 4, 0], grid(2)), ["5 5", "1"]);
    assert_eq!(side_count(17, grid(16)), 2);
    assert!(sides(&[], grid(9)).is_empty());
    assert_eq!(shown(&first(2), Layout::Single), ["1", "2"]);
}

/// The copies are made by `print_sequence` over the sides.
#[test]
fn copies_are_of_sheets() {
    let order = |layout, copies, collate, sheet_sides| {
        let sides = sides(&first(5), layout);
        let indices: Vec<usize> = (0..sides.len()).collect();
        print_sequence(&indices, copies, collate, sheet_sides)
            .iter()
            .map(|i| i.map_or(".".to_owned(), |i| i.to_string()))
            .collect::<String>()
    };
    // Grid of 4: two sides.
    assert_eq!(order(grid(4), 2, true, Sides::One), "0101");
    assert_eq!(order(grid(4), 2, false, Sides::One), "0011");
    assert_eq!(order(grid(4), 2, false, Sides::LongEdge), "0101");
    // A booklet of 5 pages has four sides: a sheet is never split.
    let both = booklet(Part::Both);
    assert_eq!(order(both, 2, false, Sides::ShortEdge), "01012323");
    assert_eq!(order(both, 2, true, Sides::ShortEdge), "01230123");
    assert_eq!(order(booklet(Part::Back), 2, true, Sides::One), "0101");
    // One page per sheet, as before, with its blank sides.
    assert_eq!(
        order(Layout::Single, 2, true, Sides::LongEdge),
        "01234.01234"
    );
}

/// A sheet with margins that differ on all four sides.
fn lopsided((width, height): (f32, f32)) -> Sheet {
    Sheet {
        width,
        height,
        printable: Rect {
            x: 10.0,
            y: 20.0,
            w: width - 10.0 - 30.0,
            h: height - 20.0 - 14.0,
        },
    }
}

fn inside(inner: Rect, outer: Rect) -> bool {
    const E: f32 = 0.01;
    inner.x >= outer.x - E
        && inner.y >= outer.y - E
        && inner.x + inner.w <= outer.x + outer.w + E
        && inner.y + inner.h <= outer.y + outer.h + E
}

fn overlap(a: Rect, b: Rect) -> bool {
    const E: f32 = 0.01;
    a.x < b.x + b.w - E && b.x < a.x + a.w - E && a.y < b.y + b.h - E && b.y < a.y + a.h - E
}

#[test]
fn cells_stay_in_the_printable_area_and_do_not_overlap() {
    let layouts = COUNTS
        .iter()
        .flat_map(|&count| {
            [Order::Across, Order::Down].map(|order| Layout::Grid {
                count,
                order,
                border: true,
            })
        })
        .chain([booklet(Part::Both)]);
    for layout in layouts {
        for paper in [A4, A4_LAND] {
            for reference in [A4, A4_LAND, (300.0, 300.0), (100.0, 2000.0)] {
                for flip in [false, true] {
                    let sheet = lopsided(paper);
                    let frame = frame(&sheet, layout, reference);
                    let printable = Rect {
                        x: 0.0,
                        y: 0.0,
                        ..sheet.printable
                    };
                    let flip = flip && matches!(layout, Layout::Booklet { .. });
                    let cells: Vec<Rect> = frame
                        .cells
                        .iter()
                        .map(|&c| to_device(c, &sheet, frame.turned, flip))
                        .collect();
                    let case = format!("{layout:?} {paper:?} {reference:?} {flip}");
                    let expected = match layout {
                        Layout::Grid { count, .. } => usize::from(count),
                        _ => 2,
                    };
                    assert_eq!(cells.len(), expected, "{case}");
                    for (n, &cell) in cells.iter().enumerate() {
                        assert!(inside(cell, printable), "{case}: {cell:?}");
                        assert!(cells[..n].iter().all(|&c| !overlap(c, cell)), "{case}");
                        // Every page fits its cell.
                        for page in [A4, A4_LAND, (50.0, 900.0)] {
                            let (read, turned) = place(page, frame.cells[n], true);
                            let device = to_device(read, &sheet, frame.turned, flip);
                            assert!(inside(device, cell), "{case}: {page:?}");
                            // The page is upright on the device after a half turn count.
                            let turn = rotation(frame.turned, turned, flip);
                            let (w, h) = if turn % 2 == 1 {
                                (page.1, page.0)
                            } else {
                                page
                            };
                            assert!((device.w / device.h - w / h).abs() < 0.01, "{case}");
                        }
                    }
                }
            }
        }
    }
}

/// Whether the frame is turned and the shape (columns, rows) of the cells.
fn chosen(count: u8, paper: (f32, f32), reference: (f32, f32)) -> (bool, usize, usize) {
    let frame = frame(&Sheet::assumed(paper), grid(count), reference);
    let mut xs: Vec<i32> = frame.cells.iter().map(|c| c.x as i32).collect();
    xs.sort_unstable();
    xs.dedup();
    (frame.turned, xs.len(), frame.cells.len() / xs.len())
}

#[test]
fn the_layout_turns_on_the_sheet_when_pages_come_out_larger() {
    assert_eq!(chosen(2, A4, A4), (true, 2, 1));
    assert_eq!(chosen(4, A4, A4), (false, 2, 2));
    assert_eq!(chosen(6, A4, A4), (true, 3, 2));
    assert_eq!(chosen(9, A4, A4), (false, 3, 3));
    assert_eq!(chosen(16, A4, A4), (false, 4, 4));
    // Landscape pages.
    assert_eq!(chosen(2, A4, A4_LAND), (false, 1, 2));
    assert_eq!(chosen(4, A4, A4_LAND), (true, 2, 2));
    // Landscape paper.
    assert_eq!(chosen(2, A4_LAND, A4), (false, 2, 1));
    assert_eq!(chosen(4, A4_LAND, A4), (true, 2, 2));
    // A square page on square paper: nothing is gained by turning.
    assert!(!chosen(4, (500.0, 500.0), (10.0, 10.0)).0);
    // The preview (assumed margins) chooses as the printer with other margins does.
    for count in COUNTS {
        for reference in [A4, A4_LAND] {
            assert_eq!(
                frame(&lopsided(A4), grid(count), reference).turned,
                frame(&Sheet::assumed(A4), grid(count), reference).turned
            );
        }
    }
}

/// The cells in the order they are filled.
#[test]
fn across_and_down() {
    let cells = |order| {
        let layout = Layout::Grid {
            count: 4,
            order,
            border: false,
        };
        frame(&Sheet::assumed(A4), layout, A4).cells
    };
    let (across, down) = (cells(Order::Across), cells(Order::Down));
    assert!(across[1].x > across[0].x && across[1].y == across[0].y);
    assert!(down[1].y > down[0].y && down[1].x == down[0].x);
    assert_eq!((across[1], across[2]), (down[2], down[1]));
}

#[test]
fn a_booklet_is_read_landscape_and_folded_in_the_middle_of_the_paper() {
    for paper in [A4, A4_LAND] {
        let sheet = lopsided(paper);
        let frame = frame(&sheet, booklet(Part::Both), A4);
        assert_eq!(frame.turned, paper == A4);
        assert_eq!((frame.width, frame.height), A4_LAND);
        let [left, right] = frame.cells[..] else {
            panic!("two cells");
        };
        assert_eq!(left.x + left.w, frame.width / 2.0);
        assert_eq!(right.x, frame.width / 2.0);
        assert_eq!(left.y + left.h / 2.0, frame.height / 2.0);
        // Turned by 180 degrees the two cells change places: front and back match.
        let plain = |c| to_device(c, &sheet, frame.turned, false);
        let flipped = |c| to_device(c, &sheet, frame.turned, true);
        let near = |a: Rect, b: Rect| (a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01;
        assert!(near(flipped(left), plain(right)) && near(flipped(right), plain(left)));
    }
    // On portrait paper the left page is at the top.
    let sheet = Sheet::assumed(A4);
    let frame = frame(&sheet, booklet(Part::Both), A4);
    let top = |n: usize| to_device(frame.cells[n], &sheet, true, false).y;
    assert!(top(0) < top(1));
}

#[test]
fn only_the_backs_of_a_booklet_over_the_long_edge_are_flipped() {
    let grid = grid(4);
    for sheet_sides in [Sides::One, Sides::LongEdge, Sides::ShortEdge] {
        for back in [false, true] {
            let side = Side {
                pages: vec![Some(0)],
                back,
            };
            let expected = back && sheet_sides == Sides::LongEdge;
            assert_eq!(flipped(booklet(Part::Both), &side, sheet_sides), expected);
            assert!(!flipped(grid, &side, sheet_sides));
            assert!(!flipped(Layout::Single, &side, sheet_sides));
        }
    }
}

#[test]
fn the_turns_add_up() {
    assert_eq!(rotation(false, false, false), 0);
    assert_eq!(rotation(true, false, false), 1);
    assert_eq!(rotation(false, true, false), 1);
    assert_eq!(rotation(true, true, false), 2);
    assert_eq!(rotation(false, false, true), 2);
    assert_eq!(rotation(true, false, true), 3);
    assert_eq!(rotation(true, true, true), 0);
    // Turned clockwise: the top left corner of the reading frame is at the top right.
    let sheet = Sheet {
        width: 100.0,
        height: 200.0,
        printable: Rect {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 200.0,
        },
    };
    let rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 30.0,
        h: 10.0,
    };
    let to = to_device(rect, &sheet, true, false);
    assert_eq!((to.x, to.y, to.w, to.h), (90.0, 0.0, 10.0, 30.0));
}

#[test]
fn a_page_is_turned_in_its_cell_only_when_clearly_larger() {
    let cell = Rect {
        x: 5.0,
        y: 5.0,
        w: 200.0,
        h: 100.0,
    };
    let (rect, turned) = place((50.0, 100.0), cell, true);
    assert!(turned);
    assert_eq!((rect.w, rect.h), (200.0, 100.0));
    let (rect, turned) = place((50.0, 100.0), cell, false);
    assert!(!turned);
    assert_eq!((rect.x, rect.w, rect.h), (80.0, 50.0, 100.0));
    // Hardly larger that way: it stays upright.
    assert!(!place((99.0, 100.0), cell, true).1);
    assert!(!place((100.0, 100.0), cell, true).1);
}

/// The points of the paper do not depend on the resolution of the device.
#[test]
fn a_device_with_two_resolutions() {
    let paper = Paper {
        printable_w: 4800,
        printable_h: 13600,
        physical_w: 4961,
        physical_h: 14032,
        offset_x: 80,
        offset_y: 216,
        dpi_x: 600,
        dpi_y: 1200,
    };
    let sheet = Sheet::of_paper(&paper);
    assert!((sheet.width - 595.3).abs() < 0.2 && (sheet.height - 841.9).abs() < 0.2);
    assert!((sheet.printable.h - 816.0).abs() < 0.1);
    assert!(frame(&sheet, booklet(Part::Both), A4).turned);
}
