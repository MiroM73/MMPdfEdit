//! Tests of form data (#123) on real documents: the values read from a form, put into a blank copy
//! through the editing layer, saved and read again; the import rules; Reset Form; Clear Field; the
//! flattened copy. The tests that render are skipped without `pdfium.dll`.

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use super::tests::{document, font, look, saved, session, whole};
use super::write::utf16;
use super::*;
use crate::editing::{DocEdit, FieldOp, FormFill, FormReport, Out, Phase};
use crate::pdf::annot::{Annot, Field};
use crate::pdf::formdata::{self, Entry, FormData, Format};

const SLOVAK: &str = "Čťľňĺŕôžšď";

pub(super) fn boxed(a: i64, b: i64, c: i64, d: i64) -> Vec<Object> {
    vec![a.into(), b.into(), c.into(), d.into()]
}

pub(super) fn stream(doc: &mut Document, content: &str) -> ObjectId {
    doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 20.into(), 20.into()],
        },
        content.as_bytes().to_vec(),
    ))
}

fn strings(values: &[&str]) -> Object {
    Object::Array(values.iter().map(|v| utf16(v)).collect())
}

/// A page of 300 x 200 with one field of every kind. `filled`: with values, else blank. The
/// text fields have no appearance of their own: filling writes it.
pub(super) fn form(filled: bool) -> Vec<u8> {
    let mut doc = document(1, 0);
    let value = |on: Object| if filled { Some(on) } else { None };
    let mut fields: Vec<Object> = Vec::new();
    let mut widgets: Vec<Object> = Vec::new();
    // A merged field and widget.
    fn add(
        doc: &mut Document,
        fields: &mut Vec<Object>,
        widgets: &mut Vec<Object>,
        dict: Dictionary,
    ) {
        let id = doc.add_object(dict);
        fields.push(id.into());
        widgets.push(id.into());
    }
    let text = |name: &str, flags: i64, y: i64| {
        dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
            "T" => Object::string_literal(name), "Ff" => flags,
            "DA" => Object::string_literal("/Helv 11 Tf 0 g"),
            "Rect" => boxed(20, y, 200, y + 18),
        }
    };
    let mut name = text("name", 0, 170);
    name.set("MaxLen", 20);
    name.set("DV", utf16("dflt"));
    if let Some(v) = value(utf16(SLOVAK)) {
        name.set("V", v);
    }
    add(&mut doc, &mut fields, &mut widgets, name);
    let mut notes = text("notes", 1 << 12, 145);
    notes.set("Rect", boxed(20, 125, 200, 160));
    if let Some(v) = value(utf16("line1\nline2")) {
        notes.set("V", v);
    }
    add(&mut doc, &mut fields, &mut widgets, notes);
    let mut pin = text("pin", 1 << 13, 105);
    if let Some(v) = value(utf16("secret")) {
        pin.set("V", v);
    }
    add(&mut doc, &mut fields, &mut widgets, pin);
    let mut id = text("id", 1 << 1, 85);
    if let Some(v) = value(utf16("R-1")) {
        id.set("V", v);
    }
    add(&mut doc, &mut fields, &mut widgets, id);
    let mut locked = text("locked", 1, 65);
    locked.set("V", utf16("orig"));
    let shown = stream(&mut doc, "0 0 20 20 re f");
    locked.set("AP", dictionary! { "N" => shown });
    add(&mut doc, &mut fields, &mut widgets, locked);

    let (yes, off) = (stream(&mut doc, "0 0 20 20 re f"), stream(&mut doc, ""));
    let mut agree = dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Btn",
        "T" => Object::string_literal("agree"),
        "AS" => if filled { "Yes" } else { "Off" },
        "AP" => dictionary! { "N" => dictionary! { "Yes" => yes, "Off" => off } },
        "Rect" => boxed(220, 170, 240, 190),
    };
    if filled {
        agree.set("V", Object::Name(b"Yes".to_vec()));
    }
    add(&mut doc, &mut fields, &mut widgets, agree);

    let radio = doc.new_object_id();
    let mut kids = Vec::new();
    for (state, x) in [("A", 220), ("B", 250)] {
        let (on, off) = (stream(&mut doc, "0 0 20 20 re f"), stream(&mut doc, ""));
        let mut normal = dictionary! { "Off" => off };
        normal.set(state, on);
        let shown = if filled && state == "B" { state } else { "Off" };
        let kid = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "Parent" => radio, "AS" => shown,
            "AP" => dictionary! { "N" => normal },
            "Rect" => boxed(x, 140, x + 20, 160),
        });
        kids.push(Object::from(kid));
        widgets.push(kid.into());
    }
    doc.objects.insert(
        radio,
        dictionary! {
            "FT" => "Btn", "Ff" => 1 << 15, "T" => Object::string_literal("shape"),
            "V" => Object::Name(if filled { b"B".to_vec() } else { b"Off".to_vec() }),
            "DV" => Object::Name(b"A".to_vec()), "Kids" => kids,
        }
        .into(),
    );
    fields.push(radio.into());

    let mut combo = dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Ch", "Ff" => 1 << 17,
        "T" => Object::string_literal("colour"),
        "Opt" => vec![
            Object::string_literal("Red"),
            vec![Object::string_literal("g"), Object::string_literal("Green")].into(),
        ],
        "DV" => Object::string_literal("Red"),
        "DA" => Object::string_literal("/Helv 0 Tf 0 g"),
        "Rect" => boxed(220, 100, 290, 118),
    };
    if let Some(v) = value(utf16("g")) {
        combo.set("V", v);
    }
    add(&mut doc, &mut fields, &mut widgets, combo);

    let choices = |a: &str, b: &str, c: &str| {
        Object::Array(
            [a, b, c]
                .iter()
                .map(|v| Object::string_literal(*v))
                .collect(),
        )
    };
    let mut tags = dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Ch", "Ff" => 1 << 21,
        "T" => Object::string_literal("tags"), "Opt" => choices("a", "b", "c"),
        "DV" => strings(&["b"]),
        "DA" => Object::string_literal("/Helv 10 Tf 0 g"),
        "Rect" => boxed(220, 40, 290, 90),
    };
    if filled {
        tags.set("V", strings(&["a", "c"]));
        tags.set("I", vec![Object::Integer(0), Object::Integer(2)]);
    }
    add(&mut doc, &mut fields, &mut widgets, tags);

    let mut size = dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Ch", "Ff" => 0,
        "T" => Object::string_literal("size"), "Opt" => choices("S", "M", "L"),
        "DA" => Object::string_literal("/Helv 10 Tf 0 g"),
        "Rect" => boxed(20, 20, 100, 60),
    };
    if let Some(v) = value(utf16("M")) {
        size.set("V", v);
    }
    add(&mut doc, &mut fields, &mut widgets, size);

    // Two fields below one parent: `address.street`, `address.city`.
    let address = doc.new_object_id();
    let mut parts = Vec::new();
    for (part, y) in [("street", 20), ("city", 40)] {
        let mut dict = text(part, 0, y);
        dict.set("Rect", boxed(110, y, 210, y + 18));
        dict.set("Parent", address);
        if let Some(v) = value(utf16(if part == "city" {
            "Košice"
        } else {
            "Hlavná 1"
        })) {
            dict.set("V", v);
        }
        let kid = doc.add_object(dict);
        parts.push(Object::from(kid));
        widgets.push(kid.into());
    }
    doc.objects.insert(
        address,
        dictionary! { "T" => Object::string_literal("address"), "Kids" => parts }.into(),
    );
    fields.push(address.into());

    let go = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Btn", "Ff" => 1 << 16,
        "T" => Object::string_literal("go"), "Rect" => boxed(250, 5, 290, 18),
    });
    fields.push(go.into());
    widgets.push(go.into());

    let page = doc.get_pages()[&1];
    doc.get_object_mut(page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Annots", widgets);
    let acro = doc.add_object(dictionary! {
        "Fields" => fields,
        "DR" => dictionary! { "Font" => dictionary! {} },
    });
    let catalog = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_object_mut(catalog)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("AcroForm", acro);
    saved(doc)
}

