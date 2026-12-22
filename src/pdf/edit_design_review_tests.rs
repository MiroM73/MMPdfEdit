//! The faults an independent review found in the engine of form design (#122): undo of a delete on a
//! turned page, values of a file that a move must not touch, names, inherited keys, export values.

use lopdf::{Document, Object, Stream, dictionary};

use super::design_tests::{add, field, foreign, list, named, node, radio, set, text};
use super::tests::{document, font, rect, saved, session, whole};
use super::*;
use crate::pdf::annot::{Field, FieldKind};
use crate::pdf::form;

/// The foreign file with one field node changed.
fn tweaked(name: &str, change: impl Fn(&mut Document, ObjectId)) -> Vec<u8> {
    let mut doc = Document::load_mem(&foreign()).unwrap();
    let id = *doc
        .objects
        .iter()
        .find(|(_, o)| {
            o.as_dict()
                .is_ok_and(|d| parse::text(&doc, d, b"T").as_deref() == Some(name))
        })
        .unwrap()
        .0;
    change(&mut doc, id);
    saved(doc)
}

fn moved(mut f: Field) -> Field {
    f.rect.x0 += 30.0;
    f.rect.x1 += 30.0;
    f
}

fn turn(s: &mut EditSession, quarters: i32) {
    s.apply_pages(&PageOp::Rotate {
        pages: vec![0],
        quarters,
    })
    .unwrap();
}

fn reload(s: &mut EditSession) -> Document {
    Document::load_mem(&whole(s)).unwrap()
}

#[test]
fn a_deleted_field_comes_back_on_a_turned_page() {
    // One of the file.
    let mut s = session(&foreign(), None);
    turn(&mut s, 1);
    let (key, shown, _) = named(&s, "person.name").remove(0);
    let gone = set(&mut s, key, None).unwrap();
    let back = Change {
        key: Some(key),
        after: gone.before,
    };
    s.apply_group(&[back]).unwrap();
    assert_eq!(named(&s, "person.name").remove(0).1.rect, shown.rect);
    turn(&mut s, -1);
    assert!(s.tail().unwrap().bytes.is_empty());
    // A new one, made before the turn.
    let mut s = session(&saved(document(1, 0)), None);
    let at = rect(20.0, 30.0, 90.0, 50.0);
    add(&mut s, vec![field("T", text(), at)]).unwrap();
    turn(&mut s, 1);
    let key = named(&s, "T")[0].0;
    let gone = set(&mut s, key, None).unwrap();
    let back = Change {
        key: Some(key),
        after: gone.before,
    };
    s.apply_group(&[back]).unwrap();
    turn(&mut s, -1);
    let got = named(&s, "T").remove(0).1.rect;
    assert!((got.x0 - at.x0).abs() < 0.01 && (got.y1 - at.y1).abs() < 0.01);
}

#[test]
fn a_refused_group_gives_back_what_it_deleted() {
    let mut s = session(&foreign(), None);
    turn(&mut s, 1);
    let key = named(&s, "person.name")[0].0;
    let bad = field("a.b", text(), rect(10.0, 10.0, 60.0, 30.0));
    let group = [
        Change {
            key: Some(key),
            after: None,
        },
        Change {
            key: None,
            after: Some(Annot::Field(bad)),
        },
    ];
    assert!(s.apply_group(&group).is_err());
    assert_eq!(named(&s, "person.name").len(), 1);
}

#[test]
fn undo_brings_back_what_a_new_field_could_not_be() {
    let odd = tweaked("name", |doc, id| {
        let dict = doc.get_dictionary_mut(id).unwrap();
        dict.set("BS", dictionary! { "W" => -1 });
        dict.set("T", Object::string_literal("a\nb"));
    });
    let mut s = session(&odd, None);
    let (key, mut f, _) = named(&s, "person.a\nb").remove(0);
    f.name = "person.good".into();
    let done = set(&mut s, key, Some(f)).unwrap();
    s.apply_group(&[Change {
        key: Some(key),
        after: done.before,
    }])
    .unwrap();
    let gone = set(&mut s, key, None).unwrap();
    s.apply_group(&[Change {
        key: Some(key),
        after: gone.before,
    }])
    .unwrap();
    assert!(s.tail().unwrap().bytes.is_empty());
}

