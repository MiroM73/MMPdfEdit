//! The visual comparison with the real engine (#201): pages drawn by PDFium from files made of
//! pictures (scans) and of text, the turned page, and the copy with the comments. Need
//! `pdfium.dll` (skipped without it).

use std::sync::Arc;

use lopdf::{Document, Object, Stream, dictionary};

use crate::compare::{CompareError, Comparison, Kind, Side};
use crate::compare_comments::{annotations, write_copy};
use crate::compare_visual::compare_visual;
use crate::compare_visual_align::Grey;
use crate::compare_visual_synth::{Edit, Rng, Scan, page, scan};
use crate::pdf::annot::Annot;
use crate::pdf::edit::EditSession;
use crate::pdf::edit::redact_marks_tests::text_file;
use crate::pdf::inmemory::Engine;
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};
use crate::pdf::protocol::CancelToken;
use crate::pdf::service::PdfService;
use crate::pdf::shape::Geometry;

const W: usize = 583;
const H: usize = 826;
/// The size of such a picture as a page (100 dpi).
const SIZE: (f32, f32) = (W as f32 * 0.72, H as f32 * 0.72);

/// A file of pages that are one picture each over the whole page.
fn image_pdf(pages: &[&Grey], size: (f32, f32)) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut kids = Vec::new();
    for g in pages {
        let image = Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => g.w as i64,
                "Height" => g.h as i64, "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
            },
            g.px.clone(),
        );
        let image = doc.add_object(image);
        let content = format!("q {} 0 0 {} 0 0 cm /Im Do Q", size.0, size.1);
        let content = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), size.0.into(), size.1.into()],
            "Contents" => content,
            "Resources" => dictionary! { "XObject" => dictionary! { "Im" => image } },
        });
        kids.push(Object::Reference(page));
    }
    let count = kids.len() as i64;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// A page of 30 lines of Courier text; `changed` replaces the words of one line.
fn text_page(seed: usize, changed: Option<usize>) -> String {
    let words = [
        "supplier", "delivery", "payment", "clause", "buyer", "goods", "notice", "annex", "term",
    ];
    let mut out = String::from("BT /F1 10 Tf 12 TL 50 700 Td\n");
    for line in 0..30 {
        let shift = if changed == Some(line) { 5 } else { 0 };
        let text: Vec<&str> = (0..8)
            .map(|i| words[(seed * 7 + line * 3 + i * 5 + shift * (i + 1)) % words.len()])
            .collect();
        out.push_str(&format!("({}) Tj T*\n", text.join(" ")));
    }
    out.push_str("ET");
    out
}

/// What a test needs of the engine: opened files and the comparison of two of them.
struct Setup {
    _service: PdfService,
    engine: Engine,
}

fn setup() -> Option<Setup> {
    if let Err(e) = PdfiumBackend::load() {
        eprintln!("skipped, no PDFium: {e}");
        return None;
    }
    let service = PdfService::start(PdfiumBackend::load, || {});
    let engine = service.engine();
    Some(Setup {
        _service: service,
        engine,
    })
}

/// Compares two files the way the window does: pictures from the engine.
fn compare_files(
    s: &Setup,
    older: &[u8],
    newer: &[u8],
    size: (f32, f32),
) -> Result<Comparison, CompareError> {
    let cancel = CancelToken::default();
    let open = |bytes: &[u8]| {
        s.engine
            .open(Arc::new(bytes.to_vec()), None, &cancel)
            .expect("open")
    };
    let files = [open(older), open(newer)];
    let sizes = [vec![size; files[0].pages], vec![size; files[1].pages]];
    let pictures = |side: usize, page: usize, w: u32, h: u32| {
        let tile = crate::pdf::Tile { x: 0, y: 0, w, h };
        let b = files[side].render(page, (w, h), tile, &cancel).ok()?;
        assert_eq!((b.width, b.height), (w, h));
        Some(Grey::from_rgba(w as usize, h as usize, &b.rgba))
    };
    compare_visual([&sizes[0], &sizes[1]], &pictures, &|| false, &mut |_| {})
}

