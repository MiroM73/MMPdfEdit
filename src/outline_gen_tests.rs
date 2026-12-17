use super::*;
use crate::pdf::links::PageLink;
use crate::pdf::styles::Trailing;
use crate::pdf::text::TextRect;

const H: f32 = 842.0;

fn line(text: &str, y: f32, size: f32, bold: bool) -> StyledLine {
    StyledLine {
        text: text.into(),
        rect: TextRect {
            x0: 72.0,
            y0: y,
            x1: 72.0 + text.len() as f32 * size * 0.5,
            y1: y + size,
        },
        size,
        bold,
        dir: TextDir::Right,
        trailing: None,
    }
}

fn at_x(mut l: StyledLine, x: f32) -> StyledLine {
    let w = l.rect.x1 - l.rect.x0;
    l.rect.x0 = x;
    l.rect.x1 = x + w;
    l
}

/// A line of a table of contents: `title ..... number`.
fn toc(title: &str, number: &str, y: f32) -> StyledLine {
    let mut l = line(&format!("{title} ........ {number}"), y, 11.0, false);
    l.trailing = Some(Trailing {
        number: number.into(),
        gap: 60.0,
        leaders: true,
    });
    l
}

fn page(lines: Vec<StyledLine>) -> PageStyles {
    PageStyles {
        width: 595.0,
        height: H,
        lines,
        links: Vec::new(),
    }
}

fn body(y: f32) -> Vec<StyledLine> {
    (0..8)
        .map(|i| {
            line(
                "Body text that runs along the whole line of the page.",
                y + i as f32 * 14.0,
                11.0,
                false,
            )
        })
        .collect()
}

/// A page with a running header, a page number and the given lines.
fn with_furniture(number: usize, mut lines: Vec<StyledLine>) -> PageStyles {
    lines.insert(
        0,
        line(
            &format!("Journal of Things, vol. {number}"),
            20.0,
            9.0,
            false,
        ),
    );
    lines.push(line(&number.to_string(), 815.0, 9.0, false));
    page(lines)
}

fn titles(items: &[GenItem]) -> Vec<(usize, &str, usize)> {
    items
        .iter()
        .map(|i| (i.level, i.title.as_str(), i.page))
        .collect()
}

fn no_title(_: usize) -> String {
    String::new()
}

#[test]
fn headings_get_levels_by_size_and_weight() {
    let mut one = vec![
        line("A Big Document Title", 80.0, 30.0, true),
        line("1 Introduction", 160.0, 24.0, true),
    ];
    one.extend(body(200.0));
    let mut two = vec![line("1.1 Background", 80.0, 18.0, false)];
    two.extend(body(110.0));
    two.push(line("Bold Heading", 260.0, 11.0, true));
    two.extend(body(280.0));
    let mut three = vec![line("2 Methods", 80.0, 24.0, true)];
    three.extend(body(120.0));
    three.push(line("2.1 Setup", 260.0, 18.0, false));
    three.extend(body(290.0));
    let pages = vec![
        with_furniture(1, one),
        with_furniture(2, two),
        with_furniture(3, three),
    ];
    let items = generate(&pages, &[], &Options::default(), &no_title);
    assert_eq!(
        titles(&items),
        vec![
            (0, "1 Introduction", 0),
            (1, "1.1 Background", 1),
            (2, "Bold Heading", 1),
            (0, "2 Methods", 2),
            (1, "2.1 Setup", 2),
        ]
    );
    // The place is a little above the heading.
    assert_eq!(items[0].y, 156.0);
    // With the title, and only two levels.
    let options = Options {
        skip_title: false,
        max_levels: 2,
        ..Options::default()
    };
    let items = generate(&pages, &[], &options, &no_title);
    assert_eq!(
        titles(&items),
        vec![
            (0, "A Big Document Title", 0),
            (1, "1 Introduction", 0),
            (1, "2 Methods", 2),
        ]
    );
    // Running headers and page numbers are kept only when asked.
    let options = Options {
        skip_running: false,
        ..Options::default()
    };
    let items = generate(&pages, &[], &options, &no_title);
    assert!(items.iter().all(|i| !i.title.starts_with("Journal")));
}

#[test]
fn a_heading_on_two_lines_is_one_bookmark_and_sideways_text_and_bold_paragraphs_are_not() {
    let mut lines = vec![
        line("A Long Heading That", 80.0, 20.0, true),
        line("Goes On", 102.0, 20.0, true),
    ];
    lines.extend(body(140.0));
    // A bold paragraph of body size.
    lines.push(line(
        "Warning: this paragraph is bold all the way",
        300.0,
        11.0,
        true,
    ));
    lines.push(line("and goes on for a second line.", 314.0, 11.0, true));
    lines.extend(body(340.0));
    // Text in the margin running up the page.
    let mut side = line("arXiv:2601.12345v1 [cs.CL]", 400.0, 20.0, false);
    side.dir = TextDir::Up;
    lines.push(side);
    let items = generate(&[page(lines)], &[], &Options::default(), &no_title);
    assert_eq!(titles(&items), vec![(0, "A Long Heading That Goes On", 0)]);
}

