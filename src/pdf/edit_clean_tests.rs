//! The cleaned copy (#60) and the pages as a file of their own (#16).

use lopdf::{Document, Object, Permissions, Stream, StringFormat, dictionary};

use super::insert_tests::{holds, source, text_of};
use super::tests::{look, note, saved, session, whole};
use super::*;

fn boxed(a: i64, b: i64, c: i64, d: i64) -> Vec<Object> {
    vec![a.into(), b.into(), c.into(), d.into()]
}

/// Three pages with texts of their own. Page 2 has a comment and a form field that holds a value,
/// page 3 a reply to the comment, and a bookmark leads to page 2.
fn secrets() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let root = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let pages: Vec<ObjectId> = (0..3).map(|_| doc.new_object_id()).collect();
    let comment = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text", "Rect" => boxed(10, 10, 30, 30),
        "Contents" => Object::string_literal("COMMENT-ON-TWO"), "P" => pages[1],
    });
    let field = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal("f"),
        "V" => Object::string_literal("FIELD-SECRET-VALUE"), "Rect" => boxed(40, 10, 90, 30),
        "P" => pages[1],
    });
    // A field of its own with the widget on page 2 as its child (the usual layout).
    let widget = doc.new_object_id();
    let parent = doc.add_object(dictionary! {
        "FT" => "Tx", "T" => Object::string_literal("p"),
        "V" => Object::string_literal("PARENT-SECRET"), "Kids" => vec![Object::Reference(widget)],
    });
    doc.objects.insert(
        widget,
        dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "Rect" => boxed(40, 40, 90, 60),
            "Parent" => parent, "P" => pages[1],
        }
        .into(),
    );
    let reply = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text", "Rect" => boxed(10, 10, 30, 30),
        "Contents" => Object::string_literal("REPLY-ON-THREE"), "IRT" => comment,
        "P" => pages[2],
    });
    let texts = ["PAGE-ONE-TEXT", "PAGE-TWO-SECRET", "PAGE-THREE-TEXT"];
    let mut kids = Vec::new();
    for (n, &page) in pages.iter().enumerate() {
        let body = format!("BT /F1 24 Tf 20 100 Td ({}) Tj ET", texts[n]);
        let mut stream = Stream::new(dictionary! {}, body.into_bytes());
        stream.compress().unwrap();
        let content = doc.add_object(stream);
        let mut dict = dictionary! {
            "Type" => "Page", "Parent" => root, "Contents" => content,
            "MediaBox" => boxed(0, 0, 300, 200),
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        };
        match n {
            1 => dict.set("Annots", vec![comment.into(), field.into(), widget.into()]),
            2 => dict.set("Annots", vec![reply.into()]),
            _ => {}
        }
        doc.objects.insert(page, dict.into());
        kids.push(Object::Reference(page));
    }
    doc.objects.insert(
        root,
        dictionary! { "Type" => "Pages", "Count" => 3, "Kids" => kids }.into(),
    );
    let item = doc.add_object(dictionary! {
        "Title" => Object::string_literal("Chapter"), "Dest" => vec![pages[1].into(), "Fit".into()],
    });
    let outlines = doc.add_object(dictionary! {
        "Type" => "Outlines", "First" => item, "Last" => item, "Count" => 1,
    });
    let form = doc.add_object(dictionary! {
        "Fields" => vec![Object::Reference(field), Object::Reference(parent)],
    });
    // One named destination to the deleted page and one to a page that stays.
    let names = dictionary! { "Dests" => dictionary! { "Names" => vec![
        Object::string_literal("gone"), vec![pages[1].into(), "Fit".into()].into(),
        Object::string_literal("kept"), vec![pages[0].into(), "Fit".into()].into(),
    ] } };
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => root, "Outlines" => outlines, "AcroForm" => form,
        "Names" => names,
    });
    doc.trailer.set("Root", catalog);
    let id = Object::String(vec![5; 16], StringFormat::Hexadecimal);
    doc.trailer.set("ID", vec![id.clone(), id]);
    saved(doc)
}