fn kinds(c: &Comparison) -> Vec<Kind> {
    c.changes.iter().map(|c| c.kind).collect()
}

#[test]
fn the_engine_draws_a_whole_page_at_the_size_asked_for() {
    let _lock = lock_engine();
    let Some(s) = setup() else { return };
    let digital = page(1, W, H, &[]);
    let file = image_pdf(&[&digital.img], SIZE);
    let cancel = CancelToken::default();
    let open = s.engine.open(Arc::new(file), None, &cancel).unwrap();
    // The engine as a thread of the program sees it: a whole page, any size.
    let doc = s
        .engine
        .open(Arc::new(image_pdf(&[&digital.img], SIZE)), None, &cancel)
        .unwrap();
    let tile = crate::pdf::Tile {
        x: 0,
        y: 0,
        w: 200,
        h: 283,
    };
    let b = doc.render(0, (200, 283), tile, &cancel).unwrap();
    assert_eq!((b.width, b.height), (200, 283));
    let grey = Grey::from_rgba(200, 283, &b.rgba);
    let ink = grey.px.iter().filter(|&&v| v < 128).count();
    assert!(ink > 200 && ink < 200 * 283 / 2, "{ink}");
    drop(open);
}

#[test]
fn two_scans_with_a_changed_paragraph_and_an_inserted_page() {
    let _lock = lock_engine();
    let Some(s) = setup() else { return };
    let ids = [1u64, 2, 3, 4];
    let older_pages: Vec<Grey> = ids
        .iter()
        .enumerate()
        .map(|(i, &n)| scan(&page(n, W, H, &[]).img, &Scan::typical(-0.7), 40 + i as u64))
        .collect();
    let mut newer_src: Vec<Grey> = ids.iter().map(|&n| page(n, W, H, &[]).img).collect();
    newer_src[1] = page(2, W, H, &[Edit::Paragraph(1)]).img;
    newer_src.insert(3, page(90, W, H, &[]).img);
    let newer_pages: Vec<Grey> = newer_src
        .iter()
        .enumerate()
        .map(|(i, g)| scan(g, &Scan::typical(1.1), 70 + i as u64))
        .collect();
    let older = image_pdf(&older_pages.iter().collect::<Vec<_>>(), SIZE);
    let newer = image_pdf(&newer_pages.iter().collect::<Vec<_>>(), SIZE);
    let c = compare_files(&s, &older, &newer, SIZE).unwrap();
    assert_eq!(
        kinds(&c),
        [Kind::Changed, Kind::PagesAdded],
        "{:?}",
        c.changes
    );
    assert_eq!(c.changes[0].b_pages, 1..2);
    assert_eq!(c.changes[1].b_pages, 3..4);
}

/// The pixel row of the baseline of line `n` of `text_page` in the space of the page (y down).
fn line_top(n: usize) -> f32 {
    800.0 - (700.0 - 12.0 * n as f32)
}

fn digital(pages: &[String], rotate: i64) -> Vec<u8> {
    let pages: Vec<(&str, i64)> = pages.iter().map(|p| (p.as_str(), rotate)).collect();
    text_file(&pages)
}

