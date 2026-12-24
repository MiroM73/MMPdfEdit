//! Hidden layers and hidden text (#184): a secret text in every place it can be, read back object by
//! object with the streams decoded, and the page drawn by PDFium before and after with the same pixels.
//! Refusals and hostile files: `edit_hidden_more_tests.rs`.

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use super::redact_tests::{Builder, courier, form, literal, numbers, reveals, stream};
use super::tests::{modern, saved, xref_stream};
use super::*;
use crate::pdf::PdfBackend;
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};

pub(super) const LAYERS: &[Item] = &[Item::HiddenLayers];
pub(super) const TEXT: &[Item] = &[Item::HiddenText];

/// A document with layers; the pages get theirs from the `/Properties` of [`Layered::resources`].
pub(super) struct Layered {
    pub b: Builder,
    pub on: ObjectId,
    pub off: ObjectId,
}

pub(super) fn group(doc: &mut Document, name: &str) -> ObjectId {
    doc.add_object(dictionary! { "Type" => "OCG", "Name" => literal(name) })
}

pub(super) fn refs(ids: &[ObjectId]) -> Object {
    let list: Vec<Object> = ids.iter().map(|id| Object::Reference(*id)).collect();
    list.into()
}

impl Layered {
    /// Two layers: `/On` is on, `/Off` is off.
    pub fn new() -> Self {
        let mut b = Builder::new();
        let on = group(&mut b.doc, "VISIBLE-LAYER");
        let off = group(&mut b.doc, "SECRET-LAYER");
        let catalog = b.catalog;
        b.set(
            catalog,
            "OCProperties",
            dictionary! {
                "OCGs" => refs(&[on, off]),
                "D" => dictionary! { "OFF" => refs(&[off]), "Order" => refs(&[on, off]) },
            },
        );
        Layered { b, on, off }
    }

    pub fn properties(&self) -> Dictionary {
        dictionary! { "On" => self.on, "Off" => self.off }
    }

    pub fn resources(&self) -> Dictionary {
        dictionary! {
            "Font" => dictionary! { "F1" => courier() },
            "Properties" => self.properties(),
        }
    }

    /// One page with this content and these resources more.
    pub fn page(&mut self, content: &str, more: Dictionary) -> ObjectId {
        let mut resources = self.resources();
        for (key, value) in &more {
            resources.set(key.clone(), value.clone());
        }
        self.b.page(content, resources)
    }

    pub fn bytes(self) -> Vec<u8> {
        self.b.bytes()
    }
}

pub(super) fn chosen(items: &[Item]) -> Items {
    let mut all = Items::default();
    items.iter().for_each(|item| all.set(*item, true));
    all
}

pub(super) fn try_clean(bytes: &[u8], items: &[Item]) -> Result<Vec<u8>, EditError> {
    sanitize(bytes, None, chosen(items), &Security::Keep).map(|done| done.bytes)
}

/// The copy, as [`sanitize`] checked it: nothing more is found, and once more changes nothing.
pub(super) fn cleaned(bytes: &[u8], items: &[Item]) -> Vec<u8> {
    let found = survey(bytes, None).unwrap();
    for &item in items {
        assert_eq!(found.blocked(item), None, "{item:?}");
        assert!(found.count(item) > 0, "{item:?} is found");
    }
    let new = try_clean(bytes, items).unwrap();
    let again = survey(&new, None).unwrap();
    for &item in items {
        assert_eq!((again.count(item), again.blocked(item)), (0, None));
    }
    new
}

/// Every page as PDFium draws it, one pixel per point; `None` without the library.
pub(super) fn drawn(bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    let _engine = lock_engine();
    let dir = crate::imagepdf::tests::temp_dir("hidden");
    let path = dir.join("doc.pdf");
    std::fs::write(&path, bytes).unwrap();
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return None;
    };
    let pages = Document::load_mem(bytes).unwrap().get_pages().len();
    backend.open(1, &path, None).unwrap();
    let list = (0..pages)
        .map(|page| {
            let tile = crate::pdf::Tile {
                x: 0,
                y: 0,
                w: 600,
                h: 800,
            };
            let spec = crate::pdf::RenderSpec {
                doc: 1,
                page,
                width: 600,
                height: 800,
                tile,
                dark: crate::pdf::dark::Dark::Off,
                revision: 0,
                turn: crate::pageview::Turn::R0,
            };
            backend.render(&spec).unwrap().rgba
        })
        .collect();
    drop(backend);
    let _ = std::fs::remove_dir_all(&dir);
    Some(list)
}

