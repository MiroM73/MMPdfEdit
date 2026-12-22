//! Tests of the export values of buttons (`/Opt`, #198) and of Flatten Form with
//! `/NeedAppearances true` (#198). The tests that render are skipped without `pdfium.dll`.

use lopdf::{Document, Object, ObjectId, Permissions, Stream, dictionary};
use pdfium_render::prelude::PdfDocument;

use super::formdata_tests::{boxed, stream};
use super::tests::{document, encrypted_with, font, saved};
use super::*;
use crate::editing::FormReport;
use crate::pdf::formdata::{self, Entry, FormData, Format};
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};

use super::formdata_tests::{data_of, import_into, pair, pairs};

fn text(value: &str) -> Object {
    Object::string_literal(value)
}

fn names(values: &[&str]) -> Object {
    Object::Array(values.iter().map(|v| super::write::utf16(v)).collect())
}

/// Puts `widgets` on the first page and `fields` into a new `/AcroForm`.
fn install(doc: &mut Document, widgets: Vec<Object>, fields: Vec<Object>, need: Option<bool>) {
    let page = doc.get_pages()[&1];
    doc.get_object_mut(page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Annots", widgets);
    let mut acro = dictionary! {
        "Fields" => fields,
        "DR" => dictionary! { "Font" => dictionary! {} },
    };
    if let Some(need) = need {
        acro.set("NeedAppearances", Object::Boolean(need));
    }
    let acro = doc.add_object(acro);
    let catalog = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_object_mut(catalog)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("AcroForm", acro);
}

/// A radio group `group` with two widgets whose on-states are `states`; `chosen` is the index of the
/// one that is on. `opt` is the `/Opt` of the group.
fn radio_doc(states: [&str; 2], opt: Option<Object>, chosen: Option<usize>) -> Document {
    let mut doc = document(1, 0);
    let group = doc.new_object_id();
    let mut kids = Vec::new();
    for (index, state) in states.iter().enumerate() {
        let (on, off) = (stream(&mut doc, "0 0 20 20 re f"), stream(&mut doc, ""));
        let mut normal = dictionary! { "Off" => off };
        normal.set(*state, on);
        let shown = if chosen == Some(index) { *state } else { "Off" };
        let x = 20 + 30 * index as i64;
        let kid = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "Parent" => group, "AS" => shown,
            "AP" => dictionary! { "N" => normal },
            "Rect" => boxed(x, 140, x + 20, 160),
        });
        kids.push(Object::from(kid));
    }
    let mut dict = dictionary! {
        "FT" => "Btn", "Ff" => 1 << 15, "T" => text("grp"), "Kids" => kids.clone(),
        "V" => Object::Name(
            chosen.map_or(b"Off".to_vec(), |c| states[c].as_bytes().to_vec())
        ),
        "DV" => Object::Name(b"1".to_vec()),
    };
    if let Some(opt) = opt {
        dict.set("Opt", opt);
    }
    doc.objects.insert(group, dict.into());
    install(&mut doc, kids, vec![group.into()], None);
    doc
}

fn xfdf(name: &str, value: &str) -> FormData {
    let file = format!(
        "<?xml version=\"1.0\"?><xfdf xmlns=\"http://ns.adobe.com/xfdf/\"><fields><field name=\"{name}\"><value>{value}</value></field></fields></xfdf>"
    );
    formdata::read(Format::Xfdf, file.as_bytes()).unwrap().data
}

/// The `/AS` of the widgets of the radio group of `bytes`.
fn states(bytes: &[u8]) -> Vec<String> {
    let doc = Document::load_mem(bytes).unwrap();
    let page = doc.get_pages()[&1];
    let annots = doc
        .get_dictionary(page)
        .unwrap()
        .get(b"Annots")
        .unwrap()
        .as_array()
        .unwrap();
    annots
        .iter()
        .map(|a| {
            let dict = doc.dereference(a).unwrap().1.as_dict().unwrap();
            String::from_utf8_lossy(dict.get(b"AS").unwrap().as_name().unwrap()).into_owned()
        })
        .collect()
}