#[test]
fn a_digital_document_against_its_changed_copy_and_a_turned_page() {
    let _lock = lock_engine();
    let Some(s) = setup() else { return };
    for rotate in [0i64, 90] {
        let size = if rotate == 0 {
            (600.0, 800.0)
        } else {
            (800.0, 600.0)
        };
        let older: Vec<String> = (0..3).map(|p| text_page(p, None)).collect();
        let mut newer = older.clone();
        newer[1] = text_page(1, Some(10));
        // Equal files have no differences.
        let same =
            compare_files(&s, &digital(&older, rotate), &digital(&older, rotate), size).unwrap();
        assert!(
            same.changes.is_empty(),
            "rotate {rotate}: {:?}",
            same.changes
        );
        let c =
            compare_files(&s, &digital(&older, rotate), &digital(&newer, rotate), size).unwrap();
        assert_eq!(
            kinds(&c),
            [Kind::Changed],
            "rotate {rotate}: {:?}",
            c.changes
        );
        assert_eq!(c.changes[0].a_pages, 1..2);
        // The box is on the changed line in the space of the page as it is shown.
        let (page, r) = c.place_at(0, Side::Newer).unwrap();
        assert_eq!(page, 1);
        let top = line_top(10);
        let (lx, ly) = if rotate == 0 {
            ((50.0, 400.0), (top - 8.0, top + 3.0))
        } else {
            // Turned clockwise: (x, y) of the upright page is (800 - y, x).
            ((800.0 - (top + 3.0), 800.0 - (top - 8.0)), (50.0, 400.0))
        };
        assert!(
            r.x0 <= lx.0 + 40.0 && r.x1 >= lx.0.min(lx.1) && r.y0 <= ly.1 && r.y1 >= ly.0,
            "rotate {rotate}: box {r:?} line {lx:?} {ly:?}"
        );
        assert!(r.x0 >= 0.0 && r.y0 >= 0.0 && r.x1 <= size.0 && r.y1 <= size.1);
    }
}

#[test]
fn the_marked_copy_of_a_visual_comparison_has_a_rectangle_per_entry() {
    let _lock = lock_engine();
    let Some(s) = setup() else { return };
    let older: Vec<String> = (0..3).map(|p| text_page(p, None)).collect();
    let mut newer = older.clone();
    newer[1] = text_page(1, Some(10));
    newer.insert(2, text_page(5, None));
    let (a, b) = (digital(&older, 0), digital(&newer, 0));
    let c = compare_files(&s, &a, &b, (600.0, 800.0)).unwrap();
    assert_eq!(
        kinds(&c),
        [Kind::Changed, Kind::PagesAdded],
        "{:?}",
        c.changes
    );
    let annots = annotations(&c, &[(600.0, 800.0); 4]);
    assert_eq!(annots.len(), c.changes.len());
    let copy = write_copy(b.clone(), None, annots, "Compare", "Comparison").unwrap();
    assert!(copy.starts_with(&b));
    let listed = EditSession::load(copy, None).unwrap().annotations();
    assert_eq!(listed.len(), c.changes.len());
    let Annot::Shape(shape) = &listed[0].annot else {
        panic!("{:?}", listed[0].annot);
    };
    assert_eq!(shape.page, 1);
    assert_eq!(listed[0].meta.author, "Compare");
    let Geometry::Rectangle(r) = &shape.geometry else {
        panic!("{:?}", shape.geometry);
    };
    assert!(r.x0 >= 0.0 && r.y1 <= 800.0 && r.x1 <= 600.0 && r.x1 > r.x0);
    assert!(matches!(listed[1].annot, Annot::Note(_)));
}

/// Writes the pictures of the text case to `target/visual/` (run it by name to look at them).
#[test]
#[ignore]
fn dump_text_case() {
    use crate::compare_visual_align::{darkness, register};
    use crate::compare_visual_diff::differences;
    use crate::compare_visual_synth::dump_boxes;
    let _lock = lock_engine();
    let Some(s) = setup() else { return };
    let older: Vec<String> = (0..3).map(|p| text_page(p, None)).collect();
    let mut newer = older.clone();
    newer[1] = text_page(1, Some(10));
    let cancel = CancelToken::default();
    let draw = |bytes: Vec<u8>| {
        let doc = s.engine.open(Arc::new(bytes), None, &cancel).unwrap();
        let tile = crate::pdf::Tile {
            x: 0,
            y: 0,
            w: 1111,
            h: 833,
        };
        let b = doc.render(1, (1111, 833), tile, &cancel).unwrap();
        Grey::from_rgba(1111, 833, &b.rgba)
    };
    let (a, b) = (draw(digital(&older, 90)), draw(digital(&newer, 90)));
    let (da, db) = (darkness(&a), darkness(&b));
    let to_b = register(&da, &db);
    let found = differences(&da, &db, &to_b, 100.0);
    eprintln!("{to_b:?}\n{found:#?}");
    let boxes: Vec<[f32; 4]> = found.iter().map(|f| f.older).collect();
    dump_boxes(&a, &boxes, "text-older");
    dump_boxes(&b, &boxes, "text-newer");
}