pub(super) fn same_look(before: &[u8], after: &[u8]) {
    let (Some(a), Some(b)) = (drawn(before), drawn(after)) else {
        return;
    };
    assert_eq!(a.len(), b.len());
    for (page, (a, b)) in a.iter().zip(&b).enumerate() {
        let differ = a.iter().zip(b).filter(|(a, b)| a != b).count();
        let at = a.iter().zip(b).position(|(a, b)| a != b).unwrap_or(0) / 4;
        let place = (at % 600, at / 600);
        assert_eq!(differ, 0, "page {page}: values that differ, from {place:?}");
    }
    assert!(
        a.iter().flatten().any(|v| *v < 100),
        "there is something to see"
    );
}

/// The secrets go, the rest stays, and the pages look the same – in a file with a plain table, with
/// a cross-reference stream and with everything in object streams.
pub(super) fn check(doc: Document, items: &[Item], gone: &[&str], stays: &[&str]) -> Vec<u8> {
    let mut last = Vec::new();
    for file in [modern(doc.clone()), xref_stream(doc.clone()), saved(doc)] {
        for text in gone.iter().chain(stays) {
            assert!(reveals(&file, text.as_bytes()), "{text} is in the file");
        }
        let new = cleaned(&file, items);
        for text in gone {
            assert!(!reveals(&new, text.as_bytes()), "{text} is still there");
        }
        for text in stays {
            assert!(reveals(&new, text.as_bytes()), "{text} was lost");
        }
        same_look(&file, &new);
        last = new;
    }
    last
}

pub(super) fn content_of(bytes: &[u8], page: usize) -> String {
    let doc = Document::load_mem(bytes).unwrap();
    let id = *doc.get_pages().values().nth(page).unwrap();
    String::from_utf8_lossy(&doc.get_page_content(id)).into_owned()
}

pub(super) const BODY: &str = "BT /F1 20 Tf 50 700 Td (BODY) Tj ET\n";
pub(super) const HIDDEN: &str = "/OC /Off BDC BT /F1 20 Tf 50 650 Td (SECRET) Tj ET EMC\n";
pub(super) const SHOWN: &str = "/OC /On BDC BT /F1 20 Tf 50 600 Td (ONLAYER) Tj ET EMC\n";

#[test]
fn a_layer_that_is_off_goes_and_one_that_is_on_stays() {
    let mut l = Layered::new();
    l.page(&format!("{BODY}{HIDDEN}{SHOWN}"), dictionary! {});
    let new = check(
        l.b.finish(),
        LAYERS,
        &["SECRET", "SECRET-LAYER"],
        &["BODY", "ONLAYER", "VISIBLE-LAYER"],
    );
    let doc = Document::load_mem(&new).unwrap();
    let all = doc.catalog().unwrap().get(b"OCProperties").unwrap();
    let (_, all) = doc.dereference(all).unwrap();
    let groups = all.as_dict().unwrap().get(b"OCGs").unwrap();
    assert_eq!(groups.as_array().unwrap().len(), 1);
}

#[test]
fn without_a_layer_left_there_is_no_list() {
    let mut l = Layered::new();
    let (catalog, off) = (l.b.catalog, l.off);
    l.b.set(
        catalog,
        "OCProperties",
        dictionary! { "OCGs" => refs(&[off]), "D" => dictionary! { "BaseState" => "OFF" } },
    );
    l.b.set(catalog, "PageMode", "UseOC");
    l.page(&format!("{BODY}{HIDDEN}"), dictionary! {});
    let new = check(l.b.finish(), LAYERS, &["SECRET"], &["BODY"]);
    let doc = Document::load_mem(&new).unwrap();
    assert!(!doc.catalog().unwrap().has(b"OCProperties"));
    let mode = doc.catalog().unwrap().get(b"PageMode").unwrap();
    assert_eq!(mode.as_name().unwrap(), b"UseNone");
}

