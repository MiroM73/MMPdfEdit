//! Page labels travel with their pages (#71): the labels written by a session and by an extraction,
//! read back from the bytes.

use lopdf::{Document, Object, dictionary};

use super::labels::{self, Range, Style};
use super::tests::{document, saved, session, whole};
use super::*;

/// Five pages that are numbered i, ii, iii, 1, 2.
fn numbered() -> Vec<u8> {
    let mut doc = document(5, 0);
    let tree = labels::write(&[
        Range {
            start: 0,
            style: Some(Style::LowerRoman),
            prefix: Vec::new(),
            first: 1,
        },
        Range {
            start: 3,
            style: Some(Style::Decimal),
            prefix: Vec::new(),
            first: 1,
        },
    ]);
    let mut catalog = doc.catalog().unwrap().clone();
    catalog.set("PageLabels", tree);
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.objects.insert(root, Object::Dictionary(catalog));
    saved(doc)
}

/// The label of every page, as a viewer would show it.
fn shown(bytes: &[u8]) -> Vec<String> {
    let doc = Document::load_mem(bytes).unwrap();
    let ranges = labels::read(&doc).unwrap().expect("the file has labels");
    let pages = doc.get_pages().len();
    (0..pages)
        .map(|page| {
            let range = ranges.iter().rev().find(|r| r.start <= page).unwrap();
            let n = range.first + (page - range.start) as i64;
            match range.style {
                Some(Style::LowerRoman) => ["i", "ii", "iii", "iv", "v"][n as usize - 1].to_owned(),
                _ => n.to_string(),
            }
        })
        .collect()
}

#[test]
fn deleting_a_page_leaves_the_others_their_labels() {
    let mut s = session(&numbered(), None);
    s.apply_pages(&PageOp::Delete { pages: vec![1] }).unwrap();
    assert_eq!(shown(&whole(&mut s)), ["i", "iii", "1", "2"]);
}

#[test]
fn a_moved_page_takes_its_label_along() {
    let mut s = session(&numbered(), None);
    // The page "1" goes to the front.
    s.apply_pages(&PageOp::Move {
        pages: vec![3],
        to: 0,
    })
    .unwrap();
    assert_eq!(shown(&whole(&mut s)), ["1", "i", "ii", "iii", "2"]);
}

#[test]
fn a_turn_alone_does_not_touch_the_catalog() {
    let base = numbered();
    let mut s = session(&base, None);
    s.apply_pages(&PageOp::Rotate {
        pages: vec![0],
        quarters: 1,
    })
    .unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let before = Document::load_mem(&base).unwrap();
    assert_eq!(doc.catalog().unwrap(), before.catalog().unwrap());
}

#[test]
fn a_file_without_labels_gets_none() {
    let base = saved(document(3, 0));
    let mut s = session(&base, None);
    s.apply_pages(&PageOp::Delete { pages: vec![0] }).unwrap();
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    assert!(!doc.catalog().unwrap().has(b"PageLabels"));
}

#[test]
fn a_tree_that_cannot_be_read_is_dropped() {
    let mut doc = document(3, 0);
    let mut catalog = doc.catalog().unwrap().clone();
    catalog.set("PageLabels", dictionary! { "Nums" => vec![0.into()] });
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.objects.insert(root, Object::Dictionary(catalog));
    let mut s = session(&saved(doc), None);
    s.apply_pages(&PageOp::Delete { pages: vec![0] }).unwrap();
    let out = Document::load_mem(&whole(&mut s)).unwrap();
    assert!(!out.catalog().unwrap().has(b"PageLabels"));
}

#[test]
fn extracted_pages_keep_their_labels() {
    let out = clean(&numbered(), None, Some(&[4, 1, 2])).unwrap().bytes;
    assert_eq!(shown(&out), ["2", "ii", "iii"]);
    // Without a selection nothing changes.
    let all = clean(&numbered(), None, None).unwrap().bytes;
    assert_eq!(shown(&all), ["i", "ii", "iii", "1", "2"]);
}
