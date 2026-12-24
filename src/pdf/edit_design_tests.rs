//! Tests of creating, changing and deleting form fields (#122): what is written into the form, what
//! is refused, undo, and what PDFium shows. The tests that render need `pdfium.dll`.

use std::sync::Arc;

use lopdf::{Dictionary, Document, Object, Stream, dictionary};

use super::tests::{dark, document, font, look, rect, saved, session, whole};
use super::*;
use crate::pdf::annot::{Choice, Field, FieldKind};
use crate::pdf::field_design::{ButtonAction, FieldDesign, FormFont};
use crate::pdf::form;

pub(super) fn text() -> FieldKind {
    FieldKind::Text {
        multiline: false,
        password: false,
        comb: false,
        max_len: None,
    }
}

fn choices() -> Vec<Choice> {
    [("r", "Červená"), ("Green", "Green")]
        .map(|(export, label)| Choice {
            export: export.into(),
            label: label.into(),
        })
        .to_vec()
}

pub(super) fn field(name: &str, kind: FieldKind, at: TextRect) -> Field {
    Field {
        page: 0,
        rect: at,
        name: name.into(),
        group: 0,
        kind,
        value: String::new(),
        selected: Vec::new(),
        checked: false,
        font: font().name().into(),
        default: Vec::new(),
        required: false,
        export: None,
        design: Arc::new(FieldDesign {
            border: Some([0, 0, 0]),
            ..FieldDesign::default()
        }),
        tab: None,
    }
}

pub(super) fn radio(name: &str, on: &str, x: f32) -> Field {
    let kind = FieldKind::Radio {
        on: on.into(),
        clear: false,
    };
    field(name, kind, rect(x, 100.0, x + 16.0, 116.0))
}

pub(super) fn add(s: &mut EditSession, fields: Vec<Field>) -> Result<Vec<Applied>, EditError> {
    let changes: Vec<Change> = fields
        .into_iter()
        .map(|f| Change {
            key: None,
            after: Some(Annot::Field(f)),
        })
        .collect();
    s.apply_group(&changes)
}

pub(super) fn set(
    s: &mut EditSession,
    key: AnnotKey,
    after: Option<Field>,
) -> Result<Applied, EditError> {
    let change = Change {
        key: Some(key),
        after: after.map(Annot::Field),
    };
    s.apply_group(&[change]).map(|mut a| a.remove(0))
}

/// Each field with its key and access, by name.
pub(super) fn named(s: &EditSession, name: &str) -> Vec<(AnnotKey, Field, Access)> {
    s.annotations()
        .into_iter()
        .filter_map(|l| match l.annot {
            Annot::Field(f) if f.name == name => Some((l.key, f, l.access)),
            _ => None,
        })
        .collect()
}

fn acro(doc: &Document) -> &Dictionary {
    form::acro_form(doc).expect("a form")
}

pub(super) fn list<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> &'a [Object] {
    parse::get(doc, dict, key)
        .and_then(|o| o.as_array().ok())
        .map_or(&[], |a| &a[..])
}

pub(super) fn node(doc: &Document, name: &str) -> Option<Dictionary> {
    // Only what the tree reaches: a field that was deleted is still an object of the file.
    let mut stack: Vec<Object> = list(doc, acro(doc), b"Fields").to_vec();
    while let Some(o) = stack.pop() {
        let dict = doc.get_dictionary(o.as_reference().unwrap()).unwrap();
        if parse::text(doc, dict, b"T").as_deref() == Some(name) {
            return Some(dict.clone());
        }
        stack.extend(list(doc, dict, b"Kids").to_vec());
    }
    None
}

