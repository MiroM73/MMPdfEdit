//! Duplicate Pages (#143): two pages share one content stream and one resource dictionary, so
//! whatever works on the saved file must change the page it is asked about and leave the other:
//! redaction, the text layer of OCR, flattening comments, optimising pictures, split, extract and
//! merge.

use lopdf::{Document, Object, Stream, dictionary};

use super::duplicate_tests::{dup, scanned, sticky};
use super::insert_tests::text_of;
use super::redact::Areas;
use super::redact_more_tests::{DRAW, flate, noise, picture, pictures};
use super::redact_tests::{Builder, LINE, fonts, redacted, reveals, word};
use super::tests::{look, session, whole};
use super::*;
use crate::ocr::{OcrLine, OcrPage, OcrWord};

/// One page with a text and a picture, both of which its copy shares.
fn shared() -> Vec<u8> {
    let mut b = Builder::new();
    let image = b
        .doc
        .add_object(picture("DeviceGray", 8, "FlateDecode", flate(&noise(1))));
    let mut resources = fonts();
    resources.set("XObject", dictionary! { "Im" => image });
    let resources = b.doc.add_object(resources);
    let page = b.page(
        format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET {DRAW}"),
        dictionary! {},
    );
    b.set(page, "Resources", resources);
    b.bytes()
}

/// The file with the page duplicated (pages 0 and 1 are the same page).
fn twice(base: &[u8]) -> Vec<u8> {
    let mut s = session(base, None);
    dup(&mut s, &[0], 1);
    whole(&mut s)
}

fn same_content(bytes: &[u8]) {
    let doc = Document::load_mem(bytes).unwrap();
    let pages: Vec<_> = doc.get_pages().into_values().collect();
    let key = |n: usize, key: &[u8]| doc.get_dictionary(pages[n]).unwrap().get(key).unwrap();
    assert_eq!(key(0, b"Contents"), key(1, b"Contents"));
}

#[test]
fn redacting_one_of_two_pages_that_share_everything() {
    let bytes = twice(&shared());
    same_content(&bytes);
    // The word and a part of the picture, on the first page only.
    let part = super::redact_tests::rect(140.0, 680.0, 200.0, 740.0);
    let areas = Areas::from([(0, vec![word(), part])]);
    let done = redacted(&bytes, &areas);
    if let (Some(first), Some(second)) =
        (text_of(&done.bytes, None, 0), text_of(&done.bytes, None, 1))
    {
        assert!(!first.contains("SECRET"), "{first:?}");
        assert!(second.contains("SECRET"), "{second:?}");
    }
    assert!(
        reveals(&done.bytes, b"SECRET"),
        "the other page still has it"
    );
    // The picture the other page draws is as it was, the redacted page has one of its own.
    let original = noise(1);
    let intact = pictures(&done.bytes)
        .iter()
        .filter(|p| p.decompressed_content().is_ok_and(|d| d == original))
        .count();
    assert_eq!(intact, 1, "the picture of the page that was not redacted");
    assert_eq!(
        pictures(&done.bytes).len(),
        2,
        "the redacted page has its own"
    );
    if let (Some(a), Some(b), Some(before)) = (
        look(&done.bytes, None, 0),
        look(&done.bytes, None, 1),
        look(&bytes, None, 1),
    ) {
        assert_ne!(a.bare, b.bare, "the first page is redacted");
        assert_eq!(b.bare, before.bare, "the second is as it was");
    }
    // The same for the copy: redact the second page, the first stays.
    let areas = Areas::from([(1, vec![word()])]);
    let done = redacted(&bytes, &areas);
    if let (Some(first), Some(second)) =
        (text_of(&done.bytes, None, 0), text_of(&done.bytes, None, 1))
    {
        assert!(first.contains("SECRET"), "{first:?}");
        assert!(!second.contains("SECRET"), "{second:?}");
    }
}

#[test]
fn a_redaction_mark_is_copied_and_applying_it_leaves_the_other_page() {
    let mut s = session(&shared(), None);
    let area = super::tests::rect(100.0, 90.0, 140.0, 105.0);
    let mark = Annot::Redact(crate::pdf::redactmark::RedactMark::new(
        0,
        vec![area.into()],
    ));
    s.apply(None, Some(mark)).unwrap();
    dup(&mut s, &[0], 1);
    let marks = |s: &EditSession| {
        s.annotations()
            .iter()
            .filter(|l| matches!(l.annot, Annot::Redact(_)))
            .map(|l| l.annot.page())
            .collect::<Vec<_>>()
    };
    assert_eq!(marks(&s), [0, 1]);
    let bytes = whole(&mut s);
    assert_eq!(marks(&session(&bytes, None)), [0, 1]);
}