#[test]
fn a_cleaned_copy_has_nothing_that_was_deleted() {
    let base = secrets();
    // A box is typed and saved, then deleted and page 2 with its comment and field is deleted.
    let mut first = session(&base, None);
    first
        .apply(None, Some(note(0, "TYPED-THEN-DELETED")))
        .unwrap();
    let typed = whole(&mut first);
    let mut s = session(&typed, None);
    let key = s
        .annotations()
        .iter()
        .find(|l| matches!(&l.annot, Annot::Text(t) if t.text == "TYPED-THEN-DELETED"))
        .map(|l| l.key)
        .expect("the typed box is read back");
    s.apply(Some(key), None).unwrap();
    s.apply_pages(&PageOp::Delete { pages: vec![1] }).unwrap();
    let saved_file = whole(&mut s);

    let gone = [
        "PAGE-TWO-SECRET",
        "COMMENT-ON-TWO",
        "FIELD-SECRET-VALUE",
        "PARENT-SECRET",
        "TYPED-THEN-DELETED",
    ];
    // A normal Save still has all of it: the test can fail.
    for text in gone {
        assert!(holds(&saved_file, text), "a plain save has {text}");
    }

    let cleaned = clean(&saved_file, None, None).unwrap().bytes;
    for text in gone {
        assert!(!holds(&cleaned, text), "the cleaned copy has {text}");
    }
    for text in ["PAGE-ONE-TEXT", "PAGE-THREE-TEXT", "REPLY-ON-THREE"] {
        assert!(holds(&cleaned, text), "the cleaned copy lost {text}");
    }
    assert!(cleaned.len() < saved_file.len());
    // One revision: no table before this one.
    assert!(!cleaned.windows(5).any(|w| w == b"/Prev"));
    assert_eq!(cleaned.windows(5).filter(|w| w == b"%%EOF").count(), 1);

    if let Some(seen) = look(&cleaned, None, 1) {
        assert_eq!(seen.pages, 2);
        assert_eq!(seen.annots, 1, "the reply is on page 3");
    }
    if let Some(text) = text_of(&cleaned, None, 1) {
        assert!(text.contains("PAGE-THREE-TEXT"), "{text:?}");
    }
    // The named destinations kept their pairs: the one to the deleted page points nowhere, the other
    // still resolves to a page.
    let doc = Document::load_mem(&cleaned).unwrap();
    let catalog = doc.catalog().unwrap();
    let list = catalog
        .get(b"Names")
        .and_then(|o| doc.dereference(o).map(|(_, o)| o))
        .and_then(Object::as_dict)
        .and_then(|d| d.get(b"Dests"))
        .and_then(|o| doc.dereference(o).map(|(_, o)| o))
        .and_then(Object::as_dict)
        .and_then(|d| d.get(b"Names"))
        .and_then(Object::as_array)
        .unwrap();
    assert_eq!(list.len(), 4, "the pairs stay pairs");
    let target = |at: usize| {
        doc.dereference(&list[at])
            .unwrap()
            .1
            .as_array()
            .unwrap()
            .clone()
    };
    assert_eq!(target(1), vec![Object::Null, "Fit".into()]);
    let first = target(3)[0].as_reference().unwrap();
    assert!(doc.get_pages().values().any(|&page| page == first));
    // It is a document a session can edit again; the reply lost its parent and is listed alone.
    let again = session(&cleaned, None);
    assert_eq!(again.page_count(), 2);
    assert_eq!(again.annotations().len(), 1);
}

#[test]
fn extracted_pages_come_in_the_order_asked_without_the_others() {
    let other = saved(source(true));
    let out = clean(&other, None, Some(&[2, 0])).unwrap().bytes;
    assert!(!holds(&out, "UNIQUE-2"));
    if let (Some(a), Some(b)) = (text_of(&out, None, 0), text_of(&out, None, 1)) {
        assert!(
            a.contains("UNIQUE-3") && b.contains("UNIQUE-1"),
            "{a:?} {b:?}"
        );
    }
    assert_eq!(session(&out, None).page_count(), 2);
    assert_eq!(
        clean(&other, None, Some(&[3])),
        Err(EditError::NoSuchTarget)
    );
    assert_eq!(clean(&other, None, Some(&[])), Err(EditError::NoSuchTarget));
}

#[test]
fn a_cleaned_copy_of_an_encrypted_file_keeps_its_passwords_and_its_content() {
    for aes256 in [false, true] {
        let base = super::tests::encrypted(aes256, "user", Permissions::all());
        // A comment typed into the encrypted file: its text is a string, its look a stream.
        let mut s = session(&base, Some("user"));
        s.apply(None, Some(note(0, "ENCRYPTED-NOTE"))).unwrap();
        let typed = whole(&mut s);
        let out = clean(&typed, Some("user"), None).unwrap().bytes;
        assert!(
            EditSession::load(out.clone(), None).is_err(),
            "it asks for the password"
        );
        let again = session(&out, Some("user"));
        assert_eq!(again.page_count(), 2, "aes256: {aes256}");
        assert!(
            again
                .annotations()
                .iter()
                .any(|l| matches!(&l.annot, Annot::Text(t) if t.text == "ENCRYPTED-NOTE")),
            "the note is read back with the password, aes256: {aes256}"
        );
        if let Some(seen) = look(&out, Some("user"), 0) {
            assert_eq!((seen.pages, seen.annots), (2, 1));
            assert!(
                super::tests::dark(&seen.bare) > 0,
                "the page content is decrypted"
            );
            assert!(super::tests::dark(&seen.drawn) > super::tests::dark(&seen.bare) / 2);
        }
        // The owner password still works.
        assert!(EditSession::load(out.clone(), Some("owner")).is_ok());
        // Extracted: one page, readable too.
        let one = clean(&typed, Some("user"), Some(&[1])).unwrap().bytes;
        assert_eq!(session(&one, Some("user")).page_count(), 1);
        if let Some(seen) = look(&one, Some("user"), 0) {
            assert_eq!(seen.pages, 1);
            assert!(super::tests::dark(&seen.bare) > 0);
        }
    }
}

