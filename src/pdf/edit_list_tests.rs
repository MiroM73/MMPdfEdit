//! List boxes that allow several choices (#75): how `/V` and `/I` are read and written.

use lopdf::{Document, Object, dictionary};

use super::tests::{document, font, saved, session, whole};
use super::*;
use crate::pdf::annot::{Field, FieldKind};

/// A page with one list box of four choices (the second and third have the same export value);
/// `extra` sets more keys of the field (`/V`, `/I`, `/Ff`).
fn list(extra: Dictionary) -> Vec<u8> {
    let mut doc = document(1, 0);
    let mut field = dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Ch",
        "Ff" => 2_097_152, // multi-select
        "T" => Object::string_literal("pick"),
        "Opt" => vec![
            Object::string_literal("a"),
            Object::string_literal("b"),
            Object::string_literal("b"),
            vec![Object::string_literal("d"), Object::string_literal("Delta")].into(),
        ],
        "DA" => Object::string_literal("/Helv 0 Tf 0 g"),
        "Rect" => vec![20.into(), 20.into(), 120.into(), 100.into()],
    };
    for (key, value) in extra {
        field.set(key, value);
    }
    let id = doc.add_object(field);
    let page = doc.get_pages()[&1];
    doc.get_object_mut(page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Annots", vec![Object::from(id)]);
    let acro = doc.add_object(dictionary! { "Fields" => vec![Object::from(id)] });
    let catalog = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_object_mut(catalog)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("AcroForm", acro);
    saved(doc)
}

fn read(bytes: &[u8]) -> (Field, Access) {
    let s = session(bytes, None);
    let listed = s.annotations().into_iter().next().unwrap();
    match listed.annot {
        Annot::Field(field) => (field, listed.access),
        other => panic!("{other:?}"),
    }
}

fn strings(items: &[&str]) -> Object {
    Object::Array(items.iter().map(|s| Object::string_literal(*s)).collect())
}

#[test]
fn the_selection_is_read_from_a_string_an_array_or_the_indexes() {
    let none = read(&list(dictionary! {}));
    assert_eq!((none.0.selected.clone(), none.1), (vec![], Access::Full));
    assert!(matches!(none.0.kind, FieldKind::List { multi: true, .. }));
    let one = read(&list(dictionary! { "V" => Object::string_literal("d") }));
    assert_eq!((one.0.selected, one.1), (vec![3], Access::Full));
    let two = read(&list(dictionary! { "V" => strings(&["d", "a"]) }));
    assert_eq!((two.0.selected, two.1), (vec![0, 3], Access::Full));
    // Two choices with the same export value: `/I` says which.
    let same = read(&list(dictionary! {
        "V" => strings(&["b"]), "I" => vec![Object::Integer(2)],
    }));
    assert_eq!(same.0.selected, vec![2]);
    let first = read(&list(dictionary! { "V" => strings(&["b"]) }));
    assert_eq!(first.0.selected, vec![1], "without /I the first one");
    // `/V` wins when `/I` disagrees.
    let wins = read(&list(dictionary! {
        "V" => strings(&["a"]), "I" => vec![Object::Integer(3)],
    }));
    assert_eq!(wins.0.selected, vec![0]);
}

#[test]
fn a_value_that_is_not_a_choice_keeps_the_field_read_only() {
    let (_, access) = read(&list(dictionary! { "V" => strings(&["a", "nothing"]) }));
    assert_eq!(access, Access::View);
    let (_, access) = read(&list(dictionary! { "V" => Object::Name(b"x".to_vec()) }));
    assert_eq!(access, Access::View);
    let (_, access) = read(&list(dictionary! { "Ff" => 2_097_153 }));
    assert_eq!(access, Access::View, "a read-only field");
    // A list box that does not allow several choices still shows an array only.
    let (_, access) = read(&list(dictionary! { "Ff" => 0, "V" => strings(&["a"]) }));
    assert_eq!(access, Access::View);
}

fn with_selection(field: &Field, selected: &[usize]) -> Annot {
    Annot::Field(Field {
        selected: selected.to_vec(),
        font: font().name().into(),
        ..field.clone()
    })
}

fn node(bytes: &[u8]) -> Dictionary {
    let doc = Document::load_mem(bytes).unwrap();
    doc.objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .find(|d| d.has(b"Opt"))
        .unwrap()
        .clone()
}

#[test]
fn several_choices_are_written_as_an_array_with_their_indexes_and_read_back() {
    let mut s = session(&list(dictionary! {}), None);
    let (key, field) = {
        let l = s.annotations().into_iter().next().unwrap();
        match l.annot {
            Annot::Field(f) => (l.key, f),
            _ => unreachable!(),
        }
    };
    s.apply(Some(key), Some(with_selection(&field, &[3, 0, 2][..])))
        .unwrap_err();
    s.apply(Some(key), Some(with_selection(&field, &[0, 2, 3])))
        .unwrap();
    let bytes = whole(&mut s);
    let written = node(&bytes);
    let texts = |o: &Object| -> Vec<String> {
        o.as_array()
            .unwrap()
            .iter()
            .map(|s| lopdf::decode_text_string(s).unwrap())
            .collect()
    };
    assert_eq!(texts(written.get(b"V").unwrap()), ["a", "b", "d"]);
    let indexes: Vec<i64> = written
        .get(b"I")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o.as_i64().unwrap())
        .collect();
    assert_eq!(indexes, [0, 2, 3]);
    let (again, access) = read(&bytes);
    assert_eq!((again.selected, access), (vec![0, 2, 3], Access::Full));

    // One choice is a string, none is an empty array that reads back as nothing.
    let mut s = session(&bytes, None);
    let (key, field) = {
        let l = s.annotations().into_iter().next().unwrap();
        match l.annot {
            Annot::Field(f) => (l.key, f),
            _ => unreachable!(),
        }
    };
    s.apply(Some(key), Some(with_selection(&field, &[3])))
        .unwrap();
    let bytes = whole(&mut s);
    let written = node(&bytes);
    assert_eq!(
        lopdf::decode_text_string(written.get(b"V").unwrap()).unwrap(),
        "d"
    );
    assert_eq!(read(&bytes).0.selected, vec![3]);
    let mut s = session(&bytes, None);
    s.apply(Some(key), Some(with_selection(&field, &[])))
        .unwrap();
    let bytes = whole(&mut s);
    assert_eq!(read(&bytes).0.selected, Vec::<usize>::new());
    assert!(
        node(&bytes)
            .get(b"V")
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn every_selected_row_is_highlighted_in_the_appearance() {
    let mut s = session(&list(dictionary! {}), None);
    let l = s.annotations().into_iter().next().unwrap();
    let Annot::Field(field) = l.annot else {
        unreachable!()
    };
    s.apply(Some(l.key), Some(with_selection(&field, &[0, 3])))
        .unwrap();
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    let ap = node(&whole(&mut s));
    let normal = ap
        .get(b"AP")
        .and_then(Object::as_dict)
        .and_then(|d| d.get(b"N"))
        .and_then(|o| o.as_reference())
        .unwrap();
    let stream = doc.get_object(normal).unwrap().as_stream().unwrap();
    let content = String::from_utf8_lossy(&stream.decompressed_content().unwrap()).into_owned();
    assert_eq!(content.matches("0.6 0.75 0.87 rg").count(), 2, "{content}");
}
