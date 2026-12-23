//! Tables over a page break, with horizontal rules only and with cells of several lines (#204),
//! and the pages near them that are no tables.
use super::*;

fn flow_of_pages(pages: &[Sheet], keep_edges: bool) -> Flow {
    let mut b = FlowBuilder::new();
    b.set_leave_out_edges(!keep_edges);
    for s in pages {
        b.add_page_ruled(&s.page, &[], Some((300.0, 400.0)), &s.rules);
    }
    b.finish()
}

/// A ruled table of three columns from `top`; the first row is bold when `bold`.
fn part(rows: &[[&str; 3]], top: f32, bold: bool) -> Sheet {
    let mut s = Sheet::default();
    let ys: Vec<f32> = (0..=rows.len()).map(|i| top + 20.0 * i as f32).collect();
    s.grid(&XS, &ys);
    for (r, row) in rows.iter().enumerate() {
        for (c, text) in row.iter().enumerate() {
            s.put(text, XS[c] + 4.0, ys[r] + 5.0, bold && r == 0);
        }
    }
    s
}

const HEAD: [&str; 3] = ["Item", "Qty", "Price"];

#[test]
fn a_table_over_three_pages_is_one_with_one_header() {
    let pages = [
        part(&[HEAD, ["a", "1", "2"]], 320.0, true),
        part(&[HEAD, ["b", "3", "4"]], 40.0, true),
        part(&[HEAD, ["c", "5", "6"]], 40.0, true),
    ];
    let flow = flow_of_pages(&pages, false);
    assert_eq!(flow.blocks.len(), 1, "{:?}", flow.blocks);
    assert_eq!(flow.tables.len(), 1);
    assert_eq!(
        grid_text(&flow.tables[0]),
        vec![HEAD, ["a", "1", "2"], ["b", "3", "4"], ["c", "5", "6"]]
    );
    assert!(flow.tables[0].header);
}

#[test]
fn a_part_without_a_header_keeps_every_row() {
    let pages = [
        part(&[HEAD, ["a", "1", "2"]], 320.0, true),
        part(&[["b", "3", "4"], ["c", "5", "6"]], 40.0, false),
    ];
    let flow = flow_of_pages(&pages, false);
    assert_eq!(flow.tables.len(), 1);
    assert_eq!(flow.tables[0].rows.len(), 4);
    // The same words in a table without a header row: nothing is left out.
    let same = [
        part(&[["a", "1", "2"], ["b", "3", "4"]], 320.0, false),
        part(&[["a", "1", "2"], ["b", "3", "4"]], 40.0, false),
    ];
    assert_eq!(flow_of_pages(&same, false).tables[0].rows.len(), 4);
}

#[test]
fn another_header_or_other_columns_make_two_tables() {
    let other = [
        part(&[HEAD, ["a", "1", "2"]], 320.0, true),
        part(&[["Name", "Age", "Town"], ["b", "3", "4"]], 40.0, true),
    ];
    let flow = flow_of_pages(&other, false);
    assert_eq!(flow.tables.len(), 2);
    assert_eq!(flow.tables[1].rows.len(), 2);

    let mut narrow = Sheet::default();
    narrow.grid(&[50.0, 90.0, 200.0, 270.0], &[40.0, 60.0, 80.0]);
    narrow
        .put("b", 54.0, 45.0, false)
        .put("3", 94.0, 45.0, false)
        .put("c", 54.0, 65.0, false)
        .put("4", 204.0, 65.0, false);
    let pages = [part(&[HEAD, ["a", "1", "2"]], 320.0, true), narrow];
    assert_eq!(flow_of_pages(&pages, false).tables.len(), 2);
}

#[test]
fn text_between_the_parts_keeps_them_apart() {
    let mut first = part(&[HEAD, ["a", "1", "2"]], 280.0, true);
    first.put("A note below the table.", 50.0, 340.0, false);
    let pages = [first, part(&[HEAD, ["b", "3", "4"]], 40.0, true)];
    let flow = flow_of_pages(&pages, false);
    assert_eq!(flow.tables.len(), 2);
    assert_eq!(flow.blocks.len(), 3);
    // And so does an empty page.
    let pages = [
        part(&[HEAD, ["a", "1", "2"]], 320.0, true),
        Sheet::default(),
        part(&[HEAD, ["b", "3", "4"]], 40.0, true),
    ];
    assert_eq!(flow_of_pages(&pages, false).tables.len(), 2);
}