#[test]
fn a_radio_group_with_numbered_states_takes_the_export_value_of_an_acrobat_file() {
    let yes_no = Some(names(&["Yes", "No"]));
    let base = saved(radio_doc(["0", "1"], yes_no.clone(), None));
    for (wanted, expected) in [("Yes", ["0", "Off"]), ("No", ["Off", "1"])] {
        let (bytes, report, steps) = import_into(&base, xfdf("grp", wanted));
        assert!(
            matches!(
                report,
                FormReport::Imported {
                    filled: 1,
                    skipped: 0,
                    ..
                }
            ),
            "{wanted}: {report:?}"
        );
        assert_eq!(steps, 1);
        assert_eq!(states(&bytes), expected, "{wanted}");
        // The file keeps the name of the state; the export value is what a data file says.
        let doc = Document::load_mem(&bytes).unwrap();
        let group = doc
            .objects
            .values()
            .filter_map(|o| o.as_dict().ok())
            .find(|d| d.has(b"Kids") && d.has(b"Opt"))
            .unwrap();
        let state = if wanted == "Yes" { "0" } else { "1" };
        assert_eq!(
            group.get(b"V").unwrap().as_name().unwrap(),
            state.as_bytes()
        );
        assert_eq!(pairs(&data_of(&bytes)), [pair("grp", &[wanted])]);
    }
    // A file the program wrote earlier names the state, which still works.
    let (bytes, ..) = import_into(&base, xfdf("grp", "1"));
    assert_eq!(states(&bytes), ["Off", "1"]);
    // Off and an empty value switch it off.
    let on = saved(radio_doc(["0", "1"], yes_no, Some(1)));
    for off in ["Off", ""] {
        let (bytes, ..) = import_into(&on, xfdf("grp", off));
        assert_eq!(states(&bytes), ["Off", "Off"], "{off:?}");
    }
}

#[test]
fn every_format_writes_the_export_value_and_reads_it_back() {
    let on = saved(radio_doc(["0", "1"], Some(names(&["Yes", "No"])), Some(1)));
    let data = data_of(&on);
    assert_eq!(pairs(&data), [pair("grp", &["No"])]);
    assert!(data.entries[0].button);
    let blank = saved(radio_doc(["0", "1"], Some(names(&["Yes", "No"])), None));
    for format in [Format::Xfdf, Format::Fdf, Format::Csv] {
        let file = formdata::write(format, &data);
        let read = formdata::read(format, &file).unwrap();
        let (bytes, ..) = import_into(&blank, read.data);
        assert_eq!(states(&bytes), ["Off", "1"], "{format:?}");
        assert_eq!(pairs(&data_of(&bytes)), pairs(&data), "{format:?}");
    }
}

#[test]
fn export_values_and_state_names_that_collide_crosswise_round_trip() {
    // The widget with the state 0 exports `1` and the other way round.
    let crossed = Some(names(&["1", "0"]));
    for chosen in [0, 1] {
        let on = saved(radio_doc(["0", "1"], crossed.clone(), Some(chosen)));
        let blank = saved(radio_doc(["0", "1"], crossed.clone(), None));
        let data = data_of(&on);
        let export = ["1", "0"][chosen];
        assert_eq!(pairs(&data), [pair("grp", &[export])]);
        for format in [Format::Xfdf, Format::Fdf, Format::Csv] {
            let file = formdata::write(format, &data);
            let (bytes, ..) = import_into(&blank, formdata::read(format, &file).unwrap().data);
            let mut want = vec!["Off".to_owned(); 2];
            want[chosen] = chosen.to_string();
            assert_eq!(states(&bytes), want, "{format:?} {chosen}");
        }
    }
}