pub(super) fn data_of(bytes: &[u8]) -> FormData {
    formdata::collect(&Document::load_mem(bytes).unwrap())
}

/// Name and values of every entry, to compare.
pub(super) fn pairs(data: &FormData) -> Vec<(String, Vec<String>)> {
    data.entries
        .iter()
        .map(|e| (e.name.clone(), e.values.clone()))
        .collect()
}

pub(super) fn pair(name: &str, values: &[&str]) -> (String, Vec<String>) {
    (
        name.to_owned(),
        values.iter().map(|v| (*v).to_owned()).collect(),
    )
}

/// A `DocEdit` ready on the session, as the program has it.
pub(super) fn editing(session: &EditSession) -> DocEdit {
    let mut edit = DocEdit::default();
    edit.ready(EditInfo {
        annots: session.annotations(),
        ..EditInfo::default()
    });
    edit
}

/// Sends what `edit` asks for to the session; how many requests (steps of the history) it was.
pub(super) fn run(edit: &mut DocEdit, session: &mut EditSession) -> usize {
    let outs = edit.take_outbox(|_| None);
    for out in &outs {
        let Out::Apply { changes } = out else {
            panic!("not a group of changes: {out:?}");
        };
        for change in changes {
            session
                .apply(change.key, change.after.clone())
                .expect("the change is allowed");
        }
    }
    outs.len()
}

