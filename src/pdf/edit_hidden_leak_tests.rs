//! Hidden layers and hidden text (#184), what an independent review found: texts, shapes, positions and
//! annotations that repeat something removed, states that are not certain, damage, and content that
//! took too long.

use std::time::{Duration, Instant};

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use super::hidden_tests::{
    BODY, HIDDEN, LAYERS, Layered, SHOWN, TEXT, check, cleaned, content_of, group, refs, same_look,
    try_clean,
};
use super::redact_tests::{Builder, courier, fonts, form, literal, numbers, reveals, stream};
use super::*;
use crate::pdf::protocol::CancelToken;

const ONE: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
const SPAN: &str = "/OC /Off BDC BT /F1 4 Tf 1 9 Td (SECRET) Tj ET EMC ";

/// The reasons why the copy is refused; empty: it is not.
fn reasons(file: &[u8], items: &[Item]) -> Vec<HiddenReason> {
    match try_clean(file, items) {
        Ok(_) => Vec::new(),
        Err(EditError::Hidden(blocked)) => {
            let found = survey(file, None).unwrap();
            assert_eq!(found.blocked(items[0]), Some(&blocked));
            blocked.reasons.into_iter().collect()
        }
        Err(e) => panic!("{e}"),
    }
}

fn layered(content: &str) -> Vec<u8> {
    let mut l = Layered::new();
    l.page(content, dictionary! {});
    l.bytes()
}

/// A form, a pattern, a font of drawings and a soft mask, all with `text` in their content.
fn drawings(l: &mut Layered, text: &str) -> [Object; 4] {
    let own = l.resources();
    let logo = form(&ONE, Some(own.clone()), &format!("{text}9 9 30 30 re f"));
    let tiles = stream(
        dictionary! { "Type" => "Pattern", "PatternType" => 1, "PaintType" => 1, "TilingType" => 1,
        "BBox" => numbers(&[0.0, 0.0, 20.0, 20.0]), "XStep" => 20, "YStep" => 20,
        "Resources" => own.clone() },
        format!("{text}1 0 0 rg 0 0 20 20 re f"),
    );
    let glyph = stream(dictionary! {}, format!("600 0 d0 {text}0 0 400 400 re f"));
    let glyph = l.b.doc.add_object(glyph);
    let font = dictionary! {
        "Type" => "Font", "Subtype" => "Type3", "FontMatrix" => numbers(&[0.001, 0.0, 0.0, 0.001, 0.0, 0.0]),
        "FontBBox" => numbers(&[0.0, 0.0, 600.0, 600.0]), "FirstChar" => 65, "LastChar" => 65,
        "Widths" => vec![600.into()], "CharProcs" => dictionary! { "a" => glyph },
        "Encoding" => dictionary! { "Differences" => vec![65.into(), "a".into()] },
        "Resources" => own.clone(),
    };
    let mut mask = form(&ONE, Some(own), &format!("{text}1 g 0 0 600 800 re f"));
    let kind = dictionary! { "S" => "Transparency", "CS" => "DeviceGray" };
    mask.dict.set("Group", kind);
    let mask = l.b.doc.add_object(mask);
    let state = dictionary! { "SMask" => dictionary! { "S" => "Luminosity", "G" => mask } };
    [
        l.b.doc.add_object(logo).into(),
        l.b.doc.add_object(tiles).into(),
        font.into(),
        state.into(),
    ]
}

