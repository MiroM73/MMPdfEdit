//! Page labels travel with their pages (#71): the labels written by a session and by an extraction,
//! read back from the bytes.

use lopdf::{Document, Object, Permissions, dictionary};

use super::labels::{self, Range, Style};
use super::tests::{document, encrypted_with, saved, session, whole};
use super::*;

/// Five pages that are numbered i, ii, iii, 1, 2.
pub(crate) fn numbered() -> Vec<u8> {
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
    let tail = s.tail().unwrap().bytes;
    let tail = String::from_utf8_lossy(&tail);
    assert!(!tail.contains("PageLabels"), "{tail}");
    assert!(!tail.contains("/Catalog"), "{tail}");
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

/// An encrypted file of three pages whose catalog holds the strings `/Lang` and a label prefix.
fn encrypted_numbered(aes256: bool) -> Vec<u8> {
    encrypted_with(aes256, "heslo", Permissions::all(), |doc| {
        let tree = labels::write(&[Range {
            start: 0,
            style: Some(Style::Decimal),
            prefix: b"A-".to_vec(),
            first: 1,
        }]);
        let mut catalog = doc.catalog().unwrap().clone();
        catalog.set("PageLabels", tree);
        catalog.set("Lang", Object::string_literal("sk-SK"));
        let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        doc.objects.insert(root, Object::Dictionary(catalog));
    })
}

/// The catalog's strings after the password opened the file.
fn plain_strings(bytes: &[u8]) -> (Vec<u8>, Vec<Range>) {
    let doc =
        Document::load_mem_with_options(bytes, lopdf::LoadOptions::with_password("heslo")).unwrap();
    let lang = doc
        .catalog()
        .unwrap()
        .get(b"Lang")
        .unwrap()
        .as_str()
        .unwrap()
        .to_vec();
    (lang, labels::read(&doc).unwrap().unwrap())
}

#[test]
fn the_catalog_of_an_encrypted_file_is_written_encrypted_once() {
    for aes256 in [false, true] {
        let base = encrypted_numbered(aes256);
        let mut s = session(&base, Some("heslo"));
        s.apply_pages(&PageOp::Delete { pages: vec![0] }).unwrap();
        let (lang, ranges) = plain_strings(&whole(&mut s));
        assert_eq!(lang, b"sk-SK", "aes256 {aes256}");
        assert_eq!(ranges.len(), 1, "aes256 {aes256}");
        assert_eq!(ranges[0].prefix, b"A-", "aes256 {aes256}");
        assert_eq!(ranges[0].first, 2, "aes256 {aes256}");
        // The same for an extraction (a whole new file with the same passwords).
        let out = clean(&base, Some("heslo"), Some(&[1])).unwrap().bytes;
        let (lang, ranges) = plain_strings(&out);
        assert_eq!(lang, b"sk-SK", "aes256 {aes256}");
        assert_eq!(ranges[0].prefix, b"A-", "aes256 {aes256}");
        assert_eq!(ranges[0].first, 2, "aes256 {aes256}");
    }
}

/// #90: a replaced page keeps its label, also when it starts a range.
#[test]
fn a_replaced_page_keeps_its_label() {
    use crate::scan::{ColorMode, ScanImage, encode_page};
    let image = ScanImage {
        width: 4,
        height: 4,
        dpi_x: 150.0,
        dpi_y: 150.0,
        rgb: vec![255; 48],
    };
    let page = encode_page(&image, ColorMode::Grey, 80).unwrap();
    let mut s = session(&numbered(), None);
    // The page "1" (it starts the decimal range) and the page "ii".
    s.apply_pages(&PageOp::Replace {
        targets: vec![(3, 0), (1, 1)],
        set: Arc::new(ImportSet::from_scans(vec![page.clone(), page])),
    })
    .unwrap();
    assert_eq!(shown(&whole(&mut s)), ["i", "ii", "iii", "1", "2"]);
}

fn range(start: usize, style: Option<Style>, prefix: &str, first: i64) -> Range {
    Range {
        start,
        style,
        prefix: super::label_text_bytes(prefix),
        first,
    }
}

/// The labels of the saved bytes, written the way the program writes them.
fn named(bytes: &[u8]) -> Vec<String> {
    let doc = Document::load_mem(bytes).unwrap();
    let ranges = labels::read(&doc).unwrap().unwrap_or_default();
    (0..doc.get_pages().len())
        .map(|page| labels::format(&ranges, page))
        .collect()
}

/// A, B and then "Príloha 7" for a file of five pages.
fn appendix() -> Vec<Range> {
    vec![
        range(0, Some(Style::UpperLetters), "", 1),
        range(2, Some(Style::Decimal), "Príloha ", 7),
    ]
}

const APPENDIX: [&str; 5] = ["A", "B", "Príloha 7", "Príloha 8", "Príloha 9"];

/// #107: the labels are written although the order of the pages did not change.
#[test]
fn labels_that_were_set_are_saved_and_can_be_undone() {
    for base in [numbered(), saved(document(5, 0))] {
        let mut s = session(&base, None);
        let change = s.apply_pages(&PageOp::SetLabels(appendix())).unwrap();
        assert_eq!(s.label_ranges(), appendix());
        assert!(s.is_dirty());
        assert_eq!(named(&whole(&mut s)), APPENDIX);
        s.apply_pages(&PageOp::Set(change.before)).unwrap();
        assert!(!s.is_dirty());
        assert!(s.tail().unwrap().bytes.is_empty());
        s.apply_pages(&PageOp::Set(change.after)).unwrap();
        assert_eq!(named(&whole(&mut s)), APPENDIX);
    }
}

#[test]
fn labels_that_were_set_travel_with_their_pages() {
    let mut s = session(&saved(document(5, 0)), None);
    s.apply_pages(&PageOp::SetLabels(appendix())).unwrap();
    s.apply_pages(&PageOp::Delete { pages: vec![0] }).unwrap();
    s.apply_pages(&PageOp::Move {
        pages: vec![3],
        to: 0,
    })
    .unwrap();
    // A new page continues the one before it.
    s.apply_pages(&PageOp::Blank { at: 2 }).unwrap();
    assert_eq!(
        named(&whole(&mut s)),
        ["Príloha 9", "B", "C", "Príloha 7", "Príloha 8"]
    );
}

/// Labels set on a replacement page stay when it is replaced again.
#[test]
fn labels_that_were_set_stay_with_a_replaced_page() {
    use crate::scan::{ColorMode, ScanImage, encode_page};
    let image = ScanImage {
        width: 4,
        height: 4,
        dpi_x: 150.0,
        dpi_y: 150.0,
        rgb: vec![255; 48],
    };
    let page = encode_page(&image, ColorMode::Grey, 80).unwrap();
    let set = Arc::new(ImportSet::from_scans(vec![page]));
    let replace = |s: &mut EditSession| {
        let slot = s.page_state().order[2];
        s.apply_pages(&PageOp::Replace {
            targets: vec![(slot, 0)],
            set: set.clone(),
        })
        .unwrap();
    };
    let mut s = session(&numbered(), None);
    replace(&mut s);
    s.apply_pages(&PageOp::SetLabels(appendix())).unwrap();
    replace(&mut s);
    assert_eq!(named(&whole(&mut s)), APPENDIX);
}

#[test]
fn plain_numbers_take_the_labels_away() {
    let mut s = session(&numbered(), None);
    s.apply_pages(&PageOp::SetLabels(vec![range(
        0,
        Some(Style::Decimal),
        "",
        1,
    )]))
    .unwrap();
    assert!(s.label_ranges().is_empty());
    let out = Document::load_mem(&whole(&mut s)).unwrap();
    assert!(!out.catalog().unwrap().has(b"PageLabels"));
    // Pages that move afterwards get no labels either.
    s.apply_pages(&PageOp::Delete { pages: vec![0] }).unwrap();
    let out = Document::load_mem(&whole(&mut s)).unwrap();
    assert!(!out.catalog().unwrap().has(b"PageLabels"));
}

#[test]
fn labels_that_make_no_sense_are_refused() {
    let mut s = session(&numbered(), None);
    for ranges in [
        vec![range(1, None, "x", 1)],
        vec![range(0, None, "x", 1), range(5, None, "y", 1)],
    ] {
        assert_eq!(
            s.apply_pages(&PageOp::SetLabels(ranges)),
            Err(EditError::NoSuchTarget)
        );
    }
    assert!(!s.is_dirty());
}

#[test]
fn a_cleaned_copy_keeps_the_labels_that_were_set() {
    let mut s = session(&numbered(), None);
    s.apply_pages(&PageOp::SetLabels(appendix())).unwrap();
    let out = clean(&whole(&mut s), None, Some(&[4, 0])).unwrap().bytes;
    assert_eq!(named(&out), ["Príloha 9", "A"]);
}
