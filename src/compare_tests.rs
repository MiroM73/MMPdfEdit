use super::*;
use crate::compare_report::{html_report, pages_text, summary, text_report};
use crate::pdf::edit::redact_marks_tests::text_file;
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};
use crate::pdf::protocol::CancelToken;
use crate::pdf::service::PdfService;
use crate::pdf::text::sample;
use crate::t;
use std::sync::Arc;

fn never() -> bool {
    false
}

/// A document of one line of text per page.
fn doc(pages: &[&str]) -> DocWords {
    let mut builder = WordsBuilder::default();
    for page in pages {
        builder.add_page(&sample(page), None);
    }
    builder.finish(false)
}

fn run(older: &[&str], newer: &[&str]) -> Comparison {
    compare(doc(older), doc(newer), false, &never).unwrap()
}

fn kinds(c: &Comparison) -> Vec<Kind> {
    c.changes.iter().map(|c| c.kind).collect()
}

#[test]
fn a_page_is_cut_into_words() {
    let text = sample("Hello  world,\r\nthe ﬁne\u{a0}print so\u{ad}ft");
    let found = words(&text, 3);
    let shown: Vec<&str> = found.iter().map(|w| w.text.as_str()).collect();
    assert_eq!(shown, ["Hello", "world,", "the", "ﬁne", "print", "soft"]);
    let keys: Vec<&str> = found.iter().map(|w| w.key.as_str()).collect();
    assert_eq!(keys[3], "fine");
    assert_eq!(keys[5], "soft");
    assert!(found.iter().all(|w| w.page == 3 && !w.rects.is_empty()));
    // The first word of a page and of a line.
    assert!(found[0].line_start && found[2].line_start && !found[1].line_start);
}

#[test]
fn case_and_punctuation_count() {
    let c = run(&["Pay 5-3 dollars. Now"], &["pay 53 dollars Now"]);
    assert_eq!(kinds(&c), [Kind::Changed]);
}

#[test]
fn a_word_divided_at_a_line_end_is_equal_to_the_whole_word() {
    let hyphen = LINE_HYPHEN;
    let older = format!("a well{hyphen}known rule b c d e");
    let c = run(&[&older], &["a well-known rule b c d e"]);
    assert!(c.changes.is_empty(), "{:?}", c.changes);
    // ... also as one word without a hyphen.
    let older = format!("a inter{hyphen}national rule b c d e");
    let c = run(&[&older], &["a international rule b c d e"]);
    assert!(c.changes.is_empty(), "{:?}", c.changes);
    // A different word is still different.
    let c = run(&[&older], &["a interstate rule b c d e"]);
    assert_eq!(kinds(&c), [Kind::Changed]);
}

#[test]
fn text_that_reflows_over_a_page_break_is_equal() {
    let c = run(
        &["one two three four five six", "seven eight nine ten"],
        &["one two NEW three four five", "six seven eight nine ten"],
    );
    assert_eq!(kinds(&c), [Kind::Added]);
    assert_eq!(c.text_of(&c.changes[0], Side::Newer, 600), "NEW");
    // Equal documents with other page breaks: nothing at all.
    let c = run(&["a b c d e f", "g h i j"], &["a b c", "d e f g h i j"]);
    assert!(c.changes.is_empty());
    assert_eq!(summary(&c), t!("compare.same"));
}

#[test]
fn an_inserted_page_is_one_entry_whatever_it_starts_with() {
    let old = ["x1 x2 x3 x4", "y1 y2 y3 y4", "z1 z2 z3 z4"];
    // The new page ends with the first word of the next one, begins with the last of the one before.
    let new = [
        "x1 x2 x3 x4",
        "x4 n1 n2 n3 n4 y1",
        "y1 y2 y3 y4",
        "z1 z2 z3 z4",
    ];
    let c = run(&old, &new);
    assert_eq!(kinds(&c), [Kind::PagesAdded]);
    assert_eq!(c.changes[0].b_pages, 1..2);
    assert_eq!(c.changes[0].b.len(), 6);
    assert_eq!(pages_text(&c.changes[0]), "2");
    // The same page taken away.
    let c = run(&new, &old);
    assert_eq!(kinds(&c), [Kind::PagesRemoved]);
    assert_eq!(c.changes[0].a_pages, 1..2);
}

#[test]
fn several_pages_and_the_words_around_them() {
    let old = ["a1 a2 a3 a4", "b1 b2 b3 b4"];
    let new = [
        "a1 a2 a3 a4 tail1",
        "p1 p2 p3 p4",
        "q1 q2 q3 q4",
        "head1 b1 b2 b3 b4",
    ];
    let c = run(&old, &new);
    assert_eq!(
        kinds(&c),
        [Kind::Added, Kind::PagesAdded, Kind::Added],
        "{:?}",
        c.changes
    );
    assert_eq!(c.changes[1].b_pages, 1..3);
}