#[test]
fn a_joined_table_leaves_the_indices_of_the_others_right() {
    let mut second = part(&[HEAD, ["b", "3", "4"]], 40.0, true);
    second.put("Between the tables.", 50.0, 120.0, false);
    let below = part(&[["Name", "Age", "Town"], ["x", "7", "8"]], 160.0, true);
    second.rules.extend(below.rules);
    let start = second.page.chars.len();
    second
        .page
        .styles
        .extend(below.page.styles.into_iter().map(|mut s| {
            s.start += start;
            s
        }));
    second.page.chars.extend(below.page.chars);
    let flow = flow_of_pages(
        &[part(&[HEAD, ["a", "1", "2"]], 320.0, true), second],
        false,
    );
    let kinds: Vec<Kind> = flow.blocks.iter().map(|b| b.kind).collect();
    assert_eq!(kinds, [Kind::Table(0), Kind::Paragraph, Kind::Table(1)]);
    assert_eq!(flow.tables[0].rows.len(), 3);
    assert_eq!(flow.tables[1].rows[1][0].blocks[0].text, "x");
}

#[test]
fn a_header_of_two_rows_is_left_out_whole() {
    let two_rows = |top: f32, data: &str| {
        let mut s = Sheet::default();
        let ys = [top, top + 20.0, top + 40.0, top + 60.0];
        s.h(ys[0], XS[0], XS[3])
            .h(ys[1], XS[1], XS[3])
            .h(ys[2], XS[0], XS[3])
            .h(ys[3], XS[0], XS[3]);
        for x in XS {
            if x == XS[2] {
                s.v(x, ys[1], ys[3]);
            } else {
                s.v(x, ys[0], ys[3]);
            }
        }
        s.put("Name", 54.0, top + 5.0, true)
            .put("Sales", 134.0, top + 5.0, true)
            .put("Q1", 134.0, top + 25.0, true)
            .put("Q2", 204.0, top + 25.0, true)
            .put(data, 54.0, top + 45.0, false)
            .put("1", 134.0, top + 45.0, false);
        s
    };
    let flow = flow_of_pages(&[two_rows(320.0, "a"), two_rows(40.0, "b")], false);
    assert_eq!(flow.tables.len(), 1);
    let t = &flow.tables[0];
    assert_eq!(t.rows.len(), 4);
    assert_eq!(t.rows[0][0].row_span, 2);
    assert_eq!(t.rows[3][0].blocks[0].text, "b");
}

#[test]
fn kept_running_lines_keep_the_parts_apart() {
    let mut pages = [
        part(&[HEAD, ["a", "1", "2"]], 320.0, true),
        part(&[HEAD, ["b", "3", "4"]], 40.0, true),
    ];
    pages[1].put("Page 2", 130.0, 10.0, false);
    assert_eq!(flow_of_pages(&pages, true).tables.len(), 2);
    assert_eq!(flow_of_pages(&pages, false).tables.len(), 1);
}

/// A table with a line under the header and one at the end; the descriptions are long and
/// wrapped, the header is not bold.
fn booktabs(top_rule: bool) -> Sheet {
    let mut s = Sheet::default();
    if top_rule {
        s.h(96.0, 40.0, 280.0);
    }
    s.h(114.0, 40.0, 280.0).h(178.0, 40.0, 280.0);
    s.put("Name", 44.0, 100.0, false)
        .put("What it does", 120.0, 100.0, false)
        .put("Alpha", 44.0, 120.0, false)
        .put("Reads the whole file and", 120.0, 120.0, false)
        .put("keeps a copy of every page", 120.0, 132.0, false)
        .put("Beta", 44.0, 146.0, false)
        .put("Writes it back when asked", 120.0, 146.0, false)
        .put("Gamma", 44.0, 160.0, false)
        .put("Does nothing at all yet", 120.0, 160.0, false);
    s
}

