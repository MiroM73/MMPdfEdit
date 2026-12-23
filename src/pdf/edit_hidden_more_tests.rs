//! Hidden layers and hidden text (#184), second part: which layers count as hidden, invisible text and
//! the search layer of a scan, what is refused, and hostile files.

use std::sync::mpsc;
use std::time::Duration;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use super::hidden_tests::{
    LAYERS, Layered, TEXT, check, chosen, cleaned, content_of, group, refs, same_look, try_clean,
};
use super::redact_tests::{Builder, courier, fonts, form, literal, numbers, reveals, stream};
use super::*;
use crate::ocr::{OcrLine, OcrPage, OcrWord};

const ONE: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

#[derive(Debug, PartialEq)]
enum Outcome {
    Stays,
    Goes,
    Refused(Vec<HiddenReason>),
}

fn outcome(file: &[u8], items: &[Item]) -> Outcome {
    assert!(reveals(file, b"SECRET"));
    let found = survey(file, None).unwrap();
    match try_clean(file, items) {
        Ok(new) => {
            assert_eq!(found.blocked(items[0]), None);
            if reveals(&new, b"SECRET") {
                Outcome::Stays
            } else {
                Outcome::Goes
            }
        }
        Err(EditError::Hidden(blocked)) => {
            // The window knew it before, and does not offer it.
            assert_eq!(found.blocked(items[0]), Some(&blocked));
            assert!(!found.suggested().contains(items[0]));
            // The other items still work.
            try_clean(file, &[Item::Metadata, Item::Scripts]).unwrap();
            Outcome::Refused(blocked.reasons.into_iter().collect())
        }
        Err(e) => panic!("{e}"),
    }
}

fn refused(reason: HiddenReason) -> Outcome {
    Outcome::Refused(vec![reason])
}

/// `make` gets the groups A, B and a third one and gives the configuration, what `/X` is, and what a
/// group gets besides its name.
fn state(make: impl Fn(&mut Document, [ObjectId; 3]) -> (Dictionary, Object)) -> Outcome {
    let mut b = Builder::new();
    let ids = [
        group(&mut b.doc, "A"),
        group(&mut b.doc, "B"),
        group(&mut b.doc, "C"),
    ];
    let (config, value) = make(&mut b.doc, ids);
    let catalog = b.catalog;
    let mut all = dictionary! { "OCGs" => refs(&ids), "D" => config };
    if let Some(configs) = b.doc.catalog_mut().unwrap().remove(b"Later") {
        all.set("Configs", configs);
    }
    b.set(catalog, "OCProperties", all);
    let mut resources = fonts();
    resources.set("Properties", dictionary! { "X" => value });
    b.page(
        "BT /F1 9 Tf 50 50 Td (BODY) Tj ET /OC /X BDC BT /F1 9 Tf (SECRET) Tj ET EMC",
        resources,
    );
    outcome(&b.bytes(), LAYERS)
}

fn set(doc: &mut Document, id: ObjectId, key: &str, value: impl Into<Object>) {
    doc.get_dictionary_mut(id).unwrap().set(key, value);
}

fn usage(kind: &str, state: &str) -> Dictionary {
    let key = format!("{kind}State");
    let mut inner = Dictionary::new();
    inner.set(key, state);
    let mut outer = Dictionary::new();
    outer.set(kind, inner);
    outer
}

