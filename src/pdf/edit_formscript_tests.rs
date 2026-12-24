//! Tests of the form scripts (#78) with a real edit session: what a calculation writes, what stays
//! in the file, and what is shown.

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use super::tests::{document, font, look, saved, session, whole};
use super::*;
use crate::editing::{FieldOp, FormFill, FormReport, Out};
use crate::pdf::annot::{Field, FieldKind};
use crate::pdf::formdata::{Entry as FormEntry, FormData};

fn js(script: &str) -> Object {
    dictionary! { "S" => "JavaScript", "JS" => Object::string_literal(script) }.into()
}

const MONEY: &str = "AFNumber_Format(2, 0, 0, 0, \" EUR\", false);";
const MONEY_KEY: &str = "AFNumber_Keystroke(2, 0, 0, 0, \" EUR\", false);";

fn money() -> Dictionary {
    dictionary! { "F" => js(MONEY), "K" => js(MONEY_KEY) }
}

/// A form of one page: `quantity`, `price`, the read-only totals `line` (PRD, two widgets) and
/// `total` (SUM of `line` and `price`), a date `day` and `odd` with a script of its own.
fn form() -> Vec<u8> {
    let mut doc = document(1, 0);
    let mut widgets: Vec<Object> = Vec::new();
    let mut fields: Vec<Object> = Vec::new();
    let mut widget = |doc: &mut Document, mut dict: Dictionary, y: i64| -> ObjectId {
        dict.set("Type", "Annot");
        dict.set("Subtype", "Widget");
        dict.set("DA", Object::string_literal("/Helv 12 Tf 0 g"));
        dict.set(
            "Rect",
            vec![100.into(), y.into(), 260.into(), (y + 20).into()] as Vec<Object>,
        );
        let id = doc.add_object(dict);
        widgets.push(id.into());
        id
    };
    let named = |name: &str, ff: i64, actions: Dictionary| {
        dictionary! {
            "FT" => "Tx", "T" => Object::string_literal(name), "Ff" => ff, "AA" => actions,
        }
    };
    for (name, y) in [("quantity", 165), ("price", 140)] {
        fields.push(widget(&mut doc, named(name, 0, money()), y).into());
    }
    let line = doc.new_object_id();
    let kids: Vec<Object> = [115, 90]
        .map(|y| widget(&mut doc, dictionary! { "Parent" => line }, y).into())
        .to_vec();
    let mut node = named("line", 1, money());
    node.set("Kids", kids);
    let mut actions = money();
    actions.set(
        "C",
        js("AFSimple_Calculate(\"PRD\", new Array(\"quantity\", \"price\"));"),
    );
    node.set("AA", actions);
    doc.objects.insert(line, node.into());
    fields.push(line.into());
    let mut actions = money();
    actions.set(
        "C",
        js("AFSimple_Calculate(\"SUM\", [\"line\", \"price\"])"),
    );
    let total = widget(&mut doc, named("total", 1, actions), 65);
    fields.push(total.into());
    let day = dictionary! {
        "F" => js("AFDate_FormatEx(\"d mmmm yyyy\")"),
        "K" => js("AFDate_KeystrokeEx(\"dd.mm.yyyy\")"),
    };
    fields.push(widget(&mut doc, named("day", 0, day), 40).into());
    let odd = dictionary! { "F" => js("event.value = '#' + event.value") };
    fields.push(widget(&mut doc, named("odd", 0, odd), 15).into());
    let page = doc.get_pages()[&1];
    doc.get_object_mut(page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Annots", widgets);
    let acro = doc.add_object(dictionary! {
        "Fields" => fields,
        "CO" => vec![line.into(), total.into()],
    });
    let catalog = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_object_mut(catalog)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("AcroForm", acro);
    saved(doc)
}

fn named(session: &EditSession, name: &str) -> Vec<(AnnotKey, Field)> {
    session
        .annotations()
        .into_iter()
        .filter_map(|l| match l.annot {
            Annot::Field(f) if f.name == name => Some((l.key, f)),
            _ => None,
        })
        .collect()
}

fn values(edit: &DocEdit, name: &str) -> Vec<String> {
    edit.all_fields()
        .into_iter()
        .filter(|(_, f, _)| f.name == name)
        .map(|(_, f, _)| f.value)
        .collect()
}

use crate::editing::DocEdit;

/// The program's side of a session, as the worker would answer it.
fn ready(session: &EditSession) -> DocEdit {
    let mut edit = DocEdit::default();
    edit.ready(EditInfo {
        annots: session.annotations(),
        ..EditInfo::default()
    });
    edit.set_form_font(font().name());
    edit
}

fn run(edit: &mut DocEdit, session: &mut EditSession) {
    for out in edit.take_outbox(|_| None) {
        let Out::Apply { changes } = out else {
            panic!("only changes of fields");
        };
        let result = session.apply_group(&changes).map(|applied| Edited {
            imported: None,
            meta: applied
                .iter()
                .filter(|a| a.after.is_some())
                .filter_map(|a| Some((a.key, session.meta_of(a.key)?)))
                .collect(),
            applied,
            reorganised: None,
            pages: vec![0],
            info: None,
            outline: None,
        });
        let answer = result.expect("the change is taken");
        edit.answered(&Ok(answer));
    }
}

fn type_into(edit: &mut DocEdit, session: &mut EditSession, name: &str, text: &str) {
    let key = named(session, name)[0].0;
    edit.request_field(
        FieldOp::Set {
            key,
            value: text.into(),
            font: font().name().into(),
        },
        None,
    );
    run(edit, session);
}

/// The text the appearance of the field's first widget draws, as hex of the glyphs.
fn shown(bytes: &[u8], name: &str) -> String {
    let s = session(bytes, None);
    named(&s, name)[0].1.shown_text().into_owned()
}

/// `/AA` of every object and `/CO`, as text.
fn scripts_of(bytes: &[u8]) -> Vec<String> {
    let doc = Document::load_mem(bytes).unwrap();
    let mut all: Vec<String> = doc
        .objects
        .iter()
        .filter_map(|(id, o)| {
            let d = o.as_dict().ok()?;
            let aa = d.get(b"AA").ok().map(|a| format!("{id:?} {a:?}"));
            let co = d.get(b"CO").ok().map(|a| format!("{id:?} {a:?}"));
            aa.or(co)
        })
        .collect();
    all.sort();
    all
}

#[test]
fn a_change_calculates_the_totals_and_one_undo_takes_back_both() {
    let base = form();
    let mut s = session(&base, None);
    let mut edit = ready(&s);
    type_into(&mut edit, &mut s, "quantity", "3");
    type_into(&mut edit, &mut s, "price", "1250.5");
    for (name, value) in [("line", "3751.5"), ("total", "5002")] {
        assert!(values(&edit, name).iter().all(|v| v == value), "{name}");
        assert!(named(&s, name).iter().all(|(_, f)| f.value == value));
    }
    // Nobody types into a calculated field that is read-only.
    type_into(&mut edit, &mut s, "total", "1");
    assert_eq!(values(&edit, "total"), ["5002"]);
    edit.undo();
    run(&mut edit, &mut s);
    assert_eq!(values(&edit, "price"), [""]);
    assert_eq!(values(&edit, "line"), ["0", "0"]);
    assert_eq!(values(&edit, "total"), ["0"]);
    edit.undo();
    run(&mut edit, &mut s);
    assert_eq!(values(&edit, "total"), [""]);
    assert!(!edit.unsaved());
    edit.redo();
    run(&mut edit, &mut s);
    edit.redo();
    run(&mut edit, &mut s);
    assert_eq!(values(&edit, "total"), ["5002"]);

    // Saved: `/V` raw, the picture formatted, the scripts as they were.
    let bytes = whole(&mut s);
    let again = session(&bytes, None);
    assert_eq!(named(&again, "total")[0].1.value, "5002");
    assert_eq!(named(&again, "line").len(), 2);
    assert!(
        named(&again, "line")
            .iter()
            .all(|(_, f)| f.value == "3751.5")
    );
    assert_eq!(shown(&bytes, "total"), "5,002.00 EUR");
    assert_eq!(shown(&bytes, "price"), "1,250.50 EUR");
    assert_eq!(scripts_of(&bytes), scripts_of(&base));

    // PDFium: the total is really on the page, and it is the formatted one.
    let (Some(before), Some(after)) = (look(&base, None, 0), look(&bytes, None, 0)) else {
        return;
    };
    let width = 600;
    // The box of `total` on the render (crop box 10 10 290 190, 600 px wide).
    let dark = |seen: &super::tests::Seen| {
        let scale = width as f32 / 280.0;
        let (x0, x1) = ((95.0 * scale) as usize, (245.0 * scale) as usize);
        let (y0, y1) = ((105.0 * scale) as usize, (125.0 * scale) as usize);
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (y * width + x) * 4))
            .filter(|&at| seen.drawn[at] < 128)
            .count()
    };
    assert_eq!(dark(&before), 0);
    assert!(dark(&after) > 100, "{}", dark(&after));
}

