//! Tests of taking out an empty signature field (#187): which fields are offered, what the update
//! changes in the form, how it merges with what else the update writes, and that PDFium opens the
//! result (skipped without `pdfium.dll`).

use lopdf::{Document, Object, ObjectId, dictionary};

use super::outline::{OutlineNode, OutlineTarget};
use super::sign::{SignError, SignSpec, Signer, Target, empty_fields, prepare, seal};
use super::tests::{document, font, look, saved, session, whole};
use super::*;
use crate::pdf::annot::{EmptySignature, Field, LinkAnnot, LinkDest};
use crate::pdf::signature::{self, Content};
use crate::pdf::text::TextRect;

fn rectangle() -> Vec<Object> {
    vec![10.into(), 10.into(), 110.into(), 50.into()]
}

/// A widget of a signature field.
fn sig(doc: &mut Document, name: &str) -> ObjectId {
    doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig",
        "T" => Object::string_literal(name), "Rect" => rectangle(), "F" => 4,
    })
}

fn change(doc: &mut Document, id: ObjectId, f: impl FnOnce(&mut Dictionary)) {
    f(doc.get_dictionary_mut(id).unwrap());
}

fn catalog(doc: &Document) -> ObjectId {
    doc.trailer.get(b"Root").unwrap().as_reference().unwrap()
}

fn page_of(doc: &Document, number: u32) -> ObjectId {
    doc.get_pages()[&number]
}

fn refs(ids: &[ObjectId]) -> Vec<Object> {
    ids.iter().map(|&id| id.into()).collect()
}

/// How the form is stored.
#[derive(Clone, Copy, Debug)]
enum Form {
    /// A direct `/AcroForm` in the catalog with a direct `/Fields`.
    Direct,
    /// An `/AcroForm` object with a direct `/Fields`.
    Object,
    /// An `/AcroForm` object with `/Fields` an object of its own.
    Indirect,
    /// A direct `/AcroForm` whose `/Fields` is an object.
    DirectWithArray,
}

const FORMS: [Form; 4] = [
    Form::Direct,
    Form::Object,
    Form::Indirect,
    Form::DirectWithArray,
];

/// Puts `fields` into the form of the file in the way `form` says, with `extra` entries.
fn set_form(doc: &mut Document, form: Form, fields: &[ObjectId], extra: Dictionary) {
    let mut acro = extra;
    let root = catalog(doc);
    match form {
        Form::Direct => {
            acro.set("Fields", refs(fields));
            doc.get_dictionary_mut(root).unwrap().set("AcroForm", acro);
        }
        Form::Object => {
            acro.set("Fields", refs(fields));
            let id = doc.add_object(acro);
            doc.get_dictionary_mut(root).unwrap().set("AcroForm", id);
        }
        Form::Indirect => {
            let array = doc.add_object(refs(fields));
            acro.set("Fields", array);
            let id = doc.add_object(acro);
            doc.get_dictionary_mut(root).unwrap().set("AcroForm", id);
        }
        Form::DirectWithArray => {
            let array = doc.add_object(refs(fields));
            acro.set("Fields", array);
            doc.get_dictionary_mut(root).unwrap().set("AcroForm", acro);
        }
    }
}

fn list_on_page(doc: &mut Document, number: u32, widgets: &[ObjectId]) {
    let page = page_of(doc, number);
    doc.get_dictionary_mut(page)
        .unwrap()
        .set("Annots", refs(widgets));
}

/// One page, one empty field named `Approval`, in a form stored as `form` says.
fn simple(form: Form) -> (Vec<u8>, ObjectId) {
    let mut doc = document(1, 0);
    let widget = sig(&mut doc, "Approval");
    list_on_page(&mut doc, 1, &[widget]);
    set_form(&mut doc, form, &[widget], dictionary! { "SigFlags" => 3 });
    (saved(doc), widget)
}

fn signature_entries(s: &EditSession) -> Vec<(AnnotKey, EmptySignature)> {
    s.annotations()
        .into_iter()
        .filter_map(|l| match l.annot {
            Annot::EmptySignature(f) => {
                assert_eq!(l.access, Access::Delete);
                Some((l.key, f))
            }
            _ => None,
        })
        .collect()
}

/// The field the form of `doc` lists at the top.
fn top_fields(doc: &Document) -> Vec<ObjectId> {
    let root = doc.get_dictionary(catalog(doc)).unwrap();
    let Ok((_, Object::Dictionary(acro))) = doc.dereference(root.get(b"AcroForm").unwrap()) else {
        panic!("no form");
    };
    match doc.dereference(acro.get(b"Fields").unwrap()).unwrap().1 {
        Object::Array(list) => list.iter().filter_map(|o| o.as_reference().ok()).collect(),
        other => panic!("{other:?}"),
    }
}

fn acro_form(doc: &Document) -> Dictionary {
    let root = doc.get_dictionary(catalog(doc)).unwrap();
    match doc.dereference(root.get(b"AcroForm").unwrap()).unwrap().1 {
        Object::Dictionary(d) => d.clone(),
        other => panic!("{other:?}"),
    }
}

