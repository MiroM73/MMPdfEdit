//! Tests of the form fields of an edit session (#15): how a file is read, what a filled value
//! writes, and what PDFium shows of it. The tests that render are skipped without `pdfium.dll`.

use lopdf::{Document, Object, Stream, dictionary};

use super::tests::{document, font, look, saved, session, whole};
use super::*;
use crate::pdf::annot::{Field, FieldKind};

const SLOVAK: &str = "Čťľňĺŕôžšď";

/// A page of 300 x 200 (crop box 10 10 290 190) with a text field, a check box, two radio buttons of
/// one field and a combo box.
fn form(read_only: bool) -> Vec<u8> {
    let mut doc = document(1, 0);
    let stream = |doc: &mut Document, content: &str| {
        doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 20.into(), 20.into()],
            },
            content.as_bytes().to_vec(),
        ))
    };
    let boxed = |a: i64, b: i64, c: i64, d: i64| -> Vec<Object> {
        vec![a.into(), b.into(), c.into(), d.into()]
    };
    let text = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
        "T" => Object::string_literal("name"),
        "Ff" => if read_only { 1 } else { 0 },
        "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
        "MaxLen" => 20,
        "Rect" => boxed(20, 150, 200, 175),
        "MK" => dictionary! { "BC" => vec![0.into()] },
    });
    let (yes, off) = (stream(&mut doc, "0 0 20 20 re f"), stream(&mut doc, ""));
    let check = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Btn",
        "T" => Object::string_literal("agree"), "AS" => "Off",
        "AP" => dictionary! { "N" => dictionary! { "Yes" => yes, "Off" => off } },
        "Rect" => boxed(20, 100, 40, 120),
    });
    let radio = doc.new_object_id();
    let kid = |doc: &mut Document, state: &str, x: i64| {
        let (on, off) = (stream(doc, "0 0 20 20 re f"), stream(doc, ""));
        let mut normal = dictionary! { "Off" => off };
        normal.set(state, on);
        doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "Parent" => radio, "AS" => "Off",
            "AP" => dictionary! { "N" => normal },
            "Rect" => boxed(x, 60, x + 20, 80),
        })
    };
    let (a, b) = (kid(&mut doc, "A", 20), kid(&mut doc, "B", 60));
    doc.objects.insert(
        radio,
        dictionary! {
            "FT" => "Btn", "Ff" => 32768, "T" => Object::string_literal("shape"),
            "V" => "Off", "Kids" => vec![a.into(), b.into()],
        }
        .into(),
    );
    let combo = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Ch", "Ff" => 131_072,
        "T" => Object::string_literal("colour"),
        "Opt" => vec![
            Object::string_literal("Red"),
            vec![Object::string_literal("g"), Object::string_literal("Green")].into(),
        ],
        "DA" => Object::string_literal("/Helv 0 Tf 0 g"),
        "Rect" => boxed(100, 100, 200, 120),
    });
    let fields: Vec<Object> = [text, check, radio, combo].map(Object::from).to_vec();
    let widgets: Vec<Object> = [text, check, a, b, combo].map(Object::from).to_vec();
    let page = doc.get_pages()[&1];
    doc.get_object_mut(page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Annots", widgets);
    let acro = doc.add_object(dictionary! { "Fields" => fields });
    let catalog = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_object_mut(catalog)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("AcroForm", acro);
    saved(doc)
}

fn fields(session: &EditSession) -> Vec<(AnnotKey, Field)> {
    session
        .annotations()
        .into_iter()
        .filter_map(|l| match l.annot {
            Annot::Field(f) => Some((l.key, f)),
            _ => None,
        })
        .collect()
}

fn named(session: &EditSession, name: &str) -> Vec<(AnnotKey, Field)> {
    fields(session)
        .into_iter()
        .filter(|(_, f)| f.name == name)
        .collect()
}

/// The dictionary with `/T` `name` in a file.
fn node(doc: &Document, name: &str) -> Dictionary {
    doc.objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .find(|d| {
            d.get(b"T")
                .ok()
                .and_then(|t| lopdf::decode_text_string(t).ok())
                .as_deref()
                == Some(name)
        })
        .unwrap_or_else(|| panic!("no field {name}"))
        .clone()
}