#[test]
fn a_move_leaves_the_value_as_the_file_has_it() {
    type Tweak = fn(&mut Document, ObjectId);
    let cases: [(&str, Tweak); 4] = [
        ("stream", |doc, id| {
            let value = doc.add_object(Stream::new(dictionary! {}, b"long".to_vec()));
            let dict = doc.get_dictionary_mut(id).unwrap();
            dict.set("V", value);
            dict.set("Ff", 1);
        }),
        ("array of a combo box", |doc, id| {
            let dict = doc.get_dictionary_mut(id).unwrap();
            dict.set("FT", "Ch");
            dict.set("Ff", form::COMBO | 1);
            dict.set("Opt", vec![Object::string_literal("Red")]);
            dict.set("V", vec![Object::string_literal("Red")]);
        }),
        ("name of a combo box", |doc, id| {
            let dict = doc.get_dictionary_mut(id).unwrap();
            dict.set("FT", "Ch");
            dict.set("Ff", form::COMBO);
            dict.set("Opt", vec![Object::string_literal("Red")]);
            dict.set("V", "Red");
        }),
        ("too long, with rich text", |doc, id| {
            let dict = doc.get_dictionary_mut(id).unwrap();
            dict.set("MaxLen", 1);
            dict.set("RV", Object::string_literal("<body/>"));
        }),
    ];
    for (what, tweak) in cases {
        let bytes = tweaked("name", tweak);
        let before = node(&Document::load_mem(&bytes).unwrap(), "name").unwrap();
        let mut s = session(&bytes, None);
        let (key, f, _) = named(&s, "person.name").remove(0);
        set(&mut s, key, Some(moved(f.clone()))).unwrap();
        let mut after = node(&reload(&mut s), "name").unwrap();
        after.set("Rect", before.get(b"Rect").unwrap().clone());
        assert_eq!(after, before, "{what}");
        if f.design.foreign_value {
            // Drawn again it would be empty; and it is not fillable when it is no more read-only.
            let mut large = f.clone();
            large.rect.y0 -= 10.0;
            large.font = font().name().into();
            assert!(set(&mut s, key, Some(large)).is_err(), "{what}");
            let mut open = f;
            open.design = std::sync::Arc::new(crate::pdf::field_design::FieldDesign {
                read_only: false,
                ..(*open.design).clone()
            });
            assert_eq!(open.access(), Access::View, "{what}");
        }
    }
}

#[test]
fn a_hidden_button_that_is_on_stays_on() {
    // The second button is on; it is hidden.
    let hidden = tweaked("shape", |doc, id| {
        let kids = doc.get_dictionary(id).unwrap().get(b"Kids").unwrap();
        let kid = kids.as_array().unwrap()[1].as_reference().unwrap();
        doc.get_dictionary_mut(kid).unwrap().set("F", 2);
    });
    let state = |s: &mut EditSession| {
        let shape = node(&reload(s), "shape").unwrap();
        String::from_utf8(shape.get(b"V").unwrap().as_name().unwrap().to_vec()).unwrap()
    };
    let mut s = session(&hidden, None);
    let (key, f, _) = named(&s, "shape").remove(0);
    set(&mut s, key, Some(moved(f))).unwrap();
    add(&mut s, vec![radio("shape", "new", 200.0)]).unwrap();
    assert_eq!(state(&mut s), "1");
    set(&mut s, key, None).unwrap();
    assert_eq!(state(&mut s), "1");
}

#[test]
fn a_group_keeps_its_changes_when_only_new_buttons_are_left() {
    let mut s = session(&foreign(), None);
    add(&mut s, vec![radio("shape", "new", 200.0)]).unwrap();
    let all: Vec<Change> = named(&s, "shape")
        .into_iter()
        .map(|(key, mut f, _)| {
            f.name = "form".into();
            f.required = true;
            Change {
                key: Some(key),
                after: Some(Annot::Field(f)),
            }
        })
        .collect();
    s.apply_group(&all).unwrap();
    for (key, ..) in named(&s, "form").into_iter().take(3) {
        set(&mut s, key, None).unwrap();
    }
    let again = session(&whole(&mut s), None);
    let left = named(&again, "form");
    assert_eq!(left.len(), 1);
    assert!(left[0].1.required);
}

#[test]
fn a_name_that_was_free_for_a_while_is_taken_again() {
    let mut s = session(&foreign(), None);
    let rename = |s: &mut EditSession, from: &str, to: &str| {
        let all: Vec<Change> = named(s, from)
            .into_iter()
            .map(|(key, mut f, _)| {
                f.name = to.into();
                Change {
                    key: Some(key),
                    after: Some(Annot::Field(f)),
                }
            })
            .collect();
        s.apply_group(&all)
    };
    rename(&mut s, "shape", "B").unwrap();
    let new = field("shape", text(), rect(10.0, 10.0, 60.0, 30.0));
    add(&mut s, vec![new]).unwrap();
    assert!(matches!(
        rename(&mut s, "B", "shape"),
        Err(EditError::FieldName(_))
    ));
    assert_eq!(named(&s, "B").len(), 3);
}