/// What is drawn in a mark loses a part: the texts of the mark and of its structure element go. The
/// texts of the same drawing without a loss stay.
#[test]
fn texts_around_a_drawing_that_lost_something_go() {
    const DRAWS: [&str; 4] = [
        "/X Do",
        "/Pattern cs /X scn 100 100 90 90 re f",
        "BT /X 30 Tf 300 300 Td (AA) Tj ET",
        "/X gs 400 500 50 50 re f",
    ];
    // Drawn by the page, or by a form on it.
    for nested in [false, true] {
        let mut l = Layered::new();
        let mut names = [(); 4].map(|()| Dictionary::new());
        names[2].set("F1", courier());
        let mut content = BODY.to_owned();
        let mut words = [Vec::new(), Vec::new()];
        for (which, (name, text)) in [("Less", SPAN), ("Whole", "")].into_iter().enumerate() {
            let objects = drawings(&mut l, text);
            for (number, (object, draw)) in objects.into_iter().zip(DRAWS).enumerate() {
                names[number].set(name, object);
                let mcid = which * 4 + number;
                let draw = draw.replace('X', name);
                content += &format!(
                    "q /Span <</MCID {mcid} /ActualText (TEXT-{mcid}-)>> BDC {draw} EMC Q\n"
                );
                words[which].push(format!("TEXT-{mcid}-"));
                words[which].push(format!("ALT-{mcid}-"));
            }
        }
        let [forms, tiles, types, states] = names;
        let mut resources = dictionary! { "XObject" => forms, "Pattern" => tiles, "Font" => types,
        "ExtGState" => states };
        let mut inner = None;
        if nested {
            let object = form(&ONE, Some(resources), &content);
            let object = l.b.doc.add_object(object);
            inner = Some(object);
            content = "/P <</MCID 99 /Alt (AROUND-ALL)>> BDC /Inner Do EMC".into();
            resources = dictionary! { "XObject" => dictionary! { "Inner" => object } };
            words[0].push("AROUND-ALL".into());
        }
        let page = l.page(&content, resources);
        let doc = &mut l.b.doc;
        let tree = doc.new_object_id();
        let mut element = |mcid: i64| {
            let mut item = dictionary! { "Type" => "MCR", "MCID" => mcid, "Pg" => page };
            if let Some(form) = inner {
                item.set("Stm", form);
            }
            doc.add_object(
                dictionary! { "Type" => "StructElem", "S" => "P", "P" => tree, "K" => item,
                "Alt" => literal(&format!("ALT-{mcid}-")) },
            )
        };
        let kids: Vec<ObjectId> = (0..8).map(&mut element).collect();
        doc.objects.insert(
            tree,
            dictionary! { "Type" => "StructTreeRoot", "K" => refs(&kids) }.into(),
        );
        let catalog = l.b.catalog;
        l.b.set(catalog, "StructTreeRoot", tree);
        let mut gone: Vec<&str> = words[0].iter().map(String::as_str).collect();
        gone.push("SECRET");
        let stays: Vec<&str> = words[1].iter().map(String::as_str).collect();
        check(l.b.finish(), LAYERS, &gone, &stays);
    }
}

#[test]
fn texts_around_a_form_with_invisible_text_go() {
    let mut b = Builder::new();
    let inner = "BT /F1 20 Tf 50 500 Td (SEEN) Tj 3 Tr (SECRET) Tj ET";
    let inner = b.doc.add_object(form(&ONE, Some(fonts()), inner));
    let mut resources = fonts();
    resources.set("XObject", dictionary! { "Fm" => inner });
    b.page("/Span <</ActualText (REPEATED)>> BDC /Fm Do EMC", resources);
    check(b.finish(), TEXT, &["SECRET", "REPEATED"], &["SEEN"]);
}

/// A page that cannot be read, with a text nobody can find, around a form that loses something.
#[test]
fn a_loss_in_a_page_that_cannot_be_read_is_refused() {
    let mut l = Layered::new();
    // How a page that cannot be read shows text is not known either, so this has none.
    let content = "/OC /Off BDC 5 5 9 9 re f EMC 0 0 9 9 re f";
    let inner = form(&ONE, Some(l.resources()), content);
    let inner = l.b.doc.add_object(inner);
    let mut resources = fonts();
    resources.set("XObject", dictionary! { "Fm" => inner });
    l.b.page(
        "/Span <</ActualText (REPEATED)>> BDC /Fm Do EMC --1 w",
        resources,
    );
    assert_eq!(reasons(&l.bytes(), LAYERS), [HiddenReason::Unreadable]);
}

/// The outline of hidden text is a clip path for a gradient, or the text itself cuts.
#[test]
fn a_hidden_clip_that_nothing_needs_goes() {
    const FILL: &str = "1 0 0 rg 0 0 600 800 re f";
    const OUTLINE: &str = "101 202 m 303 404 l 505 606 l h W n";
    const LETTERS: &str = "BT /F1 20 Tf 7 Tr 50 500 Td (SECRET) Tj ET 0 Tr";
    for content in [
        format!("/OC /Off BDC q {OUTLINE} {FILL} Q EMC"),
        format!("/OC /Off BDC q {LETTERS} {FILL} Q EMC"),
        // It is painted as well.
        "/OC /Off BDC q 101 202 m 303 404 l 505 606 l h W f Q EMC".into(),
        // It outlives the span, and nothing visible comes before its end.
        format!("q /OC /Off BDC {OUTLINE} {FILL} EMC 5 w Q 9 9 90 90 re f"),
        format!("q /OC /Off BDC {LETTERS} {FILL} EMC 5 w Q 9 9 90 90 re f"),
        // Only its shape is made in the span.
        "/OC /Off BDC q 101 202 m 303 404 l 505 606 l h EMC W n Q".into(),
        "/OC /Off BDC 101 202 m 303 404 l 505 606 l h EMC n".into(),
    ] {
        let file = layered(&format!("{BODY}{content}"));
        let new = cleaned(&file, LAYERS);
        let left = content_of(&new, 0);
        for text in ["101 202", "303", "SECRET", "W"] {
            assert!(!left.contains(text), "{content}: {text}");
        }
        same_look(&file, &new);
    }
}

