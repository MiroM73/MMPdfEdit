use super::*;
use crate::pdf::links::{LinkTarget, PageLink};
use crate::pdf::text::TextChar;
use crate::textflow_runs::plain_text;

const W: f32 = 5.0;

/// Chars of a line of text at (x, y) with letters `size` high; spaces get boxes, the line ends
/// with the break PDFium generates (no box).
fn line(text: &str, x: f32, y: f32, size: f32) -> Vec<TextChar> {
    let mut chars: Vec<TextChar> = text
        .chars()
        .enumerate()
        .map(|(i, ch)| TextChar {
            ch,
            rect: TextRect {
                x0: x + i as f32 * W,
                y0: y,
                x1: x + (i + 1) as f32 * W,
                y1: y + size,
            },
            dir: TextDir::Right,
        })
        .collect();
    for ch in ['\r', '\n'] {
        chars.push(TextChar {
            ch,
            rect: TextRect::default(),
            dir: TextDir::Right,
        });
    }
    chars
}

fn page(lines: Vec<Vec<TextChar>>) -> PageText {
    PageText {
        chars: lines.into_iter().flatten().collect(),
        ..PageText::default()
    }
}

fn texts(flow: &Flow) -> Vec<(Kind, String)> {
    flow.blocks
        .iter()
        .map(|b| (b.kind, b.text.clone()))
        .collect()
}

#[test]
fn lines_of_a_paragraph_are_joined_and_paragraphs_told_apart() {
    let p = page(vec![
        line("The first line of text", 72.0, 100.0, 10.0),
        line("goes on and on here.", 72.0, 112.0, 10.0),
        line("Second paragraph", 72.0, 136.0, 10.0),
    ]);
    let flow = analyse(&[p]);
    assert_eq!(
        texts(&flow),
        vec![
            (
                Kind::Paragraph,
                "The first line of text goes on and on here.".to_owned()
            ),
            (Kind::Paragraph, "Second paragraph".to_owned()),
        ]
    );
}

#[test]
fn a_short_last_line_ends_the_paragraph() {
    let p = page(vec![
        line("a long first line that reaches the edge", 72.0, 100.0, 10.0),
        line("short end.", 72.0, 112.0, 10.0),
        line("next paragraph starts here and is long", 72.0, 124.0, 10.0),
    ]);
    let flow = analyse(&[p]);
    assert_eq!(flow.blocks.len(), 2);
    assert_eq!(
        flow.blocks[0].text,
        "a long first line that reaches the edge short end."
    );
}

#[test]
fn an_indented_line_starts_a_paragraph() {
    let p = page(vec![
        line("text text text text text text text", 72.0, 100.0, 10.0),
        line("text text text text text text text", 72.0, 112.0, 10.0),
        line("indented text text text text text", 90.0, 124.0, 10.0),
        line("text text text text text text text", 72.0, 136.0, 10.0),
    ]);
    assert_eq!(analyse(&[p]).blocks.len(), 2);
}

#[test]
fn big_letters_make_a_heading() {
    let p = page(vec![
        line("Title", 72.0, 60.0, 24.0),
        line("body text body text body text body text", 72.0, 100.0, 10.0),
        line("body text body text body text body text", 72.0, 112.0, 10.0),
        line("Part", 72.0, 140.0, 15.0),
        line("body text body text body text body text", 72.0, 160.0, 10.0),
    ]);
    let flow = analyse(&[p]);
    let kinds: Vec<Kind> = flow.blocks.iter().map(|b| b.kind).collect();
    assert_eq!(
        kinds,
        vec![
            Kind::Heading(1),
            Kind::Paragraph,
            Kind::Heading(2),
            Kind::Paragraph
        ]
    );
}

#[test]
fn two_columns_are_read_one_after_the_other() {
    // The stream goes row by row, like an interleaved layout: left, right, left, right.
    let mut rows = Vec::new();
    for i in 0..4 {
        let y = 100.0 + i as f32 * 12.0;
        rows.push(line(&format!("left column line {i}."), 72.0, y, 10.0));
        rows.push(line(&format!("right column line {i}."), 320.0, y, 10.0));
    }
    let flow = analyse(&[page(rows)]);
    assert_eq!(flow.blocks.len(), 2, "{:?}", texts(&flow));
    assert!(flow.blocks[0].text.starts_with("left column line 0."));
    assert!(flow.blocks[0].text.ends_with("left column line 3."));
    assert!(flow.blocks[1].text.starts_with("right column line 0."));
}