fn annots_of_first_page(doc: &Document) -> Vec<ObjectId> {
    let page = doc.get_dictionary(page_of(doc, 1)).unwrap();
    match page
        .get(b"Annots")
        .ok()
        .and_then(|a| doc.dereference(a).ok())
    {
        Some((_, Object::Array(list))) => {
            list.iter().filter_map(|o| o.as_reference().ok()).collect()
        }
        _ => Vec::new(),
    }
}

/// What PDFium says: the pages and the annotations of the first page, `None` without the engine.
fn engine(bytes: &[u8]) -> Option<(usize, usize)> {
    look(bytes, None, 0).map(|seen| (seen.pages, seen.annots))
}

fn remove(s: &mut EditSession, key: AnnotKey) -> Applied {
    s.apply(Some(key), None).unwrap()
}

#[test]
fn an_empty_field_is_taken_out_wherever_the_form_keeps_it() {
    for form in FORMS {
        let (base, widget) = simple(form);
        let mut s = session(&base, None);
        let found = signature_entries(&s);
        assert_eq!(found.len(), 1, "{form:?}");
        assert_eq!(
            (found[0].1.name.as_str(), found[0].1.id),
            ("Approval", widget)
        );
        assert!(!s.annotations()[0].annot.is_comment());
        assert_eq!(s.annot_count(0), 1);

        remove(&mut s, found[0].0);
        assert_eq!(s.annot_count(0), 0, "{form:?}");
        assert!(signature_entries(&s).is_empty());
        let bytes = whole(&mut s);
        assert!(bytes.starts_with(&base));

        let doc = Document::load_mem(&bytes).unwrap();
        assert!(top_fields(&doc).is_empty(), "{form:?}");
        assert!(annots_of_first_page(&doc).is_empty(), "{form:?}");
        // No signature field is left: the flags say so.
        assert_eq!(
            acro_form(&doc).get(b"SigFlags").unwrap().as_i64().unwrap(),
            0
        );
        assert!(empty_fields(&bytes).unwrap().is_empty());
        // Read again: nothing to offer, nothing differs.
        let mut again = session(&bytes, None);
        assert!(signature_entries(&again).is_empty());
        assert!(again.tail().unwrap().bytes.is_empty());
        if let Some((pages, annots)) = engine(&bytes) {
            assert_eq!((pages, annots), (1, 0), "{form:?}");
        }
    }
}

#[test]
fn undo_gives_an_empty_tail_and_redo_removes_again() {
    let (base, _) = simple(Form::Object);
    let mut s = session(&base, None);
    let key = signature_entries(&s)[0].0;
    let done = remove(&mut s, key);
    assert!(done.after.is_none());
    assert!(s.is_dirty());
    let first = whole(&mut s);
    // Undo: the value of before comes back the way the UI hands it (with the page as shown).
    s.apply(Some(key), done.before.clone()).unwrap();
    assert!(!s.is_dirty());
    assert!(s.tail().unwrap().bytes.is_empty());
    assert_eq!(signature_entries(&s).len(), 1);
    // Redo.
    remove(&mut s, key);
    assert_eq!(whole(&mut s), first);
    // Anything but the original value or nothing is refused.
    s.apply(Some(key), done.before.clone()).unwrap();
    let Some(Annot::EmptySignature(mut other)) = done.before else {
        panic!();
    };
    other.name = "Other".into();
    assert_eq!(
        s.apply(Some(key), Some(Annot::EmptySignature(other.clone()))),
        Err(EditError::NotEditable)
    );
    assert_eq!(
        s.apply(None, Some(Annot::EmptySignature(other))),
        Err(EditError::NotEditable)
    );
}

#[test]
fn the_keys_of_the_other_annotations_do_not_change() {
    let build = |with_field: bool| {
        let mut doc = document(1, 0);
        let widget = sig(&mut doc, "Approval");
        let text = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
            "T" => Object::string_literal("name"), "Rect" => rectangle(),
            "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
        });
        let link = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Link", "Rect" => rectangle(),
            "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://a.b") },
        });
        let note = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Text", "Rect" => rectangle(),
            "Contents" => Object::string_literal("hello"),
        });
        let mut on_page = vec![note, text, link];
        let mut fields = vec![text];
        if with_field {
            on_page.insert(0, widget);
            fields.insert(0, widget);
        }
        list_on_page(&mut doc, 1, &on_page);
        set_form(&mut doc, Form::Object, &fields, Dictionary::new());
        saved(doc)
    };
    let others = |s: &EditSession| -> Vec<(AnnotKey, String)> {
        s.annotations()
            .into_iter()
            .filter(|l| !matches!(l.annot, Annot::EmptySignature(_)))
            .map(|l| {
                let kind = match l.annot {
                    Annot::Field(_) => "field",
                    Annot::Link(_) => "link",
                    _ => "comment",
                };
                (l.key, kind.to_owned())
            })
            .collect()
    };
    let (with, without) = (session(&build(true), None), session(&build(false), None));
    assert_eq!(others(&with), others(&without));
    let keys: Vec<AnnotKey> = with.annotations().iter().map(|l| l.key).collect();
    let field = signature_entries(&with)[0].0;
    assert_eq!(Some(&field), keys.last(), "numbered after everything else");
    // The comments pane and the mass operations do not see it.
    assert_eq!(
        with.annotations()
            .iter()
            .filter(|l| l.annot.is_comment())
            .count(),
        1
    );
}