#[test]
fn which_groups_are_off_on_the_screen() {
    use Outcome::{Goes, Stays};
    // The base, and the lists over it; off wins when both name a group.
    for (config, expected) in [
        (dictionary! {}, Stays),
        (dictionary! { "BaseState" => "OFF" }, Goes),
        (dictionary! { "BaseState" => "Unchanged" }, Stays),
        (
            dictionary! { "BaseState" => "Odd" },
            refused(HiddenReason::Layer),
        ),
    ] {
        assert_eq!(state(|_, ids| (config.clone(), ids[0].into())), expected);
    }
    let lists = |on: bool, off: bool| {
        state(|_, ids| {
            let mut config = dictionary! { "BaseState" => if off { "ON" } else { "OFF" } };
            if on {
                config.set("ON", refs(&ids[..1]));
            }
            if off {
                config.set("OFF", refs(&ids[..1]));
            }
            (config, ids[0].into())
        })
    };
    assert_eq!(lists(true, false), Stays);
    assert_eq!(lists(false, true), Goes);
    assert_eq!(lists(true, true), Goes);
    // A list that is none.
    let odd = state(|_, ids| (dictionary! { "OFF" => ids[0] }, ids[0].into()));
    assert_eq!(odd, refused(HiddenReason::Layer));

    // The automatic state counts for viewing only.
    let automatic = |event: &str, category: &str, kind: &str, value: &str, off: bool| {
        state(|doc, ids| {
            set(doc, ids[0], "Usage", usage(kind, value));
            let entry = dictionary! { "Event" => event, "Category" => vec![category.into()],
            "OCGs" => refs(&ids[..1]) };
            let mut config = dictionary! { "AS" => vec![entry.into()] };
            if off {
                config.set("OFF", refs(&ids[..1]));
            }
            (config, ids[0].into())
        })
    };
    assert_eq!(automatic("View", "View", "View", "OFF", false), Goes);
    assert_eq!(automatic("View", "View", "View", "ON", true), Stays);
    assert_eq!(automatic("Print", "Print", "Print", "OFF", false), Stays);
    // Off on the screen, printed all the same.
    assert_eq!(automatic("Print", "Print", "Print", "ON", true), Goes);
    assert_eq!(automatic("View", "Zoom", "Zoom", "OFF", false), Stays);
    // Its own state for viewing that nothing asks for: some programs follow it all the same, and
    // PDFium is one of them.
    let unasked = refused(HiddenReason::Layer);
    assert_eq!(automatic("Print", "Print", "View", "OFF", false), unasked);
    assert_eq!(automatic("Print", "Print", "View", "ON", true), unasked);
    assert_eq!(automatic("Print", "Print", "View", "OFF", true), Goes);
    // Another configuration does not decide.
    let other = |off: bool| {
        let mut l = Layered::new();
        let list = refs(&[l.off]);
        let catalog = l.b.catalog;
        let config = dictionary! { "OFF" => list.clone(), "Name" => literal("other") };
        let main = if off {
            dictionary! { "OFF" => list }
        } else {
            dictionary! {}
        };
        let all = dictionary! { "OCGs" => refs(&[l.on, l.off]), "D" => main,
        "Configs" => vec![config.into()] };
        l.b.set(catalog, "OCProperties", all);
        l.page(
            "/OC /Off BDC BT /F1 9 Tf (SECRET) Tj ET EMC",
            dictionary! {},
        );
        l.bytes()
    };
    let count = |file: &[u8]| survey(file, None).unwrap().count(Item::HiddenLayers);
    assert_eq!((count(&other(false)), count(&other(true))), (0, 1));
    // One made for viewing would, in PDFium.
    let viewing = state(|doc, ids| {
        let config = dictionary! { "Intent" => "View", "OFF" => refs(&ids[..1]) };
        let all = doc.catalog_mut().unwrap();
        all.set("Later", vec![Object::from(config)]);
        (dictionary! {}, ids[0].into())
    });
    assert_eq!(viewing, refused(HiddenReason::Layer));
    // A group that is not for viewing is not switched off by a configuration for viewing. Some
    // programs hide it all the same.
    let intent = |off: bool| {
        state(|doc, ids| {
            set(doc, ids[0], "Intent", "Design");
            let named = usize::from(!off);
            let config = dictionary! { "OFF" => refs(&ids[named..=named]) };
            (config, ids[0].into())
        })
    };
    assert_eq!(intent(true), refused(HiddenReason::Layer));
    assert_eq!(intent(false), Stays);
}

