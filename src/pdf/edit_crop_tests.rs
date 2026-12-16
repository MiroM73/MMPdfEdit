//! Tests of cropping pages (#104): what is written, what the engine shows, and that comments,
//! undo and the dirty state keep up with the box.

use lopdf::{Document, Object, dictionary};

use super::tests::{document, look, note, saved, session, whole};
use super::*;
use crate::pdf::text::TextRect;

fn view(x0: f32, y0: f32, x1: f32, y1: f32) -> TextRect {
    TextRect { x0, y0, x1, y1 }
}

fn crop(slot: PageId, keep: TextRect) -> PageOp {
    PageOp::SetBox(vec![(slot, Some(keep))])
}

/// The numbers of an array of a page dictionary, or of the annotation `n` of a page.
fn numbers(doc: &Document, dict: &lopdf::Dictionary, key: &[u8]) -> Vec<f32> {
    parse::numbers(doc, dict.get(key).expect("the key")).expect("numbers")
}

fn page_dict(bytes: &[u8], page: usize) -> (Document, lopdf::Dictionary) {
    let doc = Document::load_mem(bytes).expect("lopdf reads base + tail");
    let id = doc.get_pages().into_values().nth(page).expect("the page");
    let dict = doc.get_dictionary(id).expect("its dictionary").clone();
    (doc, dict)
}

/// `/Rect` of the only annotation of a page.
fn annot_rect(bytes: &[u8], page: usize) -> Vec<f32> {
    let (doc, dict) = page_dict(bytes, page);
    let annots = parse::resolve(&doc, dict.get(b"Annots").expect("annots")).expect("array");
    let annot = &annots.as_array().expect("array")[0];
    let annot = parse::resolve(&doc, annot).and_then(|o| o.as_dict().ok());
    numbers(&doc, annot.expect("a dictionary"), b"Rect")
}

fn close(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01)
}

#[test]
fn a_crop_is_written_as_the_crop_box_and_undone_to_an_empty_tail() {
    // The page shows [10 10 290 190] of its 300 x 200.
    let base = saved(document(2, 0));
    let mut s = session(&base, None);
    let change = s
        .apply_pages(&crop(1, view(20.0, 30.0, 220.0, 130.0)))
        .unwrap();
    assert!(s.is_dirty());
    assert_eq!(s.view_size(1), Some((200.0, 100.0)));
    assert_eq!(
        change.after.same_pictures(&change.before),
        vec![Some(0), None]
    );
    let bytes = whole(&mut s);
    let (doc, page) = page_dict(&bytes, 1);
    // From the top of the visible box (y 190) down.
    assert!(close(
        &numbers(&doc, &page, b"CropBox"),
        &[30.0, 60.0, 230.0, 160.0]
    ));
    let (doc, media) = page_dict(&bytes, 1);
    let inherited = parse::media_box(&doc, &media);
    assert_eq!((inherited.width(), inherited.height()), (300.0, 200.0));
    if let Some(seen) = look(&bytes, None, 1) {
        assert!((seen.size.0 - 200.0).abs() < 0.5 && (seen.size.1 - 100.0).abs() < 0.5);
    }
    s.apply_pages(&PageOp::Set(change.before)).unwrap();
    assert!(!s.is_dirty() && s.tail().unwrap().bytes.is_empty());
}

#[test]
fn a_crop_of_a_turned_page_is_a_part_of_it_as_shown() {
    let base = saved(document(1, 90));
    let mut s = session(&base, None);
    assert_eq!(s.view_size(0), Some((180.0, 280.0)));
    s.apply_pages(&crop(0, view(0.0, 0.0, 100.0, 50.0)))
        .unwrap();
    assert_eq!(s.view_size(0), Some((100.0, 50.0)));
    let bytes = whole(&mut s);
    // Turned a quarter, the top left corner of the view is the bottom left one of the page.
    let (doc, page) = page_dict(&bytes, 0);
    assert!(close(
        &numbers(&doc, &page, b"CropBox"),
        &[10.0, 10.0, 60.0, 110.0]
    ));
    if let Some(seen) = look(&bytes, None, 0) {
        assert!((seen.size.0 - 100.0).abs() < 0.5 && (seen.size.1 - 50.0).abs() < 0.5);
    }
}