/// A parent field `grp` with the empty field `Approval` and a text field `Name` below it; the
/// parent may have more kids.
fn grouped(extra: bool) -> (Vec<u8>, ObjectId, ObjectId, ObjectId) {
    let mut doc = document(1, 0);
    let parent = doc.add_object(dictionary! { "T" => Object::string_literal("grp") });
    let approval = sig(&mut doc, "Approval");
    let name = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
        "T" => Object::string_literal("Name"), "Rect" => rectangle(),
        "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
    });
    let mut kids = vec![approval];
    if extra {
        kids.push(name);
    }
    for kid in &kids {
        change(&mut doc, *kid, |d| d.set("Parent", parent));
    }
    change(&mut doc, parent, |d| d.set("Kids", refs(&kids)));
    list_on_page(&mut doc, 1, &kids);
    set_form(&mut doc, Form::Object, &[parent], Dictionary::new());
    (saved(doc), parent, approval, name)
}

#[test]
fn a_field_under_a_parent_with_a_sibling_leaves_the_parent() {
    let (base, parent, approval, name) = grouped(true);
    let mut s = session(&base, None);
    let key = signature_entries(&s)[0].0;
    remove(&mut s, key);
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let kids = doc.get_dictionary(parent).unwrap().get(b"Kids").unwrap();
    assert_eq!(kids.as_array().unwrap(), &refs(&[name]));
    assert_eq!(top_fields(&doc), vec![parent]);
    assert_eq!(annots_of_first_page(&doc), vec![name]);
    assert!(doc.get_dictionary(approval).is_ok(), "stays, unreferenced");
    // The sibling is still there and can be filled in.
    let again = session(&bytes, None);
    assert!(
        again
            .annotations()
            .iter()
            .any(|l| matches!(&l.annot, Annot::Field(f) if f.name == "grp.Name"))
    );
    if let Some((pages, annots)) = engine(&bytes) {
        assert_eq!((pages, annots), (1, 1));
    }
}

#[test]
fn a_container_that_is_left_empty_goes_too_but_not_one_with_a_widget_of_its_own() {
    // grp -> sub -> Approval: both containers go.
    let mut doc = document(1, 0);
    let (grp, sub) = (
        doc.add_object(dictionary! { "T" => Object::string_literal("grp") }),
        doc.add_object(dictionary! { "T" => Object::string_literal("sub") }),
    );
    let approval = sig(&mut doc, "Approval");
    change(&mut doc, approval, |d| d.set("Parent", sub));
    change(&mut doc, sub, |d| {
        d.set("Parent", grp);
        d.set("Kids", refs(&[approval]));
    });
    change(&mut doc, grp, |d| d.set("Kids", refs(&[sub])));
    let other = sig(&mut doc, "Other");
    list_on_page(&mut doc, 1, &[approval]);
    set_form(&mut doc, Form::Object, &[grp, other], Dictionary::new());
    let base = saved(doc);
    let mut s = session(&base, None);
    // Only the widget on the page is an entry (the other one is on no page).
    let found = signature_entries(&s);
    assert_eq!(found.len(), 1);
    remove(&mut s, found[0].0);
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    assert_eq!(top_fields(&doc), vec![other], "grp and sub are out");

    // A parent that is a widget itself stays (with its empty kids).
    let mut doc = document(1, 0);
    let host = sig(&mut doc, "Host");
    let approval = sig(&mut doc, "Approval");
    change(&mut doc, approval, |d| d.set("Parent", host));
    change(&mut doc, host, |d| d.set("Kids", refs(&[approval])));
    list_on_page(&mut doc, 1, &[approval]);
    set_form(&mut doc, Form::Object, &[host], Dictionary::new());
    let base = saved(doc);
    let mut s = session(&base, None);
    let found = signature_entries(&s);
    assert_eq!(found.len(), 1, "the kid, not the host");
    remove(&mut s, found[0].0);
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    assert_eq!(top_fields(&doc), vec![host]);
}