fn value_of(doc: &Document, name: &str) -> Option<String> {
    let v = node(doc, name).get(b"V").ok()?.clone();
    match v {
        Object::Name(n) => Some(String::from_utf8_lossy(&n).into_owned()),
        other => lopdf::decode_text_string(&other).ok(),
    }
}

fn with_value(field: &Field, value: &str) -> Annot {
    Annot::Field(Field {
        value: value.into(),
        font: font().name().into(),
        ..field.clone()
    })
}

#[test]
fn the_fields_of_a_file_are_listed_with_their_widgets() {
    let s = session(&form(false), None);
    let all = fields(&s);
    assert_eq!(all.len(), 5, "{all:?}");
    let (_, text) = &named(&s, "name")[0];
    assert!(matches!(
        text.kind,
        FieldKind::Text {
            max_len: Some(20),
            ..
        }
    ));
    let radio = named(&s, "shape");
    assert_eq!(radio.len(), 2);
    assert_eq!(radio[0].1.group, radio[1].1.group);
    assert_ne!(radio[0].1.group, text.group);
    assert!(
        matches!(&radio[1].1.kind, FieldKind::Radio { on, clear: true } if on == "B"),
        "{:?}",
        radio[1].1.kind
    );
    let combo = &named(&s, "colour")[0].1;
    let FieldKind::Combo { choices, .. } = &combo.kind else {
        panic!("{combo:?}");
    };
    assert_eq!(choices.len(), 2);
    assert_eq!(choices[1].label, "Green");
    // A widget is not a comment.
    assert!(
        s.annotations()
            .iter()
            .all(|l| matches!(l.annot, Annot::Field(_)))
    );
}

#[test]
fn a_read_only_field_is_only_shown() {
    let mut s = session(&form(true), None);
    let (key, field) = named(&s, "name").remove(0);
    assert_eq!(
        s.annotations()
            .iter()
            .find(|l| l.key == key)
            .unwrap()
            .access,
        Access::View
    );
    assert_eq!(
        s.apply(Some(key), Some(with_value(&field, "x")))
            .unwrap_err(),
        EditError::NotEditable
    );
}

#[test]
fn a_field_cannot_be_deleted_changed_in_kind_or_overfilled() {
    let mut s = session(&form(false), None);
    let (key, field) = named(&s, "name").remove(0);
    assert_eq!(
        s.apply(Some(key), None).unwrap_err(),
        EditError::NotEditable
    );
    let mut moved = field.clone();
    moved.name = "other".into();
    assert_eq!(
        s.apply(Some(key), Some(Annot::Field(moved))).unwrap_err(),
        EditError::NotEditable
    );
    assert_eq!(
        s.apply(Some(key), Some(with_value(&field, &"x".repeat(21))))
            .unwrap_err(),
        EditError::NotEditable
    );
    assert!(
        s.apply(Some(key), Some(with_value(&field, &"x".repeat(20))))
            .is_ok()
    );
}

#[test]
fn a_text_value_is_written_with_its_appearance() {
    let mut s = session(&form(false), None);
    let (key, field) = named(&s, "name").remove(0);
    s.apply(Some(key), Some(with_value(&field, SLOVAK)))
        .unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    assert_eq!(value_of(&doc, "name").as_deref(), Some(SLOVAK));
    // Read again, the value is the one that was written.
    let again = session(&bytes, None);
    assert_eq!(named(&again, "name")[0].1.value, SLOVAK);
    // The appearance draws it: dark pixels in the rectangle of the field that were not there.
    let (Some(before), Some(after)) = (look(&form(false), None, 0), look(&bytes, None, 0)) else {
        return;
    };
    let dark = |seen: &[u8]| {
        let width = 600;
        let scale = 600.0 / 280.0;
        // View: x from the left of the crop box, y from the top (190 - 175 .. 190 - 150).
        let (x0, x1) = ((30.0 * scale) as usize, (200.0 * scale) as usize);
        let (y0, y1) = ((18.0 * scale) as usize, (38.0 * scale) as usize);
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| seen[(y * width + x) * 4] < 100)
            .count()
    };
    assert!(dark(&after.drawn) > dark(&before.drawn) + 50);
}