#[test]
fn reset_shows_the_whole_page_and_a_crop_of_nothing_is_refused() {
    let base = saved(document(2, 0));
    let mut s = session(&base, None);
    s.apply_pages(&PageOp::SetBox(vec![(0, None), (1, None)]))
        .unwrap();
    assert_eq!(s.view_size(0), Some((300.0, 200.0)));
    let bytes = whole(&mut s);
    let (doc, page) = page_dict(&bytes, 0);
    assert!(close(
        &numbers(&doc, &page, b"CropBox"),
        &[0.0, 0.0, 300.0, 200.0]
    ));
    // Again it changes nothing, a sliver is not a page, an unknown page is skipped.
    for op in [
        PageOp::SetBox(vec![(0, None)]),
        crop(0, view(5.0, 5.0, 6.0, 90.0)),
        crop(7, view(0.0, 0.0, 50.0, 50.0)),
        crop(1, view(0.0, 0.0, 500.0, 500.0)),
    ] {
        assert_eq!(s.apply_pages(&op), Err(EditError::Unchanged));
    }
}

#[test]
fn comments_stay_on_their_content_when_the_page_is_cropped() {
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let added = s.apply(None, Some(note(0, "here"))).unwrap();
    let was = added.after.clone().unwrap();
    let written = annot_rect(&whole(&mut s), 0);

    s.apply_pages(&crop(0, view(10.0, 5.0, 280.0, 180.0)))
        .unwrap();
    let shown = s.annotations()[0].annot.clone();
    let (a, b) = (was.bounds(), shown.bounds());
    assert_eq!((b.x0, b.y0), (a.x0 - 10.0, a.y0 - 5.0));
    // Where it is in the file does not move.
    assert!(close(&annot_rect(&whole(&mut s), 0), &written));

    // Changed with the box in force: still the same place, and the new text.
    let mut edited = shown.clone();
    edited.set_comment("changed".to_owned());
    let done = s.apply(Some(added.key), Some(edited)).unwrap();
    assert!(close(&annot_rect(&whole(&mut s), 0), &written));
    assert_eq!(done.before.as_ref(), Some(&shown));
    // Undo of the text, then of the crop.
    s.apply(Some(added.key), done.before).unwrap();
    assert!(close(&annot_rect(&whole(&mut s), 0), &written));
}

#[test]
fn a_comment_made_after_the_crop_keeps_its_place_without_it() {
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let change = s
        .apply_pages(&crop(0, view(10.0, 5.0, 280.0, 180.0)))
        .unwrap();
    let added = s.apply(None, Some(note(0, "inside"))).unwrap();
    let cropped = added.after.unwrap().bounds();
    let written = annot_rect(&whole(&mut s), 0);
    s.apply_pages(&PageOp::Set(change.before)).unwrap();
    let whole_page = s.annotations()[0].annot.bounds();
    assert_eq!(
        (whole_page.x0, whole_page.y0),
        (cropped.x0 + 10.0, cropped.y0 + 5.0)
    );
    assert!(close(&annot_rect(&whole(&mut s), 0), &written));
}

/// A moved page is hung under the root: the box its old node gave it must not win over ours.
#[test]
fn a_cropped_page_of_an_inner_node_that_is_moved_keeps_the_new_box() {
    let mut doc = Document::with_version("1.7");
    let root = doc.new_object_id();
    let node = doc.new_object_id();
    let kids: Vec<Object> = (0..2)
        .map(|_| {
            doc.add_object(dictionary! { "Type" => "Page", "Parent" => node })
                .into()
        })
        .collect();
    let box_of = |x1: i64, y1: i64| vec![0.into(), 0.into(), x1.into(), y1.into()];
    doc.objects.insert(
        node,
        dictionary! {
            "Type" => "Pages", "Parent" => root, "Count" => 2, "Kids" => kids,
            "MediaBox" => box_of(300, 200), "CropBox" => box_of(280, 180),
        }
        .into(),
    );
    doc.objects.insert(
        root,
        dictionary! { "Type" => "Pages", "Count" => 2, "Kids" => vec![Object::Reference(node)] }
            .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    doc.trailer.set("Root", catalog);
    let base = saved(doc);
    let mut s = session(&base, None);
    s.apply_pages(&crop(0, view(0.0, 0.0, 100.0, 90.0)))
        .unwrap();
    s.apply_pages(&PageOp::Move {
        pages: vec![0],
        to: 2,
    })
    .unwrap();
    let bytes = whole(&mut s);
    let (doc, page) = page_dict(&bytes, 1);
    assert!(close(
        &numbers(&doc, &page, b"CropBox"),
        &[0.0, 90.0, 100.0, 180.0]
    ));
    if let Some(seen) = look(&bytes, None, 1) {
        assert!((seen.size.0 - 100.0).abs() < 0.5 && (seen.size.1 - 90.0).abs() < 0.5);
    }
}