#[test]
fn the_text_layer_of_a_scanned_page_goes_on_that_page_only() {
    let mut s = session(&scanned(1), None);
    dup(&mut s, &[0], 1);
    let bytes = whole(&mut s);
    let word = |text: &str| OcrWord {
        text: text.into(),
        x: 20.0,
        y: 20.0,
        w: 100.0,
        h: 30.0,
    };
    let page = OcrPage {
        width: 500,
        height: 1000,
        lines: vec![OcrLine {
            words: vec![word("RECOGNISED")],
        }],
    };
    let made = rewrite(&bytes, None, None, &Security::Keep, &[(1, page)], false).unwrap();
    let doc = Document::load_mem(&made.bytes).unwrap();
    let ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    assert_eq!(ids.len(), 2);
    assert!(
        !super::ocrlayer::page_has_text(&doc, ids[0]),
        "the page that was scanned"
    );
    assert!(
        super::ocrlayer::page_has_text(&doc, ids[1]),
        "the page that was recognised"
    );
    if let (Some(a), Some(b)) = (look(&made.bytes, None, 0), look(&bytes, None, 0)) {
        assert_eq!(a.bare, b.bare, "the first page looks as it did");
    }
}

#[test]
fn flattening_the_comments_of_a_copy_draws_them_on_the_copy() {
    let mut s = session(&scanned(1), None);
    dup(&mut s, &[0], 1);
    s.apply(None, Some(sticky(1, "only on the copy", None)))
        .unwrap();
    let bytes = whole(&mut s);
    let made = rewrite(&bytes, None, None, &Security::Keep, &[], true).unwrap();
    if let (Some(first), Some(second), Some(before)) = (
        look(&made.bytes, None, 0),
        look(&made.bytes, None, 1),
        look(&bytes, None, 0),
    ) {
        assert_eq!(first.annots, 0);
        assert_eq!(second.annots, 0);
        assert_eq!(first.bare, before.bare, "the first page is as it was");
        assert_ne!(first.bare, second.bare, "the note is drawn into the copy");
    }
}

#[test]
fn optimising_a_picture_two_pages_share() {
    // One page whose picture is larger than the screen preset keeps; the copy draws the same.
    let mut b = Builder::new();
    let data: Vec<u8> = (0..1200 * 800).map(|i| ((i % 1200) / 5) as u8).collect();
    let mut image = picture("DeviceGray", 8, "FlateDecode", flate(&data));
    image.dict.set("Width", 1200);
    image.dict.set("Height", 800);
    let image = b.doc.add_object(image);
    b.page(
        "q 300 0 0 200 100 500 cm /Im Do Q",
        dictionary! { "XObject" => dictionary! { "Im" => image } },
    );
    let mut s = session(&b.bytes(), None);
    dup(&mut s, &[0], 1);
    let bytes = whole(&mut s);
    let made = optimise(
        &bytes,
        None,
        &Preset::Screen.options(),
        &Security::Keep,
        &OptimiseProgress::default(),
    )
    .unwrap()
    .unwrap();
    let doc = Document::load_mem(&made.bytes).unwrap();
    assert_eq!(doc.get_pages().len(), 2);
    let images: Vec<&Stream> = doc
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(&b"Image"[..]))
        .collect();
    assert_eq!(images.len(), 1, "one picture for both pages");
    let width = images[0]
        .dict
        .get(b"Width")
        .and_then(Object::as_i64)
        .unwrap();
    assert!(width < 1200, "downscaled: {width}");
    if let (Some(a), Some(b)) = (look(&made.bytes, None, 0), look(&made.bytes, None, 1)) {
        assert_eq!(a.bare, b.bare);
    }
}

#[test]
fn split_and_extract_give_each_page_its_content() {
    let mut s = session(&scanned(1), None);
    dup(&mut s, &[0], 1);
    let bytes = whole(&mut s);
    let one = scanned(1).len();
    let splitter = Splitter::open(&bytes, None).unwrap();
    for pages in [[0usize], [1]] {
        let part = splitter.part(&pages).unwrap();
        let doc = Document::load_mem(&part).unwrap();
        assert_eq!(doc.get_pages().len(), 1);
        assert!(
            part.len() > one - 50_000,
            "the picture is in it: {}",
            part.len()
        );
        if let (Some(a), Some(b)) = (look(&part, None, 0), look(&bytes, None, 0)) {
            assert_eq!(a.bare, b.bare);
        }
    }
    // Both in one file: the picture is there once.
    let both = splitter.part(&[0, 1]).unwrap();
    assert!(both.len() < one + 50_000, "{} < {}", both.len(), one);
    assert_eq!(Document::load_mem(&both).unwrap().get_pages().len(), 2);
}