fn all_kinds() -> Vec<Field> {
    let mut button = field("Send", FieldKind::Button, rect(150.0, 20.0, 230.0, 45.0));
    button.design = Arc::new(FieldDesign {
        caption: "Odoslať".into(),
        background: Some([200, 200, 200]),
        border: Some([0, 0, 0]),
        action: ButtonAction::Uri("https://example.com/".into()),
        ..FieldDesign::default()
    });
    let mut first = field("Meno", text(), rect(20.0, 20.0, 140.0, 40.0));
    first.value = "Čučoriedka".into();
    first.required = true;
    first.design = Arc::new(FieldDesign {
        tooltip: "Vaše meno".into(),
        size: 14.0,
        color: [0, 0, 128],
        align: 2,
        font: FormFont::Times,
        ..FieldDesign::default()
    });
    let check = FieldKind::Check { on: "Áno".into() };
    let combo = FieldKind::Combo {
        choices: choices(),
        editable: true,
    };
    let several = FieldKind::List {
        choices: choices(),
        multi: true,
    };
    vec![
        first,
        field("Agree", check, rect(20.0, 50.0, 36.0, 66.0)),
        radio("Colour", "a", 20.0),
        radio("Colour", "b", 50.0),
        field("Combo", combo, rect(60.0, 50.0, 140.0, 68.0)),
        field("List", several, rect(150.0, 60.0, 230.0, 100.0)),
        button,
    ]
}

#[test]
fn every_kind_of_field_is_created_in_a_file_without_a_form() {
    let mut s = session(&saved(document(1, 0)), None);
    add(&mut s, all_kinds()).unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let form = acro(&doc);
    // The radio buttons are one field.
    assert_eq!(list(&doc, form, b"Fields").len(), 6);
    assert!(!form.has(b"NeedAppearances"));
    let fonts = parse::get(&doc, form, b"DR").unwrap().as_dict().unwrap();
    let fonts = parse::get(&doc, fonts, b"Font").unwrap().as_dict().unwrap();
    for name in ["Helv", "TiRo", "ZaDb"] {
        assert!(fonts.has(name.as_bytes()), "{name}");
    }
    let colour = node(&doc, "Colour").unwrap();
    assert_eq!(list(&doc, &colour, b"Kids").len(), 2);

    // Read again they are what was asked for.
    let again = session(&bytes, None);
    for want in all_kinds() {
        let found = named(&again, &want.name)
            .into_iter()
            .find(|(_, f, _)| f.kind == want.kind)
            .unwrap_or_else(|| panic!("{} is not there", want.name));
        let (_, got, access) = found;
        let mut design = (*want.design).clone();
        // The mark of a button is a letter of ZapfDingbats.
        let mark = match &want.kind {
            FieldKind::Check { .. } => Some("4"),
            FieldKind::Radio { .. } => Some("l"),
            _ => None,
        };
        if let Some(mark) = mark {
            design.caption = mark.into();
            design.font = FormFont::Other("ZaDb".into());
            design.base_font = Some("ZapfDingbats".into());
        }
        assert_eq!(*got.design, design, "{}", want.name);
        assert_eq!(got.value, want.value);
        assert_eq!(got.required, want.required);
        for (a, b) in [
            (got.rect.x0, want.rect.x0),
            (got.rect.y0, want.rect.y0),
            (got.rect.x1, want.rect.x1),
            (got.rect.y1, want.rect.y1),
        ] {
            assert!((a - b).abs() < 0.01, "{:?} {:?}", got.rect, want.rect);
        }
        assert_eq!(access == Access::View, want.kind == FieldKind::Button);
    }
    let base = saved(document(1, 0));
    if let (Some(before), Some(after)) = (look(&base, None, 0), look(&bytes, None, 0)) {
        assert_eq!(after.annots, 7);
        assert!(dark(&after.drawn) > dark(&before.drawn) + 500);
    }
}

#[test]
fn a_field_taken_back_leaves_the_file_as_it_was() {
    let mut s = session(&saved(document(1, 0)), None);
    let done = add(&mut s, all_kinds()).unwrap();
    for a in done.iter().rev() {
        set(&mut s, a.key, None).unwrap();
    }
    assert!(s.tail().unwrap().bytes.is_empty());
    // Redo: all of them in one step.
    let again: Vec<Change> = done
        .iter()
        .map(|a| Change {
            key: Some(a.key),
            after: a.after.clone(),
        })
        .collect();
    s.apply_group(&again).unwrap();
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    assert_eq!(list(&doc, acro(&doc), b"Fields").len(), 6);
}