#[test]
fn a_heading_over_two_columns_comes_first() {
    let mut rows = vec![line(
        "A Wide Title Across The Whole Page Here",
        72.0,
        50.0,
        20.0,
    )];
    for i in 0..3 {
        let y = 100.0 + i as f32 * 12.0;
        rows.push(line(&format!("left {i} aaaaaaaaaaaaaaaaa."), 72.0, y, 10.0));
        rows.push(line(
            &format!("right {i} bbbbbbbbbbbbbbbb."),
            330.0,
            y,
            10.0,
        ));
    }
    // Make the title span the page.
    rows.push(line(
        "Second wide line across the whole page width and more and more",
        72.0,
        300.0,
        10.0,
    ));
    rows[0] = line(
        "A Wide Title Across The Whole Page Here Which Is Long Enough",
        72.0,
        50.0,
        20.0,
    );
    let flow = analyse(&[page(rows)]);
    assert_eq!(flow.blocks[0].kind, Kind::Heading(1));
    assert!(flow.blocks[1].text.starts_with("left 0"));
    assert!(flow.blocks[2].text.starts_with("right 0"));
}

#[test]
fn a_single_column_with_ragged_lines_stays_one_column() {
    let p = page(vec![
        line("a longer line of the paragraph", 72.0, 100.0, 10.0),
        line("a shorter one", 72.0, 112.0, 10.0),
        line("and the page number", 250.0, 124.0, 10.0),
    ]);
    let flow = analyse(&[p]);
    assert!(!flow.blocks.is_empty());
    assert!(flow.blocks.iter().any(|b| b.text.contains("a longer line")));
}

#[test]
fn bullets_and_numbers_are_items() {
    let p = page(vec![
        line("Things to do:", 72.0, 90.0, 10.0),
        line("• first thing to do here", 72.0, 114.0, 10.0),
        line("• second thing to do here", 72.0, 126.0, 10.0),
        line("3. the third thing to do", 72.0, 138.0, 10.0),
    ]);
    let flow = analyse(&[p]);
    assert_eq!(flow.blocks.len(), 4);
    assert_eq!(flow.blocks[1].kind, Kind::Item);
    assert_eq!(flow.blocks[1].marker, "•");
    assert_eq!(flow.blocks[1].text, "first thing to do here");
    assert_eq!(flow.blocks[3].marker, "3.");
}

#[test]
fn markers() {
    assert_eq!(marker_len("• text"), Some("•".len()));
    assert_eq!(marker_len("12. text"), Some(3));
    assert_eq!(marker_len("b) text"), Some(2));
    assert_eq!(marker_len("1234. text"), None);
    assert_eq!(marker_len("2019 was"), None);
    assert_eq!(marker_len("-text"), None);
    assert_eq!(marker_len("J. Smith"), None);
}

#[test]
fn a_word_divided_at_the_end_of_a_line_is_joined() {
    let mut first = line("a very long line with a divid", 72.0, 100.0, 10.0);
    first.pop();
    first.pop();
    first.push(TextChar {
        ch: LINE_HYPHEN,
        rect: TextRect::default(),
        dir: TextDir::Right,
    });
    let second = line("ed word inside the paragraph", 72.0, 112.0, 10.0);
    let flow = analyse(&[page(vec![first, second])]);
    assert_eq!(flow.blocks.len(), 1);
    assert_eq!(
        flow.blocks[0].text,
        "a very long line with a divided word inside the paragraph"
    );
}

#[test]
fn a_hyphen_before_a_capital_stays() {
    let mut first = line("a very long line of the Czecho", 72.0, 100.0, 10.0);
    first.truncate(first.len() - 2);
    first.push(TextChar {
        ch: LINE_HYPHEN,
        rect: TextRect::default(),
        dir: TextDir::Right,
    });
    let second = line("Slovak text goes on and on here", 72.0, 112.0, 10.0);
    let flow = analyse(&[page(vec![first, second])]);
    assert!(
        flow.blocks[0].text.contains("Czecho-Slovak"),
        "{}",
        flow.blocks[0].text
    );
}

