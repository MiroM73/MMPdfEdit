//! Duplicate Pages inside the edit session (#143): a copy shares the content of its page and has
//! comments of its own; one undo step; what the saved file looks like to lopdf and PDFium.

use std::sync::Arc;

use lopdf::{Dictionary, Document, Object, ObjectId, Permissions, Stream, dictionary};

use super::insert_tests::{holds, set_of, source, text_of};
use super::tests::{by_hand, document, encrypted_with, look, rect, saved, session, whole};
use super::*;
use crate::pdf::annot::StickyNote;
use crate::pdf::marks::{Mark, MarkKind, MarkLook, Place};

/// Duplicates the pages (view indexes) as a block before page `at`.
pub(super) fn dup(s: &mut EditSession, pages: &[usize], at: usize) -> PageChange {
    let pages = pages.iter().map(|&p| s.slot_at(p).unwrap()).collect();
    s.apply_pages(&PageOp::Duplicate {
        pages,
        at,
        prefix: "dup".into(),
    })
    .expect("the pages are duplicated")
}

/// `pages` pages of 300 x 200 that each hold a picture of 500 KB (noise) of their own and a
/// resource dictionary that is an object: what a scanner makes.
pub(super) fn scanned(pages: usize) -> Vec<u8> {
    let mut doc = document(pages, 0);
    let mut seed = 1u32;
    let ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    for id in ids {
        let data: Vec<u8> = (0..500_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (seed >> 16) as u8
            })
            .collect();
        let image = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 500, "Height" => 1000,
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
            },
            data,
        ));
        let resources = doc.add_object(dictionary! { "XObject" => dictionary! { "Im0" => image } });
        let content = doc.add_object(Stream::new(
            Dictionary::new(),
            b"q 300 0 0 200 0 0 cm /Im0 Do Q".to_vec(),
        ));
        let page = doc.get_dictionary_mut(id).unwrap();
        page.set("Resources", resources);
        page.set("Contents", content);
    }
    saved(doc)
}

pub(super) fn sticky(page: usize, comment: &str, parent: Option<AnnotKey>) -> Annot {
    Annot::Note(StickyNote {
        page,
        rect: rect(30.0, 40.0, 50.0, 58.0),
        color: [255, 220, 0],
        comment: comment.into(),
        state: String::new(),
        parent,
    })
}