#[test]
fn a_membership_is_worked_out() {
    use Outcome::{Goes, Stays};
    // A is on, B is off, C is on.
    let member = |make: &dyn Fn([ObjectId; 3]) -> Dictionary| {
        state(|doc, ids| {
            let mut dict = make(ids);
            dict.set("Type", "OCMD");
            let id = doc.add_object(dict);
            (dictionary! { "OFF" => refs(&ids[1..2]) }, id.into())
        })
    };
    let policy = |name: &'static str, which: &'static [usize]| {
        member(&move |ids| {
            let list: Vec<ObjectId> = which.iter().map(|i| ids[*i]).collect();
            dictionary! { "P" => name, "OCGs" => refs(&list) }
        })
    };
    for (name, which, expected) in [
        ("AnyOn", &[0, 1][..], Stays),
        ("AnyOn", &[1], Goes),
        ("AllOn", &[0, 1], Goes),
        ("AllOn", &[0, 2], Stays),
        ("AnyOff", &[0, 1], Stays),
        ("AnyOff", &[0, 2], Goes),
        ("AllOff", &[0, 1], Goes),
        ("AllOff", &[1], Stays),
        // No group, no rule.
        ("AllOn", &[], Stays),
    ] {
        assert_eq!(policy(name, which), expected, "{name} {which:?}");
    }
    assert_eq!(policy("Some", &[1]), refused(HiddenReason::Layer));
    let single = member(&|ids| dictionary! { "OCGs" => ids[1] });
    assert_eq!(single, Goes);
    // Groups that are not there do not count.
    let missing = member(
        &|ids| dictionary! { "OCGs" => vec![Object::Null, (9999, 0).into(), ids[1].into()] },
    );
    assert_eq!(missing, Goes);
    assert_eq!(
        member(&|_| dictionary! { "OCGs" => refs(&[(9999, 0)]) }),
        Stays
    );

    // An expression counts before the policy.
    let list = |items: &[Object]| Object::Array(items.to_vec());
    let expression = |make: &dyn Fn([Object; 3]) -> Object| {
        member(&|ids| dictionary! { "OCGs" => ids[0], "VE" => make(ids.map(Object::Reference)) })
    };
    let not = |o: Object| list(&["Not".into(), o]);
    assert_eq!(expression(&|[a, ..]| not(a)), Goes);
    assert_eq!(expression(&|[_, b, _]| not(b)), Stays);
    assert_eq!(
        expression(&|[a, b, c]| list(&["And".into(), a, list(&["Or".into(), b, c])])),
        Stays
    );
    assert_eq!(
        expression(&|[a, b, c]| list(&["And".into(), list(&["Or".into(), b, not(c)]), a])),
        Goes
    );
    for bad in [
        list(&[]),
        list(&["Xor".into()]),
        list(&["Not".into(), Object::Null]),
    ] {
        assert_eq!(
            expression(&|_| bad.clone()),
            refused(HiddenReason::Layer),
            "{bad:?}"
        );
    }
}

/// Without a list of layers nothing is off, whatever the pages say or cannot say.
#[test]
fn a_document_without_layers_is_never_refused() {
    let mut b = Builder::new();
    let odd = group(&mut b.doc, "LONELY");
    let mut resources = fonts();
    resources.set("Properties", dictionary! { "X" => odd });
    b.page("/OC /X BDC BT /F1 9 Tf (SECRET) Tj ET", resources);
    b.page("BT (open", fonts());
    let page = b.page("", fonts());
    let broken = b.doc.add_object(stream(
        dictionary! { "Filter" => "FlateDecode" },
        "no flate data",
    ));
    b.set(page, "Contents", broken);
    let file = b.bytes();
    let found = survey(&file, None).unwrap();
    assert_eq!(
        (
            found.count(Item::HiddenLayers),
            found.blocked(Item::HiddenLayers)
        ),
        (0, None)
    );
    assert!(reveals(&try_clean(&file, LAYERS).unwrap(), b"SECRET"));
    // The unreadable page may have hidden text.
    let blocked = found.blocked(Item::HiddenText).unwrap();
    assert!(blocked.pages.contains(&2));
}

