//! The outline in the edit session (#94): what is read from a file, what an update writes and
//! what the engine and a second reading make of it.

use std::collections::HashMap;

use lopdf::{Document, Object, ObjectId, Permissions, StringFormat, dictionary};

use super::outline::{DestView, OutlineNode, OutlineTarget};
use super::outline_io;
use super::tests::{document, encrypted_with, saved, session, whole};
use super::*;
use crate::pdf::PdfBackend;
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};

fn node(title: &str, target: OutlineTarget, children: Vec<OutlineNode>) -> OutlineNode {
    OutlineNode {
        children,
        ..OutlineNode::new(title, target)
    }
}

fn at(slot: usize, y: f32) -> OutlineTarget {
    OutlineTarget::At { slot, y }
}

/// The outline of `bytes` as the session reads it: (depth, title, page slot).
fn read_back(bytes: &[u8]) -> Vec<(usize, String, Option<usize>)> {
    let doc = Document::load_mem(bytes).unwrap();
    let pages = doc.get_pages();
    let slot_of: HashMap<ObjectId, usize> =
        pages.values().enumerate().map(|(i, id)| (*id, i)).collect();
    let tree = outline_io::read(&doc, &slot_of, pages.len());
    let mut out = Vec::new();
    fn go(nodes: &[OutlineNode], depth: usize, out: &mut Vec<(usize, String, Option<usize>)>) {
        for n in nodes {
            let slot = match n.target {
                OutlineTarget::Page { slot, .. } => Some(slot),
                _ => None,
            };
            out.push((depth, n.title.clone(), slot));
            go(&n.children, depth + 1, out);
        }
    }
    go(&tree, 0, &mut out);
    out
}

/// An entry of the outline as PDFium shows it: depth, title, page, top.
type Seen = (usize, String, Option<usize>, Option<f32>);

