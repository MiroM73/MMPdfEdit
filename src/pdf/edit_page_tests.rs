//! Tests of the page operations of an edit session (#16): what is written, what the engine shows,
//! and that annotations, undo and the dirty state keep up with the pages.

use lopdf::{Document, Object, Permissions, dictionary};

use super::tests;
use super::tests::{document, look, note, saved, session, whole};
use super::*;
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};

fn rotate_op(pages: &[usize], quarters: i32) -> PageOp {
    PageOp::Rotate {
        pages: pages.to_vec(),
        quarters,
    }
}

fn delete(pages: &[usize]) -> PageOp {
    PageOp::Delete {
        pages: pages.to_vec(),
    }
}

/// The pages of a file in the order the page tree gives them, read again from the bytes.
fn tree(bytes: &[u8]) -> (Document, Vec<ObjectId>) {
    let doc = Document::load_mem(bytes).expect("lopdf reads base + tail");
    let pages = doc.get_pages().into_values().collect();
    (doc, pages)
}

/// Three pages of 300 x 200 below one node that holds the box and the turn, below the root.
fn nested() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let root = doc.new_object_id();
    let node = doc.new_object_id();
    let mut kids = Vec::new();
    for _ in 0..3 {
        let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => node });
        kids.push(Object::Reference(page));
    }
    doc.objects.insert(
        node,
        dictionary! {
            "Type" => "Pages",
            "Parent" => root,
            "Count" => 3,
            "Kids" => kids,
            "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
            "Rotate" => 90,
        }
        .into(),
    );
    doc.objects.insert(
        root,
        dictionary! {
            "Type" => "Pages", "Count" => 3, "Kids" => vec![Object::Reference(node)],
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    doc.trailer.set("Root", catalog);
    saved(doc)
}

#[test]
fn a_turn_is_written_into_the_page_and_undone_to_an_empty_tail() {
    let base = saved(document(3, 0));
    let mut s = session(&base, None);
    assert_eq!(s.view_size(1), Some((280.0, 180.0)));
    let change = s.apply_pages(&rotate_op(&[1], 1)).unwrap();
    assert!(s.is_dirty());
    assert_eq!(s.view_size(1), Some((180.0, 280.0)));
    let bytes = whole(&mut s);
    assert!(bytes.starts_with(&base));
    let (doc, pages) = tree(&bytes);
    assert_eq!(pages.len(), 3);
    assert_eq!(
        doc.get_dictionary(pages[1])
            .unwrap()
            .get(b"Rotate")
            .unwrap(),
        &Object::Integer(90)
    );
    // The tree was not touched: the other pages do not get a key of their own.
    assert!(!doc.get_dictionary(pages[0]).unwrap().has(b"Rotate"));
    if let Some(seen) = look(&bytes, None, 1) {
        assert_eq!(seen.pages, 3);
        assert!((seen.size.0 - 180.0).abs() < 0.5 && (seen.size.1 - 280.0).abs() < 0.5);
    }
    // Four quarters are no turn; undo is the same operation the other way round.
    s.apply_pages(&PageOp::Set(change.before)).unwrap();
    assert!(!s.is_dirty() && s.tail().unwrap().bytes.is_empty());
}

#[test]
fn a_page_turned_by_the_file_is_turned_further() {
    let base = saved(document(2, 90));
    let mut s = session(&base, None);
    assert_eq!(s.view_size(0), Some((180.0, 280.0)));
    s.apply_pages(&rotate_op(&[0], -1)).unwrap();
    // 90 - 90 = 0: the page is upright again, and the key says so.
    assert_eq!(s.view_size(0), Some((280.0, 180.0)));
    let bytes = whole(&mut s);
    let (doc, pages) = tree(&bytes);
    assert_eq!(
        doc.get_dictionary(pages[0])
            .unwrap()
            .get(b"Rotate")
            .unwrap(),
        &Object::Integer(0)
    );
    if let Some(seen) = look(&bytes, None, 0) {
        assert!((seen.size.0 - 280.0).abs() < 0.5);
    }
}

#[test]
fn deleting_pages_writes_the_tree_again() {
    let base = saved(document(4, 0));
    let mut s = session(&base, None);
    let (_, before) = tree(&base);
    s.apply_pages(&delete(&[0, 2])).unwrap();
    assert_eq!(s.page_count(), 2);
    let bytes = whole(&mut s);
    let (doc, pages) = tree(&bytes);
    assert_eq!(pages, vec![before[1], before[3]]);
    // The root says how many it has.
    let root = tree_root(&doc).unwrap();
    assert_eq!(
        doc.get_dictionary(root).unwrap().get(b"Count").unwrap(),
        &Object::Integer(2)
    );
    if let Some(seen) = look(&bytes, None, 1) {
        assert_eq!(seen.pages, 2);
    }
    // The file keeps what it had: the deleted page is still an object of it.
    assert!(doc.get_dictionary(before[0]).is_ok());
}

#[test]
fn a_page_below_an_inner_node_keeps_what_it_inherited() {
    let base = nested();
    let mut s = session(&base, None);
    assert_eq!(s.view_size(1), Some((200.0, 300.0)));
    s.apply_pages(&delete(&[0])).unwrap();
    let bytes = whole(&mut s);
    let (doc, pages) = tree(&bytes);
    assert_eq!(pages.len(), 2);
    let page = doc.get_dictionary(pages[0]).unwrap();
    // Its node is no longer its parent, so the box and the turn are its own now.
    assert!(page.has(b"MediaBox") && page.has(b"Rotate"));
    assert_eq!(s.view_size(0), Some((200.0, 300.0)));
    if let Some(seen) = look(&bytes, None, 0) {
        assert_eq!(seen.pages, 2);
        assert!((seen.size.0 - 200.0).abs() < 0.5 && (seen.size.1 - 300.0).abs() < 0.5);
    }
    // Turned further, the turn adds to the inherited one.
    s.apply_pages(&rotate_op(&[0], 1)).unwrap();
    assert_eq!(s.view_size(0), Some((300.0, 200.0)));
    let (doc, pages) = tree(&whole(&mut s));
    let turn = doc
        .get_dictionary(pages[0])
        .unwrap()
        .get(b"Rotate")
        .unwrap();
    assert_eq!(turn, &Object::Integer(180));
}

#[test]
fn the_last_page_is_never_deleted_and_wrong_pages_are_refused() {
    let base = saved(document(2, 0));
    let mut s = session(&base, None);
    assert_eq!(
        s.apply_pages(&delete(&[0, 1])),
        Err(EditError::NoSuchTarget)
    );
    assert_eq!(s.apply_pages(&delete(&[2])), Err(EditError::NoSuchTarget));
    assert_eq!(
        s.apply_pages(&rotate_op(&[], 1)),
        Err(EditError::NoSuchTarget)
    );
    let bad = PageState {
        order: vec![0, 0],
        ..PageState::default()
    };
    assert_eq!(
        s.apply_pages(&PageOp::Set(bad)),
        Err(EditError::NoSuchTarget)
    );
    assert!(!s.is_dirty());
}

#[test]
fn an_annotation_stays_on_its_page_when_pages_before_it_go() {
    let base = saved(document(4, 0));
    let mut s = session(&base, None);
    let added = s.apply(None, Some(note(2, "third"))).unwrap();
    let change = s.apply_pages(&delete(&[0])).unwrap();
    let listed = s.annotations();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].annot.page(), 1);
    assert_eq!(s.page_of(added.key), Some(1));
    // A value made before the pages moved names the old page: the session ignores it.
    let edited = s.apply(Some(added.key), Some(note(2, "changed"))).unwrap();
    assert_eq!(edited.after.as_ref().unwrap().page(), 1);
    assert_eq!(edited.before.as_ref().unwrap().page(), 1);
    let bytes = whole(&mut s);
    if let (Some(first), Some(second)) = (look(&bytes, None, 0), look(&bytes, None, 1)) {
        assert_eq!((first.annots, second.annots), (0, 1));
    }
    // The pages come back with undo, and the annotation goes with its page.
    s.apply_pages(&PageOp::Set(change.before)).unwrap();
    assert_eq!(s.annotations()[0].annot.page(), 2);
}

