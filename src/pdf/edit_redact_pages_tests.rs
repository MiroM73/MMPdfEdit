//! Redaction (#108), continued: pages that become pictures, pages as everyday programs write them,
//! and what PDFium makes of the result.

use lopdf::{Document, Object, dictionary};

use super::insert_tests::text_of;
use super::redact::{Raster, RasterReason, Rasters, apply, verify};
use super::redact_more_tests::{DRAW, flate, noise, picture, pictures, with_picture};
use super::redact_tests::{
    Builder, LINE, fonts, form, literal, numbers, on_first, reasons, rect, redacted, redacted_with,
    reveals, single, stream, word,
};
use super::tests::{look, saved};
use super::*;
use crate::ocr::{OcrLine, OcrPage, OcrWord};

#[test]
fn a_page_that_becomes_a_picture() {
    for (rotate, black) in [
        // Where the area (10..60, 750..780 of 600 x 800) is in the picture, in points.
        (0i64, (10.0, 20.0, 60.0, 50.0)),
        (90, (750.0, 10.0, 780.0, 60.0)),
        (180, (540.0, 750.0, 590.0, 780.0)),
        (270, (20.0, 540.0, 50.0, 590.0)),
    ] {
        let mut builder = Builder::new();
        // A Type 3 font, whose glyphs are drawings.
        let glyph = builder
            .doc
            .add_object(stream(dictionary! {}, "500 0 d0 0 0 400 700 re f"));
        let font = dictionary! {
            "Type" => "Font", "Subtype" => "Type3", "FontBBox" => numbers(&[0.0, 0.0, 500.0, 700.0]),
            "FontMatrix" => numbers(&[0.001, 0.0, 0.0, 0.001, 0.0, 0.0]), "FirstChar" => 65,
            "Widths" => vec![Object::from(500); 26],
            "Encoding" => dictionary! { "Differences" => vec![65.into(), "a".into()] },
            "CharProcs" => dictionary! { "a" => glyph },
        };
        let picture = picture("DeviceGray", 8, "FlateDecode", flate(&noise(1)));
        let picture = builder.doc.add_object(picture);
        let resources = dictionary! {
            "Font" => dictionary! { "F1" => font },
            "XObject" => dictionary! { "Im" => picture },
        };
        let text = format!("/P <</MCID 0>> BDC BT /F1 10 Tf 20 760 Td (SECRET) Tj ET EMC {DRAW}");
        let page = builder.page(text, resources.clone());
        builder.page("", resources);
        builder.set(page, "Rotate", rotate);
        let note = builder.doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Text", "Rect" => numbers(&[300.0, 300.0, 320.0, 320.0]),
            "Contents" => literal("KEPT-NOTE"),
        });
        builder.set(page, "Annots", vec![Object::Reference(note)]);
        let tree = builder.doc.new_object_id();
        let element = builder.doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => "P", "P" => tree, "Pg" => page,
            "ActualText" => literal("SECRET"), "K" => 77,
        });
        let root = dictionary! { "Type" => "StructTreeRoot", "K" => element };
        builder.doc.objects.insert(tree, root.into());
        builder.set(builder.catalog, "StructTreeRoot", tree);
        let before = builder.bytes();

        let areas = on_first(rect(10.0, 750.0, 60.0, 780.0));
        assert_eq!(reasons(&before, &areas), [RasterReason::DrawnFont]);
        let (w, h) = if rotate % 180 == 0 {
            (1200, 1600)
        } else {
            (1600, 1200)
        };
        let raster = Raster {
            width: w,
            height: h,
            rgb: vec![200; (w * h * 3) as usize],
        };
        let mut bad = raster.clone();
        bad.rgb.pop();
        let rasters = Rasters::from([(0, bad)]);
        assert!(matches!(
            apply(&before, None, &areas, &rasters),
            Err(EditError::Engine(_))
        ));
        let done = redacted_with(&before, &areas, &Rasters::from([(0, raster)]));
        assert_eq!(done.rastered, [0]);
        assert!(!reveals(&done.bytes, b"SECRET"));
        assert!(reveals(&done.bytes, b"KEPT-NOTE"));
        let list = pictures(&done.bytes);
        assert_eq!(list.len(), 1, "the old picture is gone");
        let pixels = list[0].get_plain_content().unwrap();
        for (x, y) in [
            (black.0, black.1),
            (black.2, black.1),
            (black.2, black.3),
            (black.0, black.3),
        ] {
            // Two pixels inside of the corner, and six outside of it.
            let (cx, cy) = ((black.0 + black.2) / 2.0, (black.1 + black.3) / 2.0);
            let at = |off: f64| {
                let (x, y) = (
                    x * 2.0 + off * f64::signum(cx - x),
                    y * 2.0 + off * f64::signum(cy - y),
                );
                pixels[(y as usize * w as usize + x as usize) * 3]
            };
            assert_eq!((at(2.0), at(-6.0)), (0, 200), "{rotate}: {x} {y}");
        }
        // PDFium shows it as the page was: one grey, and the black box in the same place.
        if let Some(seen) = look(&done.bytes, None, 0) {
            let scale = 600.0 / f64::from(w);
            let at = |x: f64, y: f64| {
                seen.bare[((y * 2.0 * scale) as usize * 600 + (x * 2.0 * scale) as usize) * 4]
            };
            let middle = ((black.0 + black.2) / 2.0, (black.1 + black.3) / 2.0);
            assert_eq!(at(middle.0, middle.1), 0, "{rotate}");
            assert_eq!(at(400.0, 400.0), 200, "{rotate}");
            assert_eq!((at(2.0, 2.0), at(598.0, 598.0)), (200, 200), "{rotate}");
        }
    }
}