/// What PDFium shows of the outline, `None` without the engine.
fn engine_outline(bytes: &[u8]) -> Option<Vec<Seen>> {
    let _engine = lock_engine();
    let mut backend = PdfiumBackend::load().ok()?;
    let path = std::env::temp_dir().join(format!(
        "mmpdfedit-outline-{}-{:?}.pdf",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::write(&path, bytes).unwrap();
    backend.open(1, &path, None).unwrap();
    let items = backend.outline(1).unwrap();
    backend.close(1);
    let _ = std::fs::remove_file(&path);
    let mut out = Vec::new();
    fn go(items: &[crate::pdf::OutlineItem], depth: usize, out: &mut Vec<Seen>) {
        for i in items {
            out.push((depth, i.title.clone(), i.page, i.top));
            go(&i.children, depth + 1, out);
        }
    }
    go(&items, 0, &mut out);
    Some(out)
}

fn l(depth: usize, title: &str, slot: Option<usize>) -> (usize, String, Option<usize>) {
    (depth, title.to_string(), slot)
}

#[test]
fn a_new_outline_is_written_and_read_back_by_both_readers() {
    let base = saved(document(3, 0));
    let mut s = session(&base, None);
    assert!(s.outline().is_empty());
    let tree = vec![
        node(
            "Kapitola 1 – Žltý kôň",
            at(0, 0.0),
            vec![node("Oddiel 1.1", at(1, 50.0), vec![])],
        ),
        node("Kapitola 2", at(2, 0.0), vec![]),
    ];
    let change = s.apply_outline(&tree).unwrap();
    assert!(change.before.is_empty() && change.base.is_empty());
    // The place became an /XYZ destination in user space: the crop box is 10..190 high, so 50
    // points below its top is y = 140.
    let OutlineTarget::Page { slot, view } = change.after[0].children[0].target else {
        panic!("{:?}", change.after[0].children[0].target);
    };
    assert_eq!(slot, 1);
    assert_eq!(
        view,
        DestView::Xyz {
            left: None,
            top: Some(140.0),
            zoom: None
        }
    );
    assert!(s.is_dirty());
    let bytes = whole(&mut s);
    assert!(bytes.starts_with(&base));
    assert_eq!(
        read_back(&bytes),
        vec![
            l(0, "Kapitola 1 – Žltý kôň", Some(0)),
            l(1, "Oddiel 1.1", Some(1)),
            l(0, "Kapitola 2", Some(2)),
        ]
    );
    if let Some(seen) = engine_outline(&bytes) {
        let short: Vec<_> = seen
            .iter()
            .map(|(d, t, p, _)| (*d, t.clone(), *p))
            .collect();
        assert_eq!(
            short,
            vec![
                l(0, "Kapitola 1 – Žltý kôň", Some(0)),
                l(1, "Oddiel 1.1", Some(1)),
                l(0, "Kapitola 2", Some(2)),
            ]
        );
        // The engine puts the place where the session asked for it.
        let top = seen[1].3.unwrap();
        assert!((top - 50.0).abs() < 1.0, "{top}");
    }
    // The items of the pane, from the session.
    let items = s.outline_items();
    assert_eq!(items[0].children[0].page, Some(1));
    assert!((items[0].children[0].top.unwrap() - 50.0).abs() < 0.01);
    // Back to nothing: nothing is written.
    s.apply_outline(&change.before).unwrap();
    assert!(!s.is_dirty() && s.tail().unwrap().bytes.is_empty());
}

/// Three pages; an outline of four items: a page object with /XYZ, a named destination from the
/// name tree, one from the old catalog /Dests, a page number, and a web address.
fn with_outline() -> Vec<u8> {
    let mut doc = document(3, 0);
    let pages: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    let root = doc.new_object_id();
    let ids: Vec<ObjectId> = (0..5).map(|_| doc.new_object_id()).collect();
    let item = |i: usize, title: &str, extra: lopdf::Dictionary| {
        let mut d = dictionary! {
            "Title" => Object::String(title.as_bytes().to_vec(), StringFormat::Literal),
            "Parent" => root,
            "C" => vec![1.into(), 0.into(), 0.into()],
        };
        if i > 0 {
            d.set("Prev", ids[i - 1]);
        }
        if i + 1 < ids.len() {
            d.set("Next", ids[i + 1]);
        }
        d.extend(&extra);
        d
    };
    let entries = [
        (
            "Explicit",
            dictionary! { "Dest" => vec![pages[0].into(), "XYZ".into(), Object::Null, 150.into(), Object::Null] },
        ),
        (
            "Named",
            dictionary! { "Dest" => Object::string_literal("two") },
        ),
        (
            "Old named",
            dictionary! { "A" => dictionary! { "S" => "GoTo", "D" => Object::Name(b"three".to_vec()) } },
        ),
        (
            "Number",
            dictionary! { "Dest" => vec![1.into(), "Fit".into()] },
        ),
        (
            "Web",
            dictionary! { "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://x.sk") } },
        ),
    ];
    for (i, (title, extra)) in entries.into_iter().enumerate() {
        let d = item(i, title, extra);
        doc.objects.insert(ids[i], d.into());
    }
    doc.objects.insert(
        root,
        dictionary! { "Type" => "Outlines", "First" => ids[0], "Last" => ids[4], "Count" => 5 }
            .into(),
    );
    let kid = doc.add_object(dictionary! {
        "Names" => vec![Object::string_literal("two"), vec![pages[1].into(), "Fit".into()].into()],
    });
    let names =
        doc.add_object(dictionary! { "Dests" => dictionary! { "Kids" => vec![kid.into()] } });
    let mut catalog = doc.catalog().unwrap().clone();
    catalog.set("Outlines", root);
    catalog.set("Names", names);
    catalog.set(
        "Dests",
        dictionary! { "three" => dictionary! { "D" => vec![pages[2].into(), "Fit".into()] } },
    );
    let cat = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.objects.insert(cat, Object::Dictionary(catalog));
    saved(doc)
}

#[test]
fn every_kind_of_destination_is_read() {
    let base = with_outline();
    assert_eq!(
        read_back(&base),
        vec![
            l(0, "Explicit", Some(0)),
            l(0, "Named", Some(1)),
            l(0, "Old named", Some(2)),
            l(0, "Number", Some(1)),
            l(0, "Web", None),
        ]
    );
    let s = session(&base, None);
    assert_eq!(s.outline()[4].target, OutlineTarget::Kept);
    assert!(s.outline_items()[4].kept);
    assert_eq!(s.outline_items()[1].page, Some(1));
}

#[test]
fn a_rename_keeps_named_destinations_actions_and_colours() {
    let base = with_outline();
    let mut s = session(&base, None);
    let mut tree = s.outline().to_vec();
    tree[0].title = "Prvá".into();
    s.apply_outline(&tree).unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let item = |i: usize| {
        let id = tree[i].origin.unwrap();
        doc.get_dictionary(id).unwrap().clone()
    };
    // The same objects; the named destination stays a name, the web address an action.
    assert_eq!(
        item(1).get(b"Dest").unwrap(),
        &Object::string_literal("two")
    );
    assert!(item(4).get(b"A").is_ok());
    assert!(item(0).get(b"C").is_ok());
    assert_eq!(
        read_back(&bytes),
        vec![
            l(0, "Prvá", Some(0)),
            l(0, "Named", Some(1)),
            l(0, "Old named", Some(2)),
            l(0, "Number", Some(1)),
            l(0, "Web", None),
        ]
    );
    if let Some(seen) = engine_outline(&bytes) {
        let pages: Vec<_> = seen.iter().map(|s| s.2).collect();
        assert_eq!(pages, vec![Some(0), Some(1), Some(2), Some(1), None]);
    }
}

