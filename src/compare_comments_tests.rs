use super::*;
use crate::compare::{DocWords, WordsBuilder, compare};
use crate::pdf::edit::redact_marks_tests::text_file;
use crate::pdf::edit::tests::encrypted_with;
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};
use crate::pdf::protocol::CancelToken;
use crate::pdf::service::PdfService;
use crate::pdf::text::{PageText, TextChar};
use lopdf::encryption::Permissions;
use std::sync::Arc;

fn never() -> bool {
    false
}

const SIZE: (f32, f32) = (600.0, 800.0);

/// A page of lines of text: one 10 x 10 box per letter, 20 points between the lines.
fn page_of(lines: &[&str], dir: TextDir) -> PageText {
    let mut chars = Vec::new();
    let gap = TextChar {
        ch: '\n',
        rect: TextRect::default(),
        dir,
    };
    for (n, line) in lines.iter().enumerate() {
        for (i, ch) in line.chars().enumerate() {
            let (x, y) = if dir.is_vertical() {
                (n as f32 * 20.0, i as f32 * 10.0)
            } else {
                (i as f32 * 10.0, n as f32 * 20.0)
            };
            let rect = if ch == ' ' {
                TextRect::default()
            } else {
                TextRect {
                    x0: x,
                    y0: y,
                    x1: x + if dir.is_vertical() { 12.0 } else { 10.0 },
                    y1: y + if dir.is_vertical() { 10.0 } else { 12.0 },
                }
            };
            chars.push(TextChar { ch, rect, dir });
        }
        chars.push(gap);
    }
    PageText {
        chars,
        styles: Vec::new(),
    }
}

fn doc_of(pages: &[PageText]) -> DocWords {
    let mut builder = WordsBuilder::default();
    for page in pages {
        builder.add_page(page, Some(SIZE));
    }
    builder.finish(false)
}

fn lines(pages: &[&[&str]]) -> DocWords {
    let pages: Vec<PageText> = pages.iter().map(|p| page_of(p, TextDir::Right)).collect();
    doc_of(&pages)
}

fn run(older: DocWords, newer: DocWords) -> Comparison {
    compare(older, newer, false, &never).unwrap()
}

fn sizes(cmp: &Comparison) -> Vec<(f32, f32)> {
    vec![SIZE; cmp.newer.page_start.len() - 1]
}

fn kinds(c: &Comparison) -> Vec<Kind> {
    c.changes.iter().map(|c| c.kind).collect()
}

fn markup(annot: &Annot) -> &Markup {
    let Annot::Markup(m) = annot else {
        panic!("{annot:?}");
    };
    m
}

fn note(annot: &Annot) -> &StickyNote {
    let Annot::Note(n) = annot else {
        panic!("{annot:?}");
    };
    n
}

fn inside(page: (f32, f32), n: &StickyNote) -> bool {
    n.rect.x0 >= 0.0 && n.rect.y0 >= 0.0 && n.rect.x1 <= page.0 && n.rect.y1 <= page.1
}

/// Words that are far enough from each other not to be joined.
const FILL: &str = "f1 f2 f3 f4 f5 f6";