/// What changes the state in a hidden span counts for what comes after it.
#[test]
fn the_state_a_hidden_span_leaves_stays() {
    let contents = [
        // Colours, line width, dashes, a matrix.
        "/OC /Off BDC 1 0 0 rg 0 0 1 RG 7 w [9 3] 0 d 1 0 0 1 40 20 cm 9 9 99 99 re f EMC
         100 100 200 100 re B",
        // A clip path whose path was painted, and one that was not.
        "/OC /Off BDC 100 100 200 200 re W f EMC 0 0 1 rg 0 0 250 250 re f",
        "/OC /Off BDC 100 100 200 200 re W* n EMC 0 0 1 rg 0 0 250 250 re f",
        // A state opened in the span and closed after it, and the other way round.
        "/OC /Off BDC q 0 1 0 rg 5 5 5 5 re f EMC 100 100 90 90 re f Q 300 100 90 90 re f",
        "q 0 1 0 rg /OC /Off BDC 5 5 5 5 re f Q EMC 100 100 90 90 re f",
        // The path starts before the span and is painted in it; the other way round it is seen.
        "0 0 40 40 re /OC /Off BDC f EMC 100 100 90 90 re f",
        "/OC /Off BDC 0 0 40 40 re EMC f",
        // Text state and the start of the line.
        "BT /F1 20 Tf 50 700 Td /OC /Off BDC 2 Tr 5 Tc 150 Tz 30 TL 1 0 0 RG 10 -50 Td (SECRET) Tj
         T* EMC (after) Tj T* (more) Tj ET",
        // Nested spans, one of them on.
        "/OC /Off BDC /OC /On BDC (SECRET) pop EMC 0 0 40 40 re f EMC 100 100 90 90 re f",
    ];
    for content in contents {
        let content = content.replace("(SECRET) pop", "BT /F1 9 Tf (SECRET) Tj ET");
        let mut l = Layered::new();
        l.page(&content, dictionary! {});
        let file = l.bytes();
        let new = cleaned(&file, LAYERS);
        assert!(!reveals(&new, b"SECRET"), "{content}");
        same_look(&file, &new);
    }
}

#[test]
fn text_after_hidden_text_stays_where_it_was() {
    let contents = [
        "(before) Tj /OC /Off BDC (SECRET) Tj EMC (after) Tj",
        "(before) Tj /OC /Off BDC [(SEC) -300 (RET)] TJ EMC [(af) 50 (ter)] TJ",
        "3 Tc 5 Tw 80 Tz (before) Tj /OC /Off BDC (SE CR ET) Tj EMC (after) Tj",
        // Another size and stretching for the text after it.
        "(before) Tj /OC /Off BDC /F1 31 Tf (SECRET) Tj /F1 11 Tf 130 Tz EMC (after) Tj",
        // These start a new line, and set the spacing.
        "18 TL (before) Tj /OC /Off BDC (SECRET) ' EMC (after) Tj",
        "18 TL (before) Tj /OC /Off BDC 4 2 (SE CRET) \" EMC (after a) Tj",
        // Only a movement.
        "(before) Tj /OC /Off BDC [-900] TJ EMC (after) Tj",
    ];
    for content in contents {
        let mut l = Layered::new();
        let content = format!("BT /F1 20 Tf 50 700 Td {content} ET");
        l.page(&content, dictionary! {});
        let file = l.bytes();
        let new = cleaned(&file, LAYERS);
        for secret in ["SECRET", "SE CR", "SEC", "RET"] {
            assert!(!reveals(&new, secret.as_bytes()), "{content}: {secret}");
        }
        assert!(reveals(&new, b"before"));
        same_look(&file, &new);
    }
}

/// How long the removed text was is only told when something depends on it.
#[test]
fn a_displacement_that_nothing_needs_is_not_written() {
    let mut l = Layered::new();
    l.page(
        "BT /F1 20 Tf 50 700 Td (BODY) Tj /OC /Off BDC (SECRET) Tj EMC 0 -30 Td (next) Tj
         /OC /Off BDC (SECRET) Tj EMC ET",
        dictionary! {},
    );
    let new = check(l.b.finish(), LAYERS, &["SECRET"], &["BODY", "next"]);
    assert!(!content_of(&new, 0).contains("TJ"));
}