#[test]
fn pages_moved_keep_their_bookmarks_deleted_ones_lose_them_and_undo_brings_them_back() {
    let base = saved(document(3, 0));
    let mut s = session(&base, None);
    let tree = vec![
        node("A", at(0, 0.0), vec![]),
        node("B", at(1, 0.0), vec![]),
        node("C", at(2, 0.0), vec![]),
    ];
    s.apply_outline(&tree).unwrap();
    // Page 3 to the front: the bookmarks follow their pages.
    let moved = s
        .apply_pages(&PageOp::Move {
            pages: vec![2],
            to: 0,
        })
        .unwrap();
    let pages = |s: &EditSession| -> Vec<Option<usize>> {
        s.outline_items().iter().map(|i| i.page).collect()
    };
    assert_eq!(pages(&s), vec![Some(1), Some(2), Some(0)]);
    let bytes = whole(&mut s);
    if let Some(seen) = engine_outline(&bytes) {
        let p: Vec<_> = seen.iter().map(|s| s.2).collect();
        assert_eq!(p, vec![Some(1), Some(2), Some(0)]);
    }
    s.apply_pages(&PageOp::Set(moved.before)).unwrap();
    // Deleting page 2: its bookmark stays without a target.
    let deleted = s.apply_pages(&PageOp::Delete { pages: vec![1] }).unwrap();
    assert_eq!(pages(&s), vec![Some(0), None, Some(1)]);
    let bytes = whole(&mut s);
    assert_eq!(
        read_back(&bytes),
        vec![l(0, "A", Some(0)), l(0, "B", None), l(0, "C", Some(1))]
    );
    // Undo: the target is there again (the slot never left the tree of the session).
    s.apply_pages(&PageOp::Set(deleted.before)).unwrap();
    assert_eq!(pages(&s), vec![Some(0), Some(1), Some(2)]);
    let bytes = whole(&mut s);
    assert_eq!(
        read_back(&bytes),
        vec![l(0, "A", Some(0)), l(0, "B", Some(1)), l(0, "C", Some(2))]
    );
}

#[test]
fn a_file_outline_is_written_again_when_its_page_is_deleted() {
    let base = with_outline();
    let mut s = session(&base, None);
    s.apply_pages(&PageOp::Delete { pages: vec![0] }).unwrap();
    let bytes = whole(&mut s);
    let seen = read_back(&bytes);
    // "Explicit" pointed at the deleted page: no target now; the others follow their pages, also
    // "Number", whose page number has to change with them.
    assert_eq!(seen[0], l(0, "Explicit", None));
    assert_eq!(seen[1].2, Some(0));
    assert_eq!(seen[2].2, Some(1));
    assert_eq!(seen[3].2, Some(0));
    // Moving pages only: a destination by number is written again too.
    let mut s = session(&base, None);
    s.apply_pages(&PageOp::Move {
        pages: vec![2],
        to: 0,
    })
    .unwrap();
    let seen = read_back(&whole(&mut s));
    assert_eq!(seen[3].2, Some(2), "page 2 is the third page now");
}

#[test]
fn labels_and_outline_are_written_together() {
    let base = super::label_tests::numbered();
    let mut s = session(&base, None);
    s.apply_pages(&PageOp::Move {
        pages: vec![4],
        to: 0,
    })
    .unwrap();
    s.apply_outline(&[node("Začiatok", at(0, 0.0), vec![])])
        .unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let catalog = doc.catalog().unwrap();
    assert!(catalog.get(b"PageLabels").is_ok());
    assert!(catalog.get(b"Outlines").is_ok());
    assert_eq!(read_back(&bytes)[0].1, "Začiatok");
}

#[test]
fn a_cyclic_outline_is_read_to_its_end() {
    let mut doc = document(1, 0);
    let root = doc.new_object_id();
    let a = doc.new_object_id();
    let b = doc.new_object_id();
    let t = |s: &str| Object::String(s.as_bytes().to_vec(), StringFormat::Literal);
    doc.objects.insert(
        a,
        dictionary! { "Title" => t("a"), "Next" => b, "First" => a }.into(),
    );
    doc.objects
        .insert(b, dictionary! { "Title" => t("b"), "Next" => a }.into());
    doc.objects.insert(
        root,
        dictionary! { "Type" => "Outlines", "First" => a }.into(),
    );
    let mut catalog = doc.catalog().unwrap().clone();
    catalog.set("Outlines", root);
    let cat = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.objects.insert(cat, Object::Dictionary(catalog));
    let base = saved(doc);
    assert_eq!(read_back(&base), vec![l(0, "a", None), l(0, "b", None)]);
}