/// A stream that cannot be read matters only where it could name something hidden.
#[test]
fn unreadable_content_next_to_a_layer_is_refused() {
    let file = |by_layer: bool| {
        let mut l = Layered::new();
        l.page(
            "/OC /Off BDC BT /F1 9 Tf (SECRET) Tj ET EMC",
            dictionary! {},
        );
        let resources = if by_layer { l.resources() } else { fonts() };
        l.b.page("BT /F1 9 Tf (BODY) Tj ET --1 w", resources);
        l.bytes()
    };
    let bad = file(true);
    assert_eq!(outcome(&bad, LAYERS), refused(HiddenReason::Unreadable));
    let found = survey(&bad, None).unwrap();
    let blocked = found.blocked(Item::HiddenLayers).unwrap();
    assert_eq!(blocked.page_list(), "2");
    assert_eq!(outcome(&file(false), LAYERS), Outcome::Goes);
}

#[test]
fn what_programs_read_differently_is_refused() {
    use HiddenReason::{Clip, Layer, Position, Unusual};
    let unsure = |l: &mut Layered| {
        let odd = dictionary! { "Type" => "OCMD", "VE" => vec!["Xor".into()] };
        let odd = l.b.doc.add_object(odd);
        let mut properties = l.properties();
        properties.set("Odd", odd);
        properties
    };
    for (content, reason) in [
        // Marks out of order.
        ("/OC /Off BDC BT /F1 9 Tf (SECRET) Tj ET", Unusual),
        ("/OC /Off BDC BT /F1 9 Tf (SECRET) Tj ET EMC EMC", Unusual),
        ("EMC /OC /Off BDC BT /F1 9 Tf (SECRET) Tj ET EMC", Unusual),
        // Properties that are not there, or a layer that is not named.
        ("/OC /Off BDC (SECRET) Tj /Span /Gone BDC EMC EMC", Unusual),
        (
            "/OC /Off BDC (SECRET) Tj EMC /OC <</Type /OCG>> BDC EMC",
            Unusual,
        ),
        // Text that cuts.
        (
            "BT /F1 9 Tf /OC /Off BDC 7 Tr (SECRET) Tj EMC ET 0 0 9 9 re f",
            Clip,
        ),
        // Text after text of unknown length.
        (
            "BT /F2 9 Tf /OC /Off BDC (SECRET) Tj EMC (after) Tj ET",
            Position,
        ),
        (
            "BT /Gone 9 Tf /OC /Off BDC (SECRET) Tj EMC (after) Tj ET",
            Position,
        ),
        (
            "BT /F1 9 Tf /OC /Off BDC (SECRET) Tj EMC /F1 0 Tf (after) Tj ET",
            Position,
        ),
        (
            "BT /F1 9 Tf /OC /Off BDC q (SECRET) Tj Q EMC (after) Tj ET",
            Position,
        ),
        // An operator nobody knows, and one with a text that would stay.
        ("/OC /Off BDC BT /F1 9 Tf (SECRET) Tj ET xyz EMC", Unusual),
        ("/OC /Off BDC (SECRET) 3 w EMC", Unusual),
        ("/OC /Off BDC /SECRET 3 w EMC", Unusual),
        // A layer nobody can tell the state of.
        ("/OC /Odd BDC BT /F1 9 Tf (SECRET) Tj ET EMC", Layer),
    ] {
        let mut l = Layered::new();
        let properties = unsure(&mut l);
        let mut other = courier();
        other.set("BaseFont", "Unknown");
        l.page("BT /F1 9 Tf (BODY) Tj ET", dictionary! {});
        l.page(
            content,
            dictionary! { "Properties" => properties,
            "Font" => dictionary! { "F1" => courier(), "F2" => other } },
        );
        let file = l.bytes();
        assert_eq!(outcome(&file, LAYERS), refused(reason), "{content}");
        let found = survey(&file, None).unwrap();
        let blocked = found.blocked(Item::HiddenLayers).unwrap();
        assert_eq!(blocked.page_list(), "2", "{content}");
    }
    // The same text of unknown length is no trouble when nothing depends on it.
    let mut l = Layered::new();
    l.page(
        "BT /Gone 9 Tf /OC /Off BDC (SECRET) Tj EMC 9 9 Td (after) Tj ET",
        dictionary! {},
    );
    assert_eq!(outcome(&l.bytes(), LAYERS), Outcome::Goes);
}

