//! Redaction (#108): files made to take all time or memory, objects that contain themselves and
//! numbers without sense. None of them may hang, panic or leave anything in an area.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use lopdf::{Object, ObjectId, dictionary};

use super::EditError;
use super::redact::{Rasters, apply, check, verify};
use super::redact_damage_tests::grey;
use super::redact_leak_tests::{I, content, form, marked, picture, shade, tagged};
use super::redact_more_tests::{flate, noise};
use super::redact_tests::{
    Builder, LINE, fonts, literal, numbers, on_first, rect, reveals, single, stream, word,
};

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
fn attributes_that_contain_themselves() {
    ends(20, || {
        let mut b = Builder::new();
        let page = b.page(marked(), fonts());
        let e = tagged(&mut b, page, 0.into(), Some("x"));
        let a = b.doc.new_object_id();
        let list = vec![Object::Reference(a); 40];
        b.doc.objects.insert(a, list.into());
        b.set(e, "A", a);
        apply(&b.bytes(), None, &on_first(word()), &Rasters::new()).unwrap();
    });
}

#[test]
fn decode_parameters_that_contain_themselves() {
    ends(20, || {
        let mut b = Builder::new();
        let page = b.page("", fonts());
        let a = b.doc.new_object_id();
        let list = vec![Object::Reference(a); 10];
        b.doc.objects.insert(a, list.into());
        let c = stream(
            dictionary! { "Filter" => "FlateDecode", "DecodeParms" => a },
            flate(b"q Q"),
        );
        let c = b.doc.add_object(c);
        b.set(page, "Contents", c);
        check(&b.bytes(), None, &on_first(word())).unwrap();
    });
}

#[test]
fn a_large_font_chosen_often() {
    ends(60, || {
        let inner = dictionary! { "Type" => "Font", "Subtype" => "CIDFontType2",
        "BaseFont" => "Abc", "W" => vec![0.into(), vec![Object::from(500); 60_000].into()] };
        let font = dictionary! { "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Abc",
        "Encoding" => "Identity-H", "DescendantFonts" => vec![Object::Dictionary(inner)] };
        let file = single(
            "/F1 1 Tf ".repeat(100_000),
            dictionary! { "Font" => dictionary! { "F1" => font } },
        );
        check(&file, None, &on_first(word())).unwrap();
    });
}

#[test]
fn dashes_times_lines() {
    // Small on purpose: the output grew with dashes x lines.
    let mut worst = 0;
    for n in [500, 1000, 2000] {
        let text = format!(
            "[{}] 0 d 140 702 m 170 702 l {} S",
            "1 ".repeat(n),
            "9 9 m 8 8 l ".repeat(n)
        );
        let file = single(text.clone(), fonts());
        let done = apply(&file, None, &on_first(word()), &Rasters::new()).unwrap();
        let after = content(&done.bytes, 0).len();
        worst = worst.max(after / text.len());
    }
    assert!(worst < 20, "{worst} times larger");
}

#[test]
fn a_long_chain_of_replies() {
    let mut last = Duration::ZERO;
    for n in [2000usize, 4000, 8000] {
        let mut b = Builder::new();
        let page = b.page("", fonts());
        let ids: Vec<_> = (0..n).map(|_| b.doc.new_object_id()).collect();
        for i in 0..n {
            let r = if i == n - 1 {
                [142.0, 698.0, 178.0, 707.0]
            } else {
                [0.0, 0.0, 9.0, 9.0]
            };
            let mut d =
                dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => numbers(&r) };
            if i < n - 1 {
                d.set("IRT", ids[i + 1]);
            }
            b.doc.objects.insert(ids[i], d.into());
        }
        let list: Vec<Object> = ids.iter().map(|i| Object::Reference(*i)).collect();
        b.set(page, "Annots", list);
        let file = b.bytes();
        let start = Instant::now();
        check(&file, None, &on_first(word())).unwrap();
        last = start.elapsed();
    }
    assert!(last < Duration::from_secs(3));
}

