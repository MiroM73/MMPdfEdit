//! The invisible text layer of recognised pages (#20), read back by PDFium: the text, where its
//! characters are on the page as shown (all four rotations, a crop box that does not start at
//! 0, 0) and that Find hits it. Skipped without `pdfium.dll`.

use lopdf::{Document, Stream, dictionary};

use super::*;
use crate::ocr::{OcrLine, OcrPage, OcrWord};
use crate::pdf::edit::{Security, rewrite};
use crate::pdf::pdfium::lock_engine;

/// A 300 x 200 page with a crop box that starts at 10, 10, turned by `rotate`, and a square.
fn page(rotate: i64) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let content = doc.add_object(Stream::new(
        lopdf::Dictionary::new(),
        // A transformation the content leaves behind: the layer must not be affected.
        b"2 0 0 2 5 5 cm 40 30 60 40 re f".to_vec(),
    ));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
        "CropBox" => vec![10.into(), 10.into(), 290.into(), 190.into()],
        "Rotate" => rotate,
    });
    doc.objects.insert(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }.into(),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", root);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

/// What the "engine" found: a line of two words on a picture twice the size of the page as shown.
fn recognised(rotate: i64) -> OcrPage {
    // The page as shown is 280 x 180 pt (180 x 280 when turned a quarter).
    let (w, h) = if rotate % 180 == 0 {
        (560, 360)
    } else {
        (360, 560)
    };
    let word = |text: &str, x: f32| OcrWord {
        text: text.into(),
        x,
        y: 50.0,
        w: 200.0,
        h: 40.0,
    };
    OcrPage {
        width: w,
        height: h,
        lines: vec![OcrLine {
            words: vec![word("Žľuťoučký", 100.0), word("kôň", 320.0)],
        }],
    }
}

#[test]
fn the_text_layer_is_where_the_words_are_for_every_rotation() {
    let _engine = lock_engine();
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return;
    };
    for (n, rotate) in [0i64, 90, 180, 270].into_iter().enumerate() {
        let bytes = rewrite(
            &page(rotate),
            None,
            None,
            &Security::Keep,
            &[(0, recognised(rotate))],
            false,
        )
        .unwrap()
        .bytes;
        let path =
            std::env::temp_dir().join(format!("mmpdfedit-ocr-{n}-{}.pdf", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        backend.open(n as u64 + 1, &path, None).unwrap();
        let text = backend.page_text(n as u64 + 1, 0).unwrap();
        let _ = std::fs::remove_file(&path);
        let all: String = text.chars.iter().map(|c| c.ch).collect();
        assert!(all.contains("Žľuťoučký"), "rotate {rotate}: {all:?}");
        assert!(all.contains("kôň"), "rotate {rotate}: {all:?}");
        // Find hits a word with diacritics, also without them.
        for query in ["žľuťoučký", "kôň"] {
            let hits = crate::pdf::text::find(&text, query, Default::default());
            assert_eq!(hits.len(), 1, "rotate {rotate}: {query}");
        }
        // The boxes of the characters of the first word: inside its box on the page as shown
        // (100..300 px x 50..90 px at two pixels to the point), width within 3 pt.
        let first: Vec<_> = text
            .chars
            .iter()
            .filter(|c| !c.rect.is_empty())
            .take("Žľuťoučký".chars().count())
            .collect();
        assert_eq!(first.len(), "Žľuťoučký".chars().count(), "rotate {rotate}");
        let left = first.iter().map(|c| c.rect.x0).fold(f32::MAX, f32::min);
        let right = first.iter().map(|c| c.rect.x1).fold(f32::MIN, f32::max);
        let top = first.iter().map(|c| c.rect.y0).fold(f32::MAX, f32::min);
        let bottom = first.iter().map(|c| c.rect.y1).fold(f32::MIN, f32::max);
        assert!((left - 50.0).abs() < 3.0, "rotate {rotate}: left {left}");
        assert!(
            (right - 150.0).abs() < 3.0,
            "rotate {rotate}: right {right}"
        );
        assert!(
            top > 25.0 - 4.0 && bottom < 45.0 + 4.0,
            "rotate {rotate}: {top} {bottom}"
        );
        assert!(bottom - top > 8.0, "rotate {rotate}: {top} {bottom}");
    }
}