/// Readers apply a clip path of a hidden layer to what comes after it.
#[test]
fn a_hidden_clip_over_visible_content_stays_only_when_it_is_plain() {
    const AFTER: &str = "EMC 0 0 1 rg 0 0 600 800 re f";
    for path in [
        "100 100 200 200 re",
        "100 100 m 300 100 l 300 300 l 100 300 l h",
        // An L that is not closed.
        "100 100 m 300 100 l 300 200 l 200 200 l 200 400 l 100 400 l",
        "100 100 90 90 re 300 300 90 90 re",
    ] {
        let file = layered(&format!("{BODY}/OC /Off BDC {path} W n {AFTER}"));
        let new = cleaned(&file, LAYERS);
        assert!(content_of(&new, 0).contains("W\nn"), "{path}");
        same_look(&file, &new);
    }
    for path in [
        "100 100 m 300 100 l 300 300 l h W n",
        "100 100 m 300 100 300 100 300 300 c 100 300 l h W n",
        // Parallel to the axes, and the shape of a letter.
        "0 0 m 9 0 l 9 2 l 3 2 l 3 4 l 9 4 l 9 6 l 3 6 l 3 8 l 9 8 l 9 9 l 0 9 l h W n",
        "BT /F1 90 Tf 7 Tr 90 90 Td (SECRET) Tj ET",
        // The state ends in the text object, the cut does not in all programs.
        "BT q /F1 90 Tf 7 Tr 90 90 Td (SECRET) Tj Q ET",
    ] {
        let file = layered(&format!("{BODY}/OC /Off BDC {path} {AFTER}"));
        assert_eq!(reasons(&file, LAYERS), [HiddenReason::Clip], "{path}");
        // The same when a form is drawn after it.
        let mut l = Layered::new();
        let inner = form(&ONE, None, "0 0 600 800 re f");
        let inner = l.b.doc.add_object(inner);
        l.page(
            &format!("/OC /Off BDC {path} EMC /Fm Do"),
            dictionary! { "XObject" => dictionary! { "Fm" => inner } },
        );
        assert_eq!(reasons(&l.bytes(), LAYERS), [HiddenReason::Clip], "{path}");
    }
}

