use super::*;
use crate::pdf::text::TextChar;
use crate::textflow::{Flow, FlowBuilder, Kind};

const W: f32 = 5.0;
const PAGE: (f32, f32) = (600.0, 800.0);

/// Letters of a line of text at (x, y), `size` high, then the break PDFium generates.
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
    chars.extend(breaks(TextDir::Right));
    chars
}

fn breaks(dir: TextDir) -> [TextChar; 2] {
    ['\r', '\n'].map(|ch| TextChar {
        ch,
        rect: TextRect::default(),
        dir,
    })
}

/// A line of text that runs in `dir`; (x, y) is the top left of its box. `Down`: top to bottom,
/// `Up`: bottom to top, `Left`: right to left (upside down).
fn turned(text: &str, dir: TextDir, x: f32, y: f32, size: f32) -> Vec<TextChar> {
    let n = text.chars().count();
    let mut chars: Vec<TextChar> = text
        .chars()
        .enumerate()
        .map(|(i, ch)| {
            let (i, back) = (i as f32, (n - i) as f32);
            let rect = match dir {
                TextDir::Down => TextRect {
                    x0: x,
                    x1: x + size,
                    y0: y + i * W,
                    y1: y + (i + 1.0) * W,
                },
                TextDir::Up => TextRect {
                    x0: x,
                    x1: x + size,
                    y0: y + (back - 1.0) * W,
                    y1: y + back * W,
                },
                _ => TextRect {
                    x0: x + (back - 1.0) * W,
                    x1: x + back * W,
                    y0: y,
                    y1: y + size,
                },
            };
            TextChar { ch, rect, dir }
        })
        .collect();
    chars.extend(breaks(dir));
    chars
}

fn page(lines: Vec<Vec<TextChar>>) -> PageText {
    PageText {
        chars: lines.into_iter().flatten().collect(),
        ..PageText::default()
    }
}

fn flow_of(pages: &[PageText], leave_out: bool) -> Flow {
    let mut builder = FlowBuilder::new();
    builder.set_leave_out_edges(leave_out);
    for p in pages {
        builder.add_page_sized(p, &[], Some(PAGE));
    }
    builder.finish()
}

fn texts(flow: &Flow) -> Vec<String> {
    flow.blocks.iter().map(|b| b.text.clone()).collect()
}

fn count(flow: &Flow, needle: &str) -> usize {
    flow.blocks
        .iter()
        .filter(|b| b.text.contains(needle))
        .count()
}

/// A report: a header (title), two lines of body text and a page number at the foot.
fn report(pages: usize, header: &str, number: impl Fn(usize) -> Option<String>) -> Vec<PageText> {
    (0..pages)
        .map(|i| {
            let mut lines = vec![
                line(
                    &format!("Paragraph on page {} says something new", i + 1),
                    72.0,
                    120.0,
                    10.0,
                ),
                line(
                    &format!("and ends here with number {}.", i * 7 + 3),
                    72.0,
                    132.0,
                    10.0,
                ),
            ];
            if !header.is_empty() {
                lines.push(line(header, 72.0, 30.0, 10.0));
            }
            if let Some(n) = number(i) {
                lines.push(line(&n, 290.0, 760.0, 10.0));
            }
            page(lines)
        })
        .collect()
}

#[test]
fn a_header_and_page_numbers_leave_the_body() {
    let pages = report(20, "Annual Report of the Board", |i| {
        Some((i + 1).to_string())
    });
    let flow = flow_of(&pages, true);
    assert_eq!(flow.blocks.len(), 20, "{:?}", texts(&flow));
    assert_eq!(count(&flow, "Annual Report"), 0);
    assert!(
        flow.blocks
            .iter()
            .all(|b| b.text.starts_with("Paragraph on page"))
    );
    // The option off brings every line back.
    let flow = flow_of(&pages, false);
    assert_eq!(count(&flow, "Annual Report"), 20);
    assert_eq!(flow.blocks.iter().filter(|b| b.text == "7").count(), 1);
    assert_eq!(flow.empty_pages, 0);
}