/// The layer of something drawn, or of an annotation, that nobody can tell the state of.
#[test]
fn an_uncertain_layer_of_an_object_is_refused() {
    for annotation in [false, true] {
        let mut l = Layered::new();
        let odd = dictionary! { "Type" => "OCMD", "P" => "AllOff", "OCGs" => l.off };
        let odd = l.b.doc.add_object(odd);
        let mut object = form(&ONE, Some(l.resources()), "BT /F1 9 Tf (SECRET) Tj ET");
        if !annotation {
            object.dict.set("OC", odd);
        }
        let object = l.b.doc.add_object(object);
        let page = l.page(
            "/Fm Do",
            dictionary! { "XObject" => dictionary! { "Fm" => object } },
        );
        if annotation {
            let note = dictionary! { "Type" => "Annot", "Subtype" => "Text", "OC" => odd,
            "Rect" => numbers(&[0.0, 0.0, 9.0, 9.0]) };
            l.b.set(page, "Annots", vec![Object::from(note)]);
        }
        assert_eq!(outcome(&l.bytes(), LAYERS), refused(HiddenReason::Layer));
    }
}

/// A form without resources of its own means something else on every page.
#[test]
fn a_form_that_is_hidden_on_one_page_only_is_refused() {
    let mut l = Layered::new();
    let shared = form(&ONE, None, "/OC /Off BDC BT /F1 9 Tf (SECRET) Tj ET EMC");
    let shared = l.b.doc.add_object(shared);
    let objects = dictionary! { "XObject" => dictionary! { "Fm" => shared } };
    l.page("/Fm Do", objects.clone());
    let mut turned = objects;
    turned.set("Properties", dictionary! { "Off" => l.on });
    l.page("/Fm Do", turned);
    assert_eq!(outcome(&l.bytes(), LAYERS), refused(HiddenReason::Differs));
}

/// A name that is not in the resources of a form is in those of the page for some programs.
#[test]
fn a_layer_named_by_the_page_only_is_refused() {
    let mut l = Layered::new();
    let shared = form(
        &ONE,
        Some(fonts()),
        "/OC /Off BDC BT /F1 9 Tf (SECRET) Tj ET EMC",
    );
    let shared = l.b.doc.add_object(shared);
    l.page(
        "/Fm Do",
        dictionary! { "XObject" => dictionary! { "Fm" => shared } },
    );
    assert_eq!(outcome(&l.bytes(), LAYERS), refused(HiddenReason::Layer));
}

/// What no page draws has no look: it leaves the file also when it could not be read.
#[test]
fn an_unused_form_with_a_hidden_part_goes() {
    let mut l = Layered::new();
    let unused = form(&ONE, None, "/OC /Off BDC BT /F1 9 Tf (SECRET) Tj ET EMC (");
    let unused = l.b.doc.add_object(unused);
    l.page(
        "BT /F1 9 Tf (BODY) Tj ET /OC /Off BDC 0 0 9 9 re f EMC",
        dictionary! { "XObject" => dictionary! { "Fm" => unused } },
    );
    assert_eq!(outcome(&l.bytes(), LAYERS), Outcome::Goes);
}

fn page_of(content: &str, resources: Dictionary) -> Document {
    let mut b = Builder::new();
    b.page(content, resources);
    b.finish()
}