#[test]
fn horizontal_rules_alone_make_a_table_with_long_cells() {
    for top_rule in [true, false] {
        let flow = booktabs(top_rule).flow();
        assert_eq!(flow.tables.len(), 1, "{top_rule}: {:?}", flow.blocks);
        assert_eq!(flow.blocks.len(), 1);
        let t = &flow.tables[0];
        assert!(t.header && !t.borders);
        assert_eq!(
            grid_text(t),
            vec![
                vec!["Name", "What it does"],
                vec![
                    "Alpha",
                    "Reads the whole file and keeps a copy of every page"
                ],
                vec!["Beta", "Writes it back when asked"],
                vec!["Gamma", "Does nothing at all yet"],
            ],
            "{top_rule}"
        );
    }
}

#[test]
fn a_rule_between_the_rows_parts_cells_of_several_lines_in_every_column() {
    let mut s = Sheet::default();
    for y in [96.0, 114.0, 142.0, 170.0, 198.0] {
        s.h(y, 40.0, 280.0);
    }
    s.put("Step", 44.0, 100.0, true)
        .put("Result", 160.0, 100.0, true);
    for (i, y) in [118.0, 146.0, 174.0].into_iter().enumerate() {
        s.put(&format!("Open the file {i}"), 44.0, y, false)
            .put("and wait for it", 44.0, y + 10.0, false)
            .put("All of the pages are", 160.0, y, false)
            .put("shown on the screen", 160.0, y + 10.0, false);
    }
    let flow = s.flow();
    assert_eq!(flow.tables.len(), 1, "{:?}", flow.blocks);
    assert_eq!(flow.tables[0].rows.len(), 4);
    assert_eq!(
        flow.tables[0].rows[2][0].blocks[0].text,
        "Open the file 1 and wait for it"
    );
}

#[test]
fn a_booktabs_table_over_a_page_break_is_one() {
    let flow = flow_of_pages(&[booktabs(true), booktabs(true)], false);
    assert_eq!(flow.tables.len(), 1, "{:?}", flow.blocks);
    assert_eq!(flow.tables[0].rows.len(), 7);
}

const ARTICLE: [&str; 12] = [
    "The council met on Monday to",
    "discuss the new plan for the",
    "river bank and the bridge that",
    "has been closed since the",
    "spring. Several members said",
    "that the cost was too high.",
    "Others argued that waiting",
    "would only make it worse and",
    "that the town could not afford",
    "another winter without a",
    "safe crossing. A vote is",
    "expected before the end of May.",
];

/// Two columns between a rule under the running head and one above the foot.
fn ruled_article() -> Sheet {
    let mut s = Sheet::default();
    s.h(90.0, 30.0, 390.0).h(200.0, 30.0, 390.0);
    s.put("The Town Gazette", 40.0, 76.0, false)
        .put("Monday edition", 230.0, 76.0, false);
    for (i, l) in ARTICLE.iter().enumerate() {
        let y = 100.0 + (i % 6) as f32 * 12.0;
        s.put(l, if i < 6 { 40.0 } else { 230.0 }, y, false);
    }
    s
}

#[test]
fn an_article_between_two_rules_is_no_table() {
    let flow = ruled_article().flow();
    assert!(flow.tables.is_empty(), "{:?}", flow.blocks);
    // With a third rule in the middle of nothing else either.
    let mut s = ruled_article();
    s.h(95.0, 30.0, 390.0);
    assert!(s.flow().tables.is_empty());
}

#[test]
fn rules_under_headings_and_around_a_paragraph_make_no_table() {
    let mut s = Sheet::default();
    // Two underlined headings with their paragraphs, and a paragraph between two rules.
    s.put("First heading", 40.0, 60.0, true)
        .h(72.0, 40.0, 280.0)
        .put("A paragraph of plain text that", 40.0, 80.0, false)
        .put("goes over two lines of the page.", 40.0, 92.0, false)
        .put("Second heading", 40.0, 120.0, true)
        .h(132.0, 40.0, 280.0)
        .put("Another paragraph, set off by", 40.0, 140.0, false)
        .put("rules above and below it.", 40.0, 152.0, false)
        .h(168.0, 40.0, 280.0)
        // A footnote rule.
        .h(300.0, 40.0, 140.0)
        .put("1 A footnote.", 40.0, 306.0, false);
    assert!(s.flow().tables.is_empty(), "{:?}", s.flow().blocks);
}