#[test]
fn a_new_field_is_filled_like_any_other() {
    let mut s = session(&saved(document(1, 0)), None);
    add(&mut s, all_kinds()).unwrap();
    let (key, mut f, _) = named(&s, "Meno").remove(0);
    f.value = "Jahoda".into();
    assert!(!s.designs(Some(key), Some(&Annot::Field(f.clone()))));
    set(&mut s, key, Some(f)).unwrap();
    let (key, mut b, _) = named(&s, "Colour").remove(1);
    b.checked = true;
    set(&mut s, key, Some(b)).unwrap();
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    let value = |name: &str| node(&doc, name).unwrap().get(b"V").unwrap().clone();
    assert_eq!(lopdf::decode_text_string(&value("Meno")).unwrap(), "Jahoda");
    assert_eq!(value("Colour").as_name().unwrap(), b"b");
}

#[test]
fn names_are_unique_and_a_radio_button_joins_its_group() {
    let mut s = session(&saved(document(1, 0)), None);
    let at = rect(20.0, 20.0, 80.0, 40.0);
    add(&mut s, vec![field("One", text(), at)]).unwrap();
    for bad in ["One", "", "  ", "a.b", "a\nb"] {
        assert!(
            matches!(
                add(&mut s, vec![field(bad, text(), at)]),
                Err(EditError::FieldName(_))
            ),
            "{bad:?}"
        );
    }
    // Nothing of a refused group stays.
    let both = vec![field("Two", text(), at), field("One", text(), at)];
    assert!(add(&mut s, both).is_err());
    assert!(named(&s, "Two").is_empty());
    // A radio button cannot join a text field.
    assert!(add(&mut s, vec![radio("One", "x", 20.0)]).is_err());

    add(&mut s, vec![radio("R", "x", 20.0)]).unwrap();
    add(&mut s, vec![radio("R", "y", 40.0)]).unwrap();
    assert!(add(&mut s, vec![radio("R", "y", 60.0)]).is_err());
    let group = named(&s, "R");
    assert_eq!(group.len(), 2);
    assert_eq!(group[0].1.group, group[1].1.group);
    // Renaming one button only would tear the group apart.
    let (key, mut one, _) = group[0].clone();
    one.name = "Q".into();
    assert_eq!(
        set(&mut s, key, Some(one)).unwrap_err(),
        EditError::NotEditable
    );
    // All of them together.
    let all: Vec<Change> = group
        .into_iter()
        .map(|(key, mut f, _)| {
            f.name = "Q".into();
            Change {
                key: Some(key),
                after: Some(Annot::Field(f)),
            }
        })
        .collect();
    s.apply_group(&all).unwrap();
    assert_eq!(named(&s, "Q").len(), 2);
}

/// A file of another program: a group `person` with the text field `name` (a dashed border, a font
/// of the file, a key of its own) and radio buttons with export values in `/Opt`.
pub(super) fn foreign() -> Vec<u8> {
    let mut doc = document(1, 0);
    let picture = |doc: &mut Document| {
        doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 20.into(), 20.into()],
            },
            b"0 0 20 20 re f".to_vec(),
        ))
    };
    let (person, shape) = (doc.new_object_id(), doc.new_object_id());
    let ap = picture(&mut doc);
    let name = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "Parent" => person,
        "T" => Object::string_literal("name"), "V" => Object::string_literal("old"),
        // Do not check the spelling: a flag the program does not know.
        "Ff" => 1 << 22,
        "DA" => Object::string_literal("/F7 11 Tf 0 g"),
        "Rect" => vec![20.into(), 150.into(), 120.into(), 170.into()],
        "MK" => dictionary! { "BC" => vec![0.into()] },
        "BS" => dictionary! { "W" => 2, "S" => "D", "D" => vec![3.into()] },
        "AP" => dictionary! { "N" => ap },
        "Custom" => 7,
    });
    doc.objects.insert(
        person,
        dictionary! { "T" => Object::string_literal("person"), "Kids" => vec![name.into()] }.into(),
    );
    let kids: Vec<Object> = (0..3i64)
        .map(|i| {
            let on = picture(&mut doc);
            let mut normal = dictionary! {};
            normal.set(i.to_string(), on);
            let x = 20 + i * 30;
            doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "Parent" => shape,
                "AS" => if i == 1 { "1" } else { "Off" },
                "AP" => dictionary! { "N" => normal },
                "Rect" => vec![x.into(), 60.into(), (x + 20).into(), 80.into()],
            })
            .into()
        })
        .collect();
    let exports = ["circle", "square", "star"].map(Object::string_literal);
    doc.objects.insert(
        shape,
        dictionary! {
            "FT" => "Btn", "Ff" => 32768 + 16384, "T" => Object::string_literal("shape"),
            "V" => "1", "Kids" => kids.clone(), "Opt" => exports.to_vec(),
        }
        .into(),
    );
    let page = doc.get_pages()[&1];
    let mut annots = vec![Object::Reference(name)];
    annots.extend(kids);
    doc.get_dictionary_mut(page).unwrap().set("Annots", annots);
    let fields = doc.add_object(Object::Array(vec![person.into(), shape.into()]));
    let form = dictionary! { "Fields" => fields };
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_dictionary_mut(root).unwrap().set("AcroForm", form);
    saved(doc)
}