#[test]
fn invisible_text_goes_and_the_rest_stays_in_place() {
    for content in [
        "BT /F1 20 Tf 50 700 Td (BODY ) Tj 3 Tr (SECRET) Tj 0 Tr (after) Tj ET",
        "BT /F1 20 Tf 50 700 Td (BODY ) Tj q 3 Tr Q (after) Tj 3 Tr 20 TL (SECRET) ' ET",
        "3.0 Tr q BT /F1 20 Tf 50 700 Td (SECRET) Tj 0 Tr (BODY after) Tj ET Q
         BT /F1 9 Tf (SECRET) Tj ET",
        "BT /F1 20 Tf 50 700 Td 3 Tr [(SEC) 200 (RET)] TJ [-300] TJ 1 Tr (BODY after) Tj ET",
    ] {
        check(
            page_of(content, fonts()),
            TEXT,
            &["SEC"],
            &["BODY", "after"],
        );
    }
    // The text around it that says it once more.
    check(
        page_of(
            "BT /F1 9 Tf (BODY) Tj 3 Tr /Span <</ActualText (SECRET-ACTUAL)>> BDC (SECRET) Tj EMC ET",
            fonts(),
        ),
        TEXT,
        &["SECRET", "SECRET-ACTUAL"],
        &["BODY"],
    );
}

/// The glyphs of a Type 3 font are painted in every mode by the specification. PDFium and others paint
/// none of them in mode 3.
#[test]
fn invisible_text_of_drawn_glyphs_is_refused() {
    let file = |mode: u8| {
        let mut b = Builder::new();
        let glyph = stream(dictionary! {}, "600 0 d0 0 0 400 400 re f");
        let glyph = b.doc.add_object(glyph);
        let font = dictionary! {
            "Type" => "Font", "Subtype" => "Type3", "FontBBox" => numbers(&[0.0, 0.0, 600.0, 600.0]),
            "FontMatrix" => numbers(&[0.001, 0.0, 0.0, 0.001, 0.0, 0.0]), "FirstChar" => 65,
            "LastChar" => 65, "Widths" => vec![600.into()], "CharProcs" => dictionary! { "a" => glyph },
            "Encoding" => dictionary! { "Differences" => vec![65.into(), "a".into()] },
        };
        b.page(
            format!("BT /F3 40 Tf {mode} Tr (AAAA) Tj 3 Tr /F1 9 Tf (SECRET) Tj ET"),
            dictionary! { "Font" => dictionary! { "F1" => courier(), "F3" => font } },
        );
        b.bytes()
    };
    assert_eq!(outcome(&file(3), TEXT), refused(HiddenReason::Unusual));
    let seen = file(1);
    assert_eq!(outcome(&seen, TEXT), Outcome::Goes);
    let new = cleaned(&seen, TEXT);
    assert!(reveals(&new, b"AAAA"));
    same_look(&seen, &new);
}

/// A form starts with the render mode of the place where it is drawn.
#[test]
fn the_mode_a_form_inherits() {
    let file = |contents: &[&str]| {
        let mut b = Builder::new();
        let inner = form(&ONE, Some(fonts()), "BT /F1 9 Tf (SECRET) Tj ET");
        let inner = b.doc.add_object(inner);
        let mut resources = fonts();
        resources.set("XObject", dictionary! { "Fm" => inner });
        for content in contents {
            b.page(*content, resources.clone());
        }
        b.bytes()
    };
    let count = |file: &[u8]| survey(file, None).unwrap().count(Item::HiddenText);
    assert_eq!(count(&file(&["q 3 Tr Q /Fm Do"])), 0);
    let hidden = file(&["3 Tr /Fm Do", "3 Tr /Fm Do"]);
    assert_eq!(outcome(&hidden, TEXT), Outcome::Goes);
    // PDFium does the same.
    let dark = |file: &[u8]| {
        let page = super::hidden_tests::drawn(file)?.swap_remove(0);
        Some(page.iter().filter(|v| **v < 128).count())
    };
    if let (Some(hidden), Some(seen)) = (dark(&hidden), dark(&file(&["/Fm Do"]))) {
        assert_eq!((hidden, seen > 0), (0, true));
    }
    assert_eq!(
        outcome(&file(&["3 Tr /Fm Do", "0 Tr /Fm Do"]), TEXT),
        refused(HiddenReason::Differs)
    );
}

