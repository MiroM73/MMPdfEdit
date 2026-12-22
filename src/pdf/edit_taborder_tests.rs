//! Tests of the tab order of the fields of a page (#122): read from `/Annots` for `/Tabs /W` and
//! `/A`, written as the order of the widgets in the places widgets have, the rest of `/Annots`
//! left alone, nothing written when nothing differs.

use std::collections::BTreeMap;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use super::design_tests::{add, field, named, set, text};
use super::tests::{document, rect, saved, session, whole};
use super::*;

struct Built {
    bytes: Vec<u8>,
}

fn widget(page: ObjectId, name: &str, x: f32, flags: i64) -> Dictionary {
    dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "F" => flags,
        "T" => Object::string_literal(name),
        "Rect" => vec![x.into(), 20.into(), (x + 40.0).into(), 40.into()],
        "P" => page,
    }
}

/// One page with the widgets A, B, a hidden H and C, a sticky note N between A and B, and
/// (`direct`) a widget D written directly into `/Annots`: `A N B H C D`. The array is an object of
/// its own with `indirect`.
fn build(tabs: Option<&str>, indirect: bool, direct: bool) -> Built {
    let mut doc = document(1, 0);
    let page = *doc.get_pages().values().next().unwrap();
    let mut ids: BTreeMap<&str, ObjectId> = BTreeMap::new();
    for (name, x, flags) in [
        ("A", 10.0, 4),
        ("B", 60.0, 4),
        ("H", 110.0, 2),
        ("C", 160.0, 4),
    ] {
        let dict = widget(page, name, x, flags);
        ids.insert(name, doc.add_object(dict));
    }
    let note = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text", "Contents" => Object::string_literal("n"),
        "Rect" => vec![200.into(), 20.into(), 220.into(), 40.into()],
    });
    ids.insert("N", note);
    let mut annots: Vec<Object> = ["A", "N", "B", "H", "C"]
        .iter()
        .map(|n| Object::Reference(ids[n]))
        .collect();
    if direct {
        annots.push(widget(page, "D", 210.0, 4).into());
    }
    let fields: Vec<Object> = ["A", "B", "H", "C"]
        .iter()
        .map(|n| Object::Reference(ids[n]))
        .collect();
    let form = doc.add_object(dictionary! { "Fields" => fields });
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_dictionary_mut(root).unwrap().set("AcroForm", form);
    let annots: Object = if indirect {
        Object::Reference(doc.add_object(Object::Array(annots)))
    } else {
        Object::Array(annots)
    };
    let dict = doc.get_dictionary_mut(page).unwrap();
    dict.set("Annots", annots);
    if let Some(tabs) = tabs {
        dict.set("Tabs", Object::Name(tabs.as_bytes().to_vec()));
    }
    Built { bytes: saved(doc) }
}

/// The names in the `/Annots` of the first page, `note` for the sticky note.
fn order(bytes: &[u8]) -> Vec<String> {
    let doc = Document::load_mem(bytes).unwrap();
    let page = *doc.get_pages().values().next().unwrap();
    let page = doc.get_dictionary(page).unwrap();
    let list = parse::get(&doc, page, b"Annots")
        .unwrap()
        .as_array()
        .unwrap();
    list.iter()
        .map(|o| {
            let dict = parse::resolve(&doc, o).unwrap().as_dict().unwrap();
            parse::text(&doc, dict, b"T").unwrap_or_else(|| "note".into())
        })
        .collect()
}

fn tabs_of(bytes: &[u8]) -> Option<Vec<u8>> {
    let doc = Document::load_mem(bytes).unwrap();
    let page = *doc.get_pages().values().next().unwrap();
    let page = doc.get_dictionary(page).unwrap();
    Some(page.get(b"Tabs").ok()?.as_name().ok()?.to_vec())
}

fn numbered(s: &EditSession, name: &str) -> Option<u32> {
    named(s, name).remove(0).1.tab
}

/// Asks for these numbers as one step, as the Tab Order tool does.
fn retab(s: &mut EditSession, numbers: &[(&str, Option<u32>)]) -> Result<(), EditError> {
    let changes: Vec<Change> = numbers
        .iter()
        .map(|&(name, tab)| {
            let (key, mut f, _) = named(s, name).remove(0);
            f.tab = tab;
            Change {
                key: Some(key),
                after: Some(Annot::Field(f)),
            }
        })
        .collect();
    s.apply_group(&changes).map(|_| ())
}