#[test]
fn moving_a_field_of_another_program_keeps_everything_else() {
    let mut s = session(&foreign(), None);
    let (key, mut f, _) = named(&s, "person.name").remove(0);
    let before = node(&Document::load_mem(&foreign()).unwrap(), "name").unwrap();
    f.rect.x0 += 30.0;
    f.rect.x1 += 30.0;
    // No font is needed: the picture stays.
    f.font = String::new();
    set(&mut s, key, Some(f)).unwrap();
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    let after = node(&doc, "name").unwrap();
    let mut same = after.clone();
    same.set("Rect", before.get(b"Rect").unwrap().clone());
    same.set("V", before.get(b"V").unwrap().clone());
    assert_eq!(same, before);
    let moved = parse::rectangle(&doc, after.get(b"Rect").unwrap()).unwrap();
    assert!((moved.x0 - 50.0).abs() < 0.01 && (moved.y0 - 150.0).abs() < 0.01);
}

#[test]
fn a_changed_property_writes_only_its_keys() {
    let mut s = session(&foreign(), None);
    let (key, mut f, _) = named(&s, "person.name").remove(0);
    assert_eq!(f.design.font, FormFont::Other("F7".into()));
    f.font = font().name().into();
    f.name = "person.surname".into();
    f.design = Arc::new(FieldDesign {
        background: Some([255, 255, 0]),
        read_only: true,
        ..(*f.design).clone()
    });
    set(&mut s, key, Some(f.clone())).unwrap();
    // A read-only field cannot be filled, but it can be designed.
    let (_, now, access) = named(&s, "person.surname").remove(0);
    assert_eq!(access, Access::View);
    let filled = Field {
        value: "x".into(),
        ..now.clone()
    };
    assert_eq!(
        set(&mut s, key, Some(filled)).unwrap_err(),
        EditError::NotEditable
    );
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    let dict = node(&doc, "surname").unwrap();
    assert_eq!(dict.get(b"Ff").unwrap().as_i64().unwrap(), (1 << 22) | 1);
    assert_eq!(dict.get(b"Custom").unwrap().as_i64().unwrap(), 7);
    let border = dict.get(b"BS").unwrap().as_dict().unwrap();
    assert_eq!(border.get(b"S").unwrap().as_name().unwrap(), b"D");
    assert!(
        parse::text(&doc, &dict, b"DA")
            .unwrap()
            .starts_with("/F7 11 Tf")
    );
    assert!(node(&doc, "person").is_some());
    // The part above the last dot is not this field's.
    f.name = "other.surname".into();
    assert!(matches!(
        set(&mut s, key, Some(f)),
        Err(EditError::FieldName(_))
    ));
}

#[test]
fn export_values_follow_the_buttons_of_a_group() {
    let mut s = session(&foreign(), None);
    let group = named(&s, "shape");
    assert_eq!(group[1].1.export.as_deref(), Some("square"));
    // The button that is on goes, a new one comes.
    set(&mut s, group[1].0, None).unwrap();
    add(&mut s, vec![radio("shape", "hexagon", 150.0)]).unwrap();
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    let shape = node(&doc, "shape").unwrap();
    assert_eq!(list(&doc, &shape, b"Kids").len(), 3);
    let exports: Vec<String> = list(&doc, &shape, b"Opt")
        .iter()
        .map(|o| lopdf::decode_text_string(o).unwrap())
        .collect();
    assert_eq!(exports, ["circle", "star", "hexagon"]);
    assert_eq!(shape.get(b"V").unwrap().as_name().unwrap(), b"Off");
    assert_eq!(list(&doc, acro(&doc), b"Fields").len(), 2);
    // Without its buttons the group is not in the form.
    let mut s = session(&foreign(), None);
    for (key, ..) in named(&s, "shape") {
        set(&mut s, key, None).unwrap();
    }
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    assert!(node(&doc, "shape").is_none());
    assert!(node(&doc, "name").is_some());
}