#[test]
fn a_typed_value_that_does_not_fit_is_refused_and_said() {
    let mut s = session(&form(), None);
    let mut edit = ready(&s);
    type_into(&mut edit, &mut s, "quantity", "two");
    assert_eq!(values(&edit, "quantity"), [""]);
    assert!(matches!(
        edit.take_form_report(),
        Some(FormReport::Refused { field, .. }) if field == "quantity"
    ));
    type_into(&mut edit, &mut s, "day", "31.2.2024");
    assert!(matches!(
        edit.take_form_report(),
        Some(FormReport::Refused { .. })
    ));
    type_into(&mut edit, &mut s, "day", "1.2.2024");
    assert_eq!(edit.take_form_report(), None);
    assert_eq!(values(&edit, "day"), ["1.2.2024"]);
    assert_eq!(shown(&whole(&mut s), "day"), "1 February 2024");
    // Anything goes where the script is unknown.
    type_into(&mut edit, &mut s, "odd", "two");
    assert_eq!(values(&edit, "odd"), ["two"]);
}

fn data(entries: &[(&str, &str)]) -> FormData {
    FormData {
        entries: entries
            .iter()
            .map(|(name, value)| FormEntry {
                name: (*name).into(),
                values: vec![(*value).into()],
                button: false,
            })
            .collect(),
    }
}