/// The comments of the document, by page (the links are not comments).
fn comments(bytes: &[u8], password: Option<&str>) -> Vec<Vec<String>> {
    let s = session(bytes, password);
    let mut out = vec![Vec::new(); s.page_count()];
    for listed in s.annotations() {
        if !matches!(listed.annot, Annot::Link(_)) {
            out[listed.annot.page()].push(listed.annot.comment().to_owned());
        }
    }
    out
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

/// The page dictionaries of a saved file, in the order of its pages.
fn pages_of(doc: &Document) -> Vec<Dictionary> {
    doc.get_pages()
        .into_values()
        .map(|id| doc.get_dictionary(id).unwrap().clone())
        .collect()
}

#[test]
fn a_copy_of_a_scanned_page_costs_a_few_kilobytes() {
    let base = scanned(2);
    assert!(base.len() > 1_000_000);
    let mut s = session(&base, None);
    let change = dup(&mut s, &[0], 1);
    assert_eq!(s.page_count(), 3);
    let tail = s.tail().unwrap().bytes;
    assert!(!tail.is_empty() && tail.len() < 5_000, "{}", tail.len());

    // The file a reader gets: the copy has the content and the resources of its page.
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let pages = pages_of(&doc);
    assert_eq!(pages.len(), 3);
    for key in [&b"Contents"[..], b"Resources"] {
        assert_eq!(pages[0].get(key).unwrap(), pages[1].get(key).unwrap());
        assert_ne!(pages[1].get(key).unwrap(), pages[2].get(key).unwrap());
    }
    assert!(pages[1].has(b"MediaBox") && pages[1].has(b"CropBox"));
    if let (Some(a), Some(b)) = (look(&bytes, None, 0), look(&bytes, None, 1)) {
        assert_eq!(a.pages, 3);
        assert_eq!(a.bare, b.bare, "the copy looks like its page");
    }
    // One step takes it back, and nothing of it is left in the update.
    s.apply_pages(&PageOp::Set(change.before)).unwrap();
    assert!(s.tail().unwrap().bytes.is_empty());
}

fn notes_file() -> Vec<u8> {
    let objects = [
        "<</Type/Annot/Subtype/Text/Rect[10 10 30 30]/Contents(first)/NM(one)>>",
        "<</Type/Annot/Subtype/Text/Rect[40 10 60 30]/Contents(second)/NM(two)>>",
        "<</Type/Annot/Subtype/Text/Rect[70 10 90 30]/Contents(third)/NM(three)>>",
        "<</Type/Annot/Subtype/Link/Rect[0 0 20 20]>>",
    ];
    by_hand("/Annots[4 0 R 5 0 R 6 0 R 7 0 R]", &objects, 0)
}

#[test]
fn a_copy_has_the_comments_the_page_shows_now_and_they_are_its_own() {
    let base = notes_file();
    let mut s = session(&base, None);
    let listed = s.annotations();
    let find = |s: &EditSession, text: &str, page: usize| {
        s.annotations()
            .into_iter()
            .find(|l| l.annot.page() == page && l.annot.comment() == text)
    };
    // A comment of the file that was edited, one that was deleted, one made here.
    let mut edited = listed[0].annot.clone();
    edited.set_comment("first edited".into());
    s.apply(Some(listed[0].key), Some(edited)).unwrap();
    s.apply(Some(listed[1].key), None).unwrap();
    s.apply(None, Some(sticky(0, "mine", None))).unwrap();

    dup(&mut s, &[0], 1);
    let bytes = whole(&mut s);
    let now = strings(&["first edited", "third", "mine"]);
    let all = comments(&bytes, None);
    assert_eq!((all[0].clone(), all[1].clone()), (now.clone(), now.clone()));
    // The link is not carried.
    let links = |s: &EditSession, page: usize| {
        let all = s.annotations();
        all.iter()
            .filter(|l| l.annot.page() == page && matches!(l.annot, Annot::Link(_)))
            .count()
    };
    assert_eq!((links(&s, 0), links(&s, 1)), (1, 0));
    let doc = Document::load_mem(&bytes).unwrap();
    let names: Vec<String> = crate::pdf::xfdf::collect(&doc)
        .into_iter()
        .map(|item| item.name)
        .collect();
    let unique: std::collections::HashSet<&String> = names.iter().collect();
    assert_eq!((names.len(), unique.len()), (6, 6), "{names:?}");
    if let (Some(a), Some(b)) = (look(&bytes, None, 0), look(&bytes, None, 1)) {
        assert_eq!((a.annots, b.annots), (4, 3));
    }

    // Each comment is its own: change one of the copy, delete one of the page.
    let copy = find(&s, "third", 1).unwrap();
    let mut changed = copy.annot.clone();
    changed.set_comment("third of the copy".into());
    s.apply(Some(copy.key), Some(changed)).unwrap();
    let page = find(&s, "first edited", 0).unwrap();
    s.apply(Some(page.key), None).unwrap();
    let all = comments(&whole(&mut s), None);
    assert_eq!(all[0], strings(&["third", "mine"]));
    assert_eq!(
        all[1],
        strings(&["first edited", "third of the copy", "mine"])
    );
    // And the other way round: a comment of the copy deleted, a new one on the copy.
    let mine = find(&s, "mine", 1).unwrap();
    s.apply(Some(mine.key), None).unwrap();
    s.apply(None, Some(sticky(1, "only here", None))).unwrap();
    let all = comments(&whole(&mut s), None);
    assert_eq!(all[0], strings(&["third", "mine"]));
    assert_eq!(
        all[1],
        strings(&["first edited", "third of the copy", "only here"])
    );
}

#[test]
fn the_replies_of_a_copy_answer_the_copy() {
    let objects = [
        "<</Type/Annot/Subtype/Text/Rect[10 10 30 30]/Contents(Question)/NM(q)/Popup 5 0 R>>",
        "<</Type/Annot/Subtype/Popup/Rect[30 10 90 40]/Parent 4 0 R>>",
        "<</Type/Annot/Subtype/Text/Rect[10 10 30 30]/Contents(Answer)/NM(a)/IRT 4 0 R/Popup 7 0 R>>",
        "<</Type/Annot/Subtype/Popup/Rect[30 10 90 40]/Parent 6 0 R>>",
    ];
    let base = by_hand("/Annots[4 0 R 5 0 R 6 0 R 7 0 R]", &objects, 0);
    let mut s = session(&base, None);
    // A thread made here as well.
    let head = s.apply(None, Some(sticky(0, "new head", None))).unwrap();
    s.apply(None, Some(sticky(0, "new reply", Some(head.key))))
        .unwrap();
    dup(&mut s, &[0], 1);

    let listed = s.annotations();
    let on = |page: usize| -> Vec<&Listed> {
        listed.iter().filter(|l| l.annot.page() == page).collect()
    };
    for page in [0, 1] {
        let notes = on(page);
        assert_eq!(notes.len(), 4);
        let parent_of = |text: &str| {
            let note = notes.iter().find(|l| l.annot.comment() == text).unwrap();
            let parent = note.meta.parent?;
            Some(notes.iter().find(|l| l.key == parent)?.annot.comment())
        };
        assert_eq!(parent_of("Answer"), Some("Question"), "page {page}");
        assert_eq!(parent_of("new reply"), Some("new head"), "page {page}");
        assert_eq!(parent_of("Question"), None);
    }
    assert!(on(0).iter().all(|a| on(1).iter().all(|b| a.key != b.key)));

    // In the file the reply of the copy names the question of the copy.
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    for page in 0..2 {
        let id = doc.get_pages().into_values().nth(page).unwrap();
        let list = doc.get_dictionary(id).unwrap().get(b"Annots").unwrap();
        let mut by_text = std::collections::HashMap::new();
        for annot in list.as_array().unwrap() {
            let id = annot.as_reference().unwrap();
            let dict = doc.get_dictionary(id).unwrap();
            // The popups of the page stay with it, the copy has none.
            if dict.get(b"Subtype").unwrap().as_name().unwrap() == b"Popup" {
                assert_eq!(page, 0, "popups are not carried");
                continue;
            }
            let text = dict.get(b"Contents").unwrap().as_str().unwrap().to_vec();
            by_text.insert(text, (id, dict.clone()));
        }
        assert_eq!(by_text.len(), 4, "page {page}");
        let reply = &by_text[&b"Answer"[..]].1;
        assert_eq!(
            reply.get(b"IRT").unwrap().as_reference().unwrap(),
            by_text[&b"Question"[..]].0
        );
    }
    // Changing the question of the copy leaves the page, and the thread stays whole.
    let copy_question = listed
        .iter()
        .find(|l| l.annot.page() == 1 && l.annot.comment() == "Question")
        .unwrap();
    let mut changed = copy_question.annot.clone();
    changed.set_comment("Question, asked again".into());
    s.apply(Some(copy_question.key), Some(changed)).unwrap();
    let again = session(&whole(&mut s), None);
    let notes = again.annotations();
    let text_of_parent = |page: usize, reply: &str| -> Option<String> {
        let note = notes
            .iter()
            .find(|l| l.annot.page() == page && l.annot.comment() == reply)?;
        let parent = notes.iter().find(|l| Some(l.key) == note.meta.parent)?;
        Some(parent.annot.comment().to_owned())
    };
    assert_eq!(text_of_parent(0, "Answer").as_deref(), Some("Question"));
    assert_eq!(
        text_of_parent(1, "Answer").as_deref(),
        Some("Question, asked again")
    );
}

#[test]
fn undo_and_redo_are_one_step_and_redo_is_byte_for_byte_the_same() {
    let base = notes_file();
    let mut s = session(&base, None);
    s.apply(None, Some(sticky(0, "mine", None))).unwrap();
    let before = whole(&mut s);
    let change = dup(&mut s, &[0], 1);
    let done = whole(&mut s);
    assert!(done.len() > before.len());
    s.apply_pages(&PageOp::Set(change.before.clone())).unwrap();
    // The copy and its comments are gone from the update, nothing of them is left.
    let undone = whole(&mut s);
    assert!(!holds(&undone, "dup-"), "no name of a copy is left");
    // (The numbers of the copy are not taken again, so the update differs in its table only.)
    let objects = |bytes: &[u8]| Document::load_mem(bytes).unwrap().objects.len();
    assert_eq!(objects(&undone), objects(&before));
    assert_eq!(comments(&undone, None)[0], comments(&before, None)[0]);
    assert_eq!(
        s.annotations()
            .iter()
            .filter(|l| l.annot.page() == 1)
            .count(),
        0
    );
    s.apply_pages(&PageOp::Set(change.after.clone())).unwrap();
    assert_eq!(whole(&mut s), done);
    // And once more, with the copy edited in between.
    let copy = s
        .annotations()
        .into_iter()
        .find(|l| l.annot.page() == 1 && l.annot.comment() == "mine")
        .unwrap();
    s.apply(Some(copy.key), None).unwrap();
    s.apply_pages(&PageOp::Set(change.before)).unwrap();
    assert_eq!(comments(&whole(&mut s), None)[0].len(), 4);
}

#[test]
fn a_copy_of_a_copy_and_pages_picked_in_any_order() {
    let base = saved(source(false));
    let mut s = session(&base, None);
    // Picked 2, 0, 0: shown 0, 2; before page 1.
    let slots: Vec<PageId> = [2, 0, 0].iter().map(|&p| s.slot_at(p).unwrap()).collect();
    s.apply_pages(&PageOp::Duplicate {
        pages: slots,
        at: 1,
        prefix: "p".into(),
    })
    .unwrap();
    assert_eq!(s.page_count(), 5);
    let bytes = whole(&mut s);
    for (page, text) in ["UNIQUE-1", "UNIQUE-1", "UNIQUE-3", "UNIQUE-2", "UNIQUE-3"]
        .iter()
        .enumerate()
    {
        if let Some(found) = text_of(&bytes, None, page) {
            assert!(found.contains(text), "{page}: {found:?}");
        }
    }
    // A copy of a copy, at the end.
    dup(&mut s, &[1], 5);
    let bytes = whole(&mut s);
    assert_eq!(session(&bytes, None).page_count(), 6);
    if let Some(found) = text_of(&bytes, None, 5) {
        assert!(found.contains("UNIQUE-1"), "{found:?}");
    }
    let doc = Document::load_mem(&bytes).unwrap();
    let pages = pages_of(&doc);
    assert_eq!(
        pages[0].get(b"Contents").unwrap(),
        pages[5].get(b"Contents").unwrap()
    );
    // Pages that are gone are skipped; none left is refused.
    let gone = s.slot_at(2).unwrap();
    s.apply_pages(&PageOp::Delete { pages: vec![2] }).unwrap();
    let before = s.page_count();
    let pages = vec![gone, s.slot_at(0).unwrap()];
    s.apply_pages(&PageOp::Duplicate {
        pages,
        at: 0,
        prefix: "q".into(),
    })
    .unwrap();
    assert_eq!(s.page_count(), before + 1);
    let none = s.apply_pages(&PageOp::Duplicate {
        pages: vec![gone],
        at: 0,
        prefix: "r".into(),
    });
    assert_eq!(none, Err(EditError::NoSuchTarget));
    let too_far = s.apply_pages(&PageOp::Duplicate {
        pages: vec![s.slot_at(0).unwrap()],
        at: 99,
        prefix: "r".into(),
    });
    assert_eq!(too_far, Err(EditError::NoSuchTarget));
}

#[test]
fn a_page_inserted_from_another_file_is_copied_and_the_original_deleted() {
    let base = saved(document(2, 0));
    let other = saved(source(true));
    let mut s = session(&base, None);
    // Page 2 of the other file: a text, a comment and a link.
    s.apply_pages(&PageOp::Insert {
        set: set_of(&other, &[1]),
        at: 1,
    })
    .unwrap();
    dup(&mut s, &[1], 2);
    s.apply_pages(&PageOp::Delete { pages: vec![1] }).unwrap();
    assert_eq!(s.page_count(), 3);
    let bytes = whole(&mut s);
    assert!(
        holds(&bytes, "UNIQUE-2"),
        "the content of the copy is written"
    );
    if let Some(found) = text_of(&bytes, None, 1) {
        assert!(found.contains("UNIQUE-2"), "{found:?}");
    }
    assert_eq!(comments(&bytes, None)[1], strings(&["a comment"]));
    let doc = Document::load_mem(&bytes).unwrap();
    assert_eq!(doc.get_pages().len(), 3);
    // The original is back with undo, and both are shown.
    let again = {
        let mut t = session(&base, None);
        t.apply_pages(&PageOp::Insert {
            set: set_of(&other, &[1]),
            at: 1,
        })
        .unwrap();
        dup(&mut t, &[1], 2);
        whole(&mut t)
    };
    assert_eq!(
        comments(&again, None)[1..3],
        [strings(&["a comment"]), strings(&["a comment"])]
    );
}

#[test]
fn a_blank_page_is_copied() {
    let base = saved(document(2, 0));
    let mut s = session(&base, None);
    s.apply_pages(&PageOp::Blank { at: 1 }).unwrap();
    dup(&mut s, &[1], 2);
    assert_eq!(s.view_size(1), s.view_size(2));
    let bytes = whole(&mut s);
    assert_eq!(session(&bytes, None).page_count(), 4);
    if let (Some(a), Some(b)) = (look(&bytes, None, 1), look(&bytes, None, 2)) {
        assert_eq!(a.size, b.size);
        assert_eq!(a.bare, b.bare);
    }
}

fn watermark(text: &str) -> Mark {
    Mark {
        look: Arc::new(MarkLook {
            kind: MarkKind::Watermark,
            font: super::tests::font(),
            size: 40,
            color: [0, 0, 0],
            opacity: 100,
            margin: [0, 0],
            angle: 0,
            behind: false,
            image: None,
        }),
        texts: vec![(Place::Middle, text.to_owned())],
    }
}

#[test]
fn a_turned_cropped_and_marked_page_is_copied_as_it_looks() {
    let base = saved(document(2, 0));
    let mut s = session(&base, None);
    s.apply_pages(&PageOp::Rotate {
        pages: vec![0],
        quarters: 1,
    })
    .unwrap();
    s.apply_pages(&PageOp::SetBox(vec![(
        s.slot_at(0).unwrap(),
        Some(rect(20.0, 10.0, 150.0, 120.0)),
    )]))
    .unwrap();
    s.apply_pages(&PageOp::Mark {
        marks: vec![(s.slot_at(0).unwrap(), watermark("COPYMARK"))],
        replace: false,
    })
    .unwrap();
    dup(&mut s, &[0], 1);
    let state = s.page_state().clone();
    let (a, b) = (state.order[0], state.order[1]);
    assert_eq!(state.turn_of(a), state.turn_of(b));
    assert_eq!(state.crop.get(&a), state.crop.get(&b));
    assert_eq!(state.marks.get(&a), state.marks.get(&b));
    assert_eq!(s.view_size(0), s.view_size(1));
    let bytes = whole(&mut s);
    for page in [0, 1] {
        if let Some(found) = text_of(&bytes, None, page) {
            assert!(found.contains("COPYMARK"), "{page}: {found:?}");
        }
    }
    if let (Some(x), Some(y)) = (look(&bytes, None, 0), look(&bytes, None, 1)) {
        assert_eq!(x.size, y.size);
        assert_eq!(x.drawn, y.drawn, "the copy looks like its page");
    }
    // Taking the mark off the copy leaves the page marked.
    s.apply_pages(&PageOp::Unmark {
        pages: vec![b],
        kinds: MarkKind::Watermark.bit(),
    })
    .unwrap();
    let bytes = whole(&mut s);
    if let (Some(x), Some(y)) = (text_of(&bytes, None, 0), text_of(&bytes, None, 1)) {
        assert!(
            x.contains("COPYMARK") && !y.contains("COPYMARK"),
            "{x:?} {y:?}"
        );
    }
}

#[test]
fn the_marks_a_file_has_come_off_a_copy_alone() {
    let mut first = session(&saved(document(2, 0)), None);
    first
        .apply_pages(&PageOp::Mark {
            marks: vec![(0, watermark("FILEMARK"))],
            replace: false,
        })
        .unwrap();
    let marked = whole(&mut first);
    // A session on the marked file: the marks are the file's.
    let mut s = session(&marked, None);
    dup(&mut s, &[0], 1);
    s.apply_pages(&PageOp::Unmark {
        pages: vec![s.slot_at(1).unwrap()],
        kinds: MarkKind::Watermark.bit(),
    })
    .unwrap();
    let bytes = whole(&mut s);
    assert_eq!(session(&bytes, None).page_count(), 3);
    if let (Some(x), Some(y)) = (text_of(&bytes, None, 0), text_of(&bytes, None, 1)) {
        assert!(x.contains("FILEMARK"), "{x:?}");
        assert!(!y.contains("FILEMARK"), "{y:?}");
    }
    // Marked again on the copy, the other page is still as the file has it.
    s.apply_pages(&PageOp::Mark {
        marks: vec![(s.slot_at(1).unwrap(), watermark("NEWMARK"))],
        replace: true,
    })
    .unwrap();
    let bytes = whole(&mut s);
    if let (Some(x), Some(y)) = (text_of(&bytes, None, 0), text_of(&bytes, None, 1)) {
        assert!(x.contains("FILEMARK") && !x.contains("NEWMARK"), "{x:?}");
        assert!(y.contains("NEWMARK") && !y.contains("FILEMARK"), "{y:?}");
    }
}

#[test]
fn what_the_page_tree_gives_a_page_goes_with_its_copy() {
    // Resources and media box sit on the node above the pages.
    let base = saved(source(true));
    let mut s = session(&base, None);
    dup(&mut s, &[0], 1);
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let pages = pages_of(&doc);
    assert!(pages[1].has(b"Resources") && pages[1].has(b"MediaBox"));
    assert!(!pages[1].has(b"StructParents"));
    if let (Some(a), Some(b)) = (look(&bytes, None, 0), look(&bytes, None, 1)) {
        assert_eq!(a.size, b.size);
        assert_eq!(a.bare, b.bare);
    }
    if let Some(found) = text_of(&bytes, None, 1) {
        assert!(found.contains("UNIQUE-1"), "{found:?}");
    }
}

#[test]
fn a_copy_in_an_encrypted_file_stays_encrypted_with_its_comments() {
    let base = encrypted_with(true, "open", Permissions::all(), |doc| {
        let page = doc.get_pages().into_values().next().unwrap();
        let note = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Text",
            "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()],
            "Contents" => Object::string_literal("PLAIN-COMMENT"),
            "NM" => Object::string_literal("secret-name"),
        });
        doc.get_dictionary_mut(page)
            .unwrap()
            .set("Annots", vec![Object::Reference(note)]);
    });
    let mut s = session(&base, Some("open"));
    dup(&mut s, &[0], 1);
    let bytes = whole(&mut s);
    assert!(
        !holds(&bytes[base.len()..], "PLAIN-COMMENT"),
        "the update is encrypted"
    );
    assert!(!holds(&bytes[base.len()..], "secret-name"));
    let all = comments(&bytes, Some("open"));
    assert_eq!(all[0], strings(&["PLAIN-COMMENT"]));
    assert_eq!(all[1], strings(&["PLAIN-COMMENT"]));
    assert_eq!(all.len(), 3);
}