/// The table of contents is page 1 (printed i), the chapters start on page 3 (printed 1).
fn book() -> Vec<PageStyles> {
    let entries = [
        ("Introduction", "1"),
        ("Methods", "3"),
        ("Results", "5"),
        ("Discussion", "7"),
        ("References", "9"),
    ];
    let mut toc_lines = vec![line("Contents", 60.0, 18.0, true)];
    for (i, (title, number)) in entries.iter().enumerate() {
        toc_lines.push(toc(title, number, 120.0 + i as f32 * 20.0));
    }
    // An indented one, wrapped over two lines.
    toc_lines.insert(
        2,
        at_x(
            line("Why this matters and what it", 140.0, 11.0, false),
            90.0,
        ),
    );
    let wrapped = at_x(toc("changes", "2", 152.0), 90.0);
    toc_lines.insert(3, wrapped);
    for l in toc_lines.iter_mut().skip(4) {
        l.rect.y0 += 40.0;
        l.rect.y1 += 40.0;
    }
    let mut pages = vec![
        page(vec![line("A Book", 200.0, 30.0, true)]),
        page(toc_lines),
    ];
    for p in 0..10 {
        let mut lines = Vec::new();
        if let Some((title, _)) = entries
            .iter()
            .find(|(_, n)| n.parse::<usize>() == Ok(p + 1))
        {
            lines.push(line(title, 80.0, 24.0, true));
        }
        lines.extend(body(120.0));
        pages.push(page(lines));
    }
    pages
}

#[test]
fn a_table_of_contents_finds_the_offset_of_its_page_numbers() {
    let items = generate(
        &book(),
        &[],
        &Options {
            method: Method::Contents,
            ..Options::default()
        },
        &no_title,
    );
    assert_eq!(
        titles(&items),
        vec![
            (0, "Introduction", 2),
            (1, "Why this matters and what it changes", 3),
            (0, "Methods", 4),
            (0, "Results", 6),
            (0, "Discussion", 8),
            (0, "References", 10),
        ]
    );
    // The chapters were found on their pages; the section has no heading of its own.
    let verified: Vec<bool> = items.iter().map(|i| i.verified).collect();
    assert_eq!(verified, vec![true, false, true, true, true, true]);
    assert_eq!(items[0].y, 76.0);
    // The table of contents is no heading of the heading method, and neither is the title page
    // before it.
    let headings = generate(&book(), &[], &Options::default(), &no_title);
    assert!(headings.iter().all(|i| i.page > 1), "{headings:?}");
    assert_eq!(headings[0].title, "Introduction");
    let all = generate(
        &book(),
        &[],
        &Options {
            skip_title: false,
            ..Options::default()
        },
        &no_title,
    );
    assert_eq!(all[0].title, "A Book");
}