#[test]
fn an_unusable_opt_gives_the_name_of_the_state() {
    let usable = |opt: Option<Object>| {
        let bytes = saved(radio_doc(["0", "1"], opt, Some(1)));
        pairs(&data_of(&bytes))
    };
    // No /Opt, too short (the second widget has no entry), not text, empty, Off.
    for opt in [
        None,
        Some(names(&["Yes"])),
        Some(Object::Array(vec![1.into(), 2.into()])),
        Some(names(&["Yes", ""])),
        Some(names(&["Yes", "Off"])),
        Some(Object::Array(vec![])),
        Some(Object::Integer(5)),
    ] {
        assert_eq!(usable(opt.clone()), [pair("grp", &["1"])], "{opt:?}");
    }
    // A reference to itself.
    let mut doc = radio_doc(["0", "1"], None, Some(1));
    let id = doc.add_object(Object::Null);
    doc.objects.insert(id, Object::Reference(id));
    let group = doc
        .objects
        .values_mut()
        .filter_map(|o| o.as_dict_mut().ok())
        .find(|d| d.has(b"Kids"))
        .unwrap();
    group.set("Opt", Object::Reference(id));
    assert_eq!(pairs(&data_of(&saved(doc))), [pair("grp", &["1"])]);
}

#[test]
fn the_position_in_kids_picks_the_entry_not_the_number_in_the_state() {
    // The states are named `1` and `0` in the order of the kids: `/Opt [(A) (B)]` is A for the first.
    let bytes = saved(radio_doc(["1", "0"], Some(names(&["A", "B"])), Some(0)));
    assert_eq!(pairs(&data_of(&bytes)), [pair("grp", &["A"])]);
    let blank = saved(radio_doc(["1", "0"], Some(names(&["A", "B"])), None));
    let (bytes, ..) = import_into(&blank, xfdf("grp", "B"));
    assert_eq!(states(&bytes), ["Off", "0"]);
}

#[test]
fn a_check_box_merged_with_its_widget_uses_the_first_entry() {
    let mut doc = document(1, 0);
    let (on, off) = (stream(&mut doc, "0 0 20 20 re f"), stream(&mut doc, ""));
    let check = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Btn", "T" => text("ok"),
        "Opt" => names(&["Sí"]), "AS" => "Off", "V" => Object::Name(b"Off".to_vec()),
        "AP" => dictionary! { "N" => dictionary! { "0" => on, "Off" => off } },
        "Rect" => boxed(20, 140, 40, 160),
    });
    install(&mut doc, vec![check.into()], vec![check.into()], None);
    let base = saved(doc);
    let (bytes, report, _) = import_into(&base, xfdf("ok", "Sí"));
    assert!(
        matches!(report, FormReport::Imported { filled: 1, .. }),
        "{report:?}"
    );
    assert_eq!(states(&bytes), ["0"]);
    assert_eq!(pairs(&data_of(&bytes)), [pair("ok", &["Sí"])]);
    // The yes of a spreadsheet and the state name still work.
    for yes in ["TRUE", "1", "0"] {
        let (bytes, ..) = import_into(&base, xfdf("ok", yes));
        assert_eq!(states(&bytes), ["0"], "{yes}");
    }
}

#[test]
fn reset_takes_the_default_as_a_state_name_before_an_export_value() {
    // /DV is the name `1`; the widget with the state 0 exports `1`, the other one the state 1.
    let bytes = saved(radio_doc(["0", "1"], Some(names(&["1", "0"])), Some(0)));
    let mut session = super::tests::session(&bytes, None);
    let mut edit = super::formdata_tests::editing(&session);
    edit.reset_form(font().name());
    super::formdata_tests::run(&mut edit, &mut session);
    let reset = super::tests::whole(&mut session);
    assert_eq!(states(&reset), ["Off", "1"]);
}

#[test]
fn entries_of_hidden_widgets_and_missing_kids_do_not_panic() {
    // Kids that are no widgets, a /Kids that is no array.
    let mut doc = radio_doc(["0", "1"], Some(names(&["Yes", "No"])), Some(1));
    let group = doc
        .objects
        .values_mut()
        .filter_map(|o| o.as_dict_mut().ok())
        .find(|d| d.has(b"Kids"))
        .unwrap();
    group.set("Kids", Object::Integer(3));
    let _ = data_of(&saved(doc));
    let entry = Entry::default();
    assert!(!entry.button);
}

// ---- Flatten Form with /NeedAppearances ----