#[test]
fn a_title_and_a_number_on_one_row_both_go() {
    let pages: Vec<PageText> = (0..8)
        .map(|i| {
            page(vec![
                line("Quarterly figures", 72.0, 30.0, 10.0),
                line(&format!("Page {} of 8", i + 1), 480.0, 30.0, 10.0),
                line(
                    &format!("Some body text number {i} stays."),
                    72.0,
                    120.0,
                    10.0,
                ),
            ])
        })
        .collect();
    let flow = flow_of(&pages, true);
    assert_eq!(flow.blocks.len(), 8, "{:?}", texts(&flow));
    assert!(flow.blocks.iter().all(|b| b.text.starts_with("Some body")));
}

#[test]
fn a_header_of_two_lines_is_peeled_from_the_edge_inwards() {
    let pages: Vec<PageText> = (0..6)
        .map(|i| {
            page(vec![
                line("ACME Corporation", 72.0, 20.0, 10.0),
                line("Internal use only", 72.0, 34.0, 10.0),
                line(&format!("Body {i} of the text."), 72.0, 120.0, 10.0),
            ])
        })
        .collect();
    let flow = flow_of(&pages, true);
    assert_eq!(flow.blocks.len(), 6, "{:?}", texts(&flow));
    assert_eq!(count(&flow, "ACME"), 0);
    assert_eq!(count(&flow, "Internal"), 0);
}

#[test]
fn roman_and_dashed_page_numbers_go_with_the_pages() {
    let roman = ["i", "ii", "iii", "iv", "v", "vi"];
    let pages = report(6, "", |i| Some(roman[i].to_owned()));
    assert_eq!(flow_of(&pages, true).blocks.len(), 6);
    let pages = report(6, "", |i| Some(format!("- {} -", i + 10)));
    assert_eq!(flow_of(&pages, true).blocks.len(), 6);
    // A few pages without a number (a cover, a chapter opening) do not matter.
    let pages = report(12, "", |i| (i != 4 && i != 7).then(|| (i + 1).to_string()));
    let flow = flow_of(&pages, true);
    assert_eq!(flow.blocks.len(), 12, "{:?}", texts(&flow));
}

#[test]
fn numbered_headings_figures_and_years_stay() {
    // "Chapter 1", "Chapter 2", "Chapter 3" at the top of three pages of ten.
    let pages: Vec<PageText> = (0..10)
        .map(|i| {
            let mut lines = vec![line(
                &format!("Body text of page {i} is here."),
                72.0,
                120.0,
                10.0,
            )];
            if i % 3 == 0 {
                lines.push(line(&format!("Chapter {}", i / 3 + 1), 72.0, 40.0, 10.0));
            }
            page(lines)
        })
        .collect();
    let flow = flow_of(&pages, true);
    assert_eq!(count(&flow, "Chapter"), 4);
    // The last row of a table: figures that do not follow the pages.
    let figures = [12, 7, 31, 5, 18, 40];
    let pages = report(6, "", |i| Some(format!("Total {}", figures[i])));
    assert_eq!(count(&flow_of(&pages, true), "Total"), 6);
    // The same year at the foot of every page is not a page number.
    let pages = report(6, "", |_| Some("2019".to_owned()));
    assert_eq!(count(&flow_of(&pages, true), "2019"), 6);
    // Neither are bare numbers that do not follow the pages.
    let pages = report(6, "", |i| {
        Some(["4", "9", "2", "30", "1", "8"][i].to_owned())
    });
    assert_eq!(flow_of(&pages, true).blocks.len(), 12);
}