#[test]
fn a_removal_merges_with_filling_a_sibling_of_the_same_parent() {
    // `Name` is a field node with the widget `w` and the empty field below it; filling `w` writes
    // `/V` to the node, the removal takes the kid out of the same node.
    let mut doc = document(1, 0);
    let node = doc.add_object(dictionary! {
        "T" => Object::string_literal("Name"), "FT" => "Tx",
        "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
    });
    let w = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "Rect" => rectangle(), "Parent" => node,
    });
    let approval = sig(&mut doc, "Approval");
    change(&mut doc, approval, |d| d.set("Parent", node));
    change(&mut doc, node, |d| d.set("Kids", refs(&[w, approval])));
    list_on_page(&mut doc, 1, &[w, approval]);
    set_form(&mut doc, Form::Object, &[node], Dictionary::new());
    let base = saved(doc);
    let mut s = session(&base, None);
    let key = signature_entries(&s)[0].0;
    let (fkey, field): (AnnotKey, Field) = s
        .annotations()
        .into_iter()
        .find_map(|l| match l.annot {
            Annot::Field(f) => Some((l.key, f)),
            _ => None,
        })
        .unwrap();
    let filled = Field {
        value: "Čťľ".into(),
        font: font().name().into(),
        ..field
    };
    s.apply(Some(fkey), Some(Annot::Field(filled))).unwrap();
    remove(&mut s, key);
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let node = doc.get_dictionary(node).unwrap();
    assert_eq!(node.get(b"Kids").unwrap().as_array().unwrap(), &refs(&[w]));
    assert!(
        node.get(b"V").is_ok_and(|v| !v.is_null()),
        "the value is kept"
    );
    let again = session(&bytes, None);
    assert!(
        again
            .annotations()
            .iter()
            .any(|l| matches!(&l.annot, Annot::Field(f) if f.value == "Čťľ"))
    );
}

#[test]
fn a_removal_merges_with_the_catalog_of_an_outline_change_and_a_deleted_page() {
    let mut doc = document(2, 0);
    let widget = sig(&mut doc, "Approval");
    list_on_page(&mut doc, 2, &[widget]);
    set_form(
        &mut doc,
        Form::Direct,
        &[widget],
        dictionary! { "SigFlags" => 3 },
    );
    let base = saved(doc);
    let mut s = session(&base, None);
    let key = signature_entries(&s)[0].0;
    assert_eq!(s.page_of(key), Some(1));
    let tree = vec![OutlineNode::new(
        "Kapitola",
        OutlineTarget::At { slot: 1, y: 20.0 },
    )];
    s.apply_outline(&tree).unwrap();
    remove(&mut s, key);
    s.apply_pages(&PageOp::Delete { pages: vec![0] }).unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    assert_eq!(doc.get_pages().len(), 1);
    assert!(top_fields(&doc).is_empty());
    let root = doc.get_dictionary(catalog(&doc)).unwrap();
    assert!(root.has(b"Outlines"), "the outline stays");
    assert_eq!(
        acro_form(&doc).get(b"SigFlags").unwrap().as_i64().unwrap(),
        0
    );
    let again = session(&bytes, None);
    assert_eq!(again.outline().len(), 1);
    if let Some((pages, _)) = engine(&bytes) {
        assert_eq!(pages, 1);
    }

    // Only the page goes (with the field on it): the removal is still written.
    let mut s = session(&base, None);
    let key = signature_entries(&s)[0].0;
    remove(&mut s, key);
    s.apply_pages(&PageOp::Delete { pages: vec![1] }).unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    assert_eq!(doc.get_pages().len(), 1);
    assert!(top_fields(&doc).is_empty());
}

#[test]
fn nothing_but_the_removal_is_enough_to_write_an_update() {
    // A field on a page that is turned in the session: the place of the field is never written.
    let (base, _) = simple(Form::Object);
    let mut s = session(&base, None);
    s.apply_pages(&PageOp::Rotate {
        pages: vec![0],
        quarters: 1,
    })
    .unwrap();
    let listed = s.annotations();
    let entry = listed
        .iter()
        .find(|l| matches!(l.annot, Annot::EmptySignature(_)))
        .unwrap();
    assert_eq!(
        entry.access,
        Access::Delete,
        "a turned page does not block it"
    );
    let key = entry.key;
    let done = remove(&mut s, key);
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    assert!(top_fields(&doc).is_empty());
    assert_eq!(
        doc.get_dictionary(page_of(&doc, 1))
            .unwrap()
            .get(b"Rotate")
            .unwrap()
            .as_i64()
            .unwrap(),
        90
    );
    // Undo on the turned page.
    s.apply(Some(key), done.before).unwrap();
    assert_eq!(signature_entries(&s).len(), 1);
}

#[test]
fn a_cropped_page_and_undo_do_not_trip_over_the_shifted_place() {
    let (base, _) = simple(Form::Object);
    let mut s = session(&base, None);
    let key = signature_entries(&s)[0].0;
    let rect = TextRect {
        x0: 30.0,
        y0: 30.0,
        x1: 200.0,
        y1: 150.0,
    };
    s.apply_pages(&PageOp::SetBox(vec![(0, Some(rect))]))
        .unwrap();
    let done = remove(&mut s, key);
    s.apply(Some(key), done.before).unwrap();
    assert!(!s.tail().unwrap().bytes.is_empty(), "the crop is written");
    assert_eq!(signature_entries(&s).len(), 1);
}