#[test]
fn the_annotations_of_a_deleted_page_are_gone_until_the_page_returns() {
    let base = saved(document(3, 0));
    let mut s = session(&base, None);
    let added = s.apply(None, Some(note(1, "lost"))).unwrap();
    let change = s.apply_pages(&delete(&[1])).unwrap();
    assert!(s.annotations().is_empty());
    assert_eq!(s.page_of(added.key), None);
    assert_eq!(
        s.apply(Some(added.key), Some(note(1, "x"))),
        Err(EditError::NoSuchTarget)
    );
    // The page is not in the tree, so nothing of it is written.
    let (_, pages) = tree(&whole(&mut s));
    assert_eq!(pages.len(), 2);
    s.apply_pages(&PageOp::Set(change.before)).unwrap();
    assert_eq!(s.annotations().len(), 1);
}

#[test]
fn an_annotation_is_editable_while_its_page_is_turned_as_it_was() {
    let base = saved(document(2, 0));
    let mut s = session(&base, None);
    let old = s.apply(None, Some(note(0, "before the turn"))).unwrap();
    let plain = s.apply_pages(&rotate_op(&[0], 1)).unwrap();
    // The box was made on the upright page: on the turned one it can only be looked at.
    assert_eq!(s.annotations()[0].access, Access::View);
    assert_eq!(
        s.apply(Some(old.key), Some(note(0, "other"))),
        Err(EditError::NotEditable)
    );
    // A box typed on the turned page is made for it, and written for it.
    let new = s.apply(None, Some(note(0, "after the turn"))).unwrap();
    let access = |s: &EditSession, key| {
        s.annotations()
            .iter()
            .find(|l| l.key == key)
            .unwrap()
            .access
    };
    assert_eq!(
        (access(&s, old.key), access(&s, new.key)),
        (Access::View, Access::Full)
    );
    s.apply(Some(new.key), Some(note(0, "edited"))).unwrap();
    let bytes = whole(&mut s);
    if let Some(seen) = look(&bytes, None, 0) {
        assert_eq!(seen.annots, 2);
        assert!((seen.size.0 - 180.0).abs() < 0.5);
    }
    // Turned back, it is the other way round.
    s.apply_pages(&PageOp::Set(plain.before.clone())).unwrap();
    assert_eq!(
        (access(&s, old.key), access(&s, new.key)),
        (Access::Full, Access::View)
    );

    // Undo and redo across the turn: every step meets its page as it was.
    s.apply_pages(&PageOp::Set(plain.after.clone())).unwrap();
    s.apply(Some(new.key), None).unwrap();
    let back = s.apply_pages(&rotate_op(&[0], -1)).unwrap();
    assert_eq!(back.after, plain.before);
    s.apply(Some(old.key), None).unwrap();
    assert!(!s.is_dirty(), "the session is clean again");
    assert!(s.tail().unwrap().bytes.is_empty());
}

