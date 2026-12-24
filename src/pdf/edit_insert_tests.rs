//! Inserting pages from another file and blank pages (#16).

use lopdf::{Dictionary, Document, Object, Permissions, Stream, dictionary};

use super::tests;
use super::tests::{document, look, modern, note, saved, session, whole};
use super::*;
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};

/// Three pages, each with a text of its own (`UNIQUE-1` ...), below a node that holds the
/// resources and the box; page 2 has a square (a comment) and a link.
pub(super) fn source(compressed: bool) -> Document {
    let mut doc = Document::with_version("1.7");
    let root = doc.new_object_id();
    let node = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let mut kids = Vec::new();
    for n in 1..=3 {
        let text = format!("BT /F1 24 Tf 20 100 Td (UNIQUE-{n}) Tj ET");
        let mut stream = Stream::new(Dictionary::new(), text.into_bytes());
        if compressed {
            stream.compress().unwrap();
        }
        let content = doc.add_object(stream);
        let mut page = dictionary! {
            "Type" => "Page",
            "Parent" => node,
            "Contents" => content,
        };
        if n == 2 {
            let square = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Square",
                "Rect" => vec![10.into(), 10.into(), 60.into(), 40.into()],
                "Contents" => Object::string_literal("a comment"),
            });
            let link = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Link",
                "Rect" => vec![0.into(), 0.into(), 20.into(), 20.into()],
            });
            page.set(
                "Annots",
                vec![Object::Reference(square), Object::Reference(link)],
            );
        }
        kids.push(Object::Reference(doc.add_object(page)));
    }
    doc.objects.insert(
        node,
        dictionary! {
            "Type" => "Pages", "Parent" => root, "Count" => 3, "Kids" => kids,
            "MediaBox" => vec![0.into(), 0.into(), 400.into(), 300.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        }
        .into(),
    );
    doc.objects.insert(
        root,
        dictionary! { "Type" => "Pages", "Count" => 3, "Kids" => vec![Object::Reference(node)] }
            .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    doc.trailer.set("Root", catalog);
    doc
}

pub(super) fn set_of(bytes: &[u8], pages: &[usize]) -> Arc<ImportSet> {
    Arc::new(ImportSet::from_file(bytes, None, pages).expect("the source is read"))
}

fn insert(set: &Arc<ImportSet>, at: usize) -> PageOp {
    PageOp::Insert {
        set: set.clone(),
        at,
    }
}

/// Whether `needle` is in the file as a reader could take it out: written as it is, as UTF-16, or
/// as hexadecimal digits of either, in the file or in any stream after it is decompressed.
pub(super) fn holds(bytes: &[u8], needle: &str) -> bool {
    let utf16: Vec<u8> = needle.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let hex = |data: &[u8]| -> Vec<u8> {
        data.iter()
            .flat_map(|b| format!("{b:02X}").into_bytes())
            .collect()
    };
    let forms = [
        needle.as_bytes().to_vec(),
        utf16.clone(),
        hex(needle.as_bytes()),
        hex(&utf16),
    ];
    let find = |hay: &[u8]| {
        let upper = hay.to_ascii_uppercase();
        forms.iter().any(|form| {
            hay.windows(form.len()).any(|w| w == &form[..])
                || upper.windows(form.len()).any(|w| w == &form[..])
        })
    };
    if find(bytes) {
        return true;
    }
    let Ok(doc) = Document::load_mem(bytes) else {
        return false;
    };
    doc.objects.values().any(|o| match o {
        Object::Stream(s) => s
            .decompressed_content()
            .map_or_else(|_| find(&s.content), |c| find(&c)),
        _ => false,
    })
}

/// The text PDFium finds on a page.
pub(super) fn text_of(bytes: &[u8], password: Option<&str>, page: usize) -> Option<String> {
    let _engine = lock_engine();
    PdfiumBackend::load().ok()?;
    let pdfium = crate::pdf::pdfium::shared();
    let doc = pdfium.load_pdf_from_byte_slice(bytes, password).ok()?;
    let page = doc.pages().get(page as i32).ok()?;
    Some(page.text().ok()?.all())
}

pub(super) fn page_ids(bytes: &[u8]) -> Vec<ObjectId> {
    Document::load_mem(bytes)
        .expect("lopdf reads base + tail")
        .get_pages()
        .into_values()
        .collect()
}

#[test]
fn a_blank_page_is_as_large_as_its_neighbour_and_comes_back_with_redo() {
    let base = saved(document(3, 0));
    let mut s = session(&base, None);
    let before = s.page_state().clone();
    let change = s.apply_pages(&PageOp::Blank { at: 1 }).unwrap();
    assert_eq!(s.page_count(), 4);
    assert_eq!(s.view_size(1), s.view_size(0));
    let first = whole(&mut s);
    let ids = page_ids(&first);
    assert_eq!(ids.len(), 4);
    let doc = Document::load_mem(&first).unwrap();
    let blank = doc.get_dictionary(ids[1]).unwrap();
    assert!(blank.get(b"Contents").is_err());
    assert_eq!(blank.get(b"Rotate").unwrap().as_i64().unwrap(), 0);
    assert!(blank.has(b"Resources") && blank.has(b"MediaBox"));
    if let Some(seen) = look(&first, None, 1) {
        assert_eq!(seen.pages, 4);
        assert_eq!(seen.size, (280.0, 180.0));
    }
    // Undo: the file's own order, nothing to write.
    s.apply_pages(&PageOp::Set(before)).unwrap();
    assert!(s.tail().unwrap().bytes.is_empty());
    // Redo: the same bytes.
    s.apply_pages(&PageOp::Set(change.after)).unwrap();
    assert_eq!(whole(&mut s), first);
    // The end, the start and past the end.
    assert!(s.apply_pages(&PageOp::Blank { at: 4 }).is_ok());
    assert!(s.apply_pages(&PageOp::Blank { at: 0 }).is_ok());
    assert_eq!(
        s.apply_pages(&PageOp::Blank { at: 99 }),
        Err(EditError::NoSuchTarget)
    );
}

#[test]
fn a_page_of_another_file_brings_its_own_text_and_nothing_else() {
    for compressed in [false, true] {
        let other = saved(source(compressed));
        let set = set_of(&other, &[1]);
        let base = saved(document(2, 0));
        let mut s = session(&base, None);
        s.apply_pages(&insert(&set, 2)).unwrap();
        let bytes = whole(&mut s);
        assert!(holds(&bytes, "UNIQUE-2"), "compressed: {compressed}");
        assert!(!holds(&bytes, "UNIQUE-1") && !holds(&bytes, "UNIQUE-3"));
        // Its inherited keys are on the page itself, below the root now.
        let doc = Document::load_mem(&bytes).unwrap();
        let ids = page_ids(&bytes);
        let page = doc.get_dictionary(ids[2]).unwrap();
        for key in [&b"Resources"[..], b"MediaBox", b"Parent"] {
            assert!(page.has(key), "{}", String::from_utf8_lossy(key));
        }
        assert_eq!(s.view_size(2), Some((400.0, 300.0)));
        if let Some(seen) = look(&bytes, None, 2) {
            assert_eq!((seen.pages, seen.size), (3, (400.0, 300.0)));
            // The square goes along, the link does not.
            assert_eq!(seen.annots, 1);
            assert!(dark(&seen.bare) > 0);
        }
        if let Some(text) = text_of(&bytes, None, 2) {
            assert!(text.contains("UNIQUE-2"), "{text:?}");
        }
    }
}

fn dark(pixels: &[u8]) -> usize {
    tests::dark(pixels)
}

#[test]
fn pages_of_a_file_are_taken_in_the_order_asked() {
    let other = saved(source(false));
    let set = set_of(&other, &[2, 0]);
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    s.apply_pages(&insert(&set, 0)).unwrap();
    let bytes = whole(&mut s);
    if let (Some(a), Some(b)) = (text_of(&bytes, None, 0), text_of(&bytes, None, 1)) {
        assert!(
            a.contains("UNIQUE-3") && b.contains("UNIQUE-1"),
            "{a:?} {b:?}"
        );
    }
    assert!(matches!(
        ImportSet::from_file(&other, None, &[3]),
        Err(EditError::NoSuchTarget)
    ));
}

#[test]
fn a_box_typed_on_an_inserted_page_keeps_its_comments() {
    let other = saved(source(false));
    let set = set_of(&other, &[1]);
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    s.apply_pages(&insert(&set, 1)).unwrap();
    assert_eq!(s.annot_count(1), 1);
    let applied = s.apply(None, Some(note(1, "typed"))).unwrap();
    assert_eq!(s.page_of(applied.key), Some(1));
    let bytes = whole(&mut s);
    let again = session(&bytes, None);
    let listed = again
        .annotations()
        .into_iter()
        .filter(|l| l.annot.page() == 1)
        .collect::<Vec<_>>();
    assert!(
        listed
            .iter()
            .any(|l| l.access == Access::Full && tests::text(&l.annot).text == "typed")
    );
    if let Some(seen) = look(&bytes, None, 1) {
        assert_eq!(seen.annots, 2);
    }
}

#[test]
fn inserts_do_not_reuse_numbers_and_an_undone_one_is_not_written() {
    let other = saved(source(false));
    let (first, second) = (set_of(&other, &[0]), set_of(&other, &[2]));
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let before = s.page_state().clone();
    let one = s.apply_pages(&insert(&first, 1)).unwrap();
    let both = s.apply_pages(&insert(&second, 2)).unwrap();
    let bytes = whole(&mut s);
    let ids = page_ids(&bytes);
    assert_eq!(ids.len(), 3);
    assert_ne!(ids[1], ids[2]);
    // Back to the first only: the second one's text is not in the file.
    s.apply_pages(&PageOp::Set(one.after)).unwrap();
    let bytes = whole(&mut s);
    assert!(holds(&bytes, "UNIQUE-1") && !holds(&bytes, "UNIQUE-3"));
    // The note made now does not take a number of the sets.
    let added = s.apply(None, Some(note(0, "n"))).unwrap();
    let bytes = whole(&mut s);
    assert_eq!(page_ids(&bytes).len(), 2);
    assert!(
        session(&bytes, None)
            .annotations()
            .iter()
            .any(|l| matches!(&l.annot, Annot::Text(t) if t.text == "n"))
    );
    s.apply_pages(&PageOp::Set(both.after)).unwrap();
    assert!(holds(&whole(&mut s), "UNIQUE-3"));
    s.apply_pages(&PageOp::Set(before)).unwrap();
    s.apply(Some(added.key), None).unwrap();
    assert!(s.tail().unwrap().bytes.is_empty());
}

#[test]
fn inserting_works_in_classic_stream_and_encrypted_files() {
    let other = modern(source(true));
    let set = set_of(&other, &[0, 1]);
    for base in [
        saved(document(2, 0)),
        tests::xref_stream(document(2, 0)),
        modern(document(2, 0)),
        tests::encrypted(false, "user", Permissions::all()),
        tests::encrypted(true, "user", Permissions::all()),
    ] {
        let password = (!base.starts_with(b"%PDF") || base.windows(8).any(|w| w == b"/Encrypt"))
            .then_some("user");
        let mut s = session(&base, password);
        s.apply_pages(&insert(&set, 1)).unwrap();
        let bytes = whole(&mut s);
        assert_eq!(rect_with(&bytes, password), 4);
        if let Some(text) = text_of(&bytes, password, 1) {
            assert!(text.contains("UNIQUE-1"), "{text:?}");
        }
        if password.is_some() {
            assert!(!holds(&bytes, "UNIQUE-1"), "stays encrypted");
        }
    }
}

fn rect_with(bytes: &[u8], password: Option<&str>) -> usize {
    EditSession::load(bytes.to_vec(), password)
        .unwrap()
        .page_count()
}

#[test]
fn a_file_that_needs_a_password_is_not_imported() {
    let other = tests::encrypted(true, "user", Permissions::all());
    assert_eq!(
        ImportSet::from_file(&other, None, &[0]).map(|_| ()),
        Err(EditError::Encrypted)
    );
}

#[test]
fn a_file_with_a_user_password_is_imported_with_it_and_a_wrong_one_is_told_apart() {
    for aes256 in [false, true] {
        let other = tests::encrypted(aes256, "user", Permissions::all());
        let take = |password| ImportSet::from_file(&other, password, &[0]).map(|set| set.len());
        assert_eq!(take(None), Err(EditError::Encrypted), "aes256 {aes256}");
        assert_eq!(
            take(Some("wrong")),
            Err(EditError::WrongPassword),
            "aes256 {aes256}"
        );
        assert_eq!(take(Some("user")), Ok(1), "aes256 {aes256}");
        // Into a plain and into an encrypted target; the target's key encrypts what comes in.
        let set = ImportSet::from_file(&other, Some("user"), &[0, 1]).unwrap();
        for target in [
            saved(document(2, 0)),
            tests::encrypted(aes256, "heslo", Permissions::all()),
        ] {
            let password = target
                .windows(8)
                .any(|w| w == b"/Encrypt")
                .then_some("heslo");
            let mut s = session(&target, password);
            s.apply_pages(&PageOp::Insert {
                set: Arc::new(set.clone()),
                at: 1,
            })
            .unwrap();
            let bytes = whole(&mut s);
            assert_eq!(session(&bytes, password).page_count(), 4, "aes256 {aes256}");
        }
    }
}

/// The source of `source`, with a note, a reply to it and the note's popup added to page 2.
fn source_with_comments() -> Vec<u8> {
    let mut doc = source(false);
    let page = doc.get_pages()[&2];
    let note = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text", "Name" => "Note",
        "Rect" => vec![100.into(), 100.into(), 118.into(), 118.into()],
        "Contents" => Object::string_literal("parent"),
        "T" => Object::string_literal("Ann"),
    });
    let reply = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text", "Name" => "Note",
        "Rect" => vec![100.into(), 100.into(), 118.into(), 118.into()],
        "Contents" => Object::string_literal("answer"),
        "IRT" => note, "RT" => "R",
    });
    let popup = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Popup", "Parent" => note,
        "Rect" => vec![120.into(), 100.into(), 220.into(), 160.into()],
    });
    doc.get_object_mut(note)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Popup", popup);
    let annots = doc
        .get_object_mut(page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .get_mut(b"Annots")
        .unwrap()
        .as_array_mut()
        .unwrap();
    annots.extend([note, reply, popup].map(Object::Reference));
    saved(doc)
}