/// A page of six paragraphs of five lines of real letters; paragraph `other` has other words in
/// the same lines, and `sum` is a number in the last line.
fn letter(seed: u64, other: Option<usize>, sum: &str) -> String {
    let words = [
        "the", "contract", "supplier", "shall", "deliver", "goods", "within", "thirty", "days",
        "after", "written", "order", "unless", "parties", "agree", "payment", "is", "due", "upon",
        "receipt", "of", "invoice", "and", "any", "delay", "carries", "interest", "law",
    ];
    let mut out = String::from("BT /F1 11 Tf 13 TL 50 720 Td\n");
    for k in 0..6 {
        let own = if other == Some(k) { 777 } else { 0 };
        let mut rng = Rng::new(seed * 100 + k as u64 + own);
        for line in 0..5 {
            let mut text = String::new();
            while text.len() < 64 {
                text.push_str(words[rng.below(words.len())]);
                text.push(' ');
            }
            if k == 5 && line == 4 {
                text = format!("the parties agree upon the sum of {sum} euro without tax");
            }
            out.push_str(&format!("({}) Tj T*\n", text.trim_end()));
        }
        out.push_str("T*\n");
    }
    out.push_str("ET");
    out
}

/// Words made of real letters: strokes of other words lie near each other everywhere, which pages
/// of blocks do not show (a replaced paragraph was once seen as three specks).
#[test]
fn a_paragraph_of_real_letters_is_found_whole_and_unchanged_scans_are_alike() {
    let _lock = lock_engine();
    let Some(s) = setup() else { return };
    let size = (600.0, 800.0);
    let (w, h) = (833u32, 1111u32);
    let cancel = CancelToken::default();
    let drawn = |text: String| {
        let doc = s
            .engine
            .open(Arc::new(digital(&[text], 0)), None, &cancel)
            .unwrap();
        let tile = crate::pdf::Tile { x: 0, y: 0, w, h };
        let b = doc.render(0, (w, h), tile, &cancel).unwrap();
        Grey::from_rgba(w as usize, h as usize, &b.rgba)
    };
    let scanned =
        |page: &Grey, seed: u64| image_pdf(&[&scan(page, &Scan::random(seed), seed + 500)], size);
    for seed in 1..=5u64 {
        let plain = drawn(letter(seed, None, "1300"));
        let first = scanned(&plain, seed * 3);
        let same = compare_files(&s, &first, &scanned(&plain, seed * 3 + 1), size).unwrap();
        assert!(same.changes.is_empty(), "seed {seed}: {:?}", same.visual);

        let changed = drawn(letter(seed, Some(2), "1300"));
        let c = compare_files(&s, &first, &scanned(&changed, seed * 3 + 2), size).unwrap();
        assert_eq!(kinds(&c), [Kind::Changed], "seed {seed}: {:?}", c.visual);
        let (_, r) = c.place_at(0, Side::Older).unwrap();
        // Five lines of 64 letters of 6.6 pt; the scan moved them by up to a few millimetres.
        let (wide, high) = (r.x1 - r.x0, r.y1 - r.y0);
        assert!(wide > 390.0 && wide < 480.0, "seed {seed}: {r:?}");
        assert!(high > 55.0 && high < 90.0, "seed {seed}: {r:?}");
        let middle = (r.y0 + r.y1) / 2.0;
        assert!((middle - 262.0).abs() < 25.0, "seed {seed}: {r:?}");

        // One number: a small place in the last paragraph.
        let number = drawn(letter(seed, None, "8650"));
        let c = compare_files(&s, &first, &scanned(&number, seed * 3 + 2), size).unwrap();
        assert_eq!(c.changes.len(), 1, "seed {seed}: {:?}", c.visual);
        let (_, r) = c.place_at(0, Side::Older).unwrap();
        assert!(r.x1 - r.x0 < 60.0 && r.y0 > 480.0, "seed {seed}: {r:?}");
    }
}