#[test]
fn near_changes_are_one_entry_far_ones_are_two() {
    let old = ["a b c d e f g h i j k l m n o p"];
    let near = run(&old, &["a b X d e Y g h i j k l m n o p"]);
    assert_eq!(kinds(&near), [Kind::Changed]);
    assert_eq!(near.text_of(&near.changes[0], Side::Older, 600), "c d e f");
    assert_eq!(near.text_of(&near.changes[0], Side::Newer, 600), "X d e Y");
    // Cut after so many letters, never by a byte; exactly as long as allowed is not cut.
    assert_eq!(near.text_of(&near.changes[0], Side::Newer, 7), "X d e Y");
    assert_eq!(
        near.text_of(&near.changes[0], Side::Newer, 3),
        "X d\u{2026}"
    );
    let far = run(&old, &["a b X d e f Y h i j k l m n o p"]);
    assert_eq!(kinds(&far), [Kind::Changed, Kind::Changed]);
}

#[test]
fn texts_and_places() {
    let c = run(&["a b c d e f g h"], &["a b c d NEW e f g h"]);
    let change = &c.changes[0];
    assert_eq!(change.kind, Kind::Added);
    // The older side is only a place: the thin box after the word before it.
    let (page, rect) = c.place(change, Side::Older).unwrap();
    assert_eq!(page, 0);
    assert_eq!(rect.x0, rect.x1);
    let (_, newer) = c.place(change, Side::Newer).unwrap();
    assert!(newer.x1 > newer.x0);
    // Marks: a bar on the newer side, a caret on the older one.
    let on_older = c.marks(Side::Older);
    assert!(on_older[&0][0].caret);
    let on_newer = c.marks(Side::Newer);
    assert!(!on_newer[&0][0].caret);
    assert_eq!(on_newer[&0][0].kind, Kind::Added);
}

#[test]
fn no_text_is_an_error_and_empty_pages_are_counted() {
    let none = compare(doc(&["", ""]), doc(&[""]), true, &never);
    assert_eq!(none.unwrap_err(), CompareError::NoText);
    let c = run(&["a b c", "", "d e"], &["a b c", "", "d e", ""]);
    assert!(c.changes.is_empty());
    assert_eq!((c.older.empty_pages, c.newer.empty_pages), (1, 2));
    assert_eq!(crate::compare_report::notes(&c).len(), 2);
}

#[test]
fn cancelling_gives_no_result() {
    let r = compare(doc(&["a b c"]), doc(&["a b d"]), false, &|| true);
    assert_eq!(r.unwrap_err(), CompareError::Cancelled);
}

#[test]
fn the_report_escapes_everything() {
    let older = "A page with <script>alert(1)</script> & more words here";
    let c = run(&[older], &["A page with plain words & more words here"]);
    let html = html_report(&c, "old <b>.pdf", "new.pdf");
    assert!(!html.contains("<script>") && !html.contains("<b>"));
    assert!(html.contains("&lt;script&gt;") && html.contains("old &lt;b&gt;.pdf"));
    assert!(html.starts_with("<!DOCTYPE html>") && html.contains("<table>"));
    let text = text_report(&c, "old.pdf", "new.pdf");
    assert!(text.contains("old.pdf") && text.contains("new.pdf"));
    assert!(text.contains("- ") && text.contains("+ "));
}

// --- Two real documents through PDFium ---------------------------------------------------------

/// Four lines of a page of the contract: the clause numbers make every word unique.
fn body(page: usize, edits: &[(usize, &str, &str)]) -> Vec<String> {
    (1..=4)
        .map(|n| {
            let line = format!(
                "Clause {page}.{n} the supplier shall deliver lot{page}{n} within thirty days to the buyer."
            );
            edits.iter().fold(line, |line, (at, from, to)| {
                if *at == page * 10 + n {
                    line.replacen(from, to, 1)
                } else {
                    line
                }
            })
        })
        .collect()
}

/// The content of a page: a running header, the lines of the body and a page number.
fn content(number: usize, total: usize, lines: &[String]) -> String {
    let mut out = String::from("BT /F1 10 Tf 50 770 Td (ACME Supply Agreement) Tj ET\n");
    out.push_str("BT /F1 10 Tf 12 TL 50 700 Td\n");
    for line in lines {
        out.push_str(&format!("({line}) Tj T*\n"));
    }
    out.push_str("ET\n");
    out.push_str(&format!(
        "BT /F1 10 Tf 280 30 Td (Page {number} of {total}) Tj ET"
    ));
    out
}

fn contract(pages: &[Vec<String>]) -> Vec<u8> {
    let total = pages.len();
    let contents: Vec<String> = pages
        .iter()
        .enumerate()
        .map(|(i, lines)| content(i + 1, total, lines))
        .collect();
    let pages: Vec<(&str, i64)> = contents.iter().map(|c| (c.as_str(), 0)).collect();
    text_file(&pages)
}