#[test]
fn an_encrypted_file_gets_an_encrypted_outline() {
    let base = encrypted_with(true, "heslo", Permissions::all(), |_| {});
    let mut s = session(&base, Some("heslo"));
    s.apply_outline(&[node("tajná kapitola", at(0, 0.0), vec![])])
        .unwrap();
    let tail = s.tail().unwrap().bytes;
    assert!(!String::from_utf8_lossy(&tail).contains("kapitola"));
    let mut bytes = base.clone();
    bytes.extend(tail);
    let doc = Document::load_mem_with_options(&bytes, lopdf::LoadOptions::with_password("heslo"))
        .unwrap();
    let pages = doc.get_pages();
    let slot_of: HashMap<ObjectId, usize> =
        pages.values().enumerate().map(|(i, id)| (*id, i)).collect();
    let tree = outline_io::read(&doc, &slot_of, pages.len());
    assert_eq!(tree[0].title, "tajná kapitola");
}

#[test]
fn an_extract_keeps_the_bookmarks_of_its_pages_and_drops_the_other_targets() {
    let base = with_outline();
    // Only page 2: "Named" and "Number" point there, the others lose their page.
    let copy = super::clean(&base, None, Some(&[1])).unwrap().bytes;
    let seen = read_back(&copy);
    let slots: Vec<Option<usize>> = seen.iter().map(|s| s.2).collect();
    assert_eq!(slots, vec![None, Some(0), None, None, None]);
    let doc = Document::load_mem(&copy).unwrap();
    assert_eq!(doc.get_pages().len(), 1);
}

/// Titles in PDFDocEncoding (what LaTeX writes: byte 0x85 is an en dash) and with double spaces
/// keep their bytes when another bookmark is renamed, and read as the engine reads them.
#[test]
fn untouched_titles_keep_their_bytes() {
    let mut doc = document(1, 0);
    let root = doc.new_object_id();
    let ids: Vec<ObjectId> = (0..3).map(|_| doc.new_object_id()).collect();
    let titles: [&[u8]; 3] = [b"a\x85b", b"x  y", b"rename me"];
    for (i, title) in titles.iter().enumerate() {
        let mut d = dictionary! {
            "Title" => Object::String(title.to_vec(), StringFormat::Literal),
            "Parent" => root,
        };
        if i > 0 {
            d.set("Prev", ids[i - 1]);
        }
        if i + 1 < ids.len() {
            d.set("Next", ids[i + 1]);
        }
        doc.objects.insert(ids[i], d.into());
    }
    doc.objects.insert(
        root,
        dictionary! { "Type" => "Outlines", "First" => ids[0], "Last" => ids[2], "Count" => 3 }
            .into(),
    );
    let mut catalog = doc.catalog().unwrap().clone();
    catalog.set("Outlines", root);
    let cat = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.objects.insert(cat, Object::Dictionary(catalog));
    let base = saved(doc);
    let mut s = session(&base, None);
    assert_eq!(s.outline()[0].title, "a\u{2013}b");
    assert_eq!(s.outline()[1].title, "x  y");
    if let Some(seen) = engine_outline(&base) {
        assert_eq!(seen[0].1, s.outline()[0].title, "the engine reads the same");
    }
    let mut tree = s.outline().to_vec();
    tree[2].title = "Nový".into();
    s.apply_outline(&tree).unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    for (i, title) in titles.iter().take(2).enumerate() {
        let written = doc.get_dictionary(ids[i]).unwrap().get(b"Title").unwrap();
        assert_eq!(written.as_str().unwrap(), *title);
    }
    assert_eq!(read_back(&bytes)[2].1, "Nový");
}

/// A bookmark made on a page turned by a quarter goes to the place it was made at, here and in
/// the engine.
#[test]
fn a_bookmark_of_a_turned_page_keeps_its_place() {
    let base = saved(document(2, 90));
    let mut s = session(&base, None);
    s.apply_outline(&[node("Otočená", at(0, 50.0), vec![])])
        .unwrap();
    let top = s.outline_items()[0].top.unwrap();
    assert!((top - 50.0).abs() < 0.01, "{top}");
    if let Some(seen) = engine_outline(&whole(&mut s)) {
        let top = seen[0].3.unwrap();
        assert!((top - 50.0).abs() < 1.0, "{top}");
    }
}