/// An appearance that shows `shown` with a standard font, as another program may have left it.
fn old_look(doc: &mut Document, shown: &str) -> ObjectId {
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 180.into(), 18.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        },
        format!("BT /F1 12 Tf 2 4 Td ({shown}) Tj ET").into_bytes(),
    ))
}

/// A text field `name` with the value `value` and an old appearance showing `old`.
fn field(
    doc: &mut Document,
    name: &str,
    y: i64,
    value: Option<&str>,
    old: Option<&str>,
) -> ObjectId {
    let mut dict = dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => text(name),
        "DA" => text("/Helv 11 Tf 0 g"), "Rect" => boxed(20, y, 200, y + 18),
    };
    if let Some(value) = value {
        dict.set("V", super::write::utf16(value));
    }
    if let Some(old) = old {
        let look = old_look(doc, old);
        dict.set("AP", dictionary! { "N" => look });
    }
    doc.add_object(dict)
}

fn form_with(need: Option<bool>, make: impl FnOnce(&mut Document) -> Vec<ObjectId>) -> Vec<u8> {
    let mut doc = document(1, 0);
    let ids = make(&mut doc);
    let objects: Vec<Object> = ids.iter().map(|id| (*id).into()).collect();
    install(&mut doc, objects.clone(), objects, need);
    saved(doc)
}

fn flat(bytes: &[u8], font: Option<&Font>) -> Result<Vec<u8>, EditError> {
    let font = || font.cloned();
    rewrite_flattened_with(
        bytes,
        None,
        None,
        &Security::Keep,
        &[],
        Flatten::FORM,
        &font,
    )
    .map(|c| c.bytes)
}

/// The text of the first page as PDFium reads it; `None` without PDFium.
fn page_text(bytes: &[u8]) -> Option<String> {
    let _engine = lock_engine();
    if let Err(e) = PdfiumBackend::load() {
        eprintln!("skipped, no PDFium: {e}");
        return None;
    }
    let pdfium = crate::pdf::pdfium::shared();
    let doc: PdfDocument = pdfium
        .load_pdf_from_byte_slice(bytes, None)
        .expect("PDFium opens the file");
    let page = doc.pages().get(0).unwrap();
    Some(page.text().unwrap().all())
}

#[test]
fn a_form_that_needs_appearances_is_flattened_with_the_current_value() {
    let bytes = form_with(Some(true), |doc| {
        vec![
            field(doc, "name", 170, Some("Newvalue"), Some("Oldvalue")),
            // Read-only fields are drawn again too.
            field(doc, "locked", 140, Some("Fresh"), Some("Stale")),
            // An empty value with an old appearance is flattened empty.
            field(doc, "empty", 110, None, Some("Ghost")),
            // No appearance at all.
            field(doc, "bare", 80, Some("Bare"), None),
        ]
    });
    // The old appearance would be flattened as it is without the flag.
    let without = form_with(None, |doc| {
        vec![field(doc, "name", 170, Some("Newvalue"), Some("Oldvalue"))]
    });
    if let Some(text) = page_text(&flat(&without, None).unwrap()) {
        assert!(
            text.contains("Oldvalue") && !text.contains("Newvalue"),
            "{text}"
        );
    }
    let font = font();
    let cleaned = flat(&bytes, Some(&font)).unwrap();
    let Some(text) = page_text(&cleaned) else {
        return;
    };
    for gone in ["Oldvalue", "Stale", "Ghost"] {
        assert!(!text.contains(gone), "{gone} in {text}");
    }
    for shown in ["Newvalue", "Fresh", "Bare"] {
        assert!(text.contains(shown), "{shown} not in {text}");
    }
}

#[test]
fn without_the_flag_nothing_changes_even_without_a_font() {
    for need in [None, Some(false)] {
        let bytes = form_with(need, |doc| {
            vec![field(doc, "name", 170, Some("New"), Some("Old"))]
        });
        let plain = flat(&bytes, None).unwrap();
        let with_font = flat(&bytes, Some(&font())).unwrap();
        assert_eq!(plain, with_font, "{need:?}");
    }
}