#[test]
fn signatures_are_counted() {
    let mut doc = Document::with_version("1.7");
    let root = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => root, "MediaBox" => boxed(0, 0, 100, 100),
    });
    doc.objects.insert(
        root,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![Object::Reference(page)] }
            .into(),
    );
    let signature = doc.add_object(dictionary! {
        "Type" => "Sig", "ByteRange" => boxed(0, 1, 2, 3),
        "Contents" => Object::String(vec![0; 8], StringFormat::Hexadecimal),
    });
    let field = doc.add_object(dictionary! { "FT" => "Sig", "V" => signature });
    let form = doc.add_object(dictionary! { "Fields" => vec![Object::Reference(field)] });
    let catalog =
        doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => root, "AcroForm" => form });
    doc.trailer.set("Root", catalog);
    let bytes = saved(doc);
    assert_eq!(clean(&bytes, None, None).unwrap().signatures, 1);
    let plain = saved(super::tests::document(1, 0));
    assert_eq!(clean(&plain, None, None).unwrap().signatures, 0);
}

/// Three pages of a tagged file: the structure element of each has a text of its own, the one of
/// page 2 a secret.
fn tagged() -> Vec<u8> {
    let mut doc = super::tests::document(3, 0);
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let tree = doc.new_object_id();
    let top = doc.new_object_id();
    let mut kids = Vec::new();
    for (n, page) in pages.iter().enumerate() {
        let mut element = dictionary! {
            "Type" => "StructElem", "S" => "Figure", "P" => top, "Pg" => *page, "K" => 0,
            "Alt" => Object::string_literal(format!("ALT-{}", n + 1)),
        };
        if n == 1 {
            element.set("ActualText", Object::string_literal("TAG-SECRET"));
        }
        kids.push(Object::Reference(doc.add_object(element)));
        doc.get_dictionary_mut(*page)
            .unwrap()
            .set("StructParents", n as i64);
    }
    let parents: Vec<Object> = kids
        .iter()
        .enumerate()
        .flat_map(|(n, kid)| [Object::Integer(n as i64), Object::Array(vec![kid.clone()])])
        .collect();
    doc.objects.insert(
        top,
        dictionary! { "Type" => "StructElem", "S" => "Document", "P" => tree, "K" => kids }.into(),
    );
    doc.objects.insert(
        tree,
        dictionary! {
            "Type" => "StructTreeRoot", "K" => top,
            "ParentTree" => dictionary! { "Nums" => parents },
        }
        .into(),
    );
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let mut catalog = doc.catalog().unwrap().clone();
    catalog.set("StructTreeRoot", tree);
    doc.objects.insert(root, Object::Dictionary(catalog));
    saved(doc)
}

#[test]
fn the_structure_of_a_deleted_page_is_not_in_the_cleaned_copy() {
    let base = tagged();
    let mut s = session(&base, None);
    s.apply_pages(&PageOp::Delete { pages: vec![1] }).unwrap();
    let file = whole(&mut s);
    // A plain save keeps it.
    assert!(holds(&file, "TAG-SECRET"));
    for (name, out) in [
        ("cleaned", clean(&file, None, None).unwrap().bytes),
        (
            "extracted",
            clean(&base, None, Some(&[0, 2])).unwrap().bytes,
        ),
    ] {
        assert!(!holds(&out, "TAG-SECRET"), "{name} copy has the secret");
        assert!(!holds(&out, "ALT-2"), "{name} copy has the alt text");
        assert!(holds(&out, "ALT-1") && holds(&out, "ALT-3"), "{name}");
        // The document element lists the two that are left.
        let doc = Document::load_mem(&out).unwrap();
        let tree = doc.catalog().unwrap().get(b"StructTreeRoot").unwrap();
        let tree = doc.dereference(tree).unwrap().1.as_dict().unwrap();
        let top = doc.dereference(tree.get(b"K").unwrap()).unwrap().1;
        let kids = top
            .as_dict()
            .unwrap()
            .get(b"K")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(kids.len(), 2, "{name}");
        assert_eq!(session(&out, None).page_count(), 2, "{name}");
    }
}