/// #72: the comments of an inserted page are listed like those of a file, with their reply linked;
/// they can be changed and deleted, and the result is written.
#[test]
fn the_comments_of_an_inserted_page_are_listed_and_editable() {
    let other = source_with_comments();
    let set = set_of(&other, &[1]);
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let before = s.annotations().len();
    s.apply_pages(&insert(&set, 1)).unwrap();
    // The square, the note and the reply (links and popups do not go along).
    let listed: Vec<_> = s
        .annotations()
        .into_iter()
        .filter(|l| l.annot.page() == 1)
        .collect();
    assert_eq!(listed.len(), 3, "{listed:?}");
    assert_eq!(s.annotations().len(), before + 3);
    let comment = |c: &str| listed.iter().find(|l| l.annot.comment() == c).unwrap();
    let (parent, answer) = (comment("parent"), comment("answer"));
    assert_eq!(answer.meta.parent, Some(parent.key));
    assert_eq!(parent.meta.author, "Ann");
    assert_ne!(answer.access, Access::View);

    // Delete the reply, undo it, change the other comment, delete the square.
    let gone = s.apply(Some(answer.key), None).unwrap();
    assert_eq!(s.annot_count(1), 2);
    s.apply(Some(answer.key), gone.before).unwrap();
    assert_eq!(s.annot_count(1), 3);
    let Annot::Note(note) = &parent.annot else {
        panic!("{parent:?}");
    };
    let edited = Annot::Note(crate::pdf::annot::StickyNote {
        comment: "changed".into(),
        ..note.clone()
    });
    s.apply(Some(parent.key), Some(edited)).unwrap();
    let square = comment("a comment");
    s.apply(Some(square.key), None).unwrap();

    let bytes = whole(&mut s);
    let again = session(&bytes, None);
    let now: Vec<_> = again
        .annotations()
        .into_iter()
        .filter(|l| l.annot.page() == 1)
        .collect();
    let mut texts: Vec<&str> = now.iter().map(|l| l.annot.comment()).collect();
    texts.sort_unstable();
    assert_eq!(texts, ["answer", "changed"], "{now:?}");
    let reply = now.iter().find(|l| l.annot.comment() == "answer").unwrap();
    let parent = now.iter().find(|l| l.annot.comment() == "changed").unwrap();
    assert_eq!(
        reply.meta.parent,
        Some(parent.key),
        "the reply is still linked"
    );
    // Nothing of the source file's pages came along.
    assert!(!holds(&bytes, "UNIQUE-1") && !holds(&bytes, "UNIQUE-3"));
}