/// Pages as Word, a browser and a scanner write them.
fn everyday() -> Vec<(&'static str, Vec<u8>, UserRect)> {
    let mut resources = fonts();
    resources.set(
        "ExtGState",
        dictionary! {
            "GS7" => dictionary! { "Type" => "ExtGState", "BM" => "Normal", "ca" => 1 },
            "GS8" => dictionary! { "Type" => "ExtGState", "BM" => "Normal", "CA" => 1 },
        },
    );
    // Word: marked content, a text clip, thin filled lines around a cell, a logo away from it.
    let word_page = format!(
        "/P <</MCID 0>> BDC q 0.000008871 0 595.32 841.92 re W* n BT /F1 10 Tf 1 0 0 1 100 700 Tm \
         0 g /GS7 gs /GS8 gs 0 G [({LINE})] TJ ET Q EMC \
         /Artifact BMC 0 g 95 690 0.48 25 re f 95 715 200 0.48 re f* 95 690 200 0.48 re f* EMC \
         q 100 60 m 120 60 130 70 130 90 c 130 110 120 120 100 120 c h f Q"
    );
    let first = single(word_page, resources.clone());
    // A browser: a flipped page with clips, a white background, an underline, a rounded button.
    let browser = format!(
        "1 0 0 -1 0 800 cm q .75 0 0 .75 0 0 cm 1 1 1 RG 1 1 1 rg /GS7 gs 0 0 800 1066 re f \
         0 0 800 1066 re W n q 1.3333333 0 0 1.3333333 0 0 cm BT /F1 10 Tf 1 0 0 -1 100 100 Tm \
         ({LINE}) Tj ET 0 0 1 rg 100 101.5 114 .8 re f Q \
         10 900 m 10 890 20 880 30 880 c 100 880 l 100 920 l h f Q"
    );
    let second = single(browser, resources);
    // A scan with the invisible text of the recognition.
    let mut scan = Vec::new();
    let pixels: Vec<u8> = (0..600 * 800)
        .map(|i| if i % 7 == 0 { 40 } else { 240 })
        .collect();
    jpeg_encoder::Encoder::new(&mut scan, 85)
        .encode(&pixels, 600, 800, jpeg_encoder::ColorType::Luma)
        .unwrap();
    let mut image = picture("DeviceGray", 8, "DCTDecode", scan);
    image.dict.set("Width", 600);
    image.dict.set("Height", 800);
    let scan = with_picture(image, "q 600 0 0 800 0 0 cm /Im Do Q");
    let word = |text: &str, x: f32| OcrWord {
        text: text.into(),
        x,
        y: 92.0,
        w: 72.0,
        h: 12.0,
    };
    let page = OcrPage {
        width: 600,
        height: 800,
        lines: vec![OcrLine {
            words: vec![
                word("public", 100.0),
                word("SECRET", 180.0),
                word("after", 260.0),
            ],
        }],
    };
    let scan = rewrite(&scan, None, None, &Security::Keep, &[(0, page)], false).unwrap();
    vec![
        ("Word", first, self::word()),
        ("browser", second, self::word()),
        ("scan", scan.bytes, rect(180.0, 696.0, 252.0, 708.0)),
    ]
}