#[test]
fn a_signed_field_is_never_an_entry_and_a_signed_document_offers_nothing() {
    // One signed, one empty field.
    let mut doc = document(1, 0);
    let (signed, empty) = (sig(&mut doc, "First"), sig(&mut doc, "Second"));
    let value = doc.add_object(dictionary! { "Type" => "Sig", "Filter" => "Adobe.PPKLite" });
    change(&mut doc, signed, |d| d.set("V", value));
    list_on_page(&mut doc, 1, &[signed, empty]);
    set_form(
        &mut doc,
        Form::Object,
        &[signed, empty],
        dictionary! { "SigFlags" => 3 },
    );
    let base = saved(doc);
    assert_eq!(
        empty_fields(&base).unwrap().len(),
        1,
        "signing would offer it"
    );
    assert!(signature_entries(&session(&base, None)).is_empty());

    // The same when the value is a dictionary inside the field, or the parent has it.
    let mut doc = document(1, 0);
    let (signed, empty) = (sig(&mut doc, "First"), sig(&mut doc, "Second"));
    change(&mut doc, signed, |d| {
        d.set(
            "V",
            dictionary! { "Type" => "Sig", "Contents" => Object::string_literal("") },
        );
    });
    list_on_page(&mut doc, 1, &[signed, empty]);
    set_form(&mut doc, Form::Direct, &[signed, empty], Dictionary::new());
    assert!(signature_entries(&session(&saved(doc), None)).is_empty());

    let mut doc = document(1, 0);
    let parent = doc.add_object(dictionary! {
        "T" => Object::string_literal("p"), "FT" => "Sig",
        "V" => dictionary! { "Type" => "Sig" },
    });
    let kid = sig(&mut doc, "kid");
    change(&mut doc, kid, |d| d.set("Parent", parent));
    change(&mut doc, parent, |d| d.set("Kids", refs(&[kid])));
    list_on_page(&mut doc, 1, &[kid]);
    set_form(&mut doc, Form::Object, &[parent], Dictionary::new());
    assert!(signature_entries(&session(&saved(doc), None)).is_empty());

    // A certified document (`/Perms`), a time stamp, a lone signature dictionary.
    for tweak in 0..3 {
        let mut doc = document(1, 0);
        let widget = sig(&mut doc, "Approval");
        list_on_page(&mut doc, 1, &[widget]);
        set_form(&mut doc, Form::Object, &[widget], Dictionary::new());
        match tweak {
            0 => {
                let root = catalog(&doc);
                let docmdp = doc.add_object(dictionary! { "Type" => "Sig" });
                change(&mut doc, root, |d| {
                    d.set("Perms", dictionary! { "DocMDP" => docmdp });
                });
            }
            1 => {
                doc.add_object(dictionary! { "Type" => "DocTimeStamp" });
            }
            _ => {
                doc.add_object(dictionary! { "ByteRange" => vec![0.into(), 1.into()] });
            }
        }
        assert!(
            signature_entries(&session(&saved(doc), None)).is_empty(),
            "{tweak}"
        );
    }
}

type Tweak<'a> = &'a dyn Fn(&mut Document, ObjectId);

#[test]
fn a_field_that_is_not_plain_is_not_offered() {
    let tweaks: [(&str, Tweak); 6] = [
        ("SV", &|d, f| {
            change(d, f, |x| x.set("SV", Dictionary::new()))
        }),
        ("Lock", &|d, f| {
            change(d, f, |x| x.set("Lock", Dictionary::new()))
        }),
        ("read only", &|d, f| change(d, f, |x| x.set("Ff", 1))),
        ("V", &|d, f| {
            change(d, f, |x| x.set("V", Object::string_literal("x")))
        }),
        ("kids", &|d, f| {
            let kid = sig(d, "k");
            change(d, f, |x| x.set("Kids", refs(&[kid])));
        }),
        ("no rectangle", &|d, f| {
            change(d, f, |x| {
                x.remove(b"Rect");
            })
        }),
    ];
    for (what, tweak) in tweaks {
        let mut doc = document(1, 0);
        let widget = sig(&mut doc, "Approval");
        tweak(&mut doc, widget);
        list_on_page(&mut doc, 1, &[widget]);
        set_form(&mut doc, Form::Object, &[widget], Dictionary::new());
        assert!(
            signature_entries(&session(&saved(doc), None)).is_empty(),
            "{what}"
        );
    }
    // An inherited value.
    let mut doc = document(1, 0);
    let parent = doc.add_object(dictionary! {
        "T" => Object::string_literal("p"), "V" => Object::string_literal("x"),
    });
    let kid = sig(&mut doc, "kid");
    change(&mut doc, kid, |d| d.set("Parent", parent));
    change(&mut doc, parent, |d| d.set("Kids", refs(&[kid])));
    list_on_page(&mut doc, 1, &[kid]);
    set_form(&mut doc, Form::Object, &[parent], Dictionary::new());
    assert!(signature_entries(&session(&saved(doc), None)).is_empty());
    // A text field is not one.
    let mut doc = document(1, 0);
    let text = sig(&mut doc, "Text");
    change(&mut doc, text, |d| d.set("FT", "Tx"));
    list_on_page(&mut doc, 1, &[text]);
    set_form(&mut doc, Form::Object, &[text], Dictionary::new());
    assert!(signature_entries(&session(&saved(doc), None)).is_empty());
}