#[test]
fn going_back_to_the_file_gives_an_empty_update() {
    let mut s = session(&form(false), None);
    let (key, field) = named(&s, "name").remove(0);
    let done = s.apply(Some(key), Some(with_value(&field, "Ann"))).unwrap();
    assert!(!s.tail().unwrap().bytes.is_empty());
    s.apply(Some(key), done.before).unwrap();
    assert!(s.tail().unwrap().bytes.is_empty());
}

#[test]
fn a_check_box_switches_its_state() {
    let mut s = session(&form(false), None);
    let (key, field) = named(&s, "agree").remove(0);
    assert!(!field.checked);
    let on = Annot::Field(Field {
        checked: true,
        ..field
    });
    s.apply(Some(key), Some(on)).unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    assert_eq!(value_of(&doc, "agree").as_deref(), Some("Yes"));
    assert_eq!(
        node(&doc, "agree").get(b"AS").unwrap().as_name().unwrap(),
        b"Yes"
    );
    assert!(named(&session(&bytes, None), "agree")[0].1.checked);
}

#[test]
fn a_radio_button_sets_the_value_of_its_field() {
    let mut s = session(&form(false), None);
    let radio = named(&s, "shape");
    let (a, b) = (&radio[0], &radio[1]);
    let checked = |f: &Field, on: bool| {
        Annot::Field(Field {
            checked: on,
            ..f.clone()
        })
    };
    let changes = [
        Change {
            key: Some(b.0),
            after: Some(checked(&b.1, true)),
        },
        Change {
            key: Some(a.0),
            after: Some(checked(&a.1, false)),
        },
    ];
    s.apply_group(&changes).unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    assert_eq!(value_of(&doc, "shape").as_deref(), Some("B"));
    let again = named(&session(&bytes, None), "shape");
    assert!(!again[0].1.checked && again[1].1.checked);
}

#[test]
fn a_combo_box_takes_a_listed_choice_only() {
    let mut s = session(&form(false), None);
    let (key, field) = named(&s, "colour").remove(0);
    assert_eq!(
        s.apply(Some(key), Some(with_value(&field, "nothing")))
            .unwrap_err(),
        EditError::NotEditable
    );
    s.apply(Some(key), Some(with_value(&field, "g"))).unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    assert_eq!(value_of(&doc, "colour").as_deref(), Some("g"));
}

#[test]
fn a_value_needs_its_font() {
    let mut s = session(&form(false), None);
    let (key, field) = named(&s, "name").remove(0);
    let without = Annot::Field(Field {
        value: "x".into(),
        font: "Missing".into(),
        ..field
    });
    assert!(matches!(
        s.apply(Some(key), Some(without)).unwrap_err(),
        EditError::UnknownFont(_)
    ));
}

/// A multi-line and a comb text field are drawn too: PDFium shows dark pixels in the field.
#[test]
fn multiline_and_comb_values_are_drawn() {
    for (flags, value) in [(4096, "first\nsecond"), (1 << 24, "ABC")] {
        let mut doc = Document::load_mem(&form(false)).unwrap();
        let text = doc
            .objects
            .iter()
            .find(|(_, o)| o.as_dict().is_ok_and(|d| d.has(b"MaxLen")))
            .map(|(id, _)| *id)
            .unwrap();
        doc.get_object_mut(text)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Ff", flags);
        let base = saved(doc);
        let mut s = session(&base, None);
        let (key, field) = named(&s, "name").remove(0);
        s.apply(Some(key), Some(with_value(&field, value))).unwrap();
        let bytes = whole(&mut s);
        let (Some(before), Some(after)) = (look(&base, None, 0), look(&bytes, None, 0)) else {
            return;
        };
        let changed = before
            .drawn
            .iter()
            .zip(&after.drawn)
            .filter(|(a, b)| a != b)
            .count();
        assert!(changed > 200, "{flags}: {changed} bytes differ");
        assert_eq!(named(&session(&bytes, None), "name")[0].1.value, value);
    }
}