#[test]
fn a_mode_that_is_not_certain_is_refused() {
    for content in ["0 3 Tr", "9 Tr", "3 0 Tr"] {
        let content = format!("BT /F1 9 Tf {content} (SECRET) Tj ET");
        let doc = page_of(&content, fonts());
        let file = super::tests::saved(doc);
        assert_eq!(
            outcome(&file, TEXT),
            refused(HiddenReason::Unusual),
            "{content}"
        );
    }
    // A comment does not hide the operator.
    let file = super::tests::saved(page_of("BT /F1 9 Tf 3 %0\nTr (SECRET) Tj ET", fonts()));
    assert_eq!(outcome(&file, TEXT), Outcome::Goes);
}

/// A scan with the search layer this program writes (`ocrlayer.rs`).
#[test]
fn the_search_layer_of_a_scan_goes_and_its_picture_stays() {
    let mut b = Builder::new();
    let mut image = Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 30, "Height" => 40,
        "BitsPerComponent" => 8, "ColorSpace" => "DeviceGray" },
        (0..1200u32).map(|i| (i * 7 % 256) as u8).collect(),
    );
    image.compress().unwrap();
    let image = b.doc.add_object(image);
    let mut resources = fonts();
    resources.set("XObject", dictionary! { "Im" => image });
    b.page("q 600 0 0 800 0 0 cm /Im Do Q", resources);
    let word = |text: &str, x: f32| OcrWord {
        text: text.into(),
        x,
        y: 100.0,
        w: 80.0,
        h: 20.0,
    };
    let page = OcrPage {
        width: 600,
        height: 800,
        lines: vec![OcrLine {
            words: vec![word("HIDDEN", 50.0), word("WORDS", 200.0)],
        }],
    };
    let scan = b.bytes();
    let file = rewrite(&scan, None, None, &Security::Keep, &[(0, page)], false)
        .unwrap()
        .bytes;
    let found = survey(&file, None).unwrap();
    assert_eq!(found.count(Item::HiddenText), 2);
    assert!(!found.suggested().contains(Item::HiddenText));
    assert!(content_of(&file, 0).contains(" Tj"));
    let new = cleaned(&file, TEXT);
    let doc = Document::load_mem(&new).unwrap();
    assert!(!content_of(&new, 0).contains(" Tj"));
    // Its font, with the list of the characters, is gone; the picture is not.
    let mut dicts = doc.objects.values().map(|o| format!("{o:?}"));
    assert!(!dicts.any(|text| text.contains("MMPdfEditOcr")));
    let images = doc.objects.values().filter_map(|o| o.as_stream().ok());
    let images = images.filter(|s| {
        s.dict
            .get(b"Width")
            .is_ok_and(|w| w.as_i64().ok() == Some(30))
    });
    assert_eq!(images.count(), 1);
    same_look(&scan, &new);
    same_look(&file, &new);
}

#[test]
fn both_items_at_once_in_an_encrypted_file() {
    let mut l = Layered::new();
    l.page(
        "BT /F1 20 Tf 50 700 Td (BODY) Tj /OC /Off BDC (SECRET) Tj EMC 3 Tr (INVISIBLE) Tj
         0 Tr (after) Tj ET",
        dictionary! {},
    );
    let file = l.bytes();
    let both = [Item::HiddenLayers, Item::HiddenText];
    let new = cleaned(&file, &both);
    assert!(!reveals(&new, b"SECRET") && !reveals(&new, b"INVISIBLE"));
    same_look(&file, &new);

    let lock = |new: Option<NewSecurity>, owner: &str| {
        Security::Change(SecurityChange {
            current_owner: owner.into(),
            new,
        })
    };
    let secured = NewSecurity {
        open: "open".into(),
        owner: "owner".into(),
        permissions: lopdf::Permissions::all(),
    };
    let locked = rewrite(&file, None, None, &lock(Some(secured), ""), &[], false)
        .unwrap()
        .bytes;
    let copy = |security: &Security| {
        sanitize(&locked, Some("open"), chosen(&both), security)
            .unwrap()
            .bytes
    };
    let kept = copy(&Security::Keep);
    let found = survey(&kept, Some("open")).unwrap();
    assert_eq!(
        found.count(Item::HiddenLayers) + found.count(Item::HiddenText),
        0
    );
    let open = copy(&lock(None, "owner"));
    assert!(!reveals(&open, b"SECRET") && reveals(&open, b"BODY"));
}