#[test]
fn a_field_that_is_listed_twice_or_nowhere_is_not_offered() {
    // On two pages.
    let mut doc = document(2, 0);
    let widget = sig(&mut doc, "Approval");
    list_on_page(&mut doc, 1, &[widget]);
    list_on_page(&mut doc, 2, &[widget]);
    set_form(&mut doc, Form::Object, &[widget], Dictionary::new());
    assert!(signature_entries(&session(&saved(doc), None)).is_empty());

    // An array of `/Annots` that two pages share.
    let mut doc = document(2, 0);
    let widget = sig(&mut doc, "Approval");
    let array = doc.add_object(refs(&[widget]));
    for n in 1..=2 {
        let page = page_of(&doc, n);
        change(&mut doc, page, |d| d.set("Annots", array));
    }
    set_form(&mut doc, Form::Object, &[widget], Dictionary::new());
    assert!(signature_entries(&session(&saved(doc), None)).is_empty());

    // Twice in the same array, in the tree twice, on no page, kid of a parent that does not list
    // it, a /Parent that the tree does not reach.
    let build = |tweak: u8| {
        let mut doc = document(1, 0);
        let widget = sig(&mut doc, "Approval");
        let stray = doc.add_object(dictionary! { "T" => Object::string_literal("stray") });
        let mut annots = vec![widget];
        let mut fields = vec![widget];
        match tweak {
            0 => annots.push(widget),
            1 => fields.push(widget),
            2 => annots.clear(),
            3 => change(&mut doc, widget, |d| d.set("Parent", stray)),
            _ => {
                let other = doc.add_object(dictionary! { "T" => Object::string_literal("o") });
                change(&mut doc, other, |d| d.set("Kids", refs(&[widget])));
                fields.push(other);
            }
        }
        list_on_page(&mut doc, 1, &annots);
        set_form(&mut doc, Form::Object, &fields, Dictionary::new());
        saved(doc)
    };
    for tweak in 0..5 {
        assert!(
            signature_entries(&session(&build(tweak), None)).is_empty(),
            "{tweak}"
        );
    }
}

#[test]
fn sigflags_stay_while_another_signature_field_is_left() {
    let mut doc = document(1, 0);
    let (first, second) = (sig(&mut doc, "First"), sig(&mut doc, "Second"));
    list_on_page(&mut doc, 1, &[first, second]);
    set_form(
        &mut doc,
        Form::Object,
        &[first, second],
        dictionary! { "SigFlags" => 3, "CO" => refs(&[first, second]) },
    );
    let base = saved(doc);
    let mut s = session(&base, None);
    let found = signature_entries(&s);
    assert_eq!(found.len(), 2);
    remove(&mut s, found[0].0);
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    assert_eq!(top_fields(&doc), vec![second]);
    let acro = acro_form(&doc);
    assert_eq!(acro.get(b"SigFlags").unwrap().as_i64().unwrap(), 3);
    assert_eq!(
        acro.get(b"CO").unwrap().as_array().unwrap(),
        &refs(&[second])
    );
    // Both: the flags go.
    remove(&mut s, found[1].0);
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    assert!(top_fields(&doc).is_empty());
    assert_eq!(
        acro_form(&doc).get(b"SigFlags").unwrap().as_i64().unwrap(),
        0
    );
}

#[test]
fn it_is_one_step_with_the_other_changes_and_a_comment_next_to_it_is_untouched() {
    let (base, _) = simple(Form::Object);
    let mut s = session(&base, None);
    let key = signature_entries(&s)[0].0;
    let link = Annot::Link(LinkAnnot {
        page: 0,
        rect: TextRect {
            x0: 20.0,
            y0: 20.0,
            x1: 80.0,
            y1: 40.0,
        },
        target: LinkDest::Uri("https://example.com".into()),
    });
    let applied = s
        .apply_group(&[
            Change {
                key: Some(key),
                after: None,
            },
            Change {
                key: None,
                after: Some(link),
            },
        ])
        .unwrap();
    assert_eq!(applied.len(), 2);
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    assert!(top_fields(&doc).is_empty());
    assert_eq!(annots_of_first_page(&doc).len(), 1, "the link");
    s.revert(&applied);
    assert!(s.tail().unwrap().bytes.is_empty());
}

/// The fake signer of the signing tests: a digest in a sequence.
struct Fake;

impl Signer for Fake {
    fn reserve(&self) -> usize {
        512
    }

    fn sign(&self, _: [&[u8]; 2]) -> Result<Vec<u8>, SignError> {
        let mut out = vec![0x30, 0x20];
        out.extend_from_slice(&[7; 32]);
        Ok(out)
    }
}