#[test]
fn every_kind_gets_one_comment_in_the_order_of_the_list() {
    let older = lines(&[
        &["one two three four five six seven eight"],
        &["alpha beta gamma delta epsilon zeta eta"],
        &[
            "red orange yellow green blue indigo violet",
            "m1 m2 m3 gone1 gone2 m4 m5 m6",
        ],
        &["tail1 tail2 tail3"],
    ]);
    let newer = lines(&[
        &["one two three FOUR five six seven eight"],
        &["alpha beta gamma delta epsilon zeta eta NEW1 NEW2"],
        // "gone1 gone2" removed.
        &[
            "red orange yellow green blue indigo violet",
            "m1 m2 m3 m4 m5 m6",
        ],
        &["page four words", "of a whole new page"],
        &["tail1 tail2 tail3"],
    ]);
    let c = run(older, newer);
    assert_eq!(
        kinds(&c),
        [Kind::Changed, Kind::Added, Kind::Removed, Kind::PagesAdded],
        "{:?}",
        c.changes
    );
    let all = annotations(&c, &sizes(&c));
    assert_eq!(all.len(), c.changes.len());
    // Changed: a highlight over the new word, the old one in the note.
    let changed = markup(&all[0]);
    assert_eq!((changed.page, changed.kind), (0, MarkupKind::Highlight));
    assert_eq!(changed.quads.len(), 1);
    assert!(changed.comment.contains("four"), "{}", changed.comment);
    assert_eq!(changed.color, CHANGED);
    // Added: a highlight on page 2 over the two words.
    let added = markup(&all[1]);
    assert_eq!(added.page, 1);
    assert_eq!(added.color, ADDED);
    assert_eq!(added.quads.len(), 1);
    // Removed: a note at the place, with the text.
    let removed = note(&all[2]);
    assert_eq!(removed.page, 2);
    assert!(removed.comment.contains("gone1 gone2"));
    assert_eq!(removed.color, REMOVED);
    assert!(inside(SIZE, removed));
    // Pages added: one note near the corner of the first one.
    let pages = note(&all[3]);
    assert_eq!(pages.page, 3);
    assert!((pages.rect.x0 - CORNER).abs() < 0.01 && (pages.rect.y0 - CORNER).abs() < 0.01);
    assert!(pages.comment.contains('4'), "{}", pages.comment);
}

#[test]
fn a_highlight_has_a_quad_for_every_line() {
    let older = lines(&[&["one two three four", "five six seven eight nine ten"]]);
    let newer = lines(&[&[
        "one two three four NEW1 NEW2",
        "NEW3 NEW4 five six seven eight nine ten",
    ]]);
    let c = run(older, newer);
    assert_eq!(kinds(&c), [Kind::Added], "{:?}", c.changes);
    let all = annotations(&c, &sizes(&c));
    let m = markup(&all[0]);
    assert_eq!(m.quads.len(), 2);
    // The first line: from NEW1 to NEW2 (one box over both words, the space between).
    let first = m.quads[0].rect;
    assert!((first.x0 - 190.0).abs() < 0.01 && (first.x1 - 280.0).abs() < 0.01);
    assert!(m.quads[1].rect.y0 > first.y0);
}

#[test]
fn text_that_runs_down_the_page_keeps_its_direction() {
    let older = page_of(&["abc def ghi jkl"], TextDir::Down);
    let newer = page_of(&["abc def NEWONE NEWTWO ghi jkl"], TextDir::Down);
    let c = run(doc_of(&[older]), doc_of(&[newer]));
    assert_eq!(kinds(&c), [Kind::Added], "{:?}", c.changes);
    let all = annotations(&c, &sizes(&c));
    let m = markup(&all[0]);
    // One column, the two words are one quad that runs down.
    assert_eq!(m.quads.len(), 1);
    assert_eq!(m.quads[0].dir, TextDir::Down);
    assert!(m.quads[0].rect.y1 - m.quads[0].rect.y0 > 100.0);
}

#[test]
fn a_change_over_two_pages_is_on_the_first_and_says_where_it_ends() {
    let older = lines(&[&["a b c d e f g"], &["h i j k l m n"]]);
    let newer = lines(&[&["a b c d X Y"], &["Z W j k l m n"]]);
    let c = run(older, newer);
    assert_eq!(kinds(&c), [Kind::Changed], "{:?}", c.changes);
    assert_eq!(c.changes[0].b_pages, 0..2);
    let all = annotations(&c, &sizes(&c));
    let m = markup(&all[0]);
    assert_eq!(m.page, 0);
    assert!(
        m.comment
            .contains(&t!("compare.comment.continues", page = 2))
    );
    assert!(m.comment.contains("e f g h i"), "{}", m.comment);
}