/// Pictures, forms, shadings, inline pictures, fonts and patterns that only hidden content used
/// leave the file, also from resources that other pages share.
#[test]
fn what_only_hidden_content_draws_leaves_every_dictionary() {
    let mut l = Layered::new();
    let picture = |text: &[u8]| {
        let mut data = text.to_vec();
        data.resize(48, 0);
        let mut image = Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 4, "Height" => 4,
            "BitsPerComponent" => 8, "ColorSpace" => "DeviceRGB" },
            data,
        );
        image.compress().unwrap();
        image
    };
    let doc = &mut l.b.doc;
    let hidden = doc.add_object(picture(b"SECRET-PIXELS"));
    let both = doc.add_object(picture(b"SHARED-PIXELS"));
    let inner = form(
        &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        None,
        "/Im1 Do (SECRET-NOTE) pop",
    );
    let inner = doc.add_object(inner);
    let outer = form(
        &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        Some(dictionary! { "XObject" => dictionary! { "In" => inner, "Im1" => hidden } }),
        "/In Do",
    );
    let outer = doc.add_object(outer);
    let program = doc.add_object(stream(dictionary! {}, "SECRET-GLYPHS"));
    let descriptor = doc.add_object(dictionary! {
        "Type" => "FontDescriptor", "FontName" => "Secret", "FontFile3" => program,
    });
    let mut font = courier();
    font.set("FontDescriptor", descriptor);
    font.set("Widths", vec![Object::from(600); 256]);
    font.set("FirstChar", 0);
    font.set("LastChar", 255);
    let font = doc.add_object(font);
    let mut pattern = stream(
        dictionary! { "Type" => "Pattern", "PatternType" => 1, "PaintType" => 1, "TilingType" => 1,
        "BBox" => numbers(&[0.0, 0.0, 9.0, 9.0]), "XStep" => 9, "YStep" => 9,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => courier() } } },
        "BT /F1 5 Tf (SECRET-PATTERN) Tj ET",
    );
    pattern.compress().unwrap();
    let pattern = doc.add_object(pattern);
    let shading = doc.add_object(dictionary! {
        "ShadingType" => 2, "ColorSpace" => "DeviceGray", "Coords" => numbers(&[0.0, 0.0, 9.0, 9.0]),
        "Function" => dictionary! { "FunctionType" => 2, "Domain" => numbers(&[0.0, 1.0]), "N" => 1,
            "Title" => literal("SECRET-SHADING") },
    });
    let mask = form(
        &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        Some(dictionary! {}),
        "(SECRET-MASK) pop",
    );
    let mask = doc.add_object(mask);
    let state = doc.add_object(dictionary! {
        "Type" => "ExtGState",
        "SMask" => dictionary! { "S" => "Luminosity", "G" => mask },
    });
    let clear = doc.add_object(dictionary! { "Type" => "ExtGState", "SMask" => "None" });
    let mut resources = l.resources();
    resources.set(
        "Font",
        dictionary! { "F1" => courier(), "SecretFont" => font },
    );
    resources.set(
        "XObject",
        dictionary! { "SecretName" => outer, "Im1" => hidden, "Im2" => both },
    );
    resources.set("Pattern", dictionary! { "P1" => pattern });
    resources.set("Shading", dictionary! { "Sh1" => shading });
    resources.set("ExtGState", dictionary! { "G1" => state, "G0" => clear });
    let resources = l.b.doc.add_object(resources);
    let first = l.b.page(
        format!(
            "{BODY}/OC /Off BDC /SecretName Do /Im1 Do 50 0 0 50 0 0 cm /Im2 Do /Sh1 sh
             BT /SecretFont 9 Tf (SECRET) Tj ET /Pattern cs /P1 scn 0 0 9 9 re f
             /G1 gs 0 0 3 3 re f /G0 gs
             BI /W 1 /H 1 /BPC 8 /CS /G /F /AHx ID 53454352> EI EMC 0 g"
        ),
        dictionary! {},
    );
    let second = l.b.page(
        format!("{BODY} 50 0 0 50 100 100 cm /Im2 Do"),
        dictionary! {},
    );
    l.b.set(first, "Resources", resources);
    l.b.set(second, "Resources", resources);
    let new = check(
        l.b.finish(),
        LAYERS,
        &[
            "SECRET-PIXELS",
            "SECRET-NOTE",
            "SECRET-GLYPHS",
            "SECRET-PATTERN",
            "SECRET-SHADING",
            "SECRET-MASK",
            "SECRET",
        ],
        &["BODY", "SHARED-PIXELS"],
    );
    let doc = Document::load_mem(&new).unwrap();
    let names = |object: &Object| format!("{object:?}").contains("Secret");
    assert!(!doc.objects.values().any(names), "no name of it is left");
}