#[test]
fn the_document_is_signed_afterwards_and_a_signed_file_offers_nothing() {
    let mut doc = document(1, 0);
    let (first, second) = (sig(&mut doc, "First"), sig(&mut doc, "Second"));
    list_on_page(&mut doc, 1, &[first, second]);
    set_form(
        &mut doc,
        Form::Object,
        &[first, second],
        dictionary! { "SigFlags" => 3 },
    );
    let base = saved(doc);
    let mut s = session(&base, None);
    let key = signature_entries(&s)
        .into_iter()
        .find(|(_, f)| f.name == "First")
        .unwrap()
        .0;
    remove(&mut s, key);
    let bytes = whole(&mut s);
    assert_eq!(empty_fields(&bytes).unwrap().len(), 1);

    let spec = SignSpec {
        target: Target::Field(second),
        name: "Signer".into(),
        reason: String::new(),
        location: String::new(),
        contact: String::new(),
        time: SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000),
        certify: None,
        look: None,
    };
    let signed = seal(prepare(&bytes, None, &spec, Fake.reserve()).unwrap(), &Fake).unwrap();
    let found = signature::scan(&signed, None).unwrap().entries;
    assert_eq!(found.len(), 1);
    assert!(matches!(found[0].content, Content::Cms(_)));
    // The signed document offers nothing, whatever is on its pages.
    assert!(signature_entries(&session(&signed, None)).is_empty());
}