#[test]
fn a_list_and_a_contents_page_between_rules_are_no_tables() {
    let mut list = Sheet::default();
    let mut contents = Sheet::default();
    for s in [&mut list, &mut contents] {
        s.h(96.0, 40.0, 280.0)
            .h(114.0, 40.0, 280.0)
            .h(180.0, 40.0, 280.0);
    }
    list.put("-", 44.0, 100.0, false)
        .put("Fruit", 90.0, 100.0, false);
    contents
        .put("Introduction", 44.0, 100.0, false)
        .put("1", 250.0, 100.0, false);
    for (i, (name, page)) in [
        ("Apples", "2"),
        ("Pears", "4"),
        ("Plums", "9"),
        ("Cherries", "15"),
    ]
    .iter()
    .enumerate()
    {
        let y = 120.0 + i as f32 * 14.0;
        list.put("-", 44.0, y, false).put(name, 90.0, y, false);
        contents
            .put(name, 44.0, y, false)
            .put(page, 250.0, y, false);
    }
    assert!(list.flow().tables.is_empty(), "{:?}", list.flow().blocks);
    assert!(
        contents.flow().tables.is_empty(),
        "{:?}",
        contents.flow().blocks
    );
}

/// Three columns without any rule; the rows have several lines and a gap between them.
fn wrapped(gap: f32) -> Sheet {
    let mut s = Sheet::default();
    let rows: [[&[&str]; 3]; 4] = [
        [&["Name"], &["What it does"], &["Price"]],
        [&["Alpha"], &["Reads the file", "and keeps it"], &["12"]],
        [&["Beta"], &["Writes it back", "when you ask"], &["7"]],
        [&["Gamma"], &["Does nothing", "at all yet"], &["150"]],
    ];
    let mut y = 100.0;
    for (r, row) in rows.iter().enumerate() {
        for (cell, x) in row.iter().zip([40.0, 110.0, 230.0]) {
            for (i, text) in cell.iter().enumerate() {
                s.put(text, x, y + 11.0 * i as f32, r == 0);
            }
        }
        y += 11.0 * row[1].len() as f32 + gap;
    }
    s
}

#[test]
fn cells_of_several_lines_without_rules_make_a_table() {
    // Rows apart by a gap, and rows told only by the first column.
    for gap in [8.0, 0.0] {
        let flow = wrapped(gap).flow();
        assert_eq!(flow.tables.len(), 1, "{gap}: {:?}", flow.blocks);
        assert_eq!(flow.blocks.len(), 1, "{gap}: {:?}", flow.blocks);
        let t = &flow.tables[0];
        assert!(t.header && !t.borders);
        assert_eq!(
            grid_text(t),
            vec![
                vec!["Name", "What it does", "Price"],
                vec!["Alpha", "Reads the file and keeps it", "12"],
                vec!["Beta", "Writes it back when you ask", "7"],
                vec!["Gamma", "Does nothing at all yet", "150"],
            ],
            "{gap}"
        );
    }
}

#[test]
fn paragraphs_side_by_side_are_no_table_of_wrapped_cells() {
    // Two and three columns of an article with blank lines between the paragraphs, level with
    // each other, and a short last column.
    for columns in [2usize, 3] {
        let mut s = Sheet::default();
        for c in 0..columns {
            let x = 30.0 + 170.0 * c as f32;
            for i in 0..9 {
                if c + 1 == columns && i == 8 {
                    continue;
                }
                let y = 100.0 + 12.0 * i as f32 + 8.0 * (i / 3) as f32;
                s.put(ARTICLE[(i + c * 3) % 12], x, y, false);
            }
        }
        assert!(
            s.flow().tables.is_empty(),
            "{columns}: {:?}",
            s.flow().blocks
        );
    }
}