/// Everything that has a content of its own.
#[test]
fn a_hidden_span_goes_from_every_kind_of_stream() {
    let secret = |n: usize| format!("/OC /Off BDC BT /F1 4 Tf 1 9 Td (SECRET{n}) Tj ET EMC\n");
    let one = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut l = Layered::new();
    let own = l.resources();
    let deep = form(&one, None, &format!("{}0 0 30 30 re f", secret(1)));
    let deep = l.b.doc.add_object(deep);
    let mut with = own.clone();
    with.set("XObject", dictionary! { "Deep" => deep });
    let outer = form(&one, Some(with), &format!("{}/Deep Do", secret(2)));
    let outer = l.b.doc.add_object(outer);
    let pattern = l.b.doc.add_object(stream(
        dictionary! { "Type" => "Pattern", "PatternType" => 1, "PaintType" => 1, "TilingType" => 1,
        "BBox" => numbers(&[0.0, 0.0, 20.0, 20.0]), "XStep" => 20, "YStep" => 20,
        "Resources" => own.clone() },
        // Under the drawing here as well.
        format!("{}1 0 0 rg 0 0 20 20 re f", secret(3)),
    ));
    let glyph = l.b.doc.add_object(stream(
        dictionary! {},
        format!("600 0 d0 {}0 0 400 400 re f", secret(4)),
    ));
    let type3 = dictionary! {
        "Type" => "Font", "Subtype" => "Type3", "FontMatrix" => numbers(&[0.001, 0.0, 0.0, 0.001, 0.0, 0.0]),
        "FontBBox" => numbers(&[0.0, 0.0, 600.0, 600.0]), "FirstChar" => 65, "LastChar" => 65,
        "Widths" => vec![600.into()], "CharProcs" => dictionary! { "a" => glyph },
        "Encoding" => dictionary! { "Differences" => vec![65.into(), "a".into()] },
        "Resources" => own.clone(),
    };
    let mask = form(
        &one,
        Some(own.clone()),
        // Under the drawing: PDFium does not ask the layers in a soft mask.
        &format!("{}1 g 0 0 600 800 re f", secret(5)),
    );
    let mut mask = mask;
    mask.dict.set(
        "Group",
        dictionary! { "S" => "Transparency", "CS" => "DeviceGray" },
    );
    let mask = l.b.doc.add_object(mask);
    let state = dictionary! { "SMask" => dictionary! { "S" => "Luminosity", "G" => mask } };
    let page = l.page(
        &format!(
            "{BODY}/Outer Do /Pattern cs /P1 scn 100 100 90 90 re f
             BT /F3 30 Tf 300 300 Td (AA) Tj ET q /G1 gs 400 500 50 50 re f Q"
        ),
        dictionary! {
            "Font" => dictionary! { "F1" => courier(), "F3" => type3 },
            "XObject" => dictionary! { "Outer" => outer },
            "Pattern" => dictionary! { "P1" => pattern },
            "ExtGState" => dictionary! { "G1" => state },
        },
    );
    // The appearance of an annotation, one of them with the resources of the page.
    let look = form(
        &one,
        Some(own),
        &format!("{}0 0 1 rg 0 0 40 40 re f", secret(6)),
    );
    let look = l.b.doc.add_object(look);
    let other = form(&one, None, &format!("{}0 0 40 40 re f", secret(7)));
    let other = l.b.doc.add_object(other);
    let stamp = |look: ObjectId, x: f64| {
        Object::from(dictionary! {
            "Type" => "Annot", "Subtype" => "Stamp", "F" => 4,
            "Rect" => numbers(&[x, 200.0, x + 90.0, 320.0]),
            "AP" => dictionary! { "N" => look },
        })
    };
    l.b.set(
        page,
        "Annots",
        vec![stamp(look, 100.0), stamp(other, 300.0)],
    );
    let all: Vec<String> = (1..=7).map(|n| format!("SECRET{n}")).collect();
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    check(l.b.finish(), LAYERS, &all, &["BODY"]);
}

#[test]
fn a_page_of_several_streams_is_one_content() {
    let mut l = Layered::new();
    let page = l.page("", dictionary! {});
    let mut ids = Vec::new();
    for part in [
        BODY,
        "/OC /Off",
        "BDC BT /F1 9 Tf 9 9 Td (SECRET)",
        "Tj ET EMC 9 9 99 99 re",
        "f",
    ] {
        ids.push(l.b.doc.add_object(stream(dictionary! {}, part)));
    }
    l.b.set(page, "Contents", refs(&ids));
    check(l.b.finish(), LAYERS, &["SECRET"], &["BODY"]);
}