/// Letters with a move of their own: the moves would tell how wide each letter was.
#[test]
fn the_places_of_hidden_letters_go() {
    const LETTERS: &str = "50 650 Td (S) Tj 8.004 0 Td (E) Tj 7.99 0 Td (C) Tj 8.6 -2.5 Td (R) Tj";
    let gone = |file: &[u8], items: &[Item], rest: &[&str]| {
        let new = cleaned(file, items);
        let content = content_of(&new, 0);
        for number in ["8.004", "7.99", "8.6", "2.5"].iter().chain(rest) {
            assert!(!content.contains(number), "{number}: {content}");
        }
        same_look(file, &new);
        content
    };
    // Nothing is left of an object that is hidden as a whole, nor of its settings.
    let file = layered(&format!(
        "{BODY}/OC /Off BDC BT /F1 12 Tf 3.25 Tc 4.5 Tw 87 Tz 13 TL 6 Ts 2 Tr {LETTERS} ET EMC"
    ));
    let content = gone(&file, LAYERS, &["Tc", "Tw", "Tz", "TL", "Ts", "Tr"]);
    assert_eq!(content.matches("BT").count(), 1, "{content}");
    // Matrices do the same as moves.
    let file = layered(&format!(
        "{BODY}/OC /Off BDC q 1 0 0 1 8.004 7.99 cm BT /F1 9 Tf (S) Tj ET 1 0 0 1 8.6 2.5 cm
         BT /F1 9 Tf (E) Tj ET Q EMC"
    ));
    gone(&file, LAYERS, &["cm"]);
    let file = layered(&format!(
        "/OC /Off BDC 0.5 0 0 0.5 8.004 7.99 cm BT /F1 9 Tf (S) Tj ET 1 0 0 1 8.6 2.5 cm
         BT /F1 9 Tf (E) Tj ET EMC {BODY}"
    ));
    let content = gone(&file, LAYERS, &[]);
    assert!(content.contains("0.5 0 0 0.5 12.304 9.24 cm"), "{content}");
    // Text after them depends on the last place only.
    for (hidden, after, left) in [
        ("", "(after) Tj", "74.594 647.5 Td"),
        ("", "0 -20 Td (after) Tj", "74.594 627.5 Td"),
        ("", "1 0 0 1 60 600 Tm (after) Tj", "1 0 0 1 60 600 Tm"),
        ("14 TL T* (T) Tj", "(after) Tj", "74.594 633.5 Td"),
        ("14 TL (T) '", "T* (after) Tj", "74.594 619.5 Td"),
        ("0 -11 TD (T) Tj", "T* (after) Tj", "74.594 625.5 Td"),
        ("0 -11 TD (T) Tj", "(after) '", "11 TL"),
        (
            "2 0 0 2 9 9 Tm 3 4 Td (T) Tj",
            "(after) Tj",
            "2 0 0 2 15 17 Tm",
        ),
        ("2 0 0 2 9 9 Tm 3 4 Td (T) Tj", "", ""),
    ] {
        let file = layered(&format!(
            "BT /F1 12 Tf /OC /Off BDC {LETTERS} {hidden} EMC {after} ET {BODY}"
        ));
        let content = gone(&file, LAYERS, &["-11", "3 4"]);
        assert!(content.contains(left), "{left}: {content}");
        let moves = content.matches("Td").count() + content.matches("Tm").count();
        assert_eq!(moves, 1 + usize::from(!after.is_empty()), "{content}");
    }
    // A setting that visible text needs is written once.
    let file = layered(&format!(
        "/OC /Off BDC BT /F1 12 Tf 3.25 Tc 5 Tc {LETTERS} 1.75 Tc ET EMC
         BT /F1 12 Tf 50 700 Td (after) Tj ET"
    ));
    let content = gone(&file, LAYERS, &["3.25", "5 Tc\n5"]);
    assert_eq!(content.matches("Tc").count(), 1, "{content}");
    assert!(content.contains("1.75 Tc"), "{content}");
    // Invisible text goes the same way.
    let mut b = Builder::new();
    b.page(
        format!("{BODY}BT 3 Tr /F1 12 Tf 91 Tz {LETTERS} ET BT 0 Tr 100 Tz 9 9 Td (after) Tj ET"),
        fonts(),
    );
    gone(&b.bytes(), TEXT, &["91", "3 Tr", "650"]);
}

/// The place in a text object after a `Q` is not the same in all programs.
#[test]
fn a_hidden_move_across_a_state_is_refused() {
    let content = "BT /F1 9 Tf (a) Tj /OC /Off BDC 9 9 Td q 5 5 Td (SECRET) Tj Q EMC (after) Tj ET";
    let file = layered(content);
    assert_eq!(reasons(&file, LAYERS), [HiddenReason::Position]);
}

fn widget(l: &mut Layered, more: &Dictionary) -> ObjectId {
    let mut dict = dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "F" => 4,
    "T" => literal("FIELD-1"), "Rect" => numbers(&[100.0, 100.0, 200.0, 200.0]) };
    for (key, value) in more {
        dict.set(key.clone(), value.clone());
    }
    l.b.doc.add_object(dict)
}