#[test]
fn pages_without_text_are_counted() {
    let flow = analyse(&[
        PageText::default(),
        page(vec![line("x y z", 72.0, 100.0, 10.0)]),
    ]);
    assert_eq!(flow.empty_pages, 1);
    assert_eq!(flow.blocks.len(), 1);
    assert!(analyse(&[PageText::default()]).is_empty());
}

#[test]
fn a_gap_without_a_space_char_becomes_a_space() {
    let mut chars = line("ab", 72.0, 100.0, 10.0);
    chars.truncate(2);
    chars.extend(line("cd", 72.0 + 2.0 * W + 6.0, 100.0, 10.0));
    let flow = analyse(&[page(vec![chars])]);
    assert_eq!(flow.blocks[0].text, "ab cd");
}

#[test]
fn control_characters_do_not_reach_the_text() {
    let mut chars = line("ab", 72.0, 100.0, 10.0);
    chars.insert(
        1,
        TextChar {
            ch: '\u{c}',
            rect: TextRect::default(),
            dir: TextDir::Right,
        },
    );
    let flow = analyse(&[page(vec![chars])]);
    assert_eq!(flow.blocks[0].text, "ab");
}

#[test]
fn letters_running_another_way_are_a_paragraph_of_their_own() {
    let mut chars = line("body text", 72.0, 100.0, 10.0);
    for c in &mut chars {
        c.dir = TextDir::Up;
    }
    // Since #196 they are written in their own direction (details: textflow_edges_tests.rs).
    let flow = analyse(&[page(vec![chars])]);
    let all: String = flow.blocks.iter().map(|b| b.text.as_str()).collect();
    assert_eq!(all.replace(' ', ""), "bodytext");
}

#[test]
fn a_heading_that_crosses_the_gutter_does_not_join_the_columns() {
    // The title is not wider than 70 % of the page, but it stands over the gutter.
    let mut rows = vec![line("A title over the gutter", 150.0, 50.0, 20.0)];
    for i in 0..6 {
        let y = 100.0 + i as f32 * 12.0;
        rows.push(line(
            &format!("left {i} aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa."),
            72.0,
            y,
            10.0,
        ));
        rows.push(line(
            &format!("right {i} bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb."),
            330.0,
            y,
            10.0,
        ));
    }
    let flow = analyse(&[page(rows)]);
    assert_eq!(flow.blocks.len(), 3, "{:?}", texts(&flow));
    assert_eq!(flow.blocks[0].kind, Kind::Heading(1));
    assert!(flow.blocks[1].text.starts_with("left 0"));
    assert!(flow.blocks[2].text.starts_with("right 0"));
}