#[test]
fn a_footnote_and_the_last_body_line_stay() {
    // A footnote above the page number: the number goes, the footnote stays.
    let pages: Vec<PageText> = (0..6)
        .map(|i| {
            page(vec![
                line(&format!("Body of page {i} goes on."), 72.0, 120.0, 10.0),
                line(
                    &format!("1 Footnote number {i} explains it."),
                    72.0,
                    735.0,
                    8.0,
                ),
                line(&(i + 1).to_string(), 290.0, 765.0, 10.0),
            ])
        })
        .collect();
    let flow = flow_of(&pages, true);
    assert_eq!(count(&flow, "Footnote"), 6);
    assert_eq!(flow.blocks.len(), 12, "{:?}", texts(&flow));
    // Body text that reaches into the zone of the foot.
    let pages: Vec<PageText> = (0..6)
        .map(|i| {
            page(vec![
                line(&format!("First line of page {i}."), 72.0, 120.0, 10.0),
                line(
                    &format!("A last line {} low on the page.", i * 7 + 3),
                    72.0,
                    740.0,
                    10.0,
                ),
            ])
        })
        .collect();
    let flow = flow_of(&pages, true);
    assert_eq!(flow.blocks.len(), 12, "{:?}", texts(&flow));
}

#[test]
fn one_or_two_pages_lose_only_an_unmistakable_page_number() {
    let flow = flow_of(
        &report(2, "Title of it", |i| Some((i + 1).to_string())),
        true,
    );
    assert_eq!(flow.blocks.len(), 6, "{:?}", texts(&flow));
    let flow = flow_of(&report(2, "", |i| Some(format!("- {} -", i + 1))), true);
    assert_eq!(flow.blocks.len(), 2, "{:?}", texts(&flow));
    let flow = flow_of(&report(1, "", |_| Some("Page 1 of 3".to_owned())), true);
    assert_eq!(flow.blocks.len(), 1);
    let flow = flow_of(&report(1, "", |_| Some("5 / 20".to_owned())), true);
    assert_eq!(flow.blocks.len(), 1);
    let flow = flow_of(&report(1, "", |_| Some("Strana 5".to_owned())), true);
    assert_eq!(flow.blocks.len(), 1);
    let flow = flow_of(&report(1, "", |_| Some("1999".to_owned())), true);
    assert_eq!(flow.blocks.len(), 2);
}

#[test]
fn a_document_of_running_lines_alone_is_kept() {
    let pages: Vec<PageText> = (0..5)
        .map(|_| page(vec![line("Draft for review", 72.0, 30.0, 10.0)]))
        .collect();
    let flow = flow_of(&pages, true);
    assert_eq!(flow.blocks.len(), 5);
    assert_eq!(flow.empty_pages, 0);
    // A page with a header only is no empty page when the others have text.
    let mut pages = report(5, "Same header", |_| None);
    pages.push(page(vec![line("Same header", 72.0, 30.0, 10.0)]));
    let flow = flow_of(&pages, true);
    assert_eq!(flow.empty_pages, 0);
    assert_eq!(count(&flow, "Same header"), 0);
}

#[test]
fn big_letters_are_a_heading_not_a_header() {
    let pages: Vec<PageText> = (0..6)
        .map(|i| {
            page(vec![
                line("Big Title", 72.0, 20.0, 24.0),
                line(&format!("Body of page {i} goes on."), 72.0, 120.0, 10.0),
            ])
        })
        .collect();
    let flow = flow_of(&pages, true);
    assert_eq!(count(&flow, "Big Title"), 6);
}

#[test]
fn pages_without_a_size_keep_everything() {
    let mut builder = FlowBuilder::new();
    for p in &report(6, "Annual Report", |i| Some((i + 1).to_string())) {
        builder.add_page(p);
    }
    assert_eq!(count(&builder.finish(), "Annual Report"), 6);
}

