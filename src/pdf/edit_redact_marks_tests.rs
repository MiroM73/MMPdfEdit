//! Marks for redaction (#108) in the edit session and in a written file, and the files the tests
//! of `redaction.rs` work on.

use lopdf::{Dictionary, Document, Object, dictionary};

use super::redact_more_tests::{flate, picture};
use super::redact_tests::{Builder, fonts, literal, numbers, stream};
use super::tests::{document, look, saved};
use super::*;
use crate::pdf::annot::Rotation;
use crate::pdf::redactmark::RedactMark;
use crate::pdf::text::{TextLine, TextRect};

pub(crate) fn session(bytes: &[u8]) -> EditSession {
    EditSession::load(bytes.to_vec(), None).unwrap()
}

pub(crate) fn whole(s: &mut EditSession) -> Vec<u8> {
    let mut bytes = s.base().to_vec();
    bytes.extend(s.tail().unwrap().bytes);
    bytes
}

/// A file with pages of 600 x 800 in Courier (`/F1`), one for each content and `/Rotate`.
pub(crate) fn text_file(pages: &[(&str, i64)]) -> Vec<u8> {
    let mut builder = Builder::new();
    for (content, rotate) in pages {
        let page = builder.page(*content, fonts());
        builder.set(page, "Rotate", *rotate);
    }
    builder.bytes()
}

/// A scan: a light picture over the whole page with a dark bar where the letters of `text` are, and
/// the text of the recognition, invisible, over it.
pub(crate) fn scan(text: &str) -> Vec<u8> {
    let mut builder = Builder::new();
    let mut pixels = vec![220u8; 600 * 800];
    // From the top of the ascenders to the feet of the descenders of Courier 10 at 700.
    for y in 800 - 706..800 - 698 {
        pixels[y * 600 + 100..y * 600 + 100 + 6 * text.len()].fill(30);
    }
    let mut image = picture("DeviceGray", 8, "FlateDecode", flate(&pixels));
    image.dict.set("Width", 600);
    image.dict.set("Height", 800);
    let image = builder.doc.add_object(image);
    let mut resources = fonts();
    resources.set("XObject", dictionary! { "Im" => image });
    let content =
        format!("q 600 0 0 800 0 0 cm /Im Do Q BT 3 Tr /F1 10 Tf 100 700 Td ({text}) Tj ET");
    builder.page(content, resources);
    builder.bytes()
}

/// Two pages of the same text whose word is also in a bookmark, the properties, an attached file,
/// a comment and a field.
pub(crate) fn repeated(content: &str, word: &str) -> Vec<u8> {
    let text = |before: &str, after: &str| info::encode_text(&format!("{before}{word}{after}"));
    let mut builder = Builder::new();
    let page = builder.page(content, fonts());
    builder.page(content, fonts());
    let outline = builder.doc.new_object_id();
    let item = builder.doc.add_object(dictionary! {
        "Title" => text("About ", ""), "Parent" => outline,
        "Dest" => vec![Object::Reference(page), "Fit".into()],
    });
    let root = dictionary! { "Type" => "Outlines", "First" => item, "Last" => item, "Count" => 1 };
    builder.doc.objects.insert(outline, root.into());
    builder.set(builder.catalog, "Outlines", outline);
    let file = stream(dictionary! { "Type" => "EmbeddedFile" }, "data");
    let file = builder.doc.add_object(file);
    let spec = builder.doc.add_object(dictionary! {
        "Type" => "Filespec", "F" => text("", ".txt"), "EF" => dictionary! { "F" => file },
    });
    let note = builder.doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "FileAttachment", "FS" => spec,
        "Rect" => numbers(&[300.0, 300.0, 320.0, 320.0]), "Contents" => text("see ", ""),
    });
    let field = builder.doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => literal("name"),
        "Rect" => numbers(&[300.0, 400.0, 360.0, 420.0]), "V" => text("", ""), "P" => page,
    });
    let form = dictionary! { "Fields" => vec![Object::Reference(field)] };
    builder.set(builder.catalog, "AcroForm", form);
    let annots = vec![Object::Reference(note), Object::Reference(field)];
    builder.set(page, "Annots", annots);
    let packet = format!("<x:xmpmeta><dc:title>A {word} &amp; B</dc:title></x:xmpmeta>");
    let packet = stream(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        packet,
    );
    let packet = builder.doc.add_object(packet);
    builder.set(builder.catalog, "Metadata", packet);
    let info = builder
        .doc
        .add_object(dictionary! { "Title" => text("", "") });
    builder.doc.trailer.set("Info", info);
    builder.bytes()
}