#[test]
fn the_columns_of_an_index_are_no_table() {
    // Entries level with each other; sub-entries and long entries go on in the next line.
    let columns = [
        [
            "bus drivers, 493",
            "caching",
            "files, 513",
            "clusters, 387–388",
        ],
        [
            "class drivers, 494",
            "clients, memory",
            "limits, 447",
            "clock",
        ],
        ["heaps, 335, 340", "I/O", "overview, 537", "threads, 539"],
    ];
    let mut s = Sheet::default();
    for (c, entries) in columns.iter().enumerate() {
        for r in 0..12 {
            // One entry of a group is indented, as a sub-entry.
            let x = 30.0 + 130.0 * c as f32 + if r % 4 == 2 { 6.0 } else { 0.0 };
            // A blank line between the groups.
            let y = 100.0 + 12.0 * r as f32 + 8.0 * (r / 4) as f32;
            s.put(entries[r % 4], x, y, false);
        }
    }
    assert!(s.flow().tables.is_empty(), "{:?}", s.flow().blocks);
}

#[test]
fn a_list_with_wrapped_items_and_a_wrapped_contents_page_are_no_tables() {
    let mut list = Sheet::default();
    let mut contents = Sheet::default();
    let mut y = 100.0;
    for (i, name) in ["Apples", "Pears", "Plums", "Cherries"].iter().enumerate() {
        list.put("-", 40.0, y, false).put(name, 70.0, y, false).put(
            "and more of them",
            70.0,
            y + 11.0,
            false,
        );
        contents
            .put(name, 40.0, y, false)
            .put("and their many uses", 40.0, y + 11.0, false)
            .put(&format!("{}", 3 * i + 1), 250.0, y, false);
        y += 30.0;
    }
    assert!(list.flow().tables.is_empty(), "{:?}", list.flow().blocks);
    assert!(
        contents.flow().tables.is_empty(),
        "{:?}",
        contents.flow().blocks
    );
}

#[test]
fn the_new_tables_keep_every_letter() {
    for mut s in [booktabs(true), booktabs(false), wrapped(8.0), wrapped(0.0)] {
        s.put("Before the table", 40.0, 40.0, false).put(
            "After the table, a sentence.",
            40.0,
            260.0,
            false,
        );
        let with = s.flow();
        assert_eq!(with.tables.len(), 1, "{:?}", with.blocks);
        let mut all: Vec<char> = s
            .page
            .chars
            .iter()
            .map(|c| c.ch)
            .filter(|c| !c.is_whitespace())
            .collect();
        all.sort_unstable();
        assert_eq!(letters(&with), all);
    }
}

#[test]
fn turned_headings_in_an_upright_table_make_no_second_table() {
    let mut s = priced();
    for (x, text) in [(150.0, "one"), (220.0, "two")] {
        for (i, ch) in text.chars().enumerate() {
            let y = 118.0 - 4.0 * i as f32;
            s.page.chars.push(TextChar {
                ch,
                rect: TextRect {
                    x0: x + 30.0,
                    y0: y - 4.0,
                    x1: x + 40.0,
                    y1: y,
                },
                dir: TextDir::Up,
            });
        }
    }
    let flow = s.flow();
    assert_eq!(flow.tables.len(), 1, "{:?}", flow.blocks);
}

#[test]
fn a_table_without_rules_goes_on_over_a_page_break() {
    let second = |rows: &[(&str, &str, &str)]| {
        let mut s = Sheet::default();
        for (i, (a, b, c)) in rows.iter().enumerate() {
            let y = 40.0 + i as f32 * 14.0;
            let right = |t: &str, edge: f32| edge - t.chars().count() as f32 * W;
            s.put(a, 50.0, y, false)
                .put(b, right(b, 200.0), y, false)
                .put(c, right(c, 280.0), y, false);
        }
        s
    };
    let next = second(&[
        ("East", "7", "31"),
        ("Centre", "450", "8"),
        ("Isles", "2", "5"),
    ]);
    let flow = flow_of_pages(&[bare(), next], false);
    assert_eq!(flow.tables.len(), 1, "{:?}", flow.blocks);
    assert_eq!(flow.tables[0].rows.len(), 7);
}