#[test]
fn pages_of_a_classic_and_of_a_modern_file_are_changed() {
    // A plain table, a cross-reference stream, and the root and the pages in object streams.
    for write in [tests::saved, tests::xref_stream, tests::modern] {
        let base = write(document(4, 0));
        let mut s = session(&base, None);
        s.apply_pages(&delete(&[1])).unwrap();
        s.apply_pages(&rotate_op(&[0], 2)).unwrap();
        let bytes = whole(&mut s);
        let (doc, pages) = tree(&bytes);
        assert_eq!(pages.len(), 3);
        assert_eq!(
            doc.get_dictionary(pages[0])
                .unwrap()
                .get(b"Rotate")
                .unwrap(),
            &Object::Integer(180)
        );
        if let Some(seen) = look(&bytes, None, 2) {
            assert_eq!(seen.pages, 3);
        }
    }
}

#[test]
fn pages_of_an_encrypted_file_are_changed_and_the_file_stays_encrypted() {
    for aes256 in [false, true] {
        let base = tests::encrypted(aes256, "heslo", Permissions::all());
        let mut s = session(&base, Some("heslo"));
        s.apply_pages(&delete(&[0])).unwrap();
        s.apply_pages(&rotate_op(&[0], 1)).unwrap();
        let bytes = whole(&mut s);
        assert!(bytes.starts_with(&base));
        if let Some(seen) = look(&bytes, Some("heslo"), 0) {
            assert_eq!(seen.pages, 1, "aes256 {aes256}");
            assert!((seen.size.0 - 180.0).abs() < 0.5, "aes256 {aes256}");
        }
        // Another session reads the update back with the password.
        let again = session(&bytes, Some("heslo"));
        assert_eq!(again.page_count(), 1);
    }
}