/// #76: a form with scripts is recognised; a plain one is not.
#[test]
fn scripts_of_a_form_are_found() {
    let plain = form(false);
    let (doc, _) = read_document(&plain, None).unwrap();
    assert!(!crate::pdf::form::has_scripts(&doc));
    // A widget with additional actions.
    let (mut doc, _) = read_document(&plain, None).unwrap();
    let widget = doc
        .objects
        .iter()
        .find_map(|(id, o)| {
            let d = o.as_dict().ok()?;
            (d.get(b"Subtype").ok()?.as_name().ok()? == b"Widget").then_some(*id)
        })
        .unwrap();
    doc.get_object_mut(widget)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("AA", dictionary! { "C" => Object::Null });
    assert!(crate::pdf::form::has_scripts(&doc));
    // A calculation order.
    let (mut doc, _) = read_document(&plain, None).unwrap();
    let catalog = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let acro = doc
        .get_object(catalog)
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"AcroForm")
        .unwrap()
        .as_reference()
        .unwrap();
    doc.get_object_mut(acro)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("CO", vec![Object::Reference(widget)]);
    assert!(crate::pdf::form::has_scripts(&doc));
}

/// #77: the fields of a page turned in the session are shown where the turned page has them, stay
/// fillable, and the value is written for the file's page; undo across the turn works.
#[test]
fn fields_of_a_turned_page_are_filled_where_the_page_shows_them() {
    let mut s = session(&form(false), None);
    let (key, upright) = named(&s, "name").remove(0);
    let turn = |quarters| PageOp::Rotate {
        pages: vec![0],
        quarters,
    };
    s.apply_pages(&turn(1)).unwrap();
    let listed = s.annotations().into_iter().find(|l| l.key == key).unwrap();
    assert_eq!(listed.access, Access::Full, "a field stays fillable");
    let Annot::Field(turned) = &listed.annot else {
        panic!("{listed:?}");
    };
    // The page is 300 x 200 (crop 280 x 180) upright, 180 x 280 turned: the box moved.
    assert_ne!(turned.rect, upright.rect);
    assert!(
        turned.rect.x1 <= 180.5 && turned.rect.y1 <= 280.5,
        "{turned:?}"
    );
    // Filled with the rect the UI has (the turned one); the answer is in that frame too.
    let done = s.apply(Some(key), Some(with_value(turned, "Ann"))).unwrap();
    let Some(Annot::Field(after)) = &done.after else {
        panic!("{done:?}");
    };
    assert_eq!((after.rect, after.value.as_str()), (turned.rect, "Ann"));
    // Turned back, the same field is where the file has it; an undo with the old rect works.
    s.apply_pages(&turn(-1)).unwrap();
    s.apply(Some(key), done.before.clone()).unwrap();
    s.apply(Some(key), done.after.clone()).unwrap();
    let bytes = whole(&mut s);
    let (doc, _) = read_document(&bytes, None).unwrap();
    assert_eq!(value_of(&doc, "name").as_deref(), Some("Ann"));
    let after = session(&bytes, None);
    assert_eq!(named(&after, "name")[0].1.rect, upright.rect);
}