#[test]
fn shared_resources_and_inline_pictures() {
    // Ordinary pages with an inline picture that share 300 pictures; one page is redacted.
    let mut last = Duration::ZERO;
    for pages in [5, 10] {
        let mut b = Builder::new();
        let mut names = dictionary! {};
        for i in 0..300 {
            let id = b.doc.add_object(grey());
            names.set(format!("Im{i}"), id);
        }
        let mut r = fonts();
        r.set("XObject", names);
        let r = b.doc.add_object(r);
        let text = format!(
            "BI /W 1 /H 1 /CS /G /BPC 8 ID x EI q 200 0 0 200 100 600 cm /Im0 Do Q {}",
            "BT /F1 10 Tf 100 300 Td (some ordinary text) Tj ET\n".repeat(20_000)
        );
        for _ in 0..pages {
            let p = b.page(text.clone(), dictionary! {});
            b.set(p, "Resources", r);
        }
        let file = b.bytes();
        let start = Instant::now();
        check(&file, None, &on_first(word())).unwrap();
        let checked = start.elapsed();
        apply(&file, None, &on_first(word()), &Rasters::new()).unwrap();
        last = start.elapsed() - checked;
    }
    assert!(last < Duration::from_secs(10));
}

#[test]
fn many_forms_with_large_resources() {
    ends(60, || {
        let mut b = Builder::new();
        let mut names = fonts();
        let mut x = dictionary! {};
        for i in 0..20_000 {
            x.set(format!("N{i}"), i as i64);
        }
        names.set("XObject", x);
        let fm = b.doc.add_object(form(&I, Some(names), "q Q"));
        b.page(
            "/Fm Do ".repeat(20_000),
            dictionary! { "XObject" => dictionary! { "Fm" => fm } },
        );
        check(&b.bytes(), None, &on_first(word())).unwrap();
    });
}

#[test]
fn many_composite_fonts() {
    // A table of 65 536 widths for each of them would be half a gigabyte.
    ends(60, || {
        let n = 2000;
        let mut b = Builder::new();
        let inner = dictionary! { "Type" => "Font", "Subtype" => "CIDFontType2" };
        let inner = b.doc.add_object(inner);
        let mut names = dictionary! {};
        let mut text = String::new();
        for i in 0..n {
            let f = b
                .doc
                .add_object(dictionary! { "Type" => "Font", "Subtype" => "Type0",
                "Encoding" => "Identity-H", "DescendantFonts" => vec![Object::Reference(inner)] });
            names.set(format!("F{i}"), f);
            text.push_str(&format!("/F{i} 1 Tf "));
        }
        b.page(text, dictionary! { "Font" => names });
        check(&b.bytes(), None, &on_first(word())).unwrap();
    });
}

#[test]
fn numbers_without_sense() {
    let tiny = "0.00000000000000000000000000000000000000000001";
    for text in [
        format!("BT /F1 {tiny} Tf 100 700 Td ({LINE}) Tj 10000 0 Td ({LINE}) Tj ET"),
        format!(
            "{tiny} 0 0 {tiny} 150 700 cm BT /F1 10 Tf ({LINE}) Tj ET 0 0 9 9 re S 0 0 5 5 re W n"
        ),
        "2000000000 0 0 2000000000 0 0 cm ".repeat(40) + "0 0 m 1 1 l S BT /F1 1 Tf (A) Tj ET",
        format!(
            "q 0 0 0 0 150 700 cm 0 0 9 9 re f 0 0 9 9 re S 1 w 0 0 m 9 9 l S BT /F1 1 Tf ({LINE}) Tj ET Q"
        ),
        format!(
            "150 700 m 150 700 l 150 700 l h W n 2000000000 w 1 j 0 0 m 600 800 l S [0 0] 0 d 100 700 m 200 700 l S [-1 {tiny}] 5 d 100 700 m 200 700 l S"
        ),
        format!(
            "1 0 0 1 {} 0 cm BT /F1 10 Tf 99999999 Tz 1999999999 Tc ({LINE}) Tj ET",
            -1999999999
        ),
    ] {
        let before = single(text.clone(), fonts());
        match apply(&before, None, &on_first(word()), &Rasters::new()) {
            Ok(done) => {
                let left = verify(&done.bytes, None, &on_first(word())).unwrap();
                assert!(left.is_empty(), "{}", &text[..60.min(text.len())]);
            }
            Err(e) => assert_eq!(e, EditError::NeedsPicture(vec![0])),
        }
    }
    let before = single(
        format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET 1 1 9 9 re f 20 w 0 0 m 9 900 l S"),
        fonts(),
    );
    let redact = |area| apply(&before, None, &on_first(area), &Rasters::new());
    for area in [
        rect(f32::NAN, 0.0, 1.0, 1.0),
        rect(0.0, 0.0, f32::INFINITY, 1.0),
        rect(3e37, 0.0, 3.1e37, 9.0),
    ] {
        assert_eq!(redact(area).unwrap_err(), EditError::NoSuchTarget);
    }
    let all = rect(-1e30, -1e30, 1e30, 1e30);
    let done = redact(all).unwrap();
    assert!(!reveals(&done.bytes, b"SECRET"));
    assert_eq!(verify(&done.bytes, None, &on_first(all)).unwrap(), []);
    redact(rect(142.0, 697.0, 142.02, 697.02)).unwrap();
}