pub(super) fn fill_of(data: FormData) -> FormFill {
    FormFill {
        data,
        extra_rows: 0,
        font: font().name().into(),
    }
}

/// `data` put into `base`: the file written, and what the import said.
pub(super) fn import_into(base: &[u8], data: FormData) -> (Vec<u8>, FormReport, usize) {
    let mut session = session(base, None);
    let mut edit = editing(&session);
    edit.fill_form(fill_of(data));
    let steps = run(&mut edit, &mut session);
    let report = edit.take_form_report().expect("a report");
    (whole(&mut session), report, steps)
}

pub(super) fn entry(name: &str, values: &[&str]) -> Entry {
    Entry {
        name: name.into(),
        values: values.iter().map(|v| (*v).to_owned()).collect(),
        button: false,
    }
}

#[test]
fn the_values_of_every_kind_of_field_are_read() {
    let data = data_of(&form(true));
    assert_eq!(
        pairs(&data),
        [
            pair("name", &[SLOVAK]),
            pair("notes", &["line1\nline2"]),
            pair("id", &["R-1"]),
            pair("locked", &["orig"]),
            pair("agree", &["Yes"]),
            pair("shape", &["B"]),
            pair("colour", &["g"]),
            pair("tags", &["a", "c"]),
            pair("size", &["M"]),
            pair("address.street", &["Hlavná 1"]),
            pair("address.city", &["Košice"]),
        ],
        "no password field, no push button"
    );
    assert!(data.entries[4].button && data.entries[5].button);
    let blank = data_of(&form(false));
    assert_eq!(blank.entries[0].values, [""]);
    assert_eq!(blank.entries[4].values, ["Off"]);
    assert_eq!(blank.entries[5].values, ["Off"]);
    assert!(blank.entries[7].values.is_empty(), "nothing selected");
}

#[test]
fn what_is_exported_comes_back_into_a_blank_copy_in_every_format() {
    let filled = data_of(&form(true));
    for format in [Format::Xfdf, Format::Fdf, Format::Csv] {
        let file = formdata::write(format, &filled);
        let read = formdata::read(format, &file).unwrap();
        let (bytes, report, steps) = import_into(&form(false), read.data);
        assert_eq!(steps, 1, "{format:?}: one step of the history");
        // The read-only field is in the file and is not changed; so is the password field.
        let FormReport::Imported {
            filled: n, skipped, ..
        } = report
        else {
            panic!("{report:?}");
        };
        assert_eq!((n, skipped), (10, 1), "{format:?}");
        assert_eq!(pairs(&data_of(&bytes)), pairs(&filled), "{format:?}");
    }
}

#[test]
fn the_imported_values_are_in_the_saved_file_and_look_right() {
    let (bytes, _, _) = import_into(&form(false), data_of(&form(true)));
    let again = session(&bytes, None);
    let fields: Vec<Field> = again
        .annotations()
        .into_iter()
        .filter_map(|l| match l.annot {
            Annot::Field(f) => Some(f),
            _ => None,
        })
        .collect();
    let named = |n: &str| fields.iter().find(|f| f.name == n).unwrap();
    assert_eq!(named("name").value, SLOVAK);
    assert!(named("agree").checked);
    assert_eq!(
        fields
            .iter()
            .filter(|f| f.name == "shape" && f.checked)
            .count(),
        1
    );
    assert_eq!(named("tags").selected, [0, 2]);
    let (Some(blank), Some(done)) = (look(&form(false), None, 0), look(&bytes, None, 0)) else {
        return;
    };
    assert!(super::tests::dark(&done.drawn) > super::tests::dark(&blank.drawn) + 50);
}

