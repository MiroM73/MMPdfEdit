//! Tests of `summary_pdf.rs`. The font is the one egui carries, so they need no installed fonts;
//! the ones that open the file in PDFium are skipped without `pdfium.dll`.

use super::*;
use crate::pdf::PdfBackend;
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};

const SLOVAK: &str = "Čťľňĺŕôžšď ČŤĽŇĹŔÔŽŠĎ";

fn font() -> Font {
    fallback_font().expect("the font of egui")
}

fn labels() -> Labels {
    Labels {
        title: "Comments".into(),
        page: "Page".into(),
        word: |name| match name {
            "text" => "Note".into(),
            other => other.to_owned(),
        },
    }
}

fn words(labels: &Labels) -> Words<'_> {
    Words {
        labels,
        document: "report.pdf",
        footer: |page, pages| format!("{page} / {pages}"),
    }
}

fn entry(page: usize, author: &str, text: &str, reply: bool) -> Entry {
    Entry {
        page,
        kind: "text",
        author: author.into(),
        text: text.into(),
        state_only: false,
        reply,
    }
}

fn slot(height: f32, before: f32, keep_next: bool) -> Slot {
    Slot {
        height,
        before,
        keep_next,
    }
}

#[test]
fn a_heading_never_stays_alone_at_the_bottom_of_a_page() {
    // Room for four lines of 10: heading, header and the first text line are one run.
    let slots = [
        slot(10.0, 0.0, false),
        slot(10.0, 0.0, false),
        slot(10.0, 0.0, false),
        slot(10.0, 0.0, true),
        slot(10.0, 0.0, true),
        slot(10.0, 0.0, false),
        slot(10.0, 0.0, false),
    ];
    let pages = paginate(&slots, 40.0);
    let first: Vec<usize> = pages[0].iter().map(|p| p.0).collect();
    let second: Vec<usize> = pages[1].iter().map(|p| p.0).collect();
    assert_eq!(first, [0, 1, 2]);
    assert_eq!(second, [3, 4, 5, 6]);
}

#[test]
fn a_long_comment_flows_over_the_pages_line_by_line() {
    let mut slots = vec![slot(10.0, 0.0, true)];
    slots.extend((0..25).map(|_| slot(10.0, 0.0, false)));
    let pages = paginate(&slots, 100.0);
    assert_eq!(pages.len(), 3);
    assert_eq!(pages[0].len(), 10);
    assert_eq!(pages[1].len(), 10);
    assert_eq!(pages[2].len(), 6);
    // Every page starts at its top and nothing is placed twice or lost.
    assert!(pages.iter().all(|p| p[0].1 == 0.0));
    assert_eq!(pages.iter().map(Vec::len).sum::<usize>(), 26);
}

#[test]
fn the_space_above_a_line_is_dropped_at_the_top_of_a_page() {
    let slots = [slot(10.0, 20.0, false), slot(10.0, 20.0, false)];
    let pages = paginate(&slots, 35.0);
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0][0].1, 0.0);
    assert_eq!(pages[1][0].1, 0.0);
}

#[test]
fn nothing_is_lost_when_there_is_nothing_or_too_much_for_a_page() {
    assert_eq!(paginate(&[], 100.0).len(), 1);
    // A run and a line that are higher than the page: placed anyway, never looping.
    let slots = [
        slot(50.0, 0.0, true),
        slot(50.0, 0.0, true),
        slot(500.0, 0.0, false),
    ];
    let pages = paginate(&slots, 60.0);
    assert_eq!(pages.iter().map(Vec::len).sum::<usize>(), 3);
}

#[test]
fn the_lines_have_the_content_of_the_html_summary() {
    let font = font();
    let labels = labels();
    let entries = [
        entry(0, "Ján", &format!("one\n{SLOVAK}"), false),
        entry(0, "Eva", "answer", true),
        entry(2, "", "far", false),
    ];
    let lines = lines(&entries, &words(&labels), &font, 400.0);
    let text: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(
        text,
        [
            "Comments",
            "report.pdf",
            "Page 1",
            "[Note] Ján",
            "one",
            SLOVAK,
            "[Note] Eva",
            "answer",
            "Page 3",
            "[Note]",
            "far"
        ]
    );
    // The heading and the header of a comment stay with what follows them.
    assert!(lines[2].keep_next && lines[3].keep_next && !lines[4].keep_next);
    // A reply is set in.
    assert!(lines[7].indent > lines[4].indent);
}

#[test]
fn a_word_wider_than_the_line_is_wrapped() {
    let font = font();
    let labels = labels();
    let word = "W".repeat(300);
    let lines = lines(
        &[entry(0, "a", &word, false)],
        &words(&labels),
        &font,
        200.0,
    );
    let body: Vec<&Line> = lines.iter().filter(|l| l.text.starts_with('W')).collect();
    assert!(body.len() > 3);
    for line in body {
        let width = font.widest_line(&line.text, line.size, 10_000.0);
        assert!(width <= 200.0 - line.indent + 0.5, "{width}");
    }
}

#[test]
fn a_character_the_font_lacks_is_shown_as_a_question_mark() {
    let font = font();
    let labels = labels();
    let text = "a\u{6f22}b\u{E000}c";
    assert!(!font.missing(text).is_empty());
    let lines = lines(&[entry(0, "x", text, false)], &words(&labels), &font, 400.0);
    assert!(lines.iter().any(|l| l.text == "a?b?c"));
    // The whole file is made all the same.
    let made = from_entries(&[entry(0, "x", text, false)], &words(&labels), &font).unwrap();
    assert!(made.bytes.starts_with(b"%PDF"));
}

#[test]
fn a_list_without_comments_is_one_page_with_the_title() {
    let font = font();
    let labels = labels();
    let made = from_entries(&[], &words(&labels), &font).unwrap();
    assert_eq!(made.pages, 1);
}

#[test]
fn pdfium_reads_the_text_and_the_pages_of_the_file() {
    let _engine = lock_engine();
    let mut backend = match PdfiumBackend::load() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("skipped, no PDFium: {e}");
            return;
        }
    };
    let font = font();
    let labels = labels();
    // 400 lines of text: many pages.
    let long = (0..400)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let entries = [
        entry(0, "Ján", SLOVAK, false),
        entry(0, "Eva", "reply", true),
        entry(1, "Ján", &long, false),
    ];
    let made = from_entries(&entries, &words(&labels), &font).unwrap();
    assert!(made.pages >= 7, "{} pages", made.pages);
    let opened = backend
        .open_memory(1, &std::sync::Arc::new(made.bytes), None)
        .unwrap();
    assert_eq!(opened, made.pages);
    let mut page_text = |page: usize| -> String {
        backend
            .page_text(1, page)
            .unwrap()
            .chars
            .iter()
            .map(|c| c.ch)
            .collect()
    };
    let first = page_text(0);
    assert!(
        first.contains("Comments") && first.contains("report.pdf"),
        "{first}"
    );
    assert!(first.contains(SLOVAK), "{first}");
    assert!(
        first.contains("[Note] Ján") && first.contains("reply"),
        "{first}"
    );
    assert!(
        first.contains("Page 1") && first.contains("Page 2"),
        "{first}"
    );
    assert!(first.contains(&format!("1 / {}", made.pages)), "{first}");
    let last = page_text(made.pages - 1);
    assert!(last.contains("line 399"), "{last}");
    assert!(last.contains(&format!("{0} / {0}", made.pages)), "{last}");
}