#[test]
fn the_assemble_permission_is_read_for_every_security_handler() {
    let _engine = lock_engine();
    if PdfiumBackend::load().is_err() {
        return;
    }
    let pdfium = crate::pdf::pdfium::shared();
    let may = |bytes: &[u8], password| {
        let doc = pdfium.load_pdf_from_byte_slice(bytes, password).unwrap();
        doc.permissions().assemble_bit()
    };
    for aes256 in [false, true] {
        let without = Permissions::all() - Permissions::ASSEMBLABLE - Permissions::MODIFIABLE;
        let bytes = tests::encrypted(aes256, "heslo", without);
        assert!(!may(&bytes, Some("heslo")), "aes256 {aes256}");
        // The owner may do everything.
        assert!(may(&bytes, Some("owner")), "aes256 {aes256}");
        // Either bit allows it.
        let modify = Permissions::all() - Permissions::ASSEMBLABLE;
        assert!(may(
            &tests::encrypted(aes256, "heslo", modify),
            Some("heslo")
        ));
        let assemble = Permissions::all() - Permissions::MODIFIABLE;
        assert!(may(
            &tests::encrypted(aes256, "heslo", assemble),
            Some("heslo")
        ));
    }
    assert!(may(&saved(document(1, 0)), None));
}

#[test]
fn an_annotation_on_a_moved_group_is_checked_where_the_engine_shows_it() {
    // Deleting the first page of two must leave PDFium and the session agreeing on page 0.
    let base = saved(document(2, 0));
    let mut s = session(&base, None);
    s.apply(None, Some(note(1, "second"))).unwrap();
    s.apply_pages(&delete(&[0])).unwrap();
    let bytes = whole(&mut s);
    if let Some(seen) = look(&bytes, None, 0) {
        assert_eq!(seen.pages, 1);
        assert_eq!(seen.annots, s.annot_count(0));
        assert_eq!(seen.annots, 1);
    }
}