#[test]
fn text_that_runs_another_way_is_a_paragraph_of_its_own() {
    for (dir, x, y) in [
        (TextDir::Down, 540.0, 200.0),
        (TextDir::Up, 30.0, 200.0),
        (TextDir::Left, 200.0, 400.0),
    ] {
        let p = page(vec![
            line("The body text of the page", 72.0, 100.0, 10.0),
            line("goes on in two lines.", 72.0, 112.0, 10.0),
            turned("Rotated side label", dir, x, y, 10.0),
        ]);
        let flow = flow_of(&[p], true);
        assert_eq!(
            texts(&flow),
            vec![
                "The body text of the page goes on in two lines.".to_owned(),
                "Rotated side label".to_owned()
            ],
            "{dir:?}"
        );
    }
}

#[test]
fn lines_of_turned_text_follow_the_direction_of_the_lines() {
    // Down: the next line lies to the left; Up: to the right; Left: above.
    for (dir, second) in [
        (TextDir::Down, (528.0, 200.0)),
        (TextDir::Up, (42.0, 245.0)),
        (TextDir::Left, (245.0, 388.0)),
    ] {
        let first = match dir {
            TextDir::Down => (540.0, 200.0),
            TextDir::Up => (30.0, 200.0),
            _ => (200.0, 400.0),
        };
        let p = page(vec![
            turned("alpha beta gamma delta", dir, first.0, first.1, 10.0),
            turned("epsilon zeta.", dir, second.0, second.1, 10.0),
        ]);
        let flow = flow_of(&[p], true);
        assert_eq!(
            texts(&flow),
            vec!["alpha beta gamma delta epsilon zeta.".to_owned()],
            "{dir:?}"
        );
    }
}

#[test]
fn a_paragraph_goes_on_after_a_turned_one_between_its_parts() {
    let first = page(vec![
        line(
            "A sentence that does not end on this page and",
            72.0,
            100.0,
            10.0,
        ),
        line("goes on and on and on and", 72.0, 112.0, 10.0),
        turned("Margin note", TextDir::Down, 560.0, 300.0, 10.0),
    ]);
    let second = page(vec![line("continues here, and ends.", 72.0, 100.0, 10.0)]);
    let flow = flow_of(&[first, second], true);
    assert_eq!(
        texts(&flow),
        vec![
            "A sentence that does not end on this page and goes on and on and on and continues here, and ends."
                .to_owned(),
            "Margin note".to_owned()
        ]
    );
    // A turned paragraph is never joined to the text.
    let first = page(vec![
        turned("starts lower case", TextDir::Down, 560.0, 100.0, 10.0),
        line("Text that is not finished and", 72.0, 100.0, 10.0),
    ]);
    let flow = flow_of(&[first], true);
    assert_eq!(flow.blocks.len(), 2);
}

#[test]
fn a_rotated_label_in_the_margin_of_every_page_is_a_running_line() {
    let pages: Vec<PageText> = (0..5)
        .map(|i| {
            page(vec![
                line(&format!("Body of page {i} goes on."), 72.0, 120.0, 10.0),
                turned("Draft copy", TextDir::Up, 20.0, 300.0, 10.0),
            ])
        })
        .collect();
    assert_eq!(flow_of(&pages, true).blocks.len(), 5);
    assert_eq!(count(&flow_of(&pages, false), "Draft copy"), 5);
    // In the middle of the page it is not a margin label.
    let pages: Vec<PageText> = (0..5)
        .map(|i| {
            page(vec![
                line(&format!("Body of page {i} goes on."), 72.0, 120.0, 10.0),
                turned("Draft copy", TextDir::Up, 280.0, 300.0, 10.0),
            ])
        })
        .collect();
    assert_eq!(count(&flow_of(&pages, true), "Draft copy"), 5);
}

/// The letters of a watermark, one by one along a slanted line.
fn watermark(text: &str, x: f32, y: f32, step: (f32, f32), size: f32) -> Vec<TextChar> {
    text.chars()
        .enumerate()
        .map(|(i, ch)| {
            let (cx, cy) = (x + i as f32 * step.0, y + i as f32 * step.1);
            TextChar {
                ch,
                rect: TextRect {
                    x0: cx,
                    y0: cy,
                    x1: cx + size,
                    y1: cy + size,
                },
                dir: TextDir::Right,
            }
        })
        .collect()
}