/// The value of a field says what its appearance showed.
#[test]
fn what_an_appearance_repeats_is_not_left() {
    // As a whole hidden: the field goes.
    let mut l = Layered::new();
    let mut hidden = form(&ONE, Some(l.resources()), "BT /F1 20 Tf (SECRET) Tj ET");
    hidden.dict.set("OC", l.off);
    let hidden = l.b.doc.add_object(hidden);
    let page = l.page(BODY, dictionary! {});
    let more = dictionary! { "V" => literal("REPEATED"), "AP" => dictionary! { "N" => hidden } };
    let field = widget(&mut l, &more);
    l.b.set(page, "Annots", refs(&[field]));
    let catalog = l.b.catalog;
    let fields = dictionary! { "Fields" => refs(&[field]) };
    l.b.set(catalog, "AcroForm", fields);
    let new = cleaned(&l.bytes(), LAYERS);
    for text in ["SECRET", "REPEATED", "FIELD-1"] {
        assert!(!reveals(&new, text.as_bytes()), "{text}");
    }

    // A part of it is hidden: refused when there is a text.
    let part = |mut more: Dictionary, above: Option<Dictionary>| {
        let mut l = Layered::new();
        let look = form(&ONE, Some(l.resources()), &format!("{SPAN}0 0 9 9 re f"));
        let look = l.b.doc.add_object(look);
        // The loss is in a form that the appearance draws.
        let outer = dictionary! { "XObject" => dictionary! { "Fm" => look } };
        let outer = l.b.doc.add_object(form(&ONE, Some(outer), "/Fm Do"));
        let page = l.page(BODY, dictionary! {});
        more.set("AP", dictionary! { "N" => outer });
        if let Some(above) = above {
            more.set("Parent", l.b.doc.add_object(above));
        }
        let annot = widget(&mut l, &more);
        l.b.set(page, "Annots", refs(&[annot]));
        reasons(&l.bytes(), LAYERS)
    };
    let refused = [HiddenReason::Unusual];
    let text = || literal("SECRET");
    assert_eq!(part(dictionary! {}, None), []);
    // The hint of a field and the state of a button are no such text.
    let quiet = dictionary! { "TU" => literal("Hint"), "V" => "On", "Contents" => literal("") };
    assert_eq!(part(quiet, None), []);
    for key in ["V", "DV", "RV", "Contents", "RC"] {
        let mut more = Dictionary::new();
        more.set(key, text());
        assert_eq!(part(more, None), refused, "{key}");
    }
    let captions = dictionary! { "MK" => dictionary! { "CA" => text() } };
    assert_eq!(part(captions, None), refused);
    let above = Some(dictionary! { "FT" => "Tx", "V" => text() });
    assert_eq!(part(dictionary! {}, above), refused);
}

#[test]
fn the_small_picture_of_a_page_that_lost_something_goes() {
    let mut l = Layered::new();
    let less = l.page(&format!("{BODY}{HIDDEN}"), dictionary! {});
    let other = l.page(BODY, dictionary! {});
    let with_note = l.page(BODY, dictionary! {});
    let note = dictionary! { "Type" => "Annot", "Subtype" => "Text", "OC" => l.off, "F" => 2,
    "Rect" => numbers(&[0.0, 0.0, 9.0, 9.0]) };
    let note = l.b.doc.add_object(note);
    l.b.set(with_note, "Annots", refs(&[note]));
    for (page, text) in [
        (less, "THUMB-LESS"),
        (other, "THUMB-OTHER"),
        (with_note, "THUMB-NOTE"),
    ] {
        let picture = dictionary! { "Width" => 1, "Height" => 1, "BitsPerComponent" => 8,
        "ColorSpace" => "DeviceGray" };
        let picture = l.b.doc.add_object(stream(picture, text));
        l.b.set(page, "Thumb", picture);
    }
    check(
        l.b.finish(),
        LAYERS,
        &["THUMB-LESS", "THUMB-NOTE"],
        &["THUMB-OTHER"],
    );
}

/// Actions that run when the document or a page is opened may switch layers.
#[test]
fn a_layer_that_an_action_switches_is_not_certain() {
    let content = format!("{BODY}{HIDDEN}/OC /On BDC 9 9 90 90 re f EMC");
    let file = |place: &str, state: &str, on_layer: bool, deep: bool| {
        let mut l = Layered::new();
        let page = l.page(&content, dictionary! {});
        let layer = if on_layer { l.on } else { l.off };
        let list: Vec<Object> = vec![state.into(), layer.into()];
        let mut action = dictionary! { "S" => "SetOCGState", "State" => list };
        if deep {
            // Behind another action, and one that leads to itself.
            let last = l.b.doc.add_object(action);
            let circle = l.b.doc.new_object_id();
            action = dictionary! { "S" => "GoTo", "Next" => refs(&[circle, last]) };
            l.b.doc.objects.insert(circle, action.clone().into());
        }
        let catalog = l.b.catalog;
        match place {
            "OpenAction" => l.b.set(catalog, "OpenAction", action),
            "page" => l.b.set(page, "AA", dictionary! { "O" => action }),
            "leaving" => l.b.set(page, "AA", dictionary! { "C" => action }),
            _ => {
                let note = dictionary! { "Type" => "Annot", "Subtype" => "Link",
                "AA" => dictionary! { "PO" => action },
                "Rect" => numbers(&[0.0, 0.0, 9.0, 9.0]) };
                l.b.set(page, "Annots", vec![Object::from(note)]);
            }
        }
        l.bytes()
    };
    let unsure = [HiddenReason::Layer];
    for place in ["OpenAction", "page", "note"] {
        for deep in [false, true] {
            for (state, on_layer) in [("ON", false), ("OFF", true), ("Toggle", false)] {
                let file = file(place, state, on_layer, deep);
                assert_eq!(reasons(&file, LAYERS), unsure, "{place} {state} {deep}");
            }
            // The state it has anyway.
            for (state, on_layer) in [("OFF", false), ("ON", true)] {
                let file = file(place, state, on_layer, deep);
                assert_eq!(reasons(&file, LAYERS), [], "{place} {state} {deep}");
            }
        }
    }
    assert_eq!(reasons(&file("leaving", "ON", false, false), LAYERS), []);

    // Switching a layer on switches the others of its set off.
    let mut l = Layered::new();
    l.page(&format!("{BODY}{HIDDEN}{SHOWN}"), dictionary! {});
    let third = group(&mut l.b.doc, "THIRD");
    let (catalog, on, off) = (l.b.catalog, l.on, l.off);
    let config = dictionary! { "OFF" => refs(&[off, third]),
    "RBGroups" => vec![refs(&[on, third])] };
    let all = dictionary! { "OCGs" => refs(&[on, off, third]), "D" => config };
    l.b.set(catalog, "OCProperties", all);
    let action = dictionary! { "S" => "SetOCGState", "State" => vec!["ON".into(), third.into()] };
    l.b.set(catalog, "OpenAction", action);
    assert_eq!(reasons(&l.bytes(), LAYERS), unsure);
}