/// Reads and compares two files the way the window does, with the real engine.
fn compare_files(older: &[u8], newer: &[u8], edges: bool) -> Option<Comparison> {
    let _lock = lock_engine();
    if let Err(e) = PdfiumBackend::load() {
        eprintln!("skipped, no PDFium: {e}");
        return None;
    }
    let service = PdfService::start(PdfiumBackend::load, || {});
    let engine = service.engine();
    let cancel = CancelToken::default();
    let read = |bytes: &[u8]| {
        let file = engine
            .open(Arc::new(bytes.to_vec()), None, &cancel)
            .expect("open");
        read_words(
            file.pages,
            |_| Some((600.0, 800.0)),
            |page| {
                file.text(page, &cancel)
                    .map_err(|_| CompareError::Cancelled)
            },
            edges,
            |_| {},
        )
        .expect("read")
    };
    let (a, b) = (read(older), read(newer));
    Some(compare(a, b, edges, &never).expect("compare"))
}

#[test]
fn a_contract_and_its_copy_with_three_edits_and_a_new_page() {
    let old: Vec<Vec<String>> = (1..=6).map(|p| body(p, &[])).collect();
    // Three sentences edited; a page inserted after page 3, so the later numbers shift.
    let edits = [
        (12, "thirty", "forty-five"),
        (33, "supplier", "contractor"),
        (51, "buyer", "client"),
    ];
    let mut new: Vec<Vec<String>> = (1..=6).map(|p| body(p, &edits)).collect();
    let inserted: Vec<String> = [
        "Annex A lists the additional services that the parties have agreed upon.",
        "The supplier will keep the records of every delivery for seven years.",
        "Disputes are settled by the court of the seat of the buyer only.",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    new.insert(3, inserted);
    let (older, newer) = (contract(&old), contract(&new));
    let Some(c) = compare_files(&older, &newer, true) else {
        return;
    };
    let counts = c.counts();
    assert_eq!(
        (counts.changed, counts.pages_added, c.changes.len()),
        (3, 1, 4),
        "{:#?}",
        c.changes
            .iter()
            .map(|ch| (
                ch.kind,
                c.text_of(ch, Side::Older, 600),
                c.text_of(ch, Side::Newer, 600)
            ))
            .collect::<Vec<_>>()
    );
    let added = c
        .changes
        .iter()
        .find(|ch| ch.kind == Kind::PagesAdded)
        .unwrap();
    assert_eq!(added.b_pages, 3..4);
    assert_eq!(pages_text(added), "4");
    // Every entry can be shown: it has a place on the page.
    for ch in &c.changes {
        assert!(c.place(ch, Side::Newer).is_some());
    }
    assert!(!html_report(&c, "contract-1.pdf", "contract-2.pdf").is_empty());
    // Without leaving the running lines out the page numbers and the header are words too.
    let with = compare_files(&older, &newer, false).unwrap();
    assert!(with.changes.len() > 4, "{} entries", with.changes.len());
}

#[test]
fn text_that_only_moved_to_the_next_page_is_not_a_difference() {
    // The same four lines of text; in the copy the first page has two lines more, so the last
    // line of each page goes to the next one.
    let line =
        |n: usize| format!("Paragraph {n} says that everything stays exactly as agreed here.");
    let page = |range: std::ops::Range<usize>| -> Vec<String> { range.map(line).collect() };
    let old = contract(&[page(0..4), page(4..8), page(8..12)]);
    let new = contract(&[page(0..6), page(6..9), page(9..12)]);
    let Some(c) = compare_files(&old, &new, true) else {
        return;
    };
    assert!(c.changes.is_empty(), "{:?}", c.changes);
}

#[test]
fn two_unrelated_documents_of_500_pages_take_seconds() {
    // 500 pages of 500 words each, from two vocabularies that only overlap a little.
    let make = |seed: u64, shift: u64| -> DocWords {
        let mut x = seed;
        let mut builder = WordsBuilder::default();
        for _ in 0..500 {
            let page: Vec<String> = (0..500)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    format!("w{}", x % 6000 + shift)
                })
                .collect();
            builder.add_page(&sample(&page.join(" ")), Some((600.0, 800.0)));
        }
        builder.finish(true)
    };
    let (older, newer) = (make(11, 0), make(23, 4000));
    let started = std::time::Instant::now();
    let c = compare(older, newer, true, &never).unwrap();
    let took = started.elapsed();
    eprintln!(
        "500 + 500 pages: compared in {took:?}, {} entries",
        c.changes.len()
    );
    assert!(took.as_secs() < 30, "took {took:?}");
    assert!(!c.changes.is_empty());
}