#[test]
fn everyday_pages_need_no_picture() {
    for (name, before, area) in everyday() {
        let areas = on_first(area);
        assert_eq!(reasons(&before, &areas), [], "{name}");
        let done = redacted(&before, &areas);
        // The blank after the first word of the scan reaches into the area.
        let expected = if name == "scan" { 7 } else { 6 };
        assert_eq!(done.removed.characters, expected, "{name}");
        assert!(!reveals(&done.bytes, b"SECRET"), "{name}");
        if let Some(text) = text_of(&before, None, 0) {
            assert!(text.contains("SECRET"), "{name}: {text}");
            let text = text_of(&done.bytes, None, 0).unwrap();
            assert!(
                text.contains("public") && text.contains("after"),
                "{name}: {text}"
            );
            assert!(
                !text.contains("SECRET") && !text.contains("SEC"),
                "{name}: {text}"
            );
        }
        let (Some(old), Some(new)) = (look(&before, None, 0), look(&done.bytes, None, 0)) else {
            continue;
        };
        // 600 x 800 points are 600 x 800 pixels.
        assert_eq!(old.bare.len(), 600 * 800 * 4);
        let near = if name == "scan" { 10.0 } else { 1.5 };
        for (at, (a, b)) in old.bare.chunks(4).zip(new.bare.chunks(4)).enumerate() {
            let (x, y) = ((at % 600) as f32 + 0.5, 800.0 - (at / 600) as f32 - 0.5);
            let inside = |by: f32| {
                x > area.x0 - by && x < area.x1 + by && y > area.y0 - by && y < area.y1 + by
            };
            if inside(-1.0) {
                assert_eq!(b[..3], [0, 0, 0], "{name}: {x} {y}");
            } else if !inside(near) {
                // Only a JPEG is encoded again.
                let limit = if name == "scan" { 40 } else { 1 };
                assert!(a[0].abs_diff(b[0]) <= limit, "{name}: {x} {y}: {a:?} {b:?}");
            }
        }
    }
}

#[test]
fn pdfium_finds_the_rest_where_it_was() {
    // Kerned text with spacing, over a line and a table cell that is cut.
    let content = "0.8 1 0.8 rg 90 690 70 25 re f 0 g 1 w [4 2] 0 d 80 695 m 300 695 l S [] 0 d \
                   q .9 0 0 1.1 10 -70 cm BT /F1 10 Tf 1 Tc 3 Tw 90 Tz 100 700 Td \
                   [(pub) 30 (lic SEC) -40 (RET after)] TJ ( and more) Tj 0 -15 Td (below) Tj ET Q";
    let before = single(content, fonts());
    let area = rect(138.0, 699.0, 178.0, 709.0);
    let done = redacted(&before, &on_first(area));
    assert!(done.removed.characters >= 5);
    let (Some(old), Some(new)) = (look(&before, None, 0), look(&done.bytes, None, 0)) else {
        return;
    };
    for (at, (a, b)) in old.bare.chunks(4).zip(new.bare.chunks(4)).enumerate() {
        let (x, y) = ((at % 600) as f32 + 0.5, 800.0 - (at / 600) as f32 - 0.5);
        // The letters go whole, so a little of them is missing around the area.
        let near = x > area.x0 - 7.0 && x < area.x1 + 7.0 && y > area.y0 - 4.0 && y < area.y1 + 4.0;
        assert!(near || a[0].abs_diff(b[0]) <= 2, "{x} {y}: {a:?} {b:?}");
    }
}

#[test]
fn damaged_bytes_never_panic() {
    // Every byte of a content with everything in it is changed once.
    let content = format!(
        "q 1 0 0 1 0 0 cm /Span <</ActualText (a)>> BDC BT /F1 10 Tf 100 700 Td [({LINE}) -20] TJ \
         ET EMC 10 10 600 700 re W n 0 0 m 5 5 l 1 2 3 4 5 6 c h S BI /W 2 /H 2 /BPC 8 /CS /G ID \
         abcd EI Q /Fm Do"
    );
    let mut builder = Builder::new();
    let fm = builder
        .doc
        .add_object(form(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], None, "0 0 5 5 re f"));
    let mut resources = fonts();
    resources.set("XObject", dictionary! { "Fm" => fm });
    let page = builder.page("", resources);
    let id = builder.doc.get_page_contents(page)[0];
    let file = builder.bytes();
    let areas = on_first(word());
    let mut state = 12345u32;
    for at in 0..content.len() {
        let mut bytes = content.clone().into_bytes();
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        bytes[at] = (state >> 16) as u8;
        let mut doc = Document::load_mem(&file).unwrap();
        doc.objects.insert(id, stream(dictionary! {}, bytes).into());
        let file = saved(doc);
        match apply(&file, None, &areas, &Rasters::new()) {
            Ok(done) => assert_eq!(verify(&done.bytes, None, &areas).unwrap(), []),
            Err(error) => assert_eq!(error, EditError::NeedsPicture(vec![0])),
        }
    }
}