/// Programs do not ask the layer of a mask: without it the picture would hide what is under it.
#[test]
fn the_mask_of_a_visible_picture_stays() {
    for key in ["SMask", "Mask"] {
        let mut l = Layered::new();
        let picture = || {
            let dict = dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 1,
            "Height" => 1, "BitsPerComponent" => 8, "ColorSpace" => "DeviceGray" };
            stream(dict, vec![0u8])
        };
        let mut mask = picture();
        mask.dict.set("OC", l.off);
        if key == "Mask" {
            mask.dict.set("ImageMask", true);
            mask.dict.set("BitsPerComponent", 1);
            mask.dict.remove(b"ColorSpace");
            mask.set_content(vec![0x80]);
        }
        let mask = l.b.doc.add_object(mask);
        let mut image = picture();
        image.dict.set(key, mask);
        let image = l.b.doc.add_object(image);
        l.page(
            &format!("{BODY}{HIDDEN} q 300 0 0 300 40 600 cm /Im Do Q"),
            dictionary! { "XObject" => dictionary! { "Im" => image } },
        );
        let file = l.bytes();
        let new = cleaned(&file, LAYERS);
        same_look(&file, &new);
        let doc = Document::load_mem(&new).unwrap();
        let mut streams = doc.objects.values().filter_map(|o| o.as_stream().ok());
        assert!(streams.any(|s| s.dict.has(key.as_bytes())), "{key}");
    }
}

/// The other items take the last thing away that named a layer.
#[test]
fn hidden_layers_go_together_with_other_items() {
    for (subtype, item) in [
        ("Link", Item::Links),
        ("Square", Item::Comments),
        ("Widget", Item::Forms),
    ] {
        for in_content in [false, true] {
            let mut l = Layered::new();
            // It is shown, and names the layer that is off.
            let member = dictionary! { "Type" => "OCMD", "OCGs" => refs(&[l.on, l.off]) };
            let member = l.b.doc.add_object(member);
            let mut properties = l.properties();
            properties.set("Either", member);
            let page = l.page(
                &format!("{BODY}{HIDDEN}"),
                dictionary! { "Properties" => properties },
            );
            let mut note = dictionary! { "Type" => "Annot", "Subtype" => subtype, "F" => 4,
            "Rect" => numbers(&[0.0, 0.0, 9.0, 9.0]) };
            if in_content {
                // By the names of the page, which are left after it.
                let look = form(&ONE, None, "/OC /Either BDC 0 0 5 5 re f EMC");
                let look = l.b.doc.add_object(look);
                note.set("AP", dictionary! { "N" => look });
            } else {
                note.set("OC", member);
            }
            l.b.set(page, "Annots", vec![Object::from(note)]);
            let file = l.bytes();
            let alone = try_clean(&file, LAYERS).unwrap();
            assert!(reveals(&alone, b"SECRET-LAYER"), "{subtype}");
            let new = cleaned(&file, &[Item::HiddenLayers, item]);
            assert!(!reveals(&new, b"SECRET"), "{subtype} {in_content}");
        }
    }
}