#[test]
fn a_diagonal_watermark_is_dropped_always() {
    let mut chars = line("Body text of the page goes on here.", 72.0, 100.0, 10.0);
    chars.extend(watermark("CONFIDENTIAL", 100.0, 600.0, (30.0, -30.0), 40.0));
    chars.extend(breaks(TextDir::Right));
    let p = PageText {
        chars,
        ..PageText::default()
    };
    for leave_out in [true, false] {
        let flow = flow_of(std::slice::from_ref(&p), leave_out);
        assert_eq!(
            texts(&flow),
            vec!["Body text of the page goes on here.".to_owned()]
        );
    }
    // Shallower and with a space between two words.
    let marks = diagonal_marks(&page(vec![watermark(
        "TOP SECRET",
        50.0,
        50.0,
        (25.0, 10.0),
        30.0,
    )]));
    assert!(marks.iter().filter(|m| **m).count() >= 8);
}

#[test]
fn stacks_rows_and_lists_of_single_letters_are_no_watermark() {
    // Stacked letters (dx 0), a row of letters (dy 0), a staircase of two steps only.
    let stack = watermark("ABCDEF", 100.0, 100.0, (0.0, 14.0), 10.0);
    let row = watermark("abcdefg", 100.0, 300.0, (14.0, 0.0), 10.0);
    let short = watermark("xyz", 100.0, 500.0, (14.0, 14.0), 10.0);
    for chars in [stack, row, short] {
        let marks = diagonal_marks(&PageText {
            chars,
            ..PageText::default()
        });
        assert!(marks.iter().all(|m| !*m));
    }
    // Normal text is not a run.
    let marks = diagonal_marks(&page(vec![line(
        "A normal line of text.",
        72.0,
        100.0,
        10.0,
    )]));
    assert!(marks.iter().all(|m| !*m));
}

#[test]
fn frames_are_inverse_to_each_other() {
    let r = TextRect {
        x0: 10.0,
        y0: 20.0,
        x1: 15.0,
        y1: 32.0,
    };
    for dir in [TextDir::Right, TextDir::Down, TextDir::Up, TextDir::Left] {
        let f = to_frame(dir, r);
        assert!(f.x0 <= f.x1 && f.y0 <= f.y1, "{dir:?}");
        assert_eq!(from_frame(dir, f), r, "{dir:?}");
    }
}

#[test]
fn forms_of_page_numbers() {
    for yes in [
        "- 5 -",
        "– 12 –",
        "5 / 20",
        "5/20",
        "Page 5",
        "Page 5 of 20",
        "page 5 of 20",
        "Strana 5",
        "Strana 5 z 20",
        "Str. 5",
        "Seite 3 von 9",
        "[5]",
        "Page iv",
    ] {
        assert!(explicit_page_number(yes), "{yes}");
    }
    for no in [
        "5",
        "2019",
        "iv",
        "Total 5",
        "5 apples",
        "Chapter 5",
        "5.",
        "-5",
        "Page",
        "5 / x",
        "Page 5 of 20 and more",
    ] {
        assert!(!explicit_page_number(no), "{no}");
    }
}

#[test]
fn roman_numerals_are_read_the_usual_way() {
    assert_eq!(roman_alone("iv"), Some(4));
    assert_eq!(roman_alone("XIV"), Some(14));
    assert_eq!(roman_alone("- ix -"), Some(9));
    assert_eq!(roman_alone("MCMXC"), Some(1990));
    for no in ["iiii", "vx", "Xi", "civil", "mild", "", "abc"] {
        assert_eq!(roman_alone(no), None, "{no}");
    }
    assert_eq!(tracked_number("Page 12 of 40"), Some((12, String::new())));
    assert_eq!(tracked_number("Report"), None);
    assert_eq!(tracked_number("123456"), None);
}