#[test]
fn import_and_reset_calculate_too() {
    let mut s = session(&form(), None);
    let mut edit = ready(&s);
    edit.fill_form(FormFill {
        data: data(&[("quantity", "2"), ("price", "4"), ("day", "not a date")]),
        extra_rows: 0,
        font: font().name().into(),
    });
    run(&mut edit, &mut s);
    assert_eq!(values(&edit, "total"), ["12"]);
    // Imported data is not refused; what cannot be read is drawn as it is.
    assert_eq!(values(&edit, "day"), ["not a date"]);
    assert_eq!(shown(&whole(&mut s), "day"), "not a date");
    edit.reset_form(font().name());
    run(&mut edit, &mut s);
    assert_eq!(values(&edit, "total"), ["0"]);
    edit.undo();
    run(&mut edit, &mut s);
    assert_eq!(values(&edit, "total"), ["12"]);
}

#[test]
fn a_session_takes_only_a_new_value_for_a_calculated_field() {
    let mut s = session(&form(), None);
    let (_, total) = named(&s, "total").remove(0);
    assert_eq!(total.access(), Access::View);
    assert!(total.takes_calculated_value());
    let (day_key, mut day) = named(&s, "day").remove(0);
    assert!(!day.takes_calculated_value());
    Arc::make_mut(&mut day.design).read_only = true;
    s.apply(Some(day_key), Some(Annot::Field(day.clone())))
        .unwrap();
    day.value = "1.1.2024".into();
    day.font = font().name().into();
    assert_eq!(
        s.apply(Some(day_key), Some(Annot::Field(day))).unwrap_err(),
        EditError::NotEditable,
        "read-only and not calculated"
    );
}

