use super::*;
use crate::pdf::text::TextChar;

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
fn letters_running_another_way_are_left_out() {
    let mut chars = line("body text", 72.0, 100.0, 10.0);
    for c in &mut chars {
        c.dir = TextDir::Up;
    }
    assert!(analyse(&[page(vec![chars])]).is_empty());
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