#[test]
fn a_form_that_needs_appearances_is_refused_without_a_font_or_a_glyph() {
    let bytes = form_with(Some(true), |doc| {
        vec![
            field(doc, "a", 170, Some("Value"), Some("Old")),
            field(doc, "b", 140, None, Some("Old")),
        ]
    });
    assert!(matches!(flat(&bytes, None), Err(EditError::NoRefresh(2))));
    // A character the font does not have must not silently disappear.
    let bytes = form_with(Some(true), |doc| {
        vec![
            field(doc, "a", 170, Some("日本語"), Some("Old")),
            field(doc, "b", 140, Some("fine"), Some("Old")),
        ]
    });
    assert!(matches!(
        flat(&bytes, Some(&font())),
        Err(EditError::NoRefresh(1))
    ));
    // Nothing to draw again: no font needed.
    let bytes = form_with(Some(true), |doc| vec![field(doc, "a", 170, None, None)]);
    assert!(flat(&bytes, None).is_ok());
}

#[test]
fn hidden_widgets_unreadable_values_passwords_and_buttons() {
    let bytes = form_with(Some(true), |doc| {
        let hidden = field(doc, "hidden", 170, Some("日本語"), Some("Hid"));
        doc.get_object_mut(hidden)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("F", 2);
        // A value that is a stream: the appearance it has stays.
        let unreadable = field(doc, "odd", 140, None, Some("Kept"));
        let value = doc.add_object(Stream::new(dictionary! {}, b"x".to_vec()));
        doc.get_object_mut(unreadable)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("V", value);
        let secret = field(doc, "pin", 110, Some("secret"), Some("Oldpin"));
        doc.get_object_mut(secret)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Ff", 1 << 13);
        let (on, off) = (old_look(doc, "Btn"), stream(doc, ""));
        let check = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Btn", "T" => text("ok"),
            "AS" => "Yes", "V" => Object::Name(b"Yes".to_vec()),
            "AP" => dictionary! { "N" => dictionary! { "Yes" => on, "Off" => off } },
            "Rect" => boxed(220, 170, 240, 190),
        });
        vec![hidden, unreadable, secret, check]
    });
    let cleaned = flat(&bytes, Some(&font())).unwrap();
    let Some(text) = page_text(&cleaned) else {
        return;
    };
    assert!(text.contains("Kept"), "{text}");
    assert!(text.contains("Btn"), "{text}");
    assert!(
        !text.contains("secret") && !text.contains("Oldpin"),
        "{text}"
    );
    assert!(!text.contains("Hid"), "{text}");
}

#[test]
fn widgets_written_directly_into_the_annots_and_encrypted_files_are_refreshed() {
    // A direct dictionary in /Annots.
    let mut doc = document(1, 0);
    let id = field(&mut doc, "name", 170, Some("Direct"), Some("Stalee"));
    let direct = doc.get_object(id).unwrap().clone();
    install(&mut doc, vec![direct], Vec::new(), Some(true));
    let bytes = saved(doc);
    if let Some(text) = page_text(&flat(&bytes, Some(&font())).unwrap()) {
        assert!(
            text.contains("Direct") && !text.contains("Stalee"),
            "{text}"
        );
    }
    // An encrypted file (the first page gets the form).
    let bytes = encrypted_with(true, "", Permissions::all(), |doc| {
        let id = field(doc, "name", 170, Some("Secure"), Some("Stalee"));
        install(doc, vec![id.into()], vec![id.into()], Some(true));
    });
    let cleaned = flat(&bytes, Some(&font())).unwrap();
    if let Some(text) = page_text(&cleaned) {
        assert!(
            text.contains("Secure") && !text.contains("Stalee"),
            "{text}"
        );
    }
}

#[test]
fn a_signature_field_needs_no_font() {
    let bytes = form_with(Some(true), |doc| {
        let look = stream(doc, "0 0 20 20 re S");
        vec![doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "T" => text("sig"),
            "AP" => dictionary! { "N" => look }, "Rect" => boxed(100, 5, 140, 30),
        })]
    });
    assert!(flat(&bytes, None).is_ok());
}