#[test]
fn long_text_is_cut_with_an_ellipsis() {
    let word = "abcdefghij";
    let long = vec![word; 400].join(" ");
    let older = lines(&[&["start of the text", &long, "end of the text"]]);
    let newer = lines(&[&["start of the text", "end of the text"]]);
    let c = run(older, newer);
    assert_eq!(kinds(&c), [Kind::Removed]);
    let all = annotations(&c, &sizes(&c));
    let text = &note(&all[0]).comment;
    assert!(text.ends_with('…'), "{}", text.len());
    // The quote is at most MAX_QUOTE letters and the ellipsis.
    assert!(text.chars().count() <= MAX_QUOTE + 1 + 30);
    assert!(text.chars().count() > MAX_QUOTE);
}

#[test]
fn pages_removed_at_the_end_have_a_note_on_an_existing_page() {
    let older = lines(&[
        &["first page text here"],
        &["second page text here"],
        &["third page words that were removed"],
    ]);
    let newer = lines(&[&["first page text here"], &["second page text here"]]);
    let c = run(older, newer);
    assert_eq!(kinds(&c), [Kind::PagesRemoved], "{:?}", c.changes);
    let all = annotations(&c, &sizes(&c));
    let n = note(&all[0]);
    assert_eq!(n.page, 1);
    assert!(inside(SIZE, n));
    assert!(n.comment.contains('3') && n.comment.contains("third page words"));
    // Every page of the newer document is there.
    assert!(all.iter().all(|a| a.page() < 2));
}

#[test]
fn a_removal_at_the_edge_stays_inside_the_page() {
    // The last word of the page ends at its right edge.
    let wide = "w".repeat(59);
    let older = lines(&[&[&format!("{wide} removed words at the end here")]]);
    let newer = lines(&[&[&wide]]);
    let c = run(older, newer);
    assert_eq!(kinds(&c), [Kind::Removed], "{:?}", c.changes);
    let all = annotations(&c, &[(600.0, 800.0)]);
    let n = note(&all[0]);
    assert!(inside((600.0, 800.0), n), "{:?}", n.rect);
    // A page smaller than the text claims.
    let all = annotations(&c, &[(300.0, 100.0)]);
    assert!(inside((300.0, 100.0), note(&all[0])));
}

#[test]
fn notes_at_one_place_do_not_hide_each_other() {
    let sizes = [SIZE];
    let mut placer = Placer {
        sizes: &sizes,
        pages: 1,
        placed: HashMap::new(),
    };
    let rects: Vec<TextRect> = (0..8)
        .map(|_| {
            let annot = placer.note(0, 100.0, 100.0, REMOVED, String::new());
            note(&annot).rect
        })
        .collect();
    for (i, a) in rects.iter().enumerate() {
        for b in &rects[i + 1..] {
            let overlap = (a.x1.min(b.x1) - a.x0.max(b.x0)).max(0.0)
                * (a.y1.min(b.y1) - a.y0.max(b.y0)).max(0.0);
            assert!(overlap < 0.36 * 20.0 * 18.0, "{a:?} {b:?}");
        }
    }
    // Also in the corner of the page.
    let mut placer = Placer {
        sizes: &sizes,
        pages: 1,
        placed: HashMap::new(),
    };
    let rects: Vec<TextRect> = (0..5)
        .map(|_| {
            let annot = placer.note(0, 5000.0, 5000.0, REMOVED, String::new());
            note(&annot).rect
        })
        .collect();
    assert!(rects.iter().all(|r| r.x1 <= 600.0 && r.y1 <= 800.0));
    assert!(rects.windows(2).all(|w| w[0] != w[1]));
    // Nonsense positions stay on the page.
    let annot = placer.note(0, f32::NAN, f32::INFINITY, REMOVED, String::new());
    assert!(inside(SIZE, note(&annot)));
}

