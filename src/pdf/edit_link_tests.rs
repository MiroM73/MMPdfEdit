//! Links in the edit session (#96): made, moved, deleted and read back, by lopdf and by PDFium
//! (the #93 reader is the oracle).

use lopdf::Document;

use super::tests::{by_hand, document, note, rect, saved, session, whole};
use super::*;
use crate::pdf::PdfBackend;
use crate::pdf::annot::{LinkAnnot, LinkDest};
use crate::pdf::links::{LinkTarget, PageLink};
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};
use crate::pdf::text::TextRect;

fn link(page: usize, r: TextRect, target: LinkDest) -> Annot {
    Annot::Link(LinkAnnot {
        page,
        rect: r,
        target,
    })
}

/// What PDFium reads as the links of `page`, `None` without the engine.
fn engine_links(bytes: &[u8], page: usize) -> Option<Vec<PageLink>> {
    let _engine = lock_engine();
    let mut backend = PdfiumBackend::load().ok()?;
    let path = std::env::temp_dir().join(format!(
        "mmpdfedit-links-{}-{:?}.pdf",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::write(&path, bytes).unwrap();
    backend.open(1, &path, None).unwrap();
    let links = backend.page_links(1, page).unwrap();
    backend.close(1);
    let _ = std::fs::remove_file(&path);
    Some(links)
}

fn links_of(s: &EditSession) -> Vec<(AnnotKey, LinkAnnot, Access)> {
    s.annotations()
        .into_iter()
        .filter_map(|l| match l.annot {
            Annot::Link(link) => Some((l.key, link, l.access)),
            _ => None,
        })
        .collect()
}

#[test]
fn new_links_are_written_and_read_back_by_both_readers() {
    // Two pages turned by 90 degrees (crop box 10..290 x 10..190).
    let base = saved(document(2, 90));
    let mut s = session(&base, None);
    let r = rect(20.0, 30.0, 80.0, 50.0);
    s.apply(None, Some(link(0, r, LinkDest::At { slot: 1, y: 40.0 })))
        .unwrap();
    s.apply(
        None,
        Some(link(
            0,
            rect(20.0, 60.0, 80.0, 80.0),
            LinkDest::Uri("https://example.com/a?b=1&c".into()),
        )),
    )
    .unwrap();
    s.apply(
        None,
        Some(link(
            0,
            rect(20.0, 90.0, 80.0, 110.0),
            LinkDest::File("časť 2.pdf".into()),
        )),
    )
    .unwrap();
    let bytes = whole(&mut s);
    // A second session reads the same links.
    let again = session(&bytes, None);
    let read = links_of(&again);
    assert_eq!(read.len(), 3);
    let first = &read[0].1;
    for (a, b) in [
        (first.rect.x0, 20.0),
        (first.rect.y0, 30.0),
        (first.rect.x1, 80.0),
        (first.rect.y1, 50.0),
    ] {
        assert!((a - b).abs() < 0.01, "{:?}", first.rect);
    }
    assert!(matches!(first.target, LinkDest::Page { slot: 1, .. }));
    assert_eq!(
        read[1].1.target,
        LinkDest::Uri("https://example.com/a?b=1&c".into())
    );
    assert_eq!(read[2].1.target, LinkDest::File("časť 2.pdf".into()));
    assert!(read.iter().all(|(_, _, access)| *access == Access::Full));
    if let Some(seen) = engine_links(&bytes, 0) {
        assert_eq!(seen.len(), 3);
        let LinkTarget::Page { page, at, .. } = &seen[0].target else {
            panic!("{:?}", seen[0].target);
        };
        assert_eq!(*page, 1);
        // The place: 40 points below the top of the page as shown.
        let y = at.and_then(|(_, y)| y).unwrap();
        assert!((y - 40.0).abs() < 1.0, "{y}");
        assert!((seen[0].rect.x0 - 20.0).abs() < 1.0, "{:?}", seen[0].rect);
        assert_eq!(
            seen[1].target,
            LinkTarget::Uri("https://example.com/a?b=1&c".into())
        );
        let LinkTarget::File { path } = &seen[2].target else {
            panic!("{:?}", seen[2].target);
        };
        assert_eq!(path.replace('\\', "/"), "časť 2.pdf");
    }
}

#[test]
fn a_link_is_moved_deleted_and_undone() {
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let made = s
        .apply(
            None,
            Some(link(
                0,
                rect(10.0, 10.0, 50.0, 30.0),
                LinkDest::Uri("https://x.sk".into()),
            )),
        )
        .unwrap();
    let Some(Annot::Link(mut moved)) = made.after.clone() else {
        panic!()
    };
    moved.rect = rect(100.0, 100.0, 140.0, 120.0);
    let step = s.apply(Some(made.key), Some(Annot::Link(moved))).unwrap();
    let bytes = whole(&mut s);
    if let Some(seen) = engine_links(&bytes, 0) {
        assert_eq!(seen.len(), 1);
        assert!((seen[0].rect.x0 - 100.0).abs() < 1.0, "{:?}", seen[0].rect);
    }
    s.apply(Some(made.key), None).unwrap();
    if let Some(seen) = engine_links(&whole(&mut s), 0) {
        assert!(seen.is_empty());
    }
    // Undo the delete, then the move.
    s.apply(Some(made.key), step.after.clone()).unwrap();
    s.apply(Some(made.key), step.before).unwrap();
    let back = links_of(&s);
    assert_eq!(back[0].1.rect, rect(10.0, 10.0, 50.0, 30.0));
    // Back to nothing: no update.
    s.apply(Some(made.key), None).unwrap();
    assert!(s.tail().unwrap().bytes.is_empty());
}

#[test]
fn file_links_keep_their_destinations_and_comments_their_keys() {
    let objects = [
        // 4: a link to a named destination, 5: one with /QuadPoints, 6: a note.
        "<</Type/Annot/Subtype/Link/Rect[10 10 60 30]/Dest(chap)/Border[0 0 0]>>",
        "<</Type/Annot/Subtype/Link/Rect[10 40 60 60]/QuadPoints[10 60 60 60 10 40 60 40]/A<</S/URI/URI(https://q.sk)>>>>",
        "<</Type/Annot/Subtype/Text/Rect[100 100 120 120]/Contents(Hi)>>",
        "<</Dests<</Names[(chap)[3 0 R/Fit]]>>>>",
    ];
    let base = by_hand("/Annots[4 0 R 5 0 R 6 0 R]", &objects, 0);
    // The catalog names the name tree (object 7).
    let mut doc = Document::load_mem(&base).unwrap();
    let mut catalog = doc.catalog().unwrap().clone();
    catalog.set("Names", lopdf::Object::Reference((7, 0)));
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.objects.insert(root, lopdf::Object::Dictionary(catalog));
    let base = saved(doc);
    let mut s = session(&base, None);
    let listed = s.annotations();
    // The note keeps key 1, the links come after it.
    assert!(matches!(listed[0].annot, Annot::Note(_)));
    assert_eq!(listed[0].key, 1);
    let links = links_of(&s);
    assert_eq!(links.len(), 2);
    assert!(matches!(links[0].1.target, LinkDest::Page { slot: 0, .. }));
    assert_eq!(
        links[1].2,
        Access::Delete,
        "a link with /QuadPoints is only deleted"
    );
    // A change of the note leaves the links of the file as they are.
    s.apply(Some(1), Some(note_like(&listed[0].annot))).unwrap();
    let tail = s.tail().unwrap().bytes;
    let tail = String::from_utf8_lossy(&tail);
    assert!(!tail.contains("4 0 obj"), "{tail}");
    // Moving the named link writes it with its name kept.
    let mut moved = links[0].1.clone();
    moved.rect = rect(20.0, 20.0, 70.0, 40.0);
    s.apply(Some(links[0].0), Some(Annot::Link(moved))).unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let dict = doc.get_dictionary((4, 0)).unwrap();
    assert_eq!(
        dict.get(b"Dest").unwrap(),
        &lopdf::Object::string_literal("chap")
    );
    if let Some(seen) = engine_links(&bytes, 0) {
        assert!(matches!(seen[0].target, LinkTarget::Page { page: 0, .. }));
    }
}

/// The note with another comment.
fn note_like(annot: &Annot) -> Annot {
    let mut a = annot.clone();
    if let Annot::Note(n) = &mut a {
        n.comment = "Changed".into();
    }
    a
}

#[test]
fn comments_beside_links_can_still_be_edited_in_the_engine() {
    let base = by_hand(
        "/Annots[4 0 R]",
        &["<</Type/Annot/Subtype/Link/Rect[10 10 60 30]/A<</S/URI/URI(https://z.sk)>>>>"],
        0,
    );
    let mut s = session(&base, None);
    s.apply(None, Some(note(0, "nová"))).unwrap();
    let bytes = whole(&mut s);
    if let Some(seen) = engine_links(&bytes, 0) {
        assert_eq!(seen.len(), 1);
    }
    assert_eq!(s.annot_count(0), 2);
}