#[test]
fn a_structure_tree_that_loops_or_has_nothing_kept_does_not_hang_or_lose_what_stays() {
    // Everything of the tree stays when no page goes.
    let base = tagged();
    let out = clean(&base, None, None).unwrap().bytes;
    assert!(holds(&out, "TAG-SECRET") && holds(&out, "ALT-1"));
    // An element that is its own child.
    let mut doc = Document::load_mem(&base).unwrap();
    let element = doc
        .objects
        .iter()
        .find(|(_, o)| matches!(o, Object::Dictionary(d) if d.has(b"ActualText")))
        .map(|(&id, _)| id)
        .unwrap();
    doc.get_dictionary_mut(element)
        .unwrap()
        .set("K", vec![Object::Reference(element)]);
    let out = clean(&saved(doc), None, Some(&[0])).unwrap().bytes;
    assert_eq!(session(&out, None).page_count(), 1);
}

#[test]
fn an_element_with_content_on_a_kept_page_stays_with_its_text() {
    // The element of page 2 also marks content on page 3 (a figure that runs over a page break).
    let mut doc = Document::load_mem(&tagged()).unwrap();
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let element = doc
        .objects
        .iter()
        .find(|(_, o)| matches!(o, Object::Dictionary(d) if d.has(b"ActualText")))
        .map(|(&id, _)| id)
        .unwrap();
    doc.get_dictionary_mut(element).unwrap().set(
        "K",
        vec![
            Object::Integer(0),
            dictionary! { "Type" => "MCR", "Pg" => pages[2], "MCID" => 1 }.into(),
        ],
    );
    let out = clean(&saved(doc), None, Some(&[0, 2])).unwrap().bytes;
    assert!(holds(&out, "TAG-SECRET"), "it still describes page 3");
}

/// A two-page file whose XMP packet says PDF/A `part`, in the element or the attribute form.
fn pdfa(part: u8, attribute: bool, write: fn(lopdf::Document) -> Vec<u8>) -> Vec<u8> {
    let mut doc = super::tests::document(2, 0);
    doc.version = "1.4".into();
    let id = if attribute {
        format!("<rdf:Description pdfaid:part=\"{part}\" pdfaid:conformance=\"B\"/>")
    } else {
        format!("<rdf:Description><pdfaid:part>{part}</pdfaid:part></rdf:Description>")
    };
    let meta = doc.add_object(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        format!("<x:xmpmeta><rdf:RDF>{id}</rdf:RDF></x:xmpmeta>").into_bytes(),
    ));
    doc.catalog_mut().unwrap().set("Metadata", meta);
    write(doc)
}

/// #192: PDF/A-1 allows no cross-reference streams (and so no object streams); parts 2 and 3 do.
#[test]
fn a_copy_of_a_pdfa1_file_has_a_plain_cross_reference_table() {
    let has = |bytes: &[u8], what: &str| bytes.windows(what.len()).any(|w| w == what.as_bytes());
    // From a plain table and from the stream kinds, which the copy has to get rid of.
    use super::tests::{modern, xref_stream};
    for (attribute, write) in [false, true]
        .into_iter()
        .flat_map(|a| [saved, xref_stream, modern].map(|write| (a, write)))
    {
        for keep in [None, Some(&[1usize][..])] {
            let copy = clean(&pdfa(1, attribute, write), None, keep).unwrap().bytes;
            assert!(has(&copy, "\nxref\n0 "), "{attribute} {keep:?}");
            assert!(has(&copy, "\ntrailer\n"));
            assert!(has(&copy, "/ID"));
            assert!(!has(&copy, "/ObjStm"));
            assert!(!has(&copy, "/XRef"));
            // The binary comment of the header (6.1.2).
            let second = copy.split(|&b| b == b'\n').nth(1).unwrap();
            assert!(second[0] == b'%' && second[1..5].iter().all(|&b| b > 127));
        }
        let copy = clean(&pdfa(2, attribute, write), None, None).unwrap().bytes;
        assert!(has(&copy, "/ObjStm") && has(&copy, "/XRef"));
    }
}

#[test]
fn a_pdfa1_packet_in_utf16_is_recognised() {
    for big_endian in [false, true] {
        let text = "\u{feff}<rdf:Description pdfaid:part='1'/>";
        let packet: Vec<u8> = text
            .encode_utf16()
            .flat_map(|unit| match big_endian {
                true => unit.to_be_bytes(),
                false => unit.to_le_bytes(),
            })
            .collect();
        let mut doc = super::tests::document(1, 0);
        let meta = doc.add_object(Stream::new(dictionary! { "Type" => "Metadata" }, packet));
        doc.catalog_mut().unwrap().set("Metadata", meta);
        let copy = clean(&saved(doc), None, None).unwrap().bytes;
        assert!(!copy.windows(7).any(|w| w == b"/ObjStm"), "{big_endian}");
    }
}
