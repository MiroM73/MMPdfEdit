//! Duplicate Pages and Replace Pages keeping the comments (#103): pages are taken from the
//! document as the session has it (`Source` on base + tail) and go back as page operations.

use lopdf::{Document, Object, Permissions};

use super::insert_tests::{set_of, source, text_of};
use super::tests::{document, encrypted, note, saved, session, whole};
use super::*;

/// The `/Contents` of the comments on each page of the document.
fn comments_by_page(bytes: &[u8], password: Option<&str>) -> Vec<Vec<String>> {
    let mut s = session(bytes, password);
    let pages = s.page_count();
    let mut out = vec![Vec::new(); pages];
    for listed in s.annotations() {
        out[listed.annot.page()].push(listed.annot.comment().to_owned());
    }
    // Nothing was changed by looking.
    assert!(s.tail().unwrap().bytes.is_empty());
    out
}

fn texts(bytes: &[u8], pages: usize) -> Vec<String> {
    (0..pages)
        .filter_map(|page| text_of(bytes, None, page))
        .map(|text| text.trim().to_owned())
        .collect()
}

fn duplicate(
    s: &mut EditSession,
    password: Option<&str>,
    pages: &[usize],
    at: usize,
) -> PageChange {
    let bytes = whole(s);
    let set = Source::open(&bytes, password).unwrap().take(pages).unwrap();
    s.apply_pages(&PageOp::Insert {
        set: Arc::new(set),
        at,
    })
    .unwrap()
}

#[test]
fn a_duplicate_is_the_page_as_it_is_now_with_its_comments() {
    let base = saved(source(true));
    let mut s = session(&base, None);
    // A comment of this session and a turn: neither is in the base.
    s.apply(None, Some(note(1, "typed here"))).unwrap();
    s.apply_pages(&PageOp::Rotate {
        pages: vec![1],
        quarters: 1,
    })
    .unwrap();
    let size = s.view_size(1).unwrap();
    let change = duplicate(&mut s, None, &[1], 2);
    assert_eq!(s.page_count(), 4);
    assert_eq!(s.view_size(2), Some(size), "the copy is turned like it");
    let bytes = whole(&mut s);
    let found = texts(&bytes, 4);
    assert!(
        found.is_empty() || found == ["UNIQUE-1", "UNIQUE-2", "UNIQUE-2", "UNIQUE-3"],
        "{found:?}"
    );
    let comments = comments_by_page(&bytes, None);
    for page in [1, 2] {
        assert!(comments[page].contains(&"a comment".to_owned()), "{page}");
        assert!(comments[page].contains(&"typed here".to_owned()), "{page}");
    }
    // The comment of the copy is one of its own: changing it leaves the original.
    let copy = s
        .annotations()
        .into_iter()
        .find(|l| l.annot.page() == 2 && l.annot.comment() == "a comment")
        .unwrap();
    s.apply(Some(copy.key), None).unwrap();
    let comments = comments_by_page(&whole(&mut s), None);
    assert!(comments[1].contains(&"a comment".to_owned()));
    assert!(!comments[2].contains(&"a comment".to_owned()));
    // One step takes the pages back.
    s.apply_pages(&PageOp::Set(change.before)).unwrap();
    assert_eq!(s.page_count(), 3);
}

/// XFDF tells comments apart by `/NM`: a copy must not share it, and its reply stays its own.
#[test]
fn the_comments_of_a_copy_have_names_of_their_own() {
    let base = saved(source(false));
    let mut s = session(&base, None);
    let first = s.apply(None, Some(note(0, "first"))).unwrap();
    assert!(first.after.is_some());
    let bytes = whole(&mut s);
    let mut set = Source::open(&bytes, None).unwrap().take(&[0]).unwrap();
    set.rename_annotations("copy");
    s.apply_pages(&PageOp::Insert {
        set: Arc::new(set),
        at: 1,
    })
    .unwrap();
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    let names: Vec<String> = crate::pdf::xfdf::collect(&doc)
        .into_iter()
        .map(|item| item.name)
        .collect();
    assert_eq!(names.len(), 3, "{names:?}"); // the text box, its copy and the square of page 2
    let unique: std::collections::HashSet<&String> = names.iter().collect();
    assert_eq!(unique.len(), names.len(), "{names:?}");
    assert!(names.iter().any(|n| n == "copy-1"), "{names:?}");
}

#[test]
fn several_pages_are_duplicated_as_one_block() {
    let base = saved(source(false));
    let mut s = session(&base, None);
    duplicate(&mut s, None, &[0, 2], 3);
    let bytes = whole(&mut s);
    let found = texts(&bytes, 5);
    assert!(
        found.is_empty() || found == ["UNIQUE-1", "UNIQUE-2", "UNIQUE-3", "UNIQUE-1", "UNIQUE-3"],
        "{found:?}"
    );
    assert_eq!(Document::load_mem(&bytes).unwrap().get_pages().len(), 5);
}

#[test]
fn a_page_of_an_encrypted_file_is_duplicated() {
    let base = encrypted(true, "", Permissions::all());
    let mut s = session(&base, None);
    let pages = s.page_count();
    duplicate(&mut s, None, &[0], 1);
    let bytes = whole(&mut s);
    assert_eq!(session(&bytes, None).page_count(), pages + 1);
}

#[test]
fn a_replacement_can_keep_the_comments_of_the_old_page() {
    let base = saved(source(true));
    let other = saved(document(1, 0));
    let mut s = session(&base, None);
    s.apply(None, Some(note(1, "typed here"))).unwrap();
    let mut set = (*set_of(&other, &[0])).clone();
    let current = whole(&mut s);
    set.adopt_annotations(&Source::open(&current, None).unwrap(), &[Some(1)]);
    let change = s
        .apply_pages(&PageOp::Replace {
            targets: vec![(1, 0)],
            set: Arc::new(set),
        })
        .unwrap();
    assert_eq!(s.page_count(), 3);
    let bytes = whole(&mut s);
    let found = texts(&bytes, 3);
    assert!(
        found.get(1).is_none_or(|t| !t.contains("UNIQUE-2")),
        "{found:?}"
    );
    let comments = comments_by_page(&bytes, None);
    assert!(comments[1].contains(&"a comment".to_owned()));
    assert!(comments[1].contains(&"typed here".to_owned()));
    // The link of the old page is not a comment and stays behind.
    let doc = Document::load_mem(&bytes).unwrap();
    let new_page = *doc.get_pages().values().nth(1).unwrap();
    let annots = doc
        .get_dictionary(new_page)
        .unwrap()
        .get(b"Annots")
        .unwrap();
    let kinds: Vec<_> = annots
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| {
            let Object::Reference(id) = a else {
                return None;
            };
            let dict = doc.get_dictionary(*id).ok()?;
            dict.get(b"Subtype").ok()?.as_name().ok()
        })
        .collect();
    assert!(!kinds.contains(&&b"Link"[..]), "{kinds:?}");
    s.apply_pages(&PageOp::Set(change.before)).unwrap();
    let comments = comments_by_page(&whole(&mut s), None);
    assert!(comments[1].contains(&"a comment".to_owned()));
}