#[test]
fn circles_everywhere() {
    let mut b = Builder::new();
    let page = b.page(
        format!("/P /X BDC BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET EMC /Im Do /G gs"),
        fonts(),
    );
    let ids: Vec<ObjectId> = (0..8).map(|_| b.doc.new_object_id()).collect();
    let [im, mask, field, e, names, gs, prop, font] = ids[..] else {
        panic!()
    };
    let mut p = picture("DeviceGray", 8, "FlateDecode", flate(&noise(1)));
    p.dict.set("SMask", mask);
    let mut m = p.clone();
    m.dict.set("SMask", im);
    b.doc.objects.insert(im, p.into());
    b.doc.objects.insert(mask, m.into());
    b.doc.objects.insert(field, dictionary! { "Type" => "Annot", "Subtype" => "Widget",
        "Rect" => numbers(&[142.0, 698.0, 178.0, 707.0]), "Parent" => field, "Kids" => vec![field.into()],
        "T" => literal("a"), "IRT" => field, "Popup" => field, "V" => field }.into());
    b.doc.objects.insert(e, dictionary! { "Type" => "StructElem", "S" => "P", "P" => e, "K" => vec![e.into(), 0.into(), names.into()],
        "A" => e, "ActualText" => literal("SECRET") }.into());
    b.doc
        .objects
        .insert(names, vec![Object::Reference(names), names.into()].into());
    b.doc.objects.insert(gs, dictionary! { "SMask" => dictionary! { "S" => "Luminosity", "G" => im }, "Font" => vec![font.into(), 5.into()] }.into());
    b.doc.objects.insert(
        prop,
        dictionary! { "MCID" => 0, "X" => prop, "ActualText" => literal("SECRET") }.into(),
    );
    b.doc.objects.insert(font, dictionary! { "Type" => "Font", "Subtype" => "Type3", "Resources" => dictionary! { "Font" => dictionary! { "F" => font } },
        "CharProcs" => dictionary! { "a" => im } }.into());
    let mut r = fonts();
    r.set("XObject", dictionary! { "Im" => im });
    r.set("ExtGState", dictionary! { "G" => gs });
    r.set("Properties", dictionary! { "X" => prop });
    b.set(page, "Resources", r);
    b.set(page, "Annots", vec![Object::Reference(field)]);
    b.set(b.catalog, "AcroForm", dictionary! { "Fields" => vec![Object::Reference(field)], "DR" => dictionary! { "Font" => dictionary! { "F" => font } } });
    let root = dictionary! { "Type" => "StructTreeRoot", "K" => e, "ParentTree" => dictionary! { "Kids" => vec![names.into()] } };
    let root = b.doc.add_object(root);
    b.set(b.catalog, "StructTreeRoot", root);
    let file = b.bytes();
    let done = apply(&file, None, &on_first(word()), &shade(99)).unwrap();
    assert!(!reveals(&done.bytes, b"SECRET"));
}

#[test]
fn page_trees_in_a_circle() {
    for k in 0..4 {
        let mut b = Builder::new();
        let page = b.page("", fonts());
        let mut doc = {
            b.page("", fonts());
            b.finish()
        };
        let root = doc
            .catalog()
            .unwrap()
            .get(b"Pages")
            .unwrap()
            .as_reference()
            .unwrap();
        let kids: Vec<Object> = match k {
            0 => vec![page.into(), root.into()],
            1 => vec![page.into(), 5.into()],
            2 => vec![page.into(), page.into(), page.into()],
            _ => vec![page.into(), (900, 0).into()],
        };
        doc.get_dictionary_mut(root).unwrap().set("Kids", kids);
        let file = super::tests::saved(doc);
        let r = check(&file, None, &on_first(word()));
        assert_eq!(r.is_err(), k < 2);
    }
}