/// Whether the file has `needle` in any form.
pub(crate) fn reveals(bytes: &[u8], needle: &str) -> bool {
    super::redact_tests::reveals(bytes, needle.as_bytes())
}

fn quad(x0: f32, y0: f32, x1: f32, y1: f32) -> TextLine {
    TextLine::from(TextRect { x0, y0, x1, y1 })
}

fn marked(annot: &Annot) -> &RedactMark {
    match annot {
        Annot::Redact(mark) => mark,
        other => panic!("no mark: {other:?}"),
    }
}

fn near(a: UserRect, b: [f32; 4]) -> bool {
    let a = [a.x0, a.y0, a.x1, a.y1];
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01)
}

/// A mark at (20, 30)..(60, 50) of the page as shown; the pages of `document` are 300 x 200,
/// cropped to 10..290 x 10..190.
fn add(s: &mut EditSession, page: usize) -> AnnotKey {
    let mark = RedactMark::new(page, vec![quad(20.0, 30.0, 60.0, 50.0)]);
    s.apply(None, Some(Annot::Redact(mark))).unwrap().key
}

/// Where that is in the user space of a page turned so.
const PLACES: [(i64, [f32; 4]); 4] = [
    (0, [30.0, 140.0, 70.0, 160.0]),
    (90, [40.0, 30.0, 60.0, 70.0]),
    (180, [230.0, 40.0, 270.0, 60.0]),
    (270, [240.0, 130.0, 260.0, 170.0]),
];

#[test]
fn a_mark_is_saved_read_back_and_its_area_is_in_user_space() {
    for (rotate, place) in PLACES {
        let base = saved(document(2, rotate));
        let mut s = session(&base);
        let key = add(&mut s, 1);
        let bytes = whole(&mut s);
        assert!(bytes.starts_with(&base), "only appended");
        let marks = marks_of(&bytes, None).unwrap();
        assert_eq!((marks.total(), marks.count), (1, 2));
        assert!(near(marks.areas()[&1][0], place), "{rotate}: {marks:?}");

        let again = session(&bytes);
        let listed = again.annotations();
        let mark = marked(&listed[0].annot);
        assert_eq!(listed[0].access, Access::Full);
        assert!(mark.drawn);
        assert_eq!(mark.page, 1);
        let b = mark.bounds();
        let same = |a: f32, b: f32| (a - b).abs() < 0.01;
        assert!(same(b.x0, 20.0) && same(b.y1, 50.0), "{b:?}");

        // Shown over the page, and the page under it can still be read.
        if let Some(seen) = look(&bytes, None, 1) {
            assert_eq!(seen.annots, 1);
            let scale = 600.0 / seen.size.0;
            let at = |x: f32, y: f32| {
                let i = ((y * scale) as usize * 600 + (x * scale) as usize) * 4;
                let mut now = [seen.drawn[i], seen.drawn[i + 1], seen.drawn[i + 2]];
                now.sort_unstable();
                now
            };
            let inside = at(40.0, 40.0);
            assert!(inside[2] > 240 || inside[2] < 10, "{inside:?}");
            if inside[2] > 240 {
                assert!((190..235).contains(&inside[0]), "{inside:?}");
            }
        }
        // Deleting it again leaves nothing to save.
        s.apply(Some(key), None).unwrap();
        assert!(s.tail().unwrap().bytes.is_empty());
    }
}