#[test]
fn a_form_that_is_a_reference_to_nothing_is_made_new() {
    let make = |place: &str| {
        let mut doc = document(1, 0);
        let nothing = Object::Reference((900, 0));
        let null = Object::Reference(doc.add_object(Object::Null));
        let form = match place {
            "form missing" => nothing,
            "form null" => null,
            "fields missing" => dictionary! { "Fields" => nothing }.into(),
            "fields null" => dictionary! { "Fields" => null }.into(),
            _ => Object::Array(Vec::new()),
        };
        let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        doc.get_dictionary_mut(root).unwrap().set("AcroForm", form);
        session(&saved(doc), None)
    };
    let new = || field("T", text(), rect(10.0, 10.0, 60.0, 30.0));
    for place in ["form missing", "form null", "fields missing", "fields null"] {
        let mut s = make(place);
        add(&mut s, vec![new()]).unwrap();
        assert!(node(&reload(&mut s), "T").is_some(), "{place}");
    }
    assert_eq!(
        add(&mut make("array"), vec![new()]).unwrap_err(),
        EditError::FormLocked(FormLock::Damaged)
    );
}

#[test]
fn a_dot_in_a_part_of_a_name_is_replaced_as_a_whole() {
    let dotted = tweaked("name", |doc, id| {
        let dict = doc.get_dictionary_mut(id).unwrap();
        dict.set("T", Object::string_literal("home.street"));
    });
    let mut s = session(&dotted, None);
    let (key, mut f, _) = named(&s, "person.home.street").remove(0);
    f.name = "person.town".into();
    set(&mut s, key, Some(f)).unwrap();
    let again = session(&whole(&mut s), None);
    assert_eq!(named(&again, "person.town").len(), 1);
}

#[test]
fn a_property_of_the_group_is_not_hidden_by_its_buttons() {
    let own = tweaked("shape", |doc, id| {
        let kids = doc.get_dictionary(id).unwrap().get(b"Kids").unwrap();
        for kid in kids.as_array().unwrap().clone() {
            let kid = kid.as_reference().unwrap();
            let flags = 32768 + 16384;
            doc.get_dictionary_mut(kid).unwrap().set("Ff", flags);
        }
    });
    let mut s = session(&own, None);
    let all: Vec<Change> = named(&s, "shape")
        .into_iter()
        .map(|(key, mut f, _)| {
            f.required = true;
            Change {
                key: Some(key),
                after: Some(Annot::Field(f)),
            }
        })
        .collect();
    s.apply_group(&all).unwrap();
    let again = session(&whole(&mut s), None);
    assert!(named(&again, "shape").iter().all(|(_, f, _)| f.required));
}

#[test]
fn export_values_stay_with_their_buttons() {
    let short = tweaked("shape", |doc, id| {
        let one = vec![Object::string_literal("circle")];
        doc.get_dictionary_mut(id).unwrap().set("Opt", one);
    });
    let mut s = session(&short, None);
    let (key, mut f, _) = named(&s, "shape").remove(0);
    f.kind = FieldKind::Radio {
        on: "oval".into(),
        clear: false,
    };
    f.font = font().name().into();
    set(&mut s, key, Some(f)).unwrap();
    add(&mut s, vec![radio("shape", "hexagon", 200.0)]).unwrap();
    let doc = reload(&mut s);
    let exports: Vec<String> = list(&doc, &node(&doc, "shape").unwrap(), b"Opt")
        .iter()
        .map(|o| lopdf::decode_text_string(o).unwrap())
        .collect();
    assert_eq!(exports, ["oval", "1", "2", "hexagon"]);
}

#[test]
fn only_one_new_radio_button_is_on() {
    let mut s = session(&saved(document(1, 0)), None);
    let on = |state: &str, x: f32| Field {
        checked: true,
        ..radio("R", state, x)
    };
    assert!(add(&mut s, vec![on("a", 20.0), on("b", 50.0)]).is_err());
}

#[test]
fn a_move_to_the_place_of_a_turned_page_is_a_move() {
    let mut s = session(&saved(document(1, 0)), None);
    let at = rect(10.0, 10.0, 60.0, 30.0);
    add(&mut s, vec![field("T", text(), at)]).unwrap();
    let (key, mut f, _) = named(&s, "T").remove(0);
    let (w, h) = s.view_size(0).unwrap();
    let there = rect(w - 60.0, h - 30.0, w - 10.0, h - 10.0);
    f.rect = there;
    set(&mut s, key, Some(f)).unwrap();
    assert_eq!(named(&s, "T").remove(0).1.rect, there);
}