/// #77: a widget turned against its page (`/MK /R`) is fillable; its appearance is drawn upright
/// in a box with the sides swapped and turned by `/Matrix`.
#[test]
fn a_rotated_widget_gets_a_turned_appearance() {
    for (turn, matrix, swapped) in [
        (90, [0.0, 1.0, -1.0, 0.0, 180.0, 0.0], true),
        (180, [-1.0, 0.0, 0.0, -1.0, 180.0, 25.0], false),
        (270, [0.0, -1.0, 1.0, 0.0, 0.0, 25.0], true),
    ] {
        let (mut doc, _) = read_document(&form(false), None).unwrap();
        let widget = doc
            .objects
            .iter()
            .find_map(|(id, o)| {
                let d = o.as_dict().ok()?;
                (d.get(b"T").ok()? == &Object::string_literal("name")).then_some(*id)
            })
            .unwrap();
        doc.get_object_mut(widget)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("MK", dictionary! { "R" => turn });
        let mut s = session(&saved(doc), None);
        let (key, field) = named(&s, "name").remove(0);
        // The text field is 180 x 25.
        s.apply(Some(key), Some(with_value(&field, "Ann"))).unwrap();
        let bytes = whole(&mut s);
        let (doc, _) = read_document(&bytes, None).unwrap();
        let ap = node(&doc, "name")
            .get(b"AP")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"N")
            .unwrap()
            .as_reference()
            .unwrap();
        let stream = doc.get_object(ap).unwrap().as_stream().unwrap();
        let numbers = |key: &[u8]| -> Vec<f32> {
            stream
                .dict
                .get(key)
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .map(|o| o.as_float().unwrap())
                .collect()
        };
        assert_eq!(numbers(b"Matrix"), matrix, "turn {turn}");
        let bbox = numbers(b"BBox");
        let want = if swapped {
            [0.0, 0.0, 25.0, 180.0]
        } else {
            [0.0, 0.0, 180.0, 25.0]
        };
        assert_eq!(bbox, want, "turn {turn}");
        assert_eq!(value_of(&doc, "name").as_deref(), Some("Ann"));
    }
}

/// #77: a widget with `/MK /R` on a page the file turns by the same angle reads upright and starts
/// where the text starts (`/Q` 0: the left end of the box on the screen). What PDFium draws of the
/// filled value is compared with the box the session lists: a wrong `/Matrix` lays the text on
/// its side (too tall), a flipped one starts at the other end.
#[test]
fn a_rotated_widget_on_a_turned_page_reads_upright() {
    for (angle, rect) in [
        (90, [30, 20, 55, 180]),
        (180, [30, 20, 200, 45]),
        (270, [30, 20, 55, 180]),
    ] {
        let (mut doc, _) = read_document(&form(false), None).unwrap();
        let page = doc.get_pages()[&1];
        let widget = doc
            .objects
            .iter()
            .find_map(|(id, o)| {
                let d = o.as_dict().ok()?;
                (d.get(b"T").ok()? == &Object::string_literal("name")).then_some(*id)
            })
            .unwrap();
        doc.get_object_mut(page)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Rotate", angle);
        let dict = doc.get_object_mut(widget).unwrap().as_dict_mut().unwrap();
        dict.set(
            "Rect",
            rect.iter().map(|&v| v.into()).collect::<Vec<Object>>(),
        );
        dict.set("MK", dictionary! { "R" => angle });
        dict.set("Q", 0);
        let base = saved(doc);
        let mut s = session(&base, None);
        let (key, field) = named(&s, "name").remove(0);
        s.apply(Some(key), Some(with_value(&field, "Hi"))).unwrap();
        let bytes = whole(&mut s);
        let (Some(before), Some(after)) = (look(&base, None, 0), look(&bytes, None, 0)) else {
            return;
        };
        let width = 600;
        let scale = width as f32 / s.view_size(0).unwrap().0;
        let (box_x0, box_x1) = (field.rect.x0 * scale, field.rect.x1 * scale);
        let (mut x0, mut x1, mut y0, mut y1) = (usize::MAX, 0, usize::MAX, 0);
        for (i, (a, b)) in after
            .drawn
            .chunks(4)
            .zip(before.drawn.chunks(4))
            .enumerate()
        {
            if a[0] < 100 && b[0] >= 100 {
                let (x, y) = (i % width, i / width);
                (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
            }
        }
        assert!(x1 > x0, "{angle}: the value is drawn");
        assert!(
            (x1 - x0) > (y1 - y0),
            "{angle}: wider than tall: {x0}..{x1} x {y0}..{y1}"
        );
        let span = box_x1 - box_x0;
        assert!(
            x0 as f32 >= box_x0 - 2.0 && (x0 as f32) < box_x0 + span * 0.3,
            "{angle}: starts at the left end of {box_x0}..{box_x1}, not at {x0}"
        );
    }
}