#[test]
fn the_digit_class_joins_numbers_of_any_length() {
    assert_eq!(digit_class("Page 5 of 20"), "Page # of #");
    assert_eq!(digit_class("a1b22c"), "a#b#c");
}

#[test]
fn headings_are_still_headings_after_the_edges_went() {
    let pages: Vec<PageText> = (0..6)
        .map(|i| {
            page(vec![
                line("Header text", 72.0, 30.0, 10.0),
                line(&format!("Heading {i}"), 72.0, 100.0, 20.0),
                line(&format!("Body of page {i} goes on."), 72.0, 140.0, 10.0),
            ])
        })
        .collect();
    let flow = flow_of(&pages, true);
    assert_eq!(flow.blocks.len(), 12);
    assert_eq!(flow.blocks[0].kind, Kind::Heading(1));
}

#[test]
fn a_chapter_title_that_changes_every_ten_pages_is_a_header() {
    let pages: Vec<PageText> = (0..100)
        .map(|i| {
            page(vec![
                line(
                    &format!("Chapter title number {}", i / 10),
                    72.0,
                    30.0,
                    10.0,
                ),
                line(
                    &format!("Body of page {} goes on.", i * 3 + 1),
                    72.0,
                    120.0,
                    10.0,
                ),
                // The numbers restart in every section of ten pages.
                line(&(i % 10 + 1).to_string(), 290.0, 760.0, 10.0),
            ])
        })
        .collect();
    let flow = flow_of(&pages, true);
    assert_eq!(flow.blocks.len(), 100, "{:?}", &texts(&flow)[..4]);
    assert_eq!(count(&flow, "Chapter title"), 0);
}

#[test]
fn one_label_word_and_a_number_per_page_is_text() {
    for label in ["Question", "Chapter", "Kapitola", "Figure", "Note"] {
        let pages: Vec<PageText> = (0..8)
            .map(|i| {
                page(vec![
                    line(&format!("{label} {}", i + 1), 72.0, 30.0, 10.0),
                    line(
                        &format!("Body of page {} goes on.", i * 3 + 1),
                        72.0,
                        120.0,
                        10.0,
                    ),
                ])
            })
            .collect();
        let flow = flow_of(&pages, true);
        assert_eq!(count(&flow, label), 8, "{label}");
    }
    // "Note 7" with text after it, on page 7 and the pages around it.
    let pages: Vec<PageText> = (0..8)
        .map(|i| {
            page(vec![
                line(
                    &format!("Body of page {} goes on.", i * 3 + 1),
                    72.0,
                    120.0,
                    10.0,
                ),
                line(
                    &format!("Note {} explains the thing", i + 1),
                    72.0,
                    740.0,
                    10.0,
                ),
            ])
        })
        .collect();
    assert_eq!(count(&flow_of(&pages, true), "Note"), 8);
}

#[test]
fn a_title_with_the_page_number_at_its_end_or_start_goes() {
    let pages = report(6, "", |i| Some(format!("Report 2026 {}", i + 1)));
    assert_eq!(flow_of(&pages, true).blocks.len(), 6);
    let pages = report(6, "", |i| Some(format!("{} Report of the board", i + 1)));
    assert_eq!(flow_of(&pages, true).blocks.len(), 6);
    // Another rest on every page: not a running title.
    let pages = report(6, "", |i| {
        Some(format!("{} Report number {}", i + 1, i * 5))
    });
    let flow = flow_of(&pages, true);
    assert_eq!(flow.blocks.len(), 18, "{:?}", texts(&flow));
    assert_eq!(
        tracked_number("Report 2026 5"),
        Some((5, "Report 2026".to_owned()))
    );
    assert_eq!(tracked_number("Question 5"), None);
}