#[test]
fn a_mark_on_a_page_changed_in_the_session() {
    // The page is turned here: the file says 0, the mark is drawn on the page as shown.
    for (quarters, (rotate, place)) in (0..4).zip(PLACES) {
        let base = saved(document(3, 0));
        let mut s = session(&base);
        if quarters > 0 {
            let pages = vec![2];
            s.apply_pages(&PageOp::Rotate { pages, quarters }).unwrap();
        }
        add(&mut s, 2);
        let to_front = PageOp::Move {
            pages: vec![2],
            to: 0,
        };
        s.apply_pages(&to_front).unwrap();
        s.apply_pages(&PageOp::Delete { pages: vec![1] }).unwrap();
        let marks = marks_of(&whole(&mut s), None).unwrap();
        assert_eq!(marks.count, 2);
        assert_eq!(marks.pages.keys().collect::<Vec<_>>(), [&0]);
        assert!(near(marks.areas()[&0][0], place), "{rotate}: {marks:?}");
        let turned = marks.pages[&0].geometry.rotate;
        assert_eq!(turned, Rotation::from_degrees(rotate));
    }
    // Cropped here: positions count from the corner of the new box.
    let mut s = session(&saved(document(1, 0)));
    let keep = quad(100.0, 50.0, 250.0, 170.0).rect;
    let crop = PageOp::SetBox(vec![(0, Some(keep))]);
    s.apply_pages(&crop).unwrap();
    add(&mut s, 0);
    let marks = marks_of(&whole(&mut s), None).unwrap();
    let place = [130.0, 90.0, 170.0, 110.0];
    assert!(near(marks.areas()[&0][0], place), "{marks:?}");
}

/// A document with a mark as another program writes it.
fn foreign(entries: Dictionary) -> Vec<u8> {
    let mut doc = document(1, 0);
    let mut dict = dictionary! {
        "Type" => "Annot", "Subtype" => "Redact",
        "Rect" => numbers(&[40.0, 100.0, 140.0, 130.0]),
        "OverlayText" => literal("REMOVED"), "IC" => numbers(&[1.0, 1.0, 1.0]),
    };
    dict.extend(&entries);
    let mark = doc.add_object(dict);
    let page = doc.get_pages()[&1];
    let dict = doc.get_dictionary_mut(page).unwrap();
    dict.set("Annots", vec![Object::Reference(mark)]);
    saved(doc)
}

