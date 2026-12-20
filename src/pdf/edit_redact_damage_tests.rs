//! Redaction (#108): what is outside of the areas looks as before, also when it shares its
//! resources with what went, and the counts are right. Pages are compared as PDFium draws them.

use lopdf::{Document, Object, dictionary};

use super::insert_tests::text_of;
use super::redact::{Raster, Rasters, apply_forced, check, verify};
use super::redact_leak_tests::{
    I, arial, broken_end, form, go, picture, safe, seen_box, shade, small_form, tagged,
};
use super::redact_more_tests::{flate, noise, pictures, with_picture};
use super::redact_tests::{
    Builder, LINE, courier, fonts, numbers, on_first, rect, reveals, single, stream, word,
};
use super::tests::look;
use super::*;

/// How many pixels (page 600 x 800) that differ further than `near` from the area.
fn damage(before: &[u8], after: &[u8], page: usize, area: UserRect, near: f32) -> usize {
    let (Some(old), Some(new)) = (look(before, None, page), look(after, None, page)) else {
        return 0;
    };
    let mut count = 0;
    for (at, (p, q)) in old.drawn.chunks(4).zip(new.drawn.chunks(4)).enumerate() {
        let (px, py) = (at % 600, 799 - at / 600);
        let (x, y) = (px as f32 + 0.5, py as f32 + 0.5);
        let inside =
            x > area.x0 - near && x < area.x1 + near && y > area.y0 - near && y < area.y1 + near;
        if !inside && (0..3).any(|i| p[i].abs_diff(q[i]) > 60) {
            count += 1;
        }
    }
    count
}

pub(super) fn grey() -> lopdf::Stream {
    picture("DeviceGray", 8, "FlateDecode", flate(&[90; 10_000]))
}

#[test]
fn a_page_with_a_wrong_checksum_loses_nothing() {
    let mut b = Builder::new();
    let page = b.page("", fonts());
    let filler = "q Q 1 0 0 rg 0 g\n".repeat(3000);
    let text = format!("{filler}BT /F1 10 Tf 100 300 Td (the end) Tj ET ");
    let c = stream(
        dictionary! { "Filter" => "FlateDecode" },
        broken_end(text.as_bytes(), true),
    );
    let c = b.doc.add_object(c);
    b.set(page, "Contents", c);
    let before = b.bytes();
    let done = go(&before, &on_first(word()));
    assert!(reveals(&done, b"the end"));
    if let Some(text) = text_of(&done, None, 0) {
        assert!(text.contains("the end"), "{text:?}");
    }
}

#[test]
fn a_picture_with_the_name_of_a_key_stays_on_another_page() {
    for name in ["Im", "Next", "P"] {
        let mut b = Builder::new();
        let im = b.doc.add_object(grey());
        let mut x = dictionary! {};
        x.set(name, im);
        let r = dictionary! { "XObject" => x };
        b.page(format!("q 200 0 0 200 100 600 cm /{name} Do Q"), r.clone());
        b.page(format!("q 200 0 0 200 300 100 cm /{name} Do Q"), r);
        let before = b.bytes();
        let done = go(&before, &on_first(word()));
        let nowhere = rect(0.0, 0.0, 0.0, 0.0);
        assert_eq!(damage(&before, &done, 1, nowhere, 0.0), 0, "{name}");
    }
}