#[test]
fn a_signed_document_and_an_xfa_form_are_not_designed() {
    let with = |change: &dyn Fn(&mut Document)| {
        let mut doc = Document::load_mem(&foreign()).unwrap();
        change(&mut doc);
        session(&saved(doc), None)
    };
    let root = |doc: &Document| doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let mut signed = with(&|doc| {
        doc.add_object(dictionary! { "Type" => "Sig", "ByteRange" => vec![0.into()] });
    });
    let mut xfa = with(&|doc| {
        let root = root(doc);
        let catalog = doc.get_dictionary_mut(root).unwrap();
        let form = catalog.get_mut(b"AcroForm").unwrap();
        form.as_dict_mut().unwrap().set("XFA", 1);
    });
    for (s, lock) in [(&mut signed, FormLock::Signed), (&mut xfa, FormLock::Xfa)] {
        let refused = EditError::FormLocked(lock);
        let new = field("New", text(), rect(10.0, 10.0, 60.0, 30.0));
        assert_eq!(add(s, vec![new]).unwrap_err(), refused);
        let (key, mut f, _) = named(s, "person.name").remove(0);
        assert_eq!(set(s, key, None).unwrap_err(), refused);
        // Filling goes on as before.
        f.value = "new".into();
        f.font = font().name().into();
        set(s, key, Some(f)).unwrap();
    }
}

#[test]
fn a_field_on_a_turned_page_is_upright_and_stays_in_its_place() {
    for degrees in [90, 180, 270] {
        let mut s = session(&saved(document(1, degrees)), None);
        let at = rect(20.0, 30.0, 90.0, 50.0);
        add(&mut s, vec![field("T", text(), at)]).unwrap();
        let bytes = whole(&mut s);
        let doc = Document::load_mem(&bytes).unwrap();
        assert_eq!(
            i64::from(form::widget_turn(&doc, &node(&doc, "T").unwrap())),
            degrees
        );
        let got = named(&session(&bytes, None), "T").remove(0).1.rect;
        assert!((got.x0 - at.x0).abs() < 0.01 && (got.y1 - at.y1).abs() < 0.01);
    }
    // Turned after it was made: it goes with the page, is filled, but not moved.
    let mut s = session(&saved(document(1, 0)), None);
    let at = rect(20.0, 30.0, 90.0, 50.0);
    add(&mut s, vec![field("T", text(), at)]).unwrap();
    s.apply_pages(&PageOp::Rotate {
        pages: vec![0],
        quarters: 1,
    })
    .unwrap();
    let (key, mut f, _) = named(&s, "T").remove(0);
    assert!((f.rect.y1 - f.rect.y0 - 70.0).abs() < 0.01, "{:?}", f.rect);
    f.value = "x".into();
    set(&mut s, key, Some(f.clone())).unwrap();
    f.name = "U".into();
    assert_eq!(
        set(&mut s, key, Some(f.clone())).unwrap_err(),
        EditError::NotEditable
    );
    let shown = named(&session(&whole(&mut s), None), "T").remove(0).1;
    assert!((shown.rect.x0 - f.rect.x0).abs() < 0.01, "{:?}", shown.rect);
    assert_eq!(shown.value, "x");
}

#[test]
fn a_new_field_on_a_deleted_page_is_not_in_the_form() {
    let mut s = session(&saved(document(2, 0)), None);
    let at = rect(20.0, 30.0, 90.0, 50.0);
    let mut second = field("Second", text(), at);
    second.page = 1;
    add(&mut s, vec![field("First", text(), at), second]).unwrap();
    s.apply_pages(&PageOp::Delete { pages: vec![1] }).unwrap();
    let doc = Document::load_mem(&whole(&mut s)).unwrap();
    assert!(node(&doc, "First").is_some());
    assert!(node(&doc, "Second").is_none());
}