#[test]
fn labels_and_links_of_a_table_of_contents_win() {
    let mut pages = book();
    // Labels that put printed 1 on page 4 (index 3) – wrong for this book, but they are trusted.
    let labels: Vec<String> = ["a", "b", "c", "1", "2", "3", "4", "5", "6", "7", "8", "9"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let options = Options {
        method: Method::Contents,
        ..Options::default()
    };
    let items = generate(&pages, &labels, &options, &no_title);
    assert_eq!(items[0].page, 3);
    assert!(!items[0].verified, "the title is not on that page");
    // A link over the line of "Results" leads to page 11.
    let results = pages[1]
        .lines
        .iter()
        .find(|l| l.text.starts_with("Results"))
        .unwrap()
        .rect;
    pages[1].links.push(PageLink {
        rect: results,
        target: LinkTarget::Page {
            page: 11,
            at: Some((None, Some(33.0))),
            zoom: None,
        },
    });
    let items = generate(&pages, &[], &options, &no_title);
    let r = items.iter().find(|i| i.title == "Results").unwrap();
    assert_eq!((r.page, r.y, r.verified), (11, 33.0, true));
}

#[test]
fn every_page_and_a_scan() {
    let pages = vec![page(Vec::new()), page(Vec::new())];
    assert!(!has_text(&pages));
    let items = generate(
        &pages,
        &[],
        &Options {
            method: Method::Pages,
            ..Options::default()
        },
        &|p| format!("Strana {}", p + 1),
    );
    assert_eq!(titles(&items), vec![(0, "Strana 1", 0), (0, "Strana 2", 1)]);
    assert!(generate(&pages, &[], &Options::default(), &no_title).is_empty());
    assert!(has_text(&book()));
}

#[test]
fn the_tree_and_the_level_edits() {
    let item = |title: &str, level: usize, keep: bool| GenItem {
        title: title.into(),
        page: 0,
        y: 0.0,
        level,
        keep,
        verified: true,
    };
    // A level skipped and an item left out: its children go to the kept item before it.
    let mut items = vec![
        item("A", 0, true),
        item("a", 2, true),
        item("B", 0, false),
        item("b", 1, true),
    ];
    let tree = to_tree(&items);
    let shape: Vec<(String, Vec<String>)> = tree
        .iter()
        .map(|n| {
            (
                n.item.title.clone(),
                n.children.iter().map(|c| c.item.title.clone()).collect(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        vec![("A".to_string(), vec!["a".to_string(), "b".to_string()])]
    );
    indent(&mut items, 0);
    assert_eq!(items[0].level, 0, "the first item stays at the top");
    indent(&mut items, 3);
    assert_eq!(
        items[3].level, 1,
        "not deeper than one below the item before"
    );
    outdent(&mut items, 1);
    assert_eq!(items[1].level, 1);
}

fn rows(spec: &[(&str, usize)]) -> Vec<GenItem> {
    spec.iter()
        .map(|(t, l)| GenItem {
            title: (*t).into(),
            page: 0,
            y: 0.0,
            level: *l,
            keep: true,
            verified: true,
        })
        .collect()
}

fn shape(items: &[GenItem]) -> Vec<(String, usize)> {
    items.iter().map(|i| (i.title.clone(), i.level)).collect()
}

fn expect(spec: &[(&str, usize)]) -> Vec<(String, usize)> {
    spec.iter().map(|(t, l)| ((*t).to_string(), *l)).collect()
}

#[test]
fn move_block_takes_the_sub_rows_along() {
    let mut items = rows(&[("A", 0), ("a", 1), ("B", 0), ("b", 1), ("C", 0)]);
    // The last row to the top.
    assert!(move_to(&mut items, 4, 0, Zone::Before));
    assert_eq!(
        shape(&items),
        expect(&[("C", 0), ("A", 0), ("a", 1), ("B", 0), ("b", 1)])
    );
    // The first row to the end, after the block of B.
    assert!(move_to(&mut items, 0, 3, Zone::After));
    assert_eq!(
        shape(&items),
        expect(&[("A", 0), ("a", 1), ("B", 0), ("b", 1), ("C", 0)])
    );
    // A block with its child into another row: one level deeper, children shift too.
    assert!(move_to(&mut items, 0, 4, Zone::Into));
    assert_eq!(
        shape(&items),
        expect(&[("B", 0), ("b", 1), ("C", 0), ("A", 1), ("a", 2)])
    );
}

#[test]
fn move_block_refuses_its_own_subtree_and_no_ops() {
    let mut items = rows(&[("A", 0), ("a", 1), ("aa", 2), ("B", 0)]);
    let before = shape(&items);
    assert!(!move_to(&mut items, 0, 0, Zone::Before));
    assert!(!move_to(&mut items, 0, 2, Zone::Into));
    assert!(!move_to(&mut items, 1, 2, Zone::After));
    assert!(!move_to(&mut items, 0, 3, Zone::Before), "same place");
    assert!(!move_block(&mut items, 0, 2, 1));
    assert!(!move_to(&mut items, 9, 0, Zone::Before));
    assert_eq!(shape(&items), before);
}

#[test]
fn move_block_keeps_the_levels_valid() {
    // A deep row to the top becomes a top row, the rows below it are tidied up.
    let mut items = rows(&[("A", 0), ("a", 1), ("aa", 2), ("B", 0)]);
    assert!(move_to(&mut items, 2, 0, Zone::Before));
    assert_eq!(
        shape(&items),
        expect(&[("aa", 0), ("A", 0), ("a", 1), ("B", 0)])
    );
    // Into the row right above: an indent.
    let mut items = rows(&[("A", 0), ("B", 0)]);
    assert!(move_to(&mut items, 1, 0, Zone::Into));
    assert_eq!(shape(&items), expect(&[("A", 0), ("B", 1)]));
    // A block taken out from between rows: the row after it is not left too deep.
    let mut items = rows(&[("A", 0), ("a", 1), ("x", 0), ("y", 1)]);
    assert!(move_to(&mut items, 2, 0, Zone::Before));
    assert!(items[0].level == 0 && items.iter().skip(1).all(|i| i.level <= 1));
}

#[test]
fn a_move_leaves_the_other_rows_as_they_are() {
    // The generator's first row need not be level 0 (title left out): seen in the running program.
    let mut items = rows(&[("P", 2), ("A", 2), ("S", 1)]);
    assert!(move_to(&mut items, 2, 0, Zone::Before));
    assert_eq!(shape(&items), expect(&[("S", 2), ("P", 2), ("A", 2)]));
    // Three siblings in the new order, not a chain.
    let tree = to_tree(&items);
    assert_eq!(tree.len(), 3);
    assert!(tree.iter().all(|n| n.children.is_empty()));
    // Taking a block out does not re-level the rows after it.
    let mut items = rows(&[("A", 0), ("a", 1), ("x", 0), ("y", 1), ("z", 1)]);
    assert!(move_to(&mut items, 0, 4, Zone::After));
    assert_eq!(
        shape(&items),
        expect(&[("x", 0), ("y", 1), ("z", 1), ("A", 1), ("a", 2)])
    );
}