fn quick(what: &str, file: &[u8]) {
    let start = Instant::now();
    survey(file, None).unwrap();
    let time = start.elapsed();
    println!("{what}: {time:?}");
    assert!(time < Duration::from_secs(20), "{what}: {time:?}");
}

/// Small files whose content took minutes: work that every operator did over and over.
#[test]
fn content_that_repeats_work_is_read_quickly() {
    let page = |content: String, more: Dictionary| {
        let mut l = Layered::new();
        l.page(&content, more);
        l.bytes()
    };
    quick("Tr", &page("f 0 Tr ".repeat(200_000), dictionary! {}));

    let mut state = dictionary! { "ca" => 1 };
    for i in 0..20_000 {
        state.set(format!("K{i}"), 1);
    }
    let states = dictionary! { "ExtGState" => dictionary! { "G" => state } };
    let content = format!("{HIDDEN}{}", "/G gs 0 0 1 1 re f ".repeat(20_000));
    quick("gs", &page(content, states));

    let mut l = Layered::new();
    let mut rule: Vec<Object> = vec!["Or".into()];
    rule.extend((0..9000).map(|_| Object::from(l.off)));
    let member = dictionary! { "Type" => "OCMD", "VE" => rule };
    let mut properties = l.properties();
    properties.set("M", member);
    let content = format!("{HIDDEN}{}", "/OC /M BDC EMC ".repeat(20_000));
    l.page(&content, dictionary! { "Properties" => properties });
    quick("rules", &l.bytes());

    // Marks in each other, and as many things that go in the innermost.
    let content = format!(
        "/OC /Off BDC {}{}{} EMC",
        "/A BMC ".repeat(50_000),
        "0 0 1 1 re f ".repeat(50_000),
        "EMC ".repeat(50_000)
    );
    quick("marks", &page(content, dictionary! {}));

    // Matrices under each other.
    let content = format!("{HIDDEN}{}", "1 0 0 1 0 0 cm 0 0 1 1 re f ".repeat(100_000));
    quick("matrices", &page(content, dictionary! {}));

    // A font with many drawings, shown many times.
    let mut l = Layered::new();
    let glyph = stream(dictionary! {}, "600 0 d0 0 0 400 400 re f");
    let glyph = l.b.doc.add_object(glyph);
    let mut glyphs = Dictionary::new();
    (0..5000).for_each(|i| glyphs.set(format!("g{i}"), glyph));
    let font = dictionary! { "Type" => "Font", "Subtype" => "Type3", "CharProcs" => glyphs };
    let content = format!("{HIDDEN}BT /F3 9 Tf {} ET", "(A) Tj ".repeat(50_000));
    let resources = dictionary! { "Font" => dictionary! { "F1" => courier(), "F3" => font } };
    l.page(&content, resources);
    quick("glyphs", &l.bytes());

    // Lists that were read again for every group.
    let mut l = Layered::new();
    let groups: Vec<ObjectId> = (0..10_000)
        .map(|_| l.b.doc.add_object(dictionary! { "Type" => "OCG" }))
        .collect();
    let catalog = l.b.catalog;
    let config = dictionary! { "OFF" => refs(&groups) };
    let all = dictionary! { "OCGs" => refs(&groups), "D" => config };
    l.b.set(catalog, "OCProperties", all);
    l.page(BODY, dictionary! {});
    quick("groups", &l.bytes());
}

/// The window was closed: nobody waits for the answer.
#[test]
fn the_survey_can_be_stopped() {
    let file = layered(&format!("{BODY}{HIDDEN}"));
    let cancel = CancelToken::default();
    assert!(survey_until(&file, None, &cancel).is_ok());
    cancel.cancel();
    assert!(survey_until(&file, None, &cancel).is_err());
}