#[test]
fn marks_of_other_programs_are_read_and_kept() {
    // Counter-clockwise corners as in the specification, two lines.
    let points = numbers(&[
        40.0, 120.0, 100.0, 120.0, 100.0, 130.0, 40.0, 130.0, //
        40.0, 100.0, 140.0, 100.0, 140.0, 110.0, 40.0, 110.0,
    ]);
    let bytes = foreign(dictionary! { "QuadPoints" => points });
    let areas = marks_of(&bytes, None).unwrap().areas();
    assert!(near(areas[&0][0], [40.0, 120.0, 100.0, 130.0]));
    assert!(near(areas[&0][1], [40.0, 100.0, 140.0, 110.0]));

    let mut s = session(&bytes);
    let listed = s.annotations();
    let mark = marked(&listed[0].annot).clone();
    assert_eq!((mark.quads.len(), mark.drawn), (2, false));
    assert!(
        s.tail().unwrap().bytes.is_empty(),
        "reading changes nothing"
    );
    // Moved by the user: what we do not know stays.
    let moved = mark.dragged(crate::pdf::shape::Grab::Move, 5.0, 5.0, (280.0, 180.0));
    s.apply(Some(listed[0].key), Some(Annot::Redact(moved)))
        .unwrap();
    let after = whole(&mut s);
    let areas = marks_of(&after, None).unwrap().areas();
    assert!(near(areas[&0][1], [45.0, 95.0, 145.0, 105.0]));
    let doc = Document::load_mem(&after).unwrap();
    let now = doc.get_page_annotations(doc.get_pages()[&1]).unwrap();
    assert!(now[0].has(b"OverlayText") && now[0].has(b"AP"));
    let color = parse::numbers(&doc, now[0].get(b"IC").unwrap());
    assert_eq!(color, Some(vec![1.0, 1.0, 1.0]));

    // Without points the rectangle counts; also a hidden mark was made to be applied.
    let hidden = foreign(dictionary! { "F" => 2 });
    let areas = marks_of(&hidden, None).unwrap().areas();
    assert!(near(areas[&0][0], [40.0, 100.0, 140.0, 130.0]));
    assert!(session(&hidden).annotations().is_empty());

    // Slanted corners: the box around them goes, and the mark is not drawn again by us.
    let slanted = numbers(&[40.0, 110.0, 100.0, 130.0, 45.0, 100.0, 105.0, 120.0]);
    let slanted = foreign(dictionary! { "QuadPoints" => slanted });
    let areas = marks_of(&slanted, None).unwrap().areas();
    assert!(near(areas[&0][0], [40.0, 100.0, 105.0, 130.0]));
    assert_eq!(session(&slanted).annotations()[0].access, Access::Comment);

    let empty = foreign(dictionary! { "Rect" => numbers(&[40.0, 100.0, 40.0, 130.0]) });
    assert_eq!(marks_of(&empty, None), Err(EditError::EmptyMark(0)));
}

#[test]
fn a_file_for_pictures_and_a_page_that_needs_one() {
    let file = repeated("BT /F1 10 Tf 100 700 Td (word) Tj ET", "word");
    let plain = content_only(&file, None).unwrap();
    let doc = Document::load_mem(&plain).unwrap();
    assert!(!doc.catalog().unwrap().has(b"AcroForm"));
    for page in doc.get_pages().into_values() {
        assert!(!doc.get_dictionary(page).unwrap().has(b"Annots"));
    }

    let area = UserRect {
        x0: 100.0,
        y0: 697.0,
        x1: 130.0,
        y1: 707.0,
    };
    let areas = Areas::from([(1, vec![area])]);
    assert!(check(&file, None, &areas).unwrap().rasters.is_empty());
    let forced = force_picture(&file, None, &[1]).unwrap();
    let survey = check(&forced, None, &areas).unwrap();
    assert_eq!(survey.rasters.keys().collect::<Vec<_>>(), [&1]);

    assert!(has_properties(&file, None).unwrap());
    let cleared = without_properties(&file, None).unwrap();
    assert!(!has_properties(&cleared, None).unwrap());
    assert!(!reveals(&cleared, "xmpmeta"));
}

#[test]
fn the_texts_outside_of_the_pages() {
    let file = repeated("", "Novák");
    let places: Vec<Place> = texts_of(&file, None, &Areas::new())
        .unwrap()
        .into_iter()
        .filter(|(_, text)| text.contains("Novák"))
        .map(|(place, _)| place)
        .collect();
    let expected = [
        Place::Bookmark,
        Place::Property,
        Place::Property,
        Place::Attachment,
        Place::Comment,
        Place::Field,
    ];
    assert_eq!(places, expected);
    // A comment and a field under a mark go with it.
    let all = UserRect {
        x0: 290.0,
        y0: 290.0,
        x1: 400.0,
        y1: 500.0,
    };
    let left = texts_of(&file, None, &Areas::from([(0, vec![all])])).unwrap();
    let on_page = |p: &Place| matches!(p, Place::Comment | Place::Field);
    assert!(!left.iter().any(|(p, _)| on_page(p)), "{left:?}");
}