#[test]
fn the_listing_of_a_file_has_the_same_keys_as_the_session() {
    let (base, _) = simple(Form::Object);
    let dir = std::env::temp_dir().join(format!("mmpdfedit-sigfield-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.pdf");
    std::fs::write(&path, &base).unwrap();
    let listed = list_file(&path, None).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let s = session(&base, None);
    let keys = |annots: Vec<Listed>| -> Vec<(AnnotKey, Access)> {
        annots.into_iter().map(|l| (l.key, l.access)).collect()
    };
    assert_eq!(keys(listed.annots), keys(s.annotations()));
}

/// An inline signature value, as a signed file has it.
fn inline_value() -> Dictionary {
    dictionary! {
        "Type" => "Sig", "Filter" => "Adobe.PPKLite",
        "ByteRange" => vec![0.into(), 1.into(), 2.into(), 3.into()],
        "Contents" => Object::String(vec![0; 8], lopdf::StringFormat::Hexadecimal),
    }
}

/// A file with the empty field `Empty` and whatever `build` makes of the rest of the form: it
/// gets the document and the empty widget and returns the objects the form lists at the top.
fn with_empty(build: impl FnOnce(&mut Document, ObjectId) -> Vec<Object>) -> Vec<u8> {
    let mut doc = document(1, 0);
    let empty = sig(&mut doc, "Empty");
    list_on_page(&mut doc, 1, &[empty]);
    let top = build(&mut doc, empty);
    let root = catalog(&doc);
    change(&mut doc, root, |d| {
        d.set("AcroForm", dictionary! { "Fields" => top });
    });
    saved(doc)
}

#[test]
fn a_signature_the_checks_could_miss_still_disables_every_entry() {
    // (a) A signed field whose `/FT` is an object, with the value written inside the field.
    let a = with_empty(|doc, empty| {
        let kind = doc.add_object(Object::Name(b"Sig".to_vec()));
        let signed = sig(doc, "Signed");
        change(doc, signed, |d| {
            d.set("FT", kind);
            d.set("V", inline_value());
        });
        vec![empty.into(), signed.into()]
    });
    // (b) A parent of the type, a kid that is neither widget nor typed, with the value.
    let b = with_empty(|doc, empty| {
        let kid = doc.add_object(dictionary! {
            "T" => Object::string_literal("c"), "V" => dictionary! { "Type" => "Sig" },
        });
        let parent = doc.add_object(dictionary! {
            "T" => Object::string_literal("Parent"), "FT" => "Sig", "Kids" => refs(&[kid]),
        });
        change(doc, kid, |d| d.set("Parent", parent));
        vec![empty.into(), parent.into()]
    });
    // (c) A signed field written directly into `/Fields`, and one into `/Kids`.
    let c = with_empty(|_, empty| {
        let direct = dictionary! {
            "T" => Object::string_literal("s"), "FT" => "Sig", "V" => inline_value(),
        };
        vec![empty.into(), direct.into()]
    });
    let d = with_empty(|doc, empty| {
        let parent = doc.add_object(dictionary! {
            "T" => Object::string_literal("p"),
            "Kids" => vec![Object::Dictionary(dictionary! {
                "T" => Object::string_literal("k"), "FT" => "Sig", "V" => inline_value(),
            })],
        });
        vec![empty.into(), parent.into()]
    });
    // (d) The type of the value is an object of its own, a nested array holds it.
    let e = with_empty(|doc, empty| {
        let kind = doc.add_object(Object::Name(b"DocTimeStamp".to_vec()));
        let holder = doc.add_object(dictionary! {
            "Odd" => vec![Object::Array(vec![dictionary! { "Type" => kind }.into()])],
        });
        vec![empty.into(), holder.into()]
    });
    for (what, bytes) in [("a", a), ("b", b), ("c", c), ("d", d), ("e", e)] {
        assert!(
            signature_entries(&session(&bytes, None)).is_empty(),
            "{what}"
        );
    }
    // Without any of it the field is offered.
    let plain = with_empty(|_, empty| vec![empty.into()]);
    assert_eq!(signature_entries(&session(&plain, None)).len(), 1);
}

#[test]
fn the_flags_go_when_the_second_field_is_removed_in_a_later_session() {
    let mut doc = document(1, 0);
    let (first, second) = (sig(&mut doc, "First"), sig(&mut doc, "Second"));
    list_on_page(&mut doc, 1, &[first, second]);
    set_form(
        &mut doc,
        Form::Object,
        &[first, second],
        dictionary! { "SigFlags" => 3 },
    );
    let mut s = session(&saved(doc), None);
    let key = signature_entries(&s)[0].0;
    remove(&mut s, key);
    let once = whole(&mut s);
    let mut s = session(&once, None);
    let left = signature_entries(&s);
    assert_eq!(left.len(), 1);
    remove(&mut s, left[0].0);
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    assert!(top_fields(&doc).is_empty());
    assert_eq!(
        acro_form(&doc).get(b"SigFlags").unwrap().as_i64().unwrap(),
        0
    );
}

#[test]
fn a_form_stored_behind_objects_that_are_only_references_is_cut_completely() {
    let mut doc = document(1, 0);
    let widget = sig(&mut doc, "Approval");
    list_on_page(&mut doc, 1, &[widget]);
    let fields = doc.add_object(refs(&[widget]));
    let alias_fields = doc.add_object(Object::Reference(fields));
    let acro = doc.add_object(dictionary! { "Fields" => alias_fields, "SigFlags" => 3 });
    let alias_acro = doc.add_object(Object::Reference(acro));
    let root = catalog(&doc);
    change(&mut doc, root, |d| d.set("AcroForm", alias_acro));
    let base = saved(doc);
    let mut s = session(&base, None);
    let key = signature_entries(&s)[0].0;
    remove(&mut s, key);
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    assert!(top_fields(&doc).is_empty(), "the widget is out of the form");
    assert!(annots_of_first_page(&doc).is_empty());
    assert_eq!(
        acro_form(&doc).get(b"SigFlags").unwrap().as_i64().unwrap(),
        0
    );
}

#[test]
fn many_fields_of_one_parent_go_in_one_step() {
    let mut doc = document(1, 0);
    let parent = doc.add_object(dictionary! { "T" => Object::string_literal("all") });
    let widgets: Vec<ObjectId> = (0..1500)
        .map(|n| {
            let w = sig(&mut doc, &format!("S{n}"));
            change(&mut doc, w, |d| d.set("Parent", parent));
            w
        })
        .collect();
    change(&mut doc, parent, |d| d.set("Kids", refs(&widgets)));
    list_on_page(&mut doc, 1, &widgets);
    set_form(&mut doc, Form::Object, &[parent], Dictionary::new());
    let mut s = session(&saved(doc), None);
    let found = signature_entries(&s);
    assert_eq!(found.len(), 1500);
    let changes: Vec<Change> = found
        .iter()
        .map(|(key, _)| Change {
            key: Some(*key),
            after: None,
        })
        .collect();
    s.apply_group(&changes).unwrap();
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    assert!(top_fields(&doc).is_empty(), "the emptied parent went too");
    assert!(annots_of_first_page(&doc).is_empty());
}

#[test]
fn a_tree_that_is_not_understood_offers_nothing() {
    // A node written directly into `/Fields`.
    let direct = with_empty(|_, empty| {
        vec![
            empty.into(),
            dictionary! { "T" => Object::string_literal("d") }.into(),
        ]
    });
    assert!(signature_entries(&session(&direct, None)).is_empty());
    // A tree deeper than the limit.
    let deep = with_empty(|doc, empty| {
        let mut parent = doc.add_object(dictionary! { "T" => Object::string_literal("n0") });
        let top = parent;
        for n in 1..50 {
            let next = doc.add_object(dictionary! {
                "T" => Object::string_literal(format!("n{n}")), "Parent" => parent,
            });
            change(doc, parent, |d| d.set("Kids", refs(&[next])));
            parent = next;
        }
        change(doc, parent, |d| d.set("Kids", Vec::<Object>::new()));
        vec![empty.into(), top.into()]
    });
    assert!(signature_entries(&session(&deep, None)).is_empty());
}

#[test]
fn a_popup_named_by_a_widget_does_not_take_another_widget_with_it() {
    let mut doc = document(1, 0);
    let (first, second) = (sig(&mut doc, "First"), sig(&mut doc, "Second"));
    change(&mut doc, first, |d| d.set("Popup", second));
    list_on_page(&mut doc, 1, &[first, second]);
    set_form(&mut doc, Form::Object, &[first, second], Dictionary::new());
    let mut s = session(&saved(doc), None);
    let key = signature_entries(&s)
        .into_iter()
        .find(|(_, f)| f.name == "First")
        .unwrap()
        .0;
    remove(&mut s, key);
    assert_eq!(s.annot_count(0), 1);
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    assert_eq!(annots_of_first_page(&doc), vec![second]);
}

#[test]
fn an_xfa_form_offers_nothing() {
    let mut doc = document(1, 0);
    let widget = sig(&mut doc, "Approval");
    list_on_page(&mut doc, 1, &[widget]);
    set_form(
        &mut doc,
        Form::Object,
        &[widget],
        dictionary! { "XFA" => vec![Object::string_literal("template")] },
    );
    assert!(signature_entries(&session(&saved(doc), None)).is_empty());
}