#[test]
fn an_appearance_that_uses_the_resources_of_the_page() {
    let mut b = Builder::new();
    let mut r = fonts();
    let im = b.doc.add_object(grey());
    r.set("XObject", dictionary! { "Im" => im });
    let page = b.page(format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET"), r);
    let mut fm = form(&I, None, "q 100 0 0 100 0 0 cm /Im Do Q");
    fm.dict.set("BBox", numbers(&[0.0, 0.0, 100.0, 100.0]));
    let fm = b.doc.add_object(fm);
    let note = b.doc.add_object(
        dictionary! { "Type" => "Annot", "Subtype" => "Stamp", "F" => 4,
        "Rect" => numbers(&[300.0, 300.0, 400.0, 400.0]), "AP" => dictionary! { "N" => fm } },
    );
    b.set(page, "Annots", vec![Object::Reference(note)]);
    let before = b.bytes();
    let done = go(&before, &on_first(word()));
    assert_eq!(damage(&before, &done, 0, word(), 8.0), 0);
}

#[test]
fn drawn_glyphs_that_use_the_resources_of_the_page() {
    let mut b = Builder::new();
    let im = b.doc.add_object(grey());
    let glyph = stream(dictionary! {}, "1000 0 d0 q 1000 0 0 1000 0 0 cm /Im Do Q");
    let glyph = b.doc.add_object(glyph);
    let font = dictionary! {
    "Type" => "Font", "Subtype" => "Type3", "FontBBox" => numbers(&[0.0, 0.0, 1000.0, 1000.0]),
    "FontMatrix" => numbers(&[0.001, 0.0, 0.0, 0.001, 0.0, 0.0]), "FirstChar" => 65,
    "LastChar" => 65, "Widths" => vec![Object::from(1000)],
    "Encoding" => dictionary! { "Differences" => vec![65.into(), "a".into()] },
    "CharProcs" => dictionary! { "a" => glyph } };
    let r = dictionary! { "Font" => dictionary! { "F1" => courier(), "F3" => font },
    "XObject" => dictionary! { "Im" => im } };
    let text = format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET BT /F3 100 Tf 300 300 Td (A) Tj ET");
    b.page(text, r);
    let before = b.bytes();
    let done = go(&before, &on_first(word()));
    assert_eq!(damage(&before, &done, 0, word(), 8.0), 0);
}

#[test]
fn a_picture_on_a_page_that_cannot_be_read_to_its_end() {
    // The other page cannot be read to its end, but shows the picture.
    let mut b = Builder::new();
    let im = b.doc.add_object(picture(
        "DeviceGray",
        8,
        "FlateDecode",
        flate(&[90; 10_000]),
    ));
    let mut r = fonts();
    r.set("XObject", dictionary! { "Im" => im });
    b.page("q 200 0 0 200 100 600 cm /Im Do Q", r.clone());
    b.page("q 200 0 0 200 100 600 cm /Im Do Q ( open", r);
    let before = b.bytes();
    let after = safe(&before, &on_first(word())).unwrap();
    assert_eq!(damage(&before, &after, 1, rect(0., 0., 0., 0.), 0.0), 0);
}

#[test]
fn a_thick_line_across_an_area() {
    for cap in [0, 1, 2] {
        let text = format!("20 w {cap} J 0.5 G 50 702 m 400 702 l S");
        let before = single(text, fonts());
        let done = go(&before, &on_first(word()));
        assert_eq!(damage(&before, &done, 0, word(), 1.5), 0, "{cap}");
    }
}

#[test]
fn a_thick_line_that_only_grazes_an_area() {
    let before = single("30 w 0.5 G 50 721 m 400 721 l S", fonts());
    let done = go(&before, &on_first(word()));
    assert_eq!(damage(&before, &done, 0, word(), 1.5), 0);
}

#[test]
fn thick_lines_of_all_kinds() {
    for (text, raster) in [
        ("20 w 0.5 G 50 645 m 400 790 l S", false),
        ("20 w 0.5 G [30 10] 5 d 50 702 m 400 702 l S", false),
        ("20 w 0.5 G 50 702 m 400 702 l 400 300 l h S", false),
        ("8 w 0.5 G 50 702 m 160 702 l S", false),
        ("8 w 0.5 G 160 720 m 160 500 l S", false),
        ("20 w 0.5 G 50 702 m 160 702 l S", true),
        ("20 w 1 J 0.5 G 50 702 m 160 702 l S", true),
        (
            "q 0 1 -2 0 600 0 cm 8 w 0.5 G 660 50 m 660 500 l S Q",
            false,
        ),
        ("3 w 0.5 G 160 600 100 100 re S", false),
        ("0.2 0.4 0.6 rg 5 w 1 0 0 RG 50 600 400 150 re B", false),
    ] {
        let before = single(text, fonts());
        match safe(&before, &on_first(word())) {
            Some(after) => {
                assert!(!raster, "{text}");
                assert_eq!(damage(&before, &after, 0, word(), 2.5), 0, "{text}");
            }
            None => assert!(raster, "{text}"),
        }
    }
}

#[test]
fn a_picture_of_few_pixels() {
    let mut p = picture("DeviceGray", 8, "FlateDecode", flate(&[200; 16]));
    p.dict.set("Width", 4);
    p.dict.set("Height", 4);
    let before = with_picture(p, "q 600 0 0 800 0 0 cm /Im Do Q");
    let done = go(&before, &on_first(word()));
    assert_eq!(damage(&before, &done, 0, word(), 1.5), 0);
}

#[test]
fn pictures_with_more_than_their_samples() {
    let areas = on_first(word());
    let draw = "q 200 0 0 200 100 600 cm /Im Do Q";
    let mut data = noise(1);
    data.extend_from_slice(b"SECRET");
    let mut list = vec![(
        "too long",
        picture("DeviceGray", 8, "FlateDecode", flate(&data)),
    )];
    let mut packed = flate(&noise(1));
    packed.extend_from_slice(b"SECRET");
    list.push(("behind", picture("DeviceGray", 8, "FlateDecode", packed)));
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 90)
        .encode(&noise(1), 100, 100, jpeg_encoder::ColorType::Luma)
        .unwrap();
    let mut comment = jpeg.clone();
    comment.splice(2..2, *b"\xFF\xFE\x00\x08SECRET");
    list.push(("comment", picture("DeviceGray", 8, "DCTDecode", comment)));
    jpeg.extend_from_slice(b"SECRET");
    list.push(("behind jpeg", picture("DeviceGray", 8, "DCTDecode", jpeg)));
    let mut rows = Vec::new();
    for row in noise(1).chunks(100) {
        rows.push(1);
        rows.extend_from_slice(row);
    }
    let mut p = picture("DeviceGray", 8, "FlateDecode", flate(&rows));
    p.dict.set(
        "DecodeParms",
        dictionary! { "Predictor" => 15, "Columns" => 100 },
    );
    list.push(("png", p));
    let mut p = picture("DeviceGray", 8, "FlateDecode", flate(&noise(1)));
    p.dict.set(
        "DecodeParms",
        dictionary! { "Predictor" => 2, "Columns" => 100 },
    );
    p.dict.set("Decode", numbers(&[1.0, 0.0]));
    list.push(("tiff", p));
    let mut p = picture("DeviceGray", 8, "FlateDecode", flate(&noise(1)));
    p.dict.set("Mask", vec![0.into(), 40.into()]);
    list.push(("key", p));
    for (name, p) in list {
        let before = with_picture(p, draw);
        let after = safe(&before, &areas).expect(name);
        assert_eq!(damage(&before, &after, 0, word(), 5.0), 0, "{name}");
        assert!(!pictures(&after)[0].dict.has(b"DecodeParms"), "{name}");
    }
}