/// `work` comes to an end in so many seconds.
fn ends(limit: u64, work: impl FnOnce() + Send + 'static) {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        work();
        send.send(())
    });
    if let Err(e) = receive.recv_timeout(Duration::from_secs(limit)) {
        panic!("no end after {limit} s ({e})");
    }
}

#[test]
fn hostile_files_come_to_an_end() {
    // Forms in a circle, and one that draws itself.
    ends(30, || {
        let mut l = Layered::new();
        let (a, b) = (l.b.doc.new_object_id(), l.b.doc.new_object_id());
        let secret = "/OC /Off BDC BT /F1 9 Tf (SECRET) Tj ET EMC";
        for (id, other) in [(a, b), (b, a)] {
            let mut resources = l.resources();
            resources.set("XObject", dictionary! { "Other" => other, "Self" => id });
            let object = form(
                &ONE,
                Some(resources),
                &format!("{secret} /Other Do /Self Do"),
            );
            l.b.doc.objects.insert(id, object.into());
        }
        l.page(
            "/A Do",
            dictionary! { "XObject" => dictionary! { "A" => a } },
        );
        assert_eq!(outcome(&l.bytes(), LAYERS), Outcome::Goes);
    });
    // An expression that contains itself, and lists of the pane that do.
    ends(30, || {
        let circle = state(|doc, ids| {
            let list = doc.new_object_id();
            let items = vec!["And".into(), list.into(), list.into(), list.into()];
            doc.objects.insert(list, Object::Array(items));
            let member = doc.add_object(dictionary! { "Type" => "OCMD", "VE" => list });
            (dictionary! { "OFF" => refs(&ids[1..2]) }, member.into())
        });
        assert_eq!(circle, refused(HiddenReason::Layer));
        let mut l = Layered::new();
        let order = l.b.doc.new_object_id();
        let items = vec![Object::from(order), order.into(), l.off.into()];
        l.b.doc.objects.insert(order, items.into());
        let (catalog, off) = (l.b.catalog, l.off);
        let all = dictionary! { "OCGs" => refs(&[l.on, off]),
        "D" => dictionary! { "OFF" => refs(&[off]), "Order" => order } };
        l.b.set(catalog, "OCProperties", all);
        l.page(
            "/OC /Off BDC BT /F1 9 Tf (SECRET) Tj ET EMC",
            dictionary! {},
        );
        let file = l.bytes();
        assert_eq!(outcome(&file, LAYERS), refused(HiddenReason::Unreadable));
    });
    // Spans and states in each other, many of them, and many pages with one form.
    ends(120, || {
        let deep = 3000;
        let mut l = Layered::new();
        let content = format!(
            "{}{}BT /F1 9 Tf (SECRET) Tj ET{}{} BT /F1 9 Tf (BODY) Tj ET",
            "/OC /Off BDC ".repeat(deep),
            "q ".repeat(deep),
            " Q".repeat(deep),
            " EMC".repeat(deep)
        );
        l.page(&content, dictionary! {});
        assert_eq!(outcome(&l.bytes(), LAYERS), Outcome::Goes);
        let mut l = Layered::new();
        l.page(
            &format!("/OC /Off BDC (SECRET) Tj {} EMC", "q ".repeat(5000)),
            dictionary! {},
        );
        assert_eq!(outcome(&l.bytes(), LAYERS), refused(HiddenReason::Limit));
        let mut l = Layered::new();
        let text = "/OC /Off BDC BT /F1 9 Tf (SECRET) Tj ET EMC 0 0 1 1 re f ".repeat(200);
        let shared = l.b.doc.add_object(form(&ONE, None, &text));
        for _ in 0..200 {
            let objects = dictionary! { "XObject" => dictionary! { "Fm" => shared } };
            l.page("/Fm Do", objects);
        }
        assert_eq!(outcome(&l.bytes(), LAYERS), Outcome::Goes);
    });
}