#[test]
fn values_the_form_cannot_take_are_skipped_and_counted() {
    let data = FormData {
        entries: vec![
            entry("id", &["ok"]),
            entry("notes", &["n"]),
            // Read-only, unknown, too long (MaxLen 20), not a choice of a closed combo, an on-state
            // that does not exist, a radio button that does not exist, a list choice that is not one,
            // a multi-select with a value that is not one, a password field.
            entry("locked", &["new"]),
            entry("unknown", &["x"]),
            entry("name", &["123456789012345678901"]),
            entry("colour", &["zzz"]),
            entry("agree", &["Maybe"]),
            entry("shape", &["Z"]),
            entry("size", &["XL"]),
            entry("tags", &["a", "zzz"]),
            entry("pin", &["p"]),
        ],
    };
    let (bytes, report, steps) = import_into(&form(false), data);
    assert_eq!(
        report,
        FormReport::Imported {
            filled: 2,
            skipped: 9,
            extra_rows: 0
        }
    );
    assert_eq!(steps, 1);
    let read = data_of(&bytes);
    let value = |n: &str| {
        read.entries
            .iter()
            .find(|e| e.name == n)
            .unwrap()
            .values
            .clone()
    };
    assert_eq!(value("id"), ["ok"]);
    assert_eq!(value("locked"), ["orig"]);
    assert_eq!(value("name"), [""]);
    assert_eq!(value("colour"), [""]);
    assert_eq!(value("agree"), ["Off"]);
}

#[test]
fn an_editable_combo_takes_any_text_and_a_check_box_takes_a_yes() {
    let mut blank = Document::load_mem(&form(false)).unwrap();
    // Make the combo editable.
    for object in blank.objects.values_mut() {
        if let Object::Dictionary(dict) = object
            && dict.get(b"T").ok() == Some(&Object::string_literal("colour"))
        {
            dict.set("Ff", (1 << 17) | (1 << 18));
        }
    }
    let base = saved(blank);
    let data = FormData {
        entries: vec![entry("colour", &["Purple"]), entry("agree", &["TRUE"])],
    };
    let (bytes, report, _) = import_into(&base, data);
    assert!(matches!(
        report,
        FormReport::Imported {
            filled: 2,
            skipped: 0,
            ..
        }
    ));
    let read = data_of(&bytes);
    let value = |n: &str| {
        read.entries
            .iter()
            .find(|e| e.name == n)
            .unwrap()
            .values
            .clone()
    };
    assert_eq!(value("colour"), ["Purple"]);
    assert_eq!(value("agree"), ["Yes"]);
}

#[test]
fn a_check_box_is_set_not_toggled() {
    let data = FormData {
        entries: vec![entry("agree", &["Yes"]), entry("shape", &["B"])],
    };
    // Twice the same file: the second time nothing changes.
    let (once, ..) = import_into(&form(false), data.clone());
    let (twice, report, steps) = import_into(&once, data);
    assert_eq!(steps, 0, "nothing to change");
    assert!(matches!(report, FormReport::Imported { filled: 2, .. }));
    assert_eq!(pairs(&data_of(&twice)), pairs(&data_of(&once)));
    assert_eq!(data_of(&twice).entries[4].values, ["Yes"]);
}

#[test]
fn an_import_waits_for_the_session() {
    let mut edit = DocEdit::default();
    edit.fill_form(fill_of(FormData {
        entries: vec![entry("id", &["queued"])],
    }));
    assert!(edit.has_queued() && edit.take_form_report().is_none());
    let mut session = session(&form(false), None);
    edit.ready(EditInfo {
        annots: session.annotations(),
        ..EditInfo::default()
    });
    assert_eq!(edit.phase, Phase::Ready);
    edit.run_queued_ops();
    assert!(matches!(
        edit.take_form_report(),
        Some(FormReport::Imported { filled: 1, .. })
    ));
    assert_eq!(run(&mut edit, &mut session), 1);
}