#[test]
fn the_numbers_are_read_only_for_a_page_that_tabs_by_widgets_or_annotations() {
    for (tabs, numbers) in [
        (Some("W"), Some([0, 1, 3])),
        (Some("A"), Some([0, 1, 3])),
        (Some("S"), None),
        (Some("R"), None),
        (None, None),
    ] {
        let s = session(&build(tabs, false, false).bytes, None);
        let got = ["A", "B", "C"].map(|n| numbered(&s, n));
        // The hidden widget is counted: C is the fourth widget.
        assert_eq!(got, numbers.map_or([None; 3], |n| n.map(Some)), "{tabs:?}");
    }
}

#[test]
fn a_new_order_moves_the_widgets_among_their_places_only() {
    for tabs in [None, Some("S"), Some("W")] {
        let built = build(tabs, false, false);
        let mut s = session(&built.bytes, None);
        retab(&mut s, &[("A", Some(1)), ("B", Some(2)), ("C", Some(0))]).unwrap();
        let bytes = whole(&mut s);
        // The note and the hidden widget stay where they were.
        assert_eq!(order(&bytes), ["C", "note", "A", "H", "B"], "{tabs:?}");
        assert_eq!(tabs_of(&bytes).as_deref(), Some(&b"W"[..]));
        // No widget is written again: the update has no dictionary of one.
        let tail = &bytes[built.bytes.len()..];
        assert!(
            !String::from_utf8_lossy(tail).contains("Widget"),
            "{tabs:?}"
        );
        // Read again, the numbers are the places in the array (the hidden widget counts).
        let again = session(&bytes, None);
        assert_eq!(
            ["C", "A", "B"].map(|n| numbered(&again, n)),
            [Some(0), Some(1), Some(3)]
        );
    }
}

#[test]
fn going_back_to_the_order_of_the_file_writes_nothing() {
    let built = build(Some("W"), false, false);
    let mut s = session(&built.bytes, None);
    retab(&mut s, &[("A", Some(5)), ("B", Some(4))]).unwrap();
    assert!(!s.tail().unwrap().bytes.is_empty());
    retab(&mut s, &[("A", Some(0)), ("B", Some(1))]).unwrap();
    assert!(s.tail().unwrap().bytes.is_empty());
    // A page without an order: numbers and back.
    let mut s = session(&build(None, false, false).bytes, None);
    retab(&mut s, &[("A", Some(0)), ("B", Some(1)), ("C", Some(2))]).unwrap();
    let bytes = whole(&mut s);
    // The order is the same, the page now says so.
    assert_eq!(order(&bytes), ["A", "note", "B", "H", "C"]);
    assert_eq!(tabs_of(&bytes).as_deref(), Some(&b"W"[..]));
    retab(&mut s, &[("A", None), ("B", None), ("C", None)]).unwrap();
    assert!(s.tail().unwrap().bytes.is_empty());
}

#[test]
fn a_page_that_says_annotations_keeps_it() {
    let mut s = session(&build(Some("A"), false, false).bytes, None);
    retab(&mut s, &[("A", Some(9))]).unwrap();
    let bytes = whole(&mut s);
    assert_eq!(order(&bytes), ["B", "note", "C", "H", "A"]);
    assert_eq!(tabs_of(&bytes).as_deref(), Some(&b"A"[..]));
}

#[test]
fn the_array_of_annotations_may_be_an_object_and_hold_a_widget_itself() {
    for indirect in [false, true] {
        let built = build(Some("W"), indirect, true);
        let mut s = session(&built.bytes, None);
        // D is written inside the array: the fifth widget, after the hidden one.
        assert_eq!(numbered(&s, "D"), Some(4));
        retab(
            &mut s,
            &[
                ("D", Some(0)),
                ("A", Some(1)),
                ("B", Some(2)),
                ("C", Some(3)),
            ],
        )
        .unwrap();
        let bytes = whole(&mut s);
        assert_eq!(
            order(&bytes),
            ["D", "note", "A", "H", "B", "C"],
            "indirect {indirect}"
        );
        // The widget inside the array stays a direct dictionary.
        let doc = Document::load_mem(&bytes).unwrap();
        let page = *doc.get_pages().values().next().unwrap();
        let page = doc.get_dictionary(page).unwrap();
        let list = parse::get(&doc, page, b"Annots")
            .unwrap()
            .as_array()
            .unwrap();
        assert!(matches!(list[0], Object::Dictionary(_)));
    }
}