#[test]
fn masks_of_other_sizes() {
    // Of the size of the picture and smaller, with a colour the samples are mixed with.
    for size in [100i64, 50] {
        let mut b = Builder::new();
        let n = (size * size) as usize;
        let mut mask = picture("DeviceGray", 8, "FlateDecode", flate(&noise(1)[..n]));
        mask.dict.set("Width", size);
        mask.dict.set("Height", size);
        mask.dict.set("Matte", numbers(&[0.5]));
        let mask = b.doc.add_object(mask);
        let mut p = picture("DeviceGray", 8, "FlateDecode", flate(&vec![99; 10_000]));
        p.dict.set("SMask", mask);
        let p = b.doc.add_object(p);
        b.page(
            "q 200 0 0 200 100 600 cm /Im Do Q",
            dictionary! { "XObject" => dictionary! { "Im" => p } },
        );
        let before = b.bytes();
        let after = safe(&before, &on_first(word())).unwrap();
        assert_eq!(damage(&before, &after, 0, word(), 6.0), 0, "{size}");
    }
}

#[test]
fn widths_with_decimals() {
    let widths = vec![Object::Real(600.9); 95];
    let text = "a long line as a typesetting program writes it before the word SECRET, and after";
    let before = single(
        format!("BT /F1 8 Tf 50 700 Td ({text}) Tj ET"),
        arial(widths, 126),
    );
    for loose in [false, true] {
        let Some(area) = seen_box(&before, "SECRET", loose) else {
            return;
        };
        let done = go(&before, &on_first(area));
        let after = text_of(&done, None, 0).unwrap();
        assert!(
            after.contains("word") && after.contains(", and after"),
            "loose {loose}"
        );
    }
}

#[test]
fn the_structure_of_a_form_that_is_written_again() {
    let mut b = Builder::new();
    let text = format!(
        "/P <</MCID 0>> BDC BT /F1 10 Tf 100 300 Td (kept) Tj ET EMC \
         BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET"
    );
    let fm = b.doc.add_object(form(&I, Some(fonts()), &text));
    let page = b.page(
        "/Fm Do",
        dictionary! { "XObject" => dictionary! { "Fm" => fm } },
    );
    let k = dictionary! { "Type" => "MCR", "Pg" => page, "Stm" => fm, "MCID" => 0 };
    tagged(&mut b, page, k.into(), Some("kept"));
    let done = go(&b.bytes(), &on_first(word()));
    let doc = Document::load_mem(&done).unwrap();
    let has = doc
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok()?.get(b"K").ok()?.as_dict().ok())
        .any(|d| d.has(b"Stm"));
    assert!(has, "the marked content of the new form has no element");
}

#[test]
fn characters_of_a_form_wholly_inside_are_counted() {
    let mut b = Builder::new();
    let fm = small_form("BT /F1 10 Tf 142 700 Td (SECRET) Tj ET");
    let fm = b.doc.add_object(fm);
    b.page(
        "/Fm Do",
        dictionary! { "XObject" => dictionary! { "Fm" => fm } },
    );
    let survey = check(&b.bytes(), None, &on_first(word())).unwrap();
    assert_eq!(survey.removed.characters, 6, "{:?}", survey.removed);
}