#[test]
fn a_new_widget_has_no_scripts() {
    let mut s = session(&form(), None);
    let (_, mut copy) = named(&s, "quantity").remove(0);
    assert!(copy.design.scripts.is_some());
    copy.name = "other".into();
    copy.group = 0;
    copy.font = font().name().into();
    let applied = s.apply(None, Some(Annot::Field(copy))).unwrap();
    let Some(Annot::Field(made)) = applied.after else {
        panic!();
    };
    assert!(made.design.scripts.is_none());
    // Nor does a copy made by Duplicate, while a deleted field comes back with its own.
    let all = |s: &EditSession| -> Vec<(AnnotKey, Field)> {
        s.annotations()
            .into_iter()
            .filter_map(|l| match l.annot {
                Annot::Field(f) => Some((l.key, f)),
                _ => None,
            })
            .collect()
    };
    let before: Vec<AnnotKey> = all(&s).into_iter().map(|(k, _)| k).collect();
    let mut edit = ready(&s);
    let key = named(&s, "price")[0].0;
    edit.form_select([key]);
    assert!(edit.duplicate_form_fields(crate::pdf::PageSize {
        width: 280.0,
        height: 180.0
    }));
    run(&mut edit, &mut s);
    let scripts = |s: &EditSession, name: &str| named(s, name)[0].1.design.scripts.clone();
    let copies: Vec<_> = all(&s)
        .into_iter()
        .filter(|(k, _)| !before.contains(k))
        .collect();
    assert_eq!(copies.len(), 1);
    assert!(copies[0].1.design.scripts.is_none(), "{copies:?}");
    let was = scripts(&s, "price");
    let deleted = s.apply(Some(key), None).unwrap();
    s.apply(Some(key), deleted.before).unwrap();
    assert_eq!(scripts(&s, "price"), was);
}

#[test]
fn the_notice_is_about_what_is_not_run() {
    let (doc, _) = read_document(&form(), None).unwrap();
    assert!(crate::pdf::form::has_scripts(&doc), "`odd` is unknown");
    let (mut doc, _) = read_document(&form(), None).unwrap();
    for object in doc.objects.values_mut() {
        if let Ok(dict) = object.as_dict_mut()
            && dict.get(b"T").and_then(Object::as_str).ok() == Some(b"odd")
        {
            dict.remove(b"AA");
        }
    }
    assert!(!crate::pdf::form::has_scripts(&doc));
}