/// Actions, states and fonts that lead to more and more work: read quickly, or refused.
#[test]
fn small_files_do_not_take_all_memory_or_time() {
    let quick = |file: &[u8]| {
        let start = Instant::now();
        let _ = survey(file, None);
        let took = start.elapsed();
        assert!(took < Duration::from_secs(20), "{took:?}");
    };
    // A list of actions whose next is the list again.
    let mut l = Layered::new();
    l.page(&format!("{BODY}{HIDDEN}"), dictionary! {});
    let list = l.b.doc.new_object_id();
    let one: Object = dictionary! { "S" => "GoTo", "Next" => list }.into();
    l.b.doc.objects.insert(list, vec![one.clone(); 5000].into());
    let root =
        l.b.doc
            .trailer
            .get(b"Root")
            .unwrap()
            .as_reference()
            .unwrap();
    let root = l.b.doc.get_dictionary_mut(root).unwrap();
    root.set("OpenAction", dictionary! { "S" => "GoTo", "Next" => list });
    let file = l.bytes();
    quick(&file);
    assert!(
        survey(&file, None)
            .unwrap()
            .blocked(Item::HiddenLayers)
            .is_none()
    );
    // Graphics states that set nothing.
    let mut l = Layered::new();
    let content = format!(
        "{HIDDEN}{}{}",
        "/G gs ".repeat(20_000),
        "0 0 1 1 re f ".repeat(100_000)
    );
    l.page(
        &content,
        dictionary! { "ExtGState" => dictionary! { "G" => dictionary! { "K" => 1 } } },
    );
    quick(&l.bytes());
}

/// A caret in a hidden layer with a visible line through the text as the other part of the mark.
#[test]
fn a_visible_part_of_a_hidden_mark_is_not_lost_silently() {
    let file = |flags: i64, looks: bool| {
        let mut l = Layered::new();
        let page = l.page(BODY, dictionary! {});
        let look =
            l.b.doc
                .add_object(form(&ONE, None, "1 0 0 rg 0 0 50 20 re f"));
        let rect = numbers(&[50.0, 400.0, 100.0, 420.0]);
        let off = l.off;
        let caret = l.b.doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Caret", "Rect" => rect.clone(), "OC" => off,
        "Contents" => literal("SECRET") });
        let mut strike = dictionary! {
        "Type" => "Annot", "Subtype" => "StrikeOut", "Rect" => rect, "F" => flags,
        "IRT" => caret, "RT" => "Group" };
        if looks {
            strike.set("AP", dictionary! { "N" => look });
        }
        let strike = l.b.doc.add_object(strike);
        l.b.set(page, "Annots", refs(&[caret, strike]));
        l.bytes()
    };
    let layers = [Item::HiddenLayers];
    assert_eq!(reasons(&file(4, true), &layers), [HiddenReason::Unusual]);
    // One that is not seen itself goes along.
    for (flags, looks) in [(4, false), (6, true)] {
        let copy = try_clean(&file(flags, looks), &layers).unwrap();
        assert!(!reveals(&copy, b"SECRET"));
    }
}

/// `/IRT` on something that is no annotation takes nothing out of the document.
#[test]
fn a_page_is_no_reply() {
    let mut l = Layered::new();
    let page = l.page(BODY, dictionary! {});
    let second = l.page(SHOWN, dictionary! {});
    let off = l.off;
    let note = l.b.doc.add_object(dictionary! {
    "Type" => "Annot", "Subtype" => "Text", "Rect" => numbers(&[50.0, 400.0, 70.0, 420.0]),
    "OC" => off, "Contents" => literal("SECRET") });
    l.b.set(page, "Annots", refs(&[note]));
    l.b.set(second, "IRT", Object::Reference(note));
    let copy = try_clean(&l.bytes(), &[Item::HiddenLayers]).unwrap();
    let (doc, _) = read_document(&copy, None).unwrap();
    assert_eq!(doc.get_pages().len(), 2);
    assert!(!reveals(&copy, b"SECRET"));
}

/// The other texts of an annotation or a field that lost a part of its look.
#[test]
fn every_text_beside_a_partly_hidden_look_counts() {
    for (kind, key) in [
        ("Square", "Subj"),
        ("Redact", "OverlayText"),
        ("Square", ""),
    ] {
        let mut l = Layered::new();
        let own = l.resources();
        let page = l.page(BODY, dictionary! {});
        let look = form(&ONE, Some(own), &format!("{SPAN}0 0 9 9 re f"));
        let look = l.b.doc.add_object(look);
        let mut annot = dictionary! {
        "Type" => "Annot", "Subtype" => kind, "F" => 4, "Rect" => numbers(&[50.0, 400.0, 100.0, 420.0]),
        "AP" => dictionary! { "N" => look } };
        if !key.is_empty() {
            annot.set(key, literal("SECRET"));
        }
        let annot = l.b.doc.add_object(annot);
        l.b.set(page, "Annots", refs(&[annot]));
        let found = reasons(&l.bytes(), &[Item::HiddenLayers]);
        let wanted: &[HiddenReason] = if key.is_empty() {
            &[]
        } else {
            &[HiddenReason::Unusual]
        };
        assert_eq!(found, wanted, "{kind} {key}");
    }
}