/// `/OC` on the object that is drawn.
#[test]
fn a_picture_or_form_of_a_hidden_layer_goes_everywhere() {
    let one = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut l = Layered::new();
    let mut hidden = form(&one, Some(l.resources()), "BT /F1 20 Tf (SECRET) Tj ET");
    hidden.dict.set("OC", l.off);
    let hidden = l.b.doc.add_object(hidden);
    let mut shown = form(
        &one,
        Some(l.resources()),
        "BT /F1 20 Tf 99 99 Td (ONFORM) Tj ET",
    );
    shown.dict.set("OC", l.on);
    let shown = l.b.doc.add_object(shown);
    let mut picture = Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 7, "Height" => 1,
        "BitsPerComponent" => 8, "ColorSpace" => "DeviceGray" },
        b"PICTURE".to_vec(),
    );
    picture.dict.set("OC", l.off);
    let picture = l.b.doc.add_object(picture);
    // An unused one is in the resources of the second page only.
    let objects = dictionary! { "A" => hidden, "B" => shown, "C" => picture };
    l.page(
        &format!("{BODY}/A Do /B Do /C Do"),
        dictionary! { "XObject" => objects.clone() },
    );
    l.page(BODY, dictionary! { "XObject" => objects });
    check(
        l.b.finish(),
        LAYERS,
        &["SECRET", "PICTURE", "SECRET-LAYER"],
        &["BODY", "ONFORM"],
    );
}

/// An annotation of which nothing is shown goes. Where another state of it is shown, the hidden one is
/// empty afterwards: without it some programs would draw one. (PDFium asks no layers here, so nothing
/// is compared.)
#[test]
fn an_appearance_of_a_hidden_layer_is_never_left() {
    let one = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut l = Layered::new();
    let mut hidden = form(&one, Some(l.resources()), "BT /F1 20 Tf (SECRET) Tj ET");
    hidden.dict.set("OC", l.off);
    let hidden = l.b.doc.add_object(hidden);
    let shown = form(&one, Some(l.resources()), "BT /F1 20 Tf (ON) Tj ET");
    let shown = l.b.doc.add_object(shown);
    let page = l.page(
        &format!("{BODY}/A Do"),
        dictionary! { "XObject" => dictionary! { "A" => hidden } },
    );
    let rect = || numbers(&[100.0, 100.0, 200.0, 200.0]);
    let stamp = dictionary! { "Type" => "Annot", "Subtype" => "Stamp", "F" => 4, "Rect" => rect(),
    "Contents" => literal("REPEATED"), "AP" => dictionary! { "N" => hidden } };
    let states = |name: &str, other: ObjectId| {
        dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => "Btn", "F" => 4,
        "Rect" => rect(), "AS" => "On", "T" => literal(name),
        "AP" => dictionary! { "N" => dictionary! { "On" => other, "Off" => hidden } } }
    };
    let fields = [("BOTH", hidden), ("SINGLE", shown)]
        .map(|(name, other)| l.b.doc.add_object(states(name, other)));
    let stamp = l.b.doc.add_object(stamp);
    l.b.set(page, "Annots", refs(&[stamp, fields[0], fields[1]]));
    let catalog = l.b.catalog;
    l.b.set(
        catalog,
        "AcroForm",
        dictionary! { "Fields" => refs(&fields) },
    );
    let new = cleaned(&l.bytes(), LAYERS);
    for text in ["SECRET", "REPEATED", "BOTH"] {
        assert!(!reveals(&new, text.as_bytes()), "{text}");
    }
    assert!(reveals(&new, b"SINGLE"));
    let doc = Document::load_mem(&new).unwrap();
    let looks = doc.objects.values().filter_map(|o| o.as_dict().ok());
    let look = looks.filter_map(|d| d.get(b"AP").ok()?.as_dict().ok()?.get(b"N").ok());
    let [look] = look.collect::<Vec<_>>()[..] else {
        panic!("one annotation is left")
    };
    let look = look.as_dict().unwrap().get(b"Off").unwrap();
    let look = doc.get_object(look.as_reference().unwrap()).unwrap();
    let look = look.as_stream().unwrap();
    assert!(look.dict.has(b"BBox") && !look.dict.has(b"OC"));
}