#[test]
fn filled_copies_of_the_command_line_are_calculated() {
    let dir = std::env::temp_dir().join(format!("mmpdfedit-formcalc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (pdf, csv) = (dir.join("form.pdf"), dir.join("rows.csv"));
    std::fs::write(&pdf, form()).unwrap();
    std::fs::write(&csv, "quantity,price\r\n2,10\r\n").unwrap();
    let options = crate::fillform::FillOptions {
        data: Some(csv),
        ..Default::default()
    };
    crate::fillform::run(&pdf, &options, Some(&dir.join("out"))).unwrap();
    let copy = std::fs::read(dir.join("out").join("form - 1.pdf")).unwrap();
    let s = EditSession::load(copy, None).unwrap();
    assert_eq!(named(&s, "total")[0].1.value, "30");
    assert_eq!(named(&s, "line")[0].1.value, "20");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_comb_that_the_format_does_not_fit_shows_the_value() {
    let s = session(&form(), None);
    let (_, mut price) = named(&s, "price").remove(0);
    price.value = "5".into();
    let comb = |max_len| FieldKind::Text {
        multiline: false,
        password: false,
        comb: true,
        max_len: Some(max_len),
    };
    price.kind = comb(8);
    assert_eq!(price.shown_text(), "5.00 EUR");
    price.kind = comb(7);
    assert_eq!(price.shown_text(), "5");
    price.kind = FieldKind::Text {
        multiline: false,
        password: true,
        comb: false,
        max_len: None,
    };
    assert_eq!(price.shown_text(), "5");
}

/// Writes a form to try in the window into the folder of `MMPDFEDIT_SAMPLE_DIR`:
/// `$env:MMPDFEDIT_SAMPLE_DIR="C:\somewhere"; cargo test write_the_sample_form -- --ignored`.
#[test]
#[ignore = "writes a sample form for a check in the window"]
fn write_the_sample_form() {
    let Ok(dir) = std::env::var("MMPDFEDIT_SAMPLE_DIR") else {
        panic!("set MMPDFEDIT_SAMPLE_DIR to the folder for the sample");
    };
    let mut doc = Document::load_mem(&form()).unwrap();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    // The names of the fields beside them.
    let labels: String = [
        ("quantity", 170),
        ("price", 145),
        ("line = q x p", 120),
        ("line again", 95),
        ("total = line + p", 70),
        ("date d.m.y", 45),
        ("unknown script", 20),
    ]
    .iter()
    .map(|(text, y)| format!("BT /F1 10 Tf 15 {y} Td ({text}) Tj ET\n"))
    .collect();
    let content = doc.add_object(Stream::new(Dictionary::new(), labels.into_bytes()));
    let page = doc.get_pages()[&1];
    let page = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    page.set("Contents", content);
    page.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    std::fs::create_dir_all(&dir).unwrap();
    let path = std::path::Path::new(&dir).join("form-scripts-sample.pdf");
    std::fs::write(&path, saved(doc)).unwrap();
    println!("{}", path.display());
}

/// What the field below the node `sum` next to `sum.a` is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Other {
    Shown,
    Hidden,
    NoWidget,
    NoPage,
    NoKind,
    Foreign,
    Button,
    Signature,
}

/// `sum.a`, `sum.b` as `other` says, a check box, `total` = SUM of `names` and `grand` of `total`.
fn tree(other: Other, names: &str) -> Vec<u8> {
    let mut doc = document(1, 0);
    let mut shown: Vec<Object> = Vec::new();
    let boxed = |y: i64| -> Vec<Object> { vec![100.into(), y.into(), 200.into(), (y + 20).into()] };
    let sum = doc.new_object_id();
    let a = doc.add_object(dictionary! {
        "Subtype" => "Widget", "Parent" => sum, "FT" => "Tx",
        "T" => Object::string_literal("a"), "Rect" => boxed(150),
    });
    shown.push(a.into());
    let mut b = dictionary! {
        "Subtype" => "Widget", "Parent" => sum, "FT" => "Tx",
        "T" => Object::string_literal("b"), "Rect" => boxed(125),
    };
    match other {
        Other::Hidden => b.set("F", 2),
        Other::NoWidget => {
            b.remove(b"Subtype");
            b.remove(b"Rect");
        }
        Other::NoKind => {
            b.remove(b"FT");
        }
        Other::Foreign => {
            let stream = doc.add_object(Stream::new(Dictionary::new(), b"7".to_vec()));
            b.set("V", stream);
        }
        Other::Button => {
            b.set("FT", "Btn");
            b.set("Ff", 1 << 16);
        }
        Other::Signature => {
            b.set("FT", "Sig");
            b.set("F", 2);
        }
        Other::Shown | Other::NoPage => {}
    }
    let b = doc.add_object(b);
    if !matches!(other, Other::NoWidget | Other::NoPage) {
        shown.push(b.into());
    }
    doc.objects.insert(
        sum,
        dictionary! {
            "T" => Object::string_literal("sum"), "Kids" => vec![a.into(), b.into()],
        }
        .into(),
    );
    let total = |doc: &mut Document, name: &str, names: &str, y: i64| {
        let script = format!("AFSimple_Calculate(\"SUM\", [{names}])");
        doc.add_object(dictionary! {
            "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal(name),
            "Rect" => boxed(y), "AA" => dictionary! { "C" => js(&script) },
        })
    };
    let total_id = total(&mut doc, "total", names, 90);
    let grand = total(&mut doc, "grand", "\"total\"", 65);
    let on = doc.add_object(Stream::new(Dictionary::new(), Vec::new()));
    let check = doc.add_object(dictionary! {
        "Subtype" => "Widget", "FT" => "Btn", "T" => Object::string_literal("tick"),
        "AS" => "Off", "Rect" => boxed(40),
        "AP" => dictionary! { "N" => dictionary! { "5" => on, "Off" => on } },
    });
    shown.extend([total_id.into(), grand.into(), check.into()]);
    let page = doc.get_pages()[&1];
    doc.get_object_mut(page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Annots", shown);
    let acro = doc.add_object(dictionary! {
        "Fields" => vec![sum.into(), total_id.into(), grand.into(), check.into()],
        "CO" => vec![total_id.into(), grand.into()],
    });
    let catalog = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_object_mut(catalog)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("AcroForm", acro);
    saved(doc)
}

/// The values of `total` and `grand` after 3 is typed into `sum.a`, and whether the notice shows.
fn typed(base: &[u8]) -> (String, String, bool) {
    let mut s = session(base, None);
    let mut edit = ready(&s);
    type_into(&mut edit, &mut s, "sum.a", "3");
    assert_eq!(values(&edit, "sum.a"), ["3"]);
    let (doc, _) = read_document(base, None).unwrap();
    let of = |name: &str| named(&s, name)[0].1.value.clone();
    (
        of("total"),
        of("grand"),
        crate::pdf::form::has_scripts(&doc),
    )
}

#[test]
fn a_total_that_would_leave_a_field_out_is_not_calculated_and_is_told_of() {
    let done = ("3".to_owned(), "3".to_owned(), false);
    let stays = (String::new(), String::new(), true);
    for other in [Other::Shown, Other::Button, Other::Signature] {
        assert_eq!(typed(&tree(other, "\"sum\"")), done, "{other:?}");
    }
    for other in [
        Other::Hidden,
        Other::NoWidget,
        Other::NoPage,
        Other::NoKind,
        Other::Foreign,
    ] {
        assert_eq!(typed(&tree(other, "\"sum\"")), stays, "{other:?}");
    }
    // By its own name: a field that is not listed, and one that is not there.
    assert_eq!(typed(&tree(Other::Hidden, "\"sum.a\", \"sum.b\"")), stays);
    assert_eq!(typed(&tree(Other::Shown, "\"sum.a\", \"nothing\"")), stays);
    // What does not read the hidden field is calculated.
    assert_eq!(typed(&tree(Other::Hidden, "\"sum.a\"")), done);
}

#[test]
fn without_a_font_a_filled_copy_keeps_its_totals() {
    let base = tree(Other::Shown, "\"tick\"");
    let tick = data(&[("tick", "5")]);
    let copy = crate::fillform::fill_copy(&base, &tick, None, false).expect("a copy");
    let s = EditSession::load(copy.bytes, None).unwrap();
    assert!(named(&s, "tick")[0].1.checked);
    assert_eq!(named(&s, "total")[0].1.value, "");
    // A text fails without a font, as before.
    let text = data(&[("sum.a", "1")]);
    assert!(crate::fillform::fill_copy(&base, &text, None, false).is_err());
    let font = font();
    let copy = crate::fillform::fill_copy(&base, &tick, Some(&font), false).expect("a copy");
    let s = EditSession::load(copy.bytes, None).unwrap();
    assert_eq!(named(&s, "total")[0].1.value, "5");
}