/// Where the annotations of a rendering are: the bounding box of the pixels that differ between the
/// page with and without them, in points of the view.
fn ink_box(seen: &super::tests::Seen, view: (f32, f32)) -> (f32, f32, f32, f32) {
    let width = 600usize;
    let scale = view.0 / width as f32;
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (i, (a, b)) in seen.drawn.chunks(4).zip(seen.bare.chunks(4)).enumerate() {
        if a != b {
            let (x, y) = (i % width, i / width);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    assert!(x0 != usize::MAX, "nothing was drawn");
    (
        x0 as f32 * scale,
        y0 as f32 * scale,
        (x1 + 1) as f32 * scale,
        (y1 + 1) as f32 * scale,
    )
}

/// A box typed on a page turned here is written in the frame of the turned page: another session
/// reads it back at the same place, and the engine draws it there.
fn typing_after_a_turn(rotate: i64, quarters: i32) {
    let base = saved(document(2, rotate));
    let mut s = session(&base, None);
    s.apply_pages(&rotate_op(&[0], quarters)).unwrap();
    let view = s.view_size(0).unwrap();
    let mut boxed = note(0, "Turned");
    if let Annot::Text(text) = &mut boxed {
        text.rect = super::tests::rect(20.0, 30.0, 150.0, 50.0);
    }
    let applied = s.apply(None, Some(boxed)).unwrap();
    let wanted = tests::text(applied.after.as_ref().unwrap()).clone();
    let bytes = whole(&mut s);

    let again = session(&bytes, None);
    let listed = again.annotations();
    let found = listed.last().expect("the box is read back");
    assert_eq!(
        found.access,
        Access::Full,
        "rotate {rotate}, turn {quarters}"
    );
    let got = tests::text(&found.annot).rect;
    let off = (got.x0 - wanted.rect.x0)
        .abs()
        .max((got.y0 - wanted.rect.y0).abs())
        .max((got.x1 - wanted.rect.x1).abs())
        .max((got.y1 - wanted.rect.y1).abs());
    assert!(off < 0.01, "{got:?} != {:?}", wanted.rect);

    if let Some(seen) = look(&bytes, None, 0) {
        assert!((seen.size.0 - view.0).abs() < 0.5 && (seen.size.1 - view.1).abs() < 0.5);
        let (x0, y0, x1, y1) = ink_box(&seen, view);
        let r = wanted.rect;
        let inside = x0 >= r.x0 - 2.0 && x1 <= r.x1 + 2.0 && y0 >= r.y0 - 2.0 && y1 <= r.y1 + 2.0;
        assert!(inside, "ink ({x0}, {y0}, {x1}, {y1}) is outside {r:?}");
        // And it is not a speck: the text has a size.
        assert!(x1 - x0 > 20.0 && y1 - y0 > 5.0);
    }
}

#[test]
fn a_box_typed_after_a_turn_is_written_where_the_page_shows_it() {
    typing_after_a_turn(0, 1);
    typing_after_a_turn(0, 3);
    typing_after_a_turn(0, 2);
    // A page the file turns already, turned back to upright.
    typing_after_a_turn(90, -1);
    typing_after_a_turn(270, 1);
}

#[test]
fn moving_pages_writes_the_new_order_and_the_annotations_go_with_them() {
    let base = saved(document(4, 0));
    let mut s = session(&base, None);
    let (_, before) = tree(&base);
    let added = s.apply(None, Some(note(0, "first"))).unwrap();
    let change = s
        .apply_pages(&PageOp::Move {
            pages: vec![0],
            to: 3,
        })
        .unwrap();
    assert_eq!(s.page_of(added.key), Some(2));
    let bytes = whole(&mut s);
    let (doc, pages) = tree(&bytes);
    assert_eq!(pages, vec![before[1], before[2], before[0], before[3]]);
    // The tree is rewritten; the moved page is no longer first, the file's own order is not touched.
    assert_eq!(
        doc.get_dictionary(pages[2])
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    if let (Some(first), Some(third)) = (look(&bytes, None, 0), look(&bytes, None, 2)) {
        assert_eq!((first.annots, third.annots), (0, 1));
    }
    // Moving back is the old state: the order of the file again, an empty page update.
    s.apply_pages(&PageOp::Set(change.before)).unwrap();
    assert_eq!(s.page_of(added.key), Some(0));
    assert_eq!(
        s.apply_pages(&PageOp::Move {
            pages: vec![1],
            to: 2
        }),
        Err(EditError::NoSuchTarget),
        "a move onto itself is refused, not a step"
    );
}