#[test]
fn merging_a_file_with_copies_keeps_every_page() {
    let mut s = session(&scanned(1), None);
    dup(&mut s, &[0], 1);
    let copies = whole(&mut s);
    let other = super::tests::saved(super::tests::document(1, 0));
    let mut merger = Merger::new(false, false);
    merger
        .add(&Source::open(&other, None).unwrap(), &[0], "other")
        .unwrap();
    merger
        .add(&Source::open(&copies, None).unwrap(), &[0, 1], "copies")
        .unwrap();
    let merged = merger.finish().unwrap();
    let doc = Document::load_mem(&merged).unwrap();
    assert_eq!(doc.get_pages().len(), 3);
    assert!(merged.len() < copies.len() + 20_000, "{}", merged.len());
    if let (Some(a), Some(b), Some(c)) = (
        look(&merged, None, 1),
        look(&merged, None, 2),
        look(&copies, None, 0),
    ) {
        assert_eq!(a.bare, b.bare);
        assert_eq!(a.bare, c.bare);
    }
}

#[test]
fn annotations_the_session_does_not_list_go_along_as_they_are() {
    // A hidden comment has no entry; the copy still has it, and so has the file after a save.
    let objects = [
        "<</Type/Annot/Subtype/Text/Rect[10 10 30 30]/Contents(shown)>>",
        "<</Type/Annot/Subtype/Text/Rect[40 10 60 30]/Contents(hidden)/F 2/NM(h)>>",
    ];
    let base = super::tests::by_hand("/Annots[4 0 R 5 0 R]", &objects, 0);
    let mut s = session(&base, None);
    assert_eq!(s.annotations().len(), 1);
    dup(&mut s, &[0], 1);
    assert_eq!(s.annot_count(0), 2);
    assert_eq!(s.annot_count(1), 2);
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let hidden = |id| {
        let list = doc.get_dictionary(id).unwrap().get(b"Annots").unwrap();
        list.as_array()
            .unwrap()
            .iter()
            .filter_map(|a| doc.get_dictionary(a.as_reference().ok()?).ok())
            .filter(|d| d.has(b"F"))
            .map(|d| d.get(b"NM").unwrap().as_str().unwrap().to_vec())
            .collect::<Vec<_>>()
    };
    assert_eq!(hidden(ids[0]), [b"h".to_vec()]);
    let copied = hidden(ids[1]);
    assert_eq!(copied.len(), 1);
    assert_ne!(copied, hidden(ids[0]), "it has a name of its own");
}

#[test]
fn a_stamp_of_the_file_is_copied_and_turned_alone() {
    let objects = [
        "<</Type/Annot/Subtype/Stamp/Rect[20 20 100 60]/F 4/Contents(stamp)/AP<</N 5 0 R>>>>",
        "<</Type/XObject/Subtype/Form/BBox[0 0 80 40]/Length 8>>\nstream\n0 g 0 G \nendstream",
    ];
    let base = super::tests::by_hand("/Annots[4 0 R]", &objects, 0);
    let mut s = session(&base, None);
    dup(&mut s, &[0], 1);
    let copy = s
        .annotations()
        .into_iter()
        .find(|l| l.annot.page() == 1 && matches!(l.annot, Annot::Stamp(_)))
        .expect("the stamp is copied");
    let mut turned = copy.annot.clone();
    if let Annot::Stamp(stamp) = &mut turned {
        stamp.angle = 30.0;
    }
    s.apply(Some(copy.key), Some(turned)).unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let appearance = |id: ObjectId| {
        let list = doc.get_dictionary(id).unwrap().get(b"Annots").unwrap();
        let first = list.as_array().unwrap()[0].as_reference().unwrap();
        let dict = doc.get_dictionary(first).unwrap();
        dict.get(b"AP")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"N")
            .unwrap()
            .as_reference()
            .unwrap()
    };
    assert_eq!(appearance(ids[0]), (5, 0), "the page keeps its appearance");
    assert_ne!(appearance(ids[1]), (5, 0), "the copy is drawn turned");
    if let Some(seen) = look(&bytes, None, 1) {
        assert_eq!(seen.annots, 1);
    }
}