#[test]
fn words_without_boxes_fall_back_to_a_note() {
    // A page of letters that have no box (the engine gives none for some text).
    let mut newer = page_of(&["some brand new words here and there"], TextDir::Right);
    for c in &mut newer.chars {
        c.rect = TextRect::default();
    }
    let older = lines(&[&["some here and there"]]);
    let c = run(older, doc_of(&[newer]));
    assert_eq!(kinds(&c), [Kind::Added], "{:?}", c.changes);
    let all = annotations(&c, &sizes(&c));
    let n = note(&all[0]);
    assert_eq!(n.page, 0);
    assert!(inside(SIZE, n));
}

#[test]
fn a_comparison_without_entries_has_no_comments() {
    let same = || lines(&[&["nothing changed here at all"]]);
    let c = run(same(), same());
    assert!(annotations(&c, &sizes(&c)).is_empty());
}

#[test]
fn many_entries_give_as_many_comments() {
    // 200 words of the older document replaced, every tenth one.
    let words = |change: bool| -> String {
        (0..200)
            .map(|i| {
                if change && i % 10 == 5 {
                    format!("N{i}")
                } else {
                    format!("w{i}")
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let page = |text: &str| -> PageText {
        // 20 words to the line, 10 lines.
        let all: Vec<&str> = text.split(' ').collect();
        let rows: Vec<String> = all.chunks(20).map(|c| c.join(" ")).collect();
        let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
        page_of(&rows, TextDir::Right)
    };
    let c = run(
        doc_of(&[page(&words(false))]),
        doc_of(&[page(&words(true))]),
    );
    assert_eq!(c.changes.len(), 20);
    let all = annotations(&c, &sizes(&c));
    assert_eq!(all.len(), 20);
    let _ = FILL;
}

// --- The copy as a file -----------------------------------------------------------------------

/// What the program reads back from a written copy.
fn read_back(bytes: &[u8], password: Option<&str>) -> Vec<crate::pdf::edit::Listed> {
    EditSession::load(bytes.to_vec(), password)
        .expect("the copy is read")
        .annotations()
}

/// `/T` and `/Subj` of the comments of the copy, as the file has them (only the new ones).
fn subjects(bytes: &[u8]) -> Vec<(String, String)> {
    let doc = lopdf::Document::load_mem(bytes).expect("read");
    let text = |d: &lopdf::Dictionary, key: &[u8]| {
        d.get(key)
            .ok()
            .and_then(|o| o.as_str().ok())
            .map(crate::pdf::edit::label_text)
    };
    doc.objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter(|d| {
            d.get(b"Subtype")
                .and_then(|s| s.as_name())
                .is_ok_and(|n| n == b"Highlight" || n == b"Text")
        })
        .filter_map(|d| Some((text(d, b"T")?, text(d, b"Subj")?)))
        .collect()
}

fn text_page(lines: &[&str]) -> String {
    let mut out = String::from("BT /F1 10 Tf 12 TL 50 700 Td\n");
    for line in lines {
        out.push_str(&format!("({line}) Tj T*\n"));
    }
    out.push_str("ET");
    out
}

/// Reads and compares two files with the real engine; the sizes are those of the newer file.
fn compare_files(older: &[u8], newer: &[u8]) -> Option<(Comparison, Vec<(f32, f32)>)> {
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
        let words = crate::compare::read_words(
            file.pages,
            |_| Some(SIZE),
            |page| {
                file.text(page, &cancel)
                    .map_err(|_| crate::compare::CompareError::Cancelled)
            },
            false,
            |_| {},
        )
        .expect("read");
        (words, file.pages)
    };
    let ((a, _), (b, pages)) = (read(older), read(newer));
    let c = compare(a, b, false, &never).expect("compare");
    Some((c, vec![SIZE; pages]))
}

const OLD: [&str; 8] = [
    "Clause 1 the supplier shall deliver the goods within thirty days.",
    "Clause 2 the buyer shall pay the price within fourteen days after delivery.",
    "Clause 3 each party keeps the secrets of the other party for five years.",
    "Clause 4 disputes are settled by the court of the seat of the supplier.",
    "Clause 5 this agreement is governed by the law of the seller country.",
    "Clause 6 the parties may end the agreement with a notice of three months.",
    "Clause 7 changes of the agreement are made in writing and signed by both.",
    "Clause 8 the annex belongs to this agreement and is part of it entirely.",
];

fn variants() -> (Vec<&'static str>, Vec<&'static str>) {
    let mut new = OLD.to_vec();
    new[0] = "Clause 1 the supplier shall deliver the goods within forty-five days.";
    new[3] = "Clause 4 disputes are settled by arbitration in the seat of the supplier.";
    new.remove(5);
    (OLD.to_vec(), new)
}

fn contract(pages: &[Vec<&str>], rotate: i64) -> Vec<u8> {
    let contents: Vec<String> = pages.iter().map(|p| text_page(p)).collect();
    let pages: Vec<(&str, i64)> = contents.iter().map(|c| (c.as_str(), rotate)).collect();
    text_file(&pages)
}

#[test]
fn the_copy_has_one_comment_per_entry_and_keeps_the_file_as_its_beginning() {
    let (old, new) = variants();
    // Two pages in the newer document and an added one.
    let mut new_pages = vec![new[..4].to_vec(), new[4..].to_vec()];
    new_pages.push(vec![
        "Annex A lists the additional services of the supplier",
        "to the buyer under this agreement",
    ]);
    let older_file = contract(&[old[..4].to_vec(), old[4..].to_vec()], 0);
    let newer_file = contract(&new_pages, 0);
    let Some((c, sizes)) = compare_files(&older_file, &newer_file) else {
        return;
    };
    assert!(c.changes.len() >= 4, "{:?}", kinds(&c));
    let annots = annotations(&c, &sizes);
    assert_eq!(annots.len(), c.changes.len());
    let copy = write_copy(newer_file.clone(), None, annots, "Compare", "Comparison").unwrap();
    assert!(copy.starts_with(&newer_file) && copy.len() > newer_file.len());
    let listed = read_back(&copy, None);
    assert_eq!(listed.len(), c.changes.len());
    for (listed, change) in listed.iter().zip(&c.changes) {
        assert_eq!(listed.meta.author, "Compare");
        // The same place as the entry of the list: the page and the first box of its words.
        match change.kind {
            Kind::Changed | Kind::Added => {
                let m = markup(&listed.annot);
                let (page, rect) = c.place(change, Side::Newer).unwrap();
                assert_eq!(m.page, page);
                let first = m.quads[0].rect;
                assert!(
                    (first.x0 - rect.x0).abs() < 1.0 && (first.y0 - rect.y0).abs() < 1.0,
                    "{first:?} {rect:?}"
                );
            }
            Kind::PagesAdded => assert_eq!(note(&listed.annot).page, change.b_pages.start),
            Kind::Removed | Kind::PagesRemoved => {
                assert!(inside(SIZE, note(&listed.annot)));
            }
        }
    }
    let found = subjects(&copy);
    assert_eq!(found.len(), c.changes.len());
    assert!(
        found
            .iter()
            .all(|s| s.0 == "Compare" && s.1 == "Comparison"),
        "{found:?}"
    );
    // PDFium opens it and shows the comments.
    let _lock = lock_engine();
    if PdfiumBackend::load().is_ok() {
        let pdfium = crate::pdf::pdfium::shared();
        let doc = pdfium.load_pdf_from_byte_slice(&copy, None).expect("opens");
        assert_eq!(doc.pages().len() as usize, new_pages.len());
        let shown: usize = (0..doc.pages().len())
            .map(|p| doc.pages().get(p).unwrap().annotations().len())
            .sum();
        assert_eq!(shown, c.changes.len());
    }
}

#[test]
fn a_turned_page_gets_its_comments_where_the_text_is() {
    let (old, new) = variants();
    let older_file = contract(std::slice::from_ref(&old), 90);
    let newer_file = contract(std::slice::from_ref(&new), 90);
    let Some((c, _)) = compare_files(&older_file, &newer_file) else {
        return;
    };
    // The page is shown turned: 800 wide and 600 high.
    let sizes = vec![(800.0, 600.0)];
    let annots = annotations(&c, &sizes);
    assert_eq!(annots.len(), c.changes.len());
    let copy = write_copy(newer_file, None, annots, "Compare", "Comparison").unwrap();
    let listed = read_back(&copy, None);
    assert_eq!(listed.len(), c.changes.len());
    for (listed, change) in listed.iter().zip(&c.changes) {
        if let Annot::Markup(m) = &listed.annot {
            let (_, rect) = c.place(change, Side::Newer).unwrap();
            let first = m.quads[0].rect;
            assert!(
                (first.x0 - rect.x0).abs() < 1.0 && (first.y0 - rect.y0).abs() < 1.0,
                "{first:?} {rect:?}"
            );
        }
    }
}

#[test]
fn an_encrypted_newer_document_stays_encrypted_and_keeps_its_own_comment() {
    // Two pages of 300 x 200 (the test file of the edit layer); one comment of its own.
    let base = encrypted_with(true, "heslo", Permissions::all(), |_| {});
    let mut own = EditSession::load(base.clone(), Some("heslo")).unwrap();
    own.apply(
        None,
        Some(Annot::Note(StickyNote {
            page: 1,
            rect: TextRect {
                x0: 20.0,
                y0: 20.0,
                x1: 40.0,
                y1: 38.0,
            },
            color: [1, 2, 3],
            comment: "mine".into(),
            state: String::new(),
            parent: None,
        })),
    )
    .unwrap();
    let mut with_own = own.base().read_all(0).unwrap();
    with_own.extend(own.tail().unwrap().bytes);

    let size = (300.0, 200.0);
    let one = |text: &str| {
        let mut b = WordsBuilder::default();
        b.add_page(&page_of(&[text], TextDir::Right), Some(size));
        b.add_page(
            &page_of(&["second page words stay equal"], TextDir::Right),
            Some(size),
        );
        b.finish(false)
    };
    let c = run(one("a b c d e f g h"), one("a b c d NEW e f g h"));
    assert_eq!(kinds(&c), [Kind::Added]);
    let annots = annotations(&c, &[size, size]);
    let copy = write_copy(
        with_own.clone(),
        Some("heslo"),
        annots,
        "Compare",
        "Comparison",
    )
    .unwrap();
    assert!(copy.starts_with(&with_own));
    // Still encrypted: it cannot be read without the password, and the text is not in it.
    assert!(EditSession::load(copy.clone(), None).is_err());
    let listed = read_back(&copy, Some("heslo"));
    assert_eq!(listed.len(), 2);
    assert!(
        listed
            .iter()
            .any(|l| matches!(&l.annot, Annot::Note(n) if n.comment == "mine"))
    );
    assert!(listed.iter().any(|l| matches!(&l.annot, Annot::Markup(_))));
    assert!(!String::from_utf8_lossy(&copy[with_own.len()..]).contains("Added"));
}

#[test]
fn the_wrong_file_is_an_error_not_a_panic() {
    let annots = vec![Annot::Note(StickyNote {
        page: 0,
        rect: TextRect {
            x0: 0.0,
            y0: 0.0,
            x1: 20.0,
            y1: 18.0,
        },
        color: [0, 0, 0],
        comment: String::new(),
        state: String::new(),
        parent: None,
    })];
    assert!(write_copy(b"not a pdf".to_vec(), None, annots, "a", "b").is_err());
}