/// A form drawn on two pages, on one of them in a hidden span.
#[test]
fn a_form_that_is_also_seen_stays_without_its_own_hidden_part() {
    let one = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut l = Layered::new();
    let both = form(
        &one,
        Some(l.resources()),
        "BT /F1 20 Tf 9 99 Td (SEEN) Tj ET /OC /Off BDC BT /F1 20 Tf (SECRET) Tj ET EMC",
    );
    let both = l.b.doc.add_object(both);
    let objects = dictionary! { "XObject" => dictionary! { "Fm" => both } };
    l.page(&format!("{BODY}/OC /Off BDC /Fm Do EMC"), objects.clone());
    l.page("/Fm Do", objects);
    check(l.b.finish(), LAYERS, &["SECRET"], &["BODY", "SEEN"]);
}

/// Data of other programs hold the page once more, and a hidden form may be named elsewhere.
#[test]
fn copies_of_hidden_content_go_too() {
    let mut l = Layered::new();
    let private = l.b.doc.add_object(stream(dictionary! {}, "SECRET-PRIVATE"));
    let hidden = form(
        &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        Some(l.resources()),
        "BT /F1 9 Tf (SECRET-FORM) Tj ET",
    );
    let hidden = l.b.doc.add_object(hidden);
    let page = l.page(
        &format!("{BODY}{HIDDEN}/OC /Off BDC /Fm Do EMC"),
        dictionary! { "XObject" => dictionary! { "Fm" => hidden } },
    );
    l.b.set(
        page,
        "PieceInfo",
        dictionary! { "Illustrator" => dictionary! { "Private" => private } },
    );
    let element = l.b.doc.add_object(dictionary! {
        "Type" => "StructElem", "S" => "Figure", "Alt" => literal("SECRET-FIGURE"),
        "K" => dictionary! { "Type" => "OBJR", "Obj" => hidden, "Pg" => page },
    });
    let tree =
        l.b.doc
            .add_object(dictionary! { "Type" => "StructTreeRoot", "K" => element });
    let catalog = l.b.catalog;
    l.b.set(catalog, "StructTreeRoot", tree);
    l.b.set(
        catalog,
        "Names",
        dictionary! { "AP" => dictionary! { "Names" => vec![literal("x"), hidden.into()] } },
    );
    check(
        l.b.finish(),
        LAYERS,
        &["SECRET-PRIVATE", "SECRET-FORM", "SECRET-FIGURE"],
        &["BODY"],
    );
}

/// The mix of everything on one page.
#[test]
fn a_busy_page_looks_the_same() {
    let one = [1.0, 0.0, 0.0, 1.0, 60.0, 60.0];
    let mut l = Layered::new();
    let logo = form(
        &one,
        Some(l.resources()),
        "q 0.5 g 0 0 90 90 re f /OC /Off BDC 1 0 0 rg 9 9 50 50 re f 5 w EMC 9 9 m 80 80 l S Q",
    );
    let logo = l.b.doc.add_object(logo);
    let state = dictionary! { "ca" => Object::Real(0.5), "BM" => "Multiply" };
    l.page(
        "q 1 0 0 1 20 20 cm 0 0 1 rg 100 100 200 200 re f
         /OC /Off BDC q 0 0 300 300 re W n /G1 gs 1 0 0 rg /Logo Do 0 0 500 500 re f EMC
         0 1 0 rg 200 200 200 200 re f /OC /On BDC /Logo Do EMC
         /OC /Off BDC Q Q 3 w 1 J [5 2] 1 d EMC 10 10 m 500 700 l S
         BT /F1 14 Tf 1 0 0.2 1 50 500 Tm (one ) Tj /OC /Off BDC (SECRET ) Tj /OC /On BDC (SECRET) Tj
         EMC EMC (two) Tj /OC /Off BDC 0 -20 TD (SECRET) ' EMC (three) Tj T* (four) Tj ET",
        dictionary! {
            "XObject" => dictionary! { "Logo" => logo },
            "ExtGState" => dictionary! { "G1" => state },
        },
    );
    check(
        l.b.finish(),
        LAYERS,
        &["SECRET"],
        &["one ", "two", "three", "four"],
    );
}