#[test]
fn reset_form_goes_back_to_the_defaults() {
    let base = form(true);
    let mut session = session(&base, None);
    let mut edit = editing(&session);
    edit.reset_form(font().name());
    assert_eq!(
        edit.take_form_report(),
        Some(FormReport::Reset { count: 11 })
    );
    assert_eq!(run(&mut edit, &mut session), 1, "one step");
    let bytes = whole(&mut session);
    let read = data_of(&bytes);
    assert_eq!(
        pairs(&read),
        [
            pair("name", &["dflt"]),
            pair("notes", &[""]),
            pair("id", &[""]),
            pair("locked", &["orig"]),
            pair("agree", &["Off"]),
            pair("shape", &["A"]),
            pair("colour", &["Red"]),
            pair("tags", &["b"]),
            pair("size", &[""]),
            pair("address.street", &[""]),
            pair("address.city", &[""]),
        ]
    );
    // The password field is cleared as well.
    let pin = Document::load_mem(&bytes).unwrap();
    let cleared = pin
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .any(|d| {
            d.get(b"T").ok() == Some(&Object::string_literal("pin"))
                && lopdf::decode_text_string(d.get(b"V").unwrap())
                    .unwrap()
                    .is_empty()
        });
    assert!(cleared);
    // Again: nothing is left to reset.
    let mut edit = editing(&session);
    edit.reset_form(font().name());
    assert_eq!(
        edit.take_form_report(),
        Some(FormReport::Reset { count: 0 })
    );
    assert!(edit.take_outbox(|_| None).is_empty());
}

#[test]
fn clear_field_empties_one_field() {
    let mut session = session(&form(true), None);
    let mut edit = editing(&session);
    let key_of = |session: &EditSession, name: &str| {
        session
            .annotations()
            .into_iter()
            .find_map(|l| match &l.annot {
                Annot::Field(f) if f.name == name => Some(l.key),
                _ => None,
            })
            .unwrap()
    };
    for name in ["name", "shape", "tags", "agree"] {
        let key = key_of(&session, name);
        edit.request_field(
            FieldOp::Clear {
                key,
                font: font().name().into(),
            },
            None,
        );
    }
    assert_eq!(run(&mut edit, &mut session), 4);
    let read = data_of(&whole(&mut session));
    let value = |n: &str| {
        read.entries
            .iter()
            .find(|e| e.name == n)
            .unwrap()
            .values
            .clone()
    };
    assert_eq!(value("name"), [""]);
    assert_eq!(value("shape"), ["Off"]);
    assert_eq!(value("agree"), ["Off"]);
    assert!(value("tags").is_empty());
    assert_eq!(value("id"), ["R-1"], "the others stay");
}

#[test]
fn the_required_flag_and_the_default_are_read() {
    let session = session(&form(true), None);
    let fields: Vec<Field> = session
        .annotations()
        .into_iter()
        .filter_map(|l| match l.annot {
            Annot::Field(f) => Some(f),
            _ => None,
        })
        .collect();
    let named = |n: &str| fields.iter().find(|f| f.name == n).unwrap();
    assert!(named("id").required && !named("name").required);
    assert_eq!(named("name").default, ["dflt"]);
    assert_eq!(named("shape").default, ["A"]);
    assert_eq!(named("tags").default, ["b"]);
    assert!(named("id").default.is_empty());
}

/// A radio group that never lets go of its choice by a click (*NoToggleToOff*) can still be reset
/// and cleared.
#[test]
fn a_radio_group_without_toggle_to_off_can_be_reset_and_cleared() {
    let mut doc = Document::load_mem(&form(true)).unwrap();
    for object in doc.objects.values_mut() {
        if let Object::Dictionary(dict) = object
            && dict.get(b"T").ok() == Some(&Object::string_literal("shape"))
        {
            dict.set("Ff", (1 << 15) | (1 << 14));
            dict.remove(b"DV");
        }
    }
    let base = saved(doc);
    let shape = |bytes: &[u8]| {
        data_of(bytes)
            .entries
            .iter()
            .find(|e| e.name == "shape")
            .unwrap()
            .values
            .clone()
    };
    assert_eq!(shape(&base), ["B"]);
    // Reset: no default, so off.
    let mut session = session(&base, None);
    let mut edit = editing(&session);
    edit.reset_form(font().name());
    run(&mut edit, &mut session);
    assert_eq!(shape(&whole(&mut session)), ["Off"]);
    // Clear Field does the same.
    let mut session = crate::pdf::edit::tests::session(&base, None);
    let mut edit = editing(&session);
    let key = session
        .annotations()
        .into_iter()
        .find_map(|l| match &l.annot {
            Annot::Field(f) if f.name == "shape" => Some(l.key),
            _ => None,
        })
        .unwrap();
    edit.request_field(
        FieldOp::Clear {
            key,
            font: font().name().into(),
        },
        None,
    );
    assert_eq!(run(&mut edit, &mut session), 1);
    assert_eq!(shape(&whole(&mut session)), ["Off"]);
}