#[test]
fn a_pale_jpeg_was_not_redacted() {
    let pixels: Vec<u8> = (0..10_000)
        .map(|i| if i / 8 % 2 == 0 { 250 } else { 205 })
        .collect();
    let mut data = Vec::new();
    jpeg_encoder::Encoder::new(&mut data, 95)
        .encode(&pixels, 100, 100, jpeg_encoder::ColorType::Luma)
        .unwrap();
    let before = with_picture(
        picture("DeviceGray", 8, "DCTDecode", data),
        "q 200 0 0 200 100 600 cm /Im Do Q",
    );
    let left = verify(&before, None, &on_first(word())).unwrap();
    assert!(
        !left.is_empty(),
        "nothing was redacted and verify finds nothing"
    );
}

#[test]
fn a_page_can_be_forced_to_become_a_picture() {
    let before = single(format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET"), fonts());
    let areas = on_first(word());
    let forced = [0].into();
    let e = apply_forced(&before, None, &areas, &Rasters::new(), &forced).unwrap_err();
    assert_eq!(e, EditError::NeedsPicture(vec![0]));
    // A page without an area.
    let e = apply_forced(&before, None, &areas, &shade(9), &[1].into()).unwrap_err();
    assert_eq!(e, EditError::NoSuchTarget);
    let done = apply_forced(&before, None, &areas, &shade(200), &forced).unwrap();
    assert_eq!(done.rastered, [0]);
    assert!(!reveals(&done.bytes, b"after"));
}

#[test]
fn a_page_with_a_crop_box_and_a_unit_becomes_a_picture() {
    for rotate in [0i64, 90, 180, 270] {
        let mut b = Builder::new();
        let page = b.page(
            "BT /F1 10 Tf 100 700 Td (SECRET) Tj ET 1 g 0 0 m 600 0 l 600 800 l f",
            fonts(),
        );
        b.set(page, "Rotate", rotate);
        b.set(page, "CropBox", numbers(&[50.0, 100.0, 550.0, 760.0]));
        b.set(page, "UserUnit", 2);
        let fm = b.doc.add_object(form(&I, None, "/Im Do"));
        let im = b.doc.add_object(picture(
            "DeviceGray",
            8,
            "FlateDecode",
            flate(&[90; 10_000]),
        ));
        let mut r = fonts();
        r.set("XObject", dictionary! { "Page" => fm, "Im" => im });
        b.set(page, "Resources", r);
        let mut ap = form(&I, None, "q 100 0 0 100 0 0 cm /Im Do Q");
        ap.dict.set("BBox", numbers(&[0.0, 0.0, 100.0, 100.0]));
        let ap = b.doc.add_object(ap);
        let note = b
            .doc
            .add_object(dictionary! { "Type" => "Annot", "Subtype" => "Stamp",
            "F" => 4, "Rect" => numbers(&[300.0, 300.0, 400.0, 400.0]),
            "AP" => dictionary! { "N" => ap } });
        b.set(page, "Annots", vec![Object::Reference(note)]);
        let before = b.bytes();
        let area = rect(100.0, 690.0, 200.0, 740.0);
        let (w, h) = if rotate % 180 == 0 {
            (500, 660)
        } else {
            (660, 500)
        };
        let raster = Raster {
            width: w,
            height: h,
            rgb: vec![200; (w * h * 3) as usize],
        };
        let done = apply_forced(
            &before,
            None,
            &on_first(area),
            &Rasters::from([(0, raster)]),
            &[0].into(),
        )
        .unwrap();
        assert!(!reveals(&done.bytes, b"SECRET"));
        let Some(seen) = look(&done.bytes, None, 0) else {
            return;
        };
        // Where a point of the page is on the picture of it.
        let k = 600.0 / f64::from(w);
        let height = (f64::from(h) * k) as usize;
        let at = |pixels: &[u8], x: f64, y: f64| {
            let (u, v) = match rotate {
                0 => (x - 50.0, 760.0 - y),
                90 => (y - 100.0, x - 50.0),
                180 => (550.0 - x, y - 100.0),
                _ => (760.0 - y, 550.0 - x),
            };
            let (u, v) = ((u * k) as usize, ((v * k) as usize).min(height - 1));
            pixels[(v * 600 + u) * 4]
        };
        assert_eq!(at(&seen.bare, 150.0, 715.0), 0, "{rotate}");
        assert_eq!(at(&seen.bare, 103.0, 693.0), 0, "{rotate}");
        assert_eq!(at(&seen.bare, 90.0, 715.0), 200, "{rotate}");
        assert_eq!(at(&seen.bare, 210.0, 715.0), 200, "{rotate}");
        assert_eq!(at(&seen.drawn, 350.0, 350.0), 90, "{rotate}: the stamp");
    }
}