#[test]
fn deleted_and_new_fields_take_part_in_the_order() {
    let built = build(Some("W"), false, false);
    let mut s = session(&built.bytes, None);
    let (key, ..) = named(&s, "B").remove(0);
    set(&mut s, key, None).unwrap();
    // Taking a field out does not touch the order of the rest.
    assert_eq!(order(&whole(&mut s)), ["A", "note", "H", "C"]);
    // A new field with a number between A and C goes between them.
    let mut new = field("New", text(), rect(20.0, 100.0, 80.0, 120.0));
    new.tab = Some(2);
    add(&mut s, vec![new]).unwrap();
    assert_eq!(order(&whole(&mut s)), ["A", "note", "H", "New", "C"]);
    // One without a number comes after the numbered ones.
    let last = field("Last", text(), rect(20.0, 130.0, 80.0, 150.0));
    add(&mut s, vec![last]).unwrap();
    assert_eq!(
        order(&whole(&mut s)),
        ["A", "note", "H", "New", "C", "Last"]
    );
}

#[test]
fn a_page_turned_in_the_session_can_be_numbered() {
    let mut s = session(&build(Some("W"), false, false).bytes, None);
    s.apply_pages(&PageOp::Rotate {
        pages: vec![0],
        quarters: 1,
    })
    .unwrap();
    // Moving or resizing there is refused, the order is not a place.
    retab(&mut s, &[("A", Some(7)), ("C", Some(0))]).unwrap();
    let bytes = whole(&mut s);
    assert_eq!(order(&bytes), ["C", "note", "B", "H", "A"]);
    let doc = Document::load_mem(&bytes).unwrap();
    let page = *doc.get_pages().values().next().unwrap();
    let rotate = doc.get_dictionary(page).unwrap().get(b"Rotate").unwrap();
    assert_eq!(rotate.as_i64().unwrap(), 90);
}

#[test]
fn a_number_is_a_design_change_but_draws_nothing() {
    let mut s = session(&build(Some("W"), false, false).bytes, None);
    let (key, mut f, _) = named(&s, "A").remove(0);
    let before = f.clone();
    f.tab = Some(8);
    assert!(s.designs(Some(key), Some(&Annot::Field(f.clone()))));
    assert!(f.same_picture(&before));
    assert!(f.same_but_tab(&before));
    set(&mut s, key, Some(f)).unwrap();
    // Filling the field afterwards still works and changes only its value.
    let (key, mut g, _) = named(&s, "A").remove(0);
    g.value = "x".into();
    assert!(!s.designs(Some(key), Some(&Annot::Field(g))));
}

#[test]
fn a_signed_form_does_not_change_its_order() {
    // A file with a signature field that is signed refuses designing; so it does the order.
    let mut doc = document(1, 0);
    let page = *doc.get_pages().values().next().unwrap();
    let w = doc.add_object(widget(page, "A", 10.0, 4));
    let sig = doc.add_object(Stream::new(Dictionary::new(), b"x".to_vec()));
    let field = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "T" => Object::string_literal("S"),
        "Rect" => vec![0.into(), 0.into(), 0.into(), 0.into()],
        "V" => dictionary! { "Type" => "Sig", "Contents" => Object::string_literal("x") },
        "Extra" => sig,
    });
    let form = doc.add_object(dictionary! { "Fields" => vec![Object::Reference(w), field.into()] });
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_dictionary_mut(root).unwrap().set("AcroForm", form);
    doc.get_dictionary_mut(page).unwrap().set(
        "Annots",
        vec![Object::Reference(w), Object::Reference(field)],
    );
    doc.get_dictionary_mut(page)
        .unwrap()
        .set("Tabs", Object::Name(b"W".to_vec()));
    let mut s = session(&saved(doc), None);
    let result = retab(&mut s, &[("A", Some(3))]);
    assert_eq!(result, Err(EditError::FormLocked(FormLock::Signed)));
}