#[test]
fn two_stretches_of_columns_keep_their_order() {
    let mut rows = Vec::new();
    for (top, title) in [
        (100.0, "First heading that stands across the gutter"),
        (300.0, "Second heading that stands across the gutter"),
    ] {
        rows.push(line(title, 150.0, top - 30.0, 18.0));
        for i in 0..4 {
            let y = top + i as f32 * 12.0;
            rows.push(line(
                &format!("L{top} {i} aaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
                72.0,
                y,
                10.0,
            ));
            rows.push(line(
                &format!("R{top} {i} bbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
                330.0,
                y,
                10.0,
            ));
        }
    }
    let flow = analyse(&[page(rows)]);
    let order: Vec<String> = flow
        .blocks
        .iter()
        .map(|b| b.text.chars().take(4).collect())
        .collect();
    assert_eq!(
        order,
        ["Firs", "L100", "R100", "Seco", "L300", "R300"],
        "{:?}",
        texts(&flow)
    );
}

#[test]
fn ragged_columns_with_longer_lines_are_still_columns() {
    // The lines of the left column end at different places, some close to the gutter.
    let mut rows = vec![line(
        "A title that stands over the gutter",
        100.0,
        50.0,
        20.0,
    )];
    for i in 0..8 {
        let y = 100.0 + i as f32 * 12.0;
        let left = format!("left {i} {}.", "a".repeat(10 + (i % 3) * 12));
        rows.push(line(&left, 72.0, y, 10.0));
        rows.push(line(
            &format!("right {i} {}", "b".repeat(20) + "."),
            330.0,
            y,
            10.0,
        ));
    }
    let flow = analyse(&[page(rows)]);
    let texts = texts(&flow);
    let last_left = texts.iter().rposition(|(_, t)| t.contains("left")).unwrap();
    let first_right = texts.iter().position(|(_, t)| t.contains("right")).unwrap();
    assert!(last_left < first_right, "{texts:?}");
}

#[test]
fn a_paragraph_goes_on_in_the_next_column_and_on_the_next_page() {
    let long =
        |t: &str, x: f32, y: f32| line(&format!("{t} {}", "w".repeat(40 - t.len())), x, y, 10.0);
    let mut rows = Vec::new();
    for i in 0..6 {
        let y = 100.0 + i as f32 * 12.0;
        // The left column ends in the middle of a sentence, the right one goes on with it.
        let left = if i == 5 {
            long("the sentence is not", 72.0, y)
        } else {
            long(&format!("left {i}"), 72.0, y)
        };
        rows.push(left);
        let right = if i == 0 {
            long("finished in the other column.", 330.0, y)
        } else {
            long(&format!("right {i}"), 330.0, y)
        };
        rows.push(right);
    }
    let flow = analyse(&[page(rows)]);
    let first = &flow.blocks[0].text;
    assert!(
        first.contains("not www") && first.contains("finished in the other column."),
        "{:?}",
        texts(&flow)
    );
    // A finished paragraph or a capital letter keeps the blocks apart.
    let a = page(vec![line(
        "one sentence that ends here.",
        72.0,
        100.0,
        10.0,
    )]);
    let b = page(vec![line("next page starts lower", 72.0, 100.0, 10.0)]);
    assert_eq!(analyse(&[a, b]).blocks.len(), 2);
    let a = page(vec![line("an unfinished sentence", 72.0, 100.0, 10.0)]);
    let b = page(vec![line("Starts with a capital", 72.0, 100.0, 10.0)]);
    assert_eq!(analyse(&[a, b]).blocks.len(), 2);
    let a = page(vec![line("an unfinished sentence", 72.0, 100.0, 10.0)]);
    let b = page(vec![line("goes on here.", 72.0, 100.0, 10.0)]);
    assert_eq!(
        analyse(&[a, b]).blocks[0].text,
        "an unfinished sentence goes on here."
    );
}

#[test]
fn a_heading_of_two_lines_is_one_heading() {
    let p = page(vec![
        line("A heading that wraps over", 72.0, 60.0, 14.0),
        line("two lines", 72.0, 76.0, 14.0),
        line("body text body text body text body text", 72.0, 110.0, 10.0),
        line("body text body text body text body text", 72.0, 122.0, 10.0),
        line("body text body text body text body text", 72.0, 134.0, 10.0),
    ]);
    let flow = analyse(&[p]);
    assert_eq!(flow.blocks[0].kind, Kind::Heading(2), "{:?}", texts(&flow));
    assert_eq!(flow.blocks[0].text, "A heading that wraps over two lines");
}

// ---------------------------------------------------------------------------------------------
// The look of the text (#194)

fn look(bold: bool, italic: bool, family: &str, color: [u8; 3]) -> CharStyle {
    CharStyle {
        bold,
        italic,
        family: Some(family.into()),
        color,
    }
}

fn regular() -> CharStyle {
    look(false, false, "Arial", [0, 0, 0])
}

fn bold() -> CharStyle {
    look(true, false, "Arial", [0, 0, 0])
}

/// A page of rows `(text, y)` with 10 pt letters; `style(row, column)` is the look of a letter.
fn styled_page(rows: &[(&str, f32)], style: impl Fn(usize, usize) -> CharStyle) -> PageText {
    let mut chars = Vec::new();
    let mut styles = Vec::new();
    for (r, (text, y)) in rows.iter().enumerate() {
        let n = text.chars().count();
        for (c, ch) in line(text, 10.0, *y, 10.0).into_iter().enumerate() {
            if c < n {
                crate::pdf::textstyle::push_style(&mut styles, chars.len(), style(r, c));
            }
            chars.push(ch);
        }
    }
    PageText { chars, styles }
}

const BODY: [&str; 3] = [
    "This is the first line of a body text",
    "that goes on for a while and then",
    "it ends here with a full stop.",
];

/// A heading row (`y` 0) over the three body lines.
fn with_heading(heading: &str) -> Vec<(&str, f32)> {
    vec![
        (heading, 0.0),
        (BODY[0], 28.0),
        (BODY[1], 40.0),
        (BODY[2], 52.0),
    ]
}

fn kinds(flow: &Flow) -> Vec<(Kind, &str)> {
    flow.blocks
        .iter()
        .map(|b| (b.kind, b.text.as_str()))
        .collect()
}

#[test]
fn a_bold_line_at_body_size_is_a_heading() {
    let rows = with_heading("Methods");
    let page = styled_page(&rows, |r, _| if r == 0 { bold() } else { regular() });
    let flow = analyse(&[page]);
    let blocks = kinds(&flow);
    assert_eq!(blocks.len(), 2, "{blocks:?}");
    assert_eq!(blocks[0], (Kind::Heading(3), "Methods"));
    assert_eq!(blocks[1].0, Kind::Paragraph);
    // The heading is bold by its style: its run says nothing.
    assert_eq!(flow.blocks[0].runs, vec![Run::plain("Methods")]);
}

#[test]
fn bold_lines_that_are_no_headings() {
    let regular_body = |r: usize, _c: usize| if r == 0 { bold() } else { regular() };
    // Ends like a sentence.
    let flow = analyse(&[styled_page(&with_heading("Methods."), regular_body)]);
    assert_eq!(flow.blocks[0].kind, Kind::Paragraph);
    // A list item.
    let flow = analyse(&[styled_page(&with_heading("1. Methods"), regular_body)]);
    assert_eq!(flow.blocks[0].kind, Kind::Item);
    // As wide as the column.
    let wide = "Methods that are as wide as the body text";
    let flow = analyse(&[styled_page(&with_heading(wide), regular_body)]);
    assert_eq!(flow.blocks[0].kind, Kind::Paragraph);
    // A bold run-in at the start of a paragraph.
    let page = styled_page(&with_heading("Note: details"), |r, c| {
        if r == 0 && c < 5 { bold() } else { regular() }
    });
    let flow = analyse(&[page]);
    assert_eq!(flow.blocks[0].kind, Kind::Paragraph);
    assert!(flow.blocks[0].runs[0].style.bold);
    assert_eq!(flow.blocks[0].runs[0].text, "Note:");
    // A paragraph of bold lines.
    let rows = [
        ("Some bold paragraph that is long", 0.0),
        ("and goes on for two lines", 12.0),
        (BODY[0], 40.0),
        (BODY[1], 52.0),
        (BODY[2], 64.0),
    ];
    let page = styled_page(&rows, |r, _| if r < 2 { bold() } else { regular() });
    let flow = analyse(&[page]);
    assert!(flow.blocks.iter().all(|b| b.kind == Kind::Paragraph));
}

#[test]
fn when_most_of_the_text_is_bold_bold_means_nothing() {
    let page = styled_page(&with_heading("Methods"), |_, _| bold());
    let flow = analyse(&[page]);
    assert!(flow.blocks.iter().all(|b| b.kind == Kind::Paragraph));
    // The text is bold all the same.
    assert!(flow.blocks[0].runs.iter().all(|r| r.style.bold));
}

#[test]
fn a_paragraph_keeps_its_bold_word_and_italic_phrase() {
    // `one bold word and an italic phrase`: the letters 4..8 are bold, 18..34 italic.
    let rows = [("one bold word and an italic phrase here", 0.0)];
    let italic = look(false, true, "Arial", [0, 0, 0]);
    let page = styled_page(&rows, |_, c| match c {
        4..=7 => bold(),
        18..=33 => italic.clone(),
        _ => regular(),
    });
    let flow = analyse(&[page]);
    let runs = &flow.blocks[0].runs;
    let texts: Vec<&str> = runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(
        texts,
        ["one ", "bold", " word and ", "an italic phrase", " here"]
    );
    assert!(runs[1].style.bold && !runs[1].style.italic);
    assert!(runs[3].style.italic && !runs[3].style.bold);
    assert_eq!(plain_text(runs), flow.blocks[0].text);
    // A space between two bold words is bold.
    let page = styled_page(&[("two bold words here", 0.0)], |_, c| {
        if c < 14 { bold() } else { regular() }
    });
    let flow = analyse(&[page]);
    assert_eq!(flow.blocks[0].runs.len(), 2);
    assert_eq!(flow.blocks[0].runs[0].text, "two bold words");
    assert!(flow.blocks[0].runs[0].style.bold);
}

#[test]
fn the_runs_follow_the_text_over_lines_and_pages() {
    let rows = [
        ("the first line of a para-", 0.0),
        ("graph and the second line", 12.0),
    ];
    let page = styled_page(&rows, |r, _| if r == 1 { bold() } else { regular() });
    let mut first = page.clone();
    // The hyphen at the end of the first line is a generated one.
    let at = first.chars.iter().position(|c| c.ch == '-').unwrap();
    first.chars[at].ch = LINE_HYPHEN;
    first.chars[at].rect = TextRect::default();
    let flow = analyse(&[first]);
    assert_eq!(
        flow.blocks[0].text,
        "the first line of a paragraph and the second line"
    );
    assert_eq!(plain_text(&flow.blocks[0].runs), flow.blocks[0].text);
    assert!(!flow.blocks[0].runs[0].style.bold);
    assert!(flow.blocks[0].runs.last().unwrap().style.bold);
}

#[test]
fn family_and_colour_are_kept_only_when_they_differ() {
    let red = look(false, false, "Arial", [255, 0, 0]);
    let white = look(false, false, "Arial", [255, 255, 255]);
    let mono = look(false, false, "Courier New", [10, 10, 10]);
    let rows = [("normal red white mono and more normal text here", 0.0)];
    let page = styled_page(&rows, |_, c| match c {
        7..=9 => red.clone(),
        11..=15 => white.clone(),
        17..=20 => mono.clone(),
        _ => regular(),
    });
    let flow = analyse(&[page]);
    assert_eq!(flow.default_family.as_deref(), Some("Arial"));
    let runs = &flow.blocks[0].runs;
    let red_run = runs.iter().find(|r| r.text == "red").unwrap();
    assert_eq!(red_run.style.color, Some([255, 0, 0]));
    // White text on a white page is written without a colour, black is the default.
    assert!(
        runs.iter()
            .filter(|r| r.text != "red")
            .all(|r| r.style.color.is_none())
    );
    let mono_run = runs.iter().find(|r| r.text == "mono").unwrap();
    assert_eq!(mono_run.style.family.as_deref(), Some("Courier New"));
    assert!(
        runs.iter()
            .filter(|r| r.text != "mono")
            .all(|r| r.style.family.is_none())
    );
}

fn link(x0: f32, x1: f32, target: LinkTarget) -> PageLink {
    PageLink {
        rect: TextRect {
            x0,
            y0: -1.0,
            x1,
            y1: 11.0,
        },
        target,
    }
}

#[test]
fn only_web_and_mail_links_become_hyperlinks() {
    // Letters 10 + 5 * column; `see site and mail me or run it`.
    let page = styled_page(&[("see site and mail me or run it", 0.0)], |_, _| regular());
    let uri = |s: &str| LinkTarget::Uri(s.into());
    let links = [
        link(31.0, 49.0, uri("https://example.com/a?b=1&c=2")),
        link(76.0, 94.0, uri("mailto:me@example.com")),
        link(96.0, 120.0, uri("javascript:alert(1)")),
        link(125.0, 150.0, uri("file:///C:/Windows/system32/cmd.exe")),
        link(
            0.0,
            20.0,
            LinkTarget::Page {
                page: 2,
                at: None,
                zoom: None,
            },
        ),
    ];
    let mut builder = FlowBuilder::new();
    builder.add_page_with_links(&page, &links);
    let flow = builder.finish();
    let linked: Vec<(&str, &str)> = flow.blocks[0]
        .runs
        .iter()
        .filter_map(|r| r.link.as_deref().map(|l| (r.text.as_str(), l)))
        .collect();
    assert_eq!(
        linked,
        [
            ("site", "https://example.com/a?b=1&c=2"),
            ("mail", "mailto:me@example.com")
        ]
    );
    assert_eq!(flow.blocks[0].text, "see site and mail me or run it");
}
