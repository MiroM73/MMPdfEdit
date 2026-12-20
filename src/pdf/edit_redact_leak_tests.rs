//! Redaction (#108): files in which what was redacted could be found again – in resources that
//! pages share, in the structure, in fields and permissions, and where PDFium reads a file in
//! another way than the specification says. Found by a review that tried to get the text back.

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use super::insert_tests::text_of;
use super::redact::{Areas, Raster, Rasters, apply, verify};
use super::redact_more_tests::flate;
use super::redact_tests::{
    Builder, LINE, courier, fonts, literal, numbers, on_first, rect, reveals, single, stream, word,
};
use super::*;

pub(super) const I: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// A form without the private data of the one for other tests, which name the secret too.
pub(super) fn form(matrix: &[f64], resources: Option<Dictionary>, content: &str) -> Stream {
    let mut f = super::redact_tests::form(matrix, resources, content);
    f.dict.remove(b"PieceInfo");
    f
}

/// The same for a picture.
pub(super) fn picture(space: &str, bits: i64, filter: &str, data: Vec<u8>) -> Stream {
    let mut p = super::redact_more_tests::picture(space, bits, filter, data);
    p.dict.remove(b"Metadata");
    p
}

/// A pattern whose cell is the word.
fn tiling(content: &str) -> Stream {
    stream(
        dictionary! { "Type" => "Pattern", "PatternType" => 1, "PaintType" => 1, "TilingType" => 1,
        "BBox" => numbers(&[0.0, 0.0, 40.0, 12.0]), "XStep" => 40, "YStep" => 12,
        "Matrix" => numbers(&[1.0, 0.0, 0.0, 1.0, 142.0, 697.0]), "Resources" => fonts() },
        content,
    )
}

/// Redacts a file that needs no picture.
pub(super) fn go(bytes: &[u8], areas: &Areas) -> Vec<u8> {
    let done = apply(bytes, None, areas, &Rasters::new()).expect("no picture needed");
    assert_eq!(verify(&done.bytes, None, areas).unwrap(), []);
    done.bytes
}

pub(super) fn content(bytes: &[u8], page: usize) -> String {
    let doc = Document::load_mem(bytes).unwrap();
    let id = *doc.get_pages().values().nth(page).unwrap();
    String::from_utf8_lossy(&doc.get_page_content(id)).into_owned()
}

/// The box PDFium gives for `needle` on the first page.
pub(super) fn seen_box(bytes: &[u8], needle: &str, loose: bool) -> Option<UserRect> {
    let _engine = crate::pdf::pdfium::lock_engine();
    crate::pdf::pdfium::PdfiumBackend::load().ok()?;
    let pdfium = crate::pdf::pdfium::shared();
    let doc = pdfium.load_pdf_from_byte_slice(bytes, None).ok()?;
    let page = doc.pages().get(0).ok()?;
    let text = page.text().ok()?;
    let mut list = Vec::new();
    for c in text.chars().iter() {
        let b = if loose {
            c.loose_bounds()
        } else {
            c.tight_bounds()
        };
        let Ok(b) = b else { continue };
        list.push((
            c.unicode_char().unwrap_or('?'),
            [
                b.left().value,
                b.bottom().value,
                b.right().value,
                b.top().value,
            ],
        ));
    }
    let all: String = list.iter().map(|c| c.0).collect();
    let at = all.find(needle)?;
    let at = all[..at].chars().count();
    let part = &list[at..at + needle.chars().count()];
    let low = |i: usize| part.iter().map(|c| c.1[i]).fold(f32::MAX, f32::min);
    let high = |i: usize| part.iter().map(|c| c.1[i]).fold(f32::MIN, f32::max);
    Some(rect(low(0), low(1), high(2), high(3)))
}

/// Redacts what PDFium shows as SECRET; it must be gone, or a picture asked for.
fn by_pdfium(before: &[u8]) {
    if super::redact_fuzz_tests::characters(before).is_none() {
        return;
    }
    let area = seen_box(before, "SECRET", false).expect("PDFium shows it");
    let areas = on_first(area);
    match apply(before, None, &areas, &Rasters::new()) {
        Err(e) => assert_eq!(e, EditError::NeedsPicture(vec![0])),
        Ok(done) => {
            let left = verify(&done.bytes, None, &areas).unwrap();
            let text = text_of(&done.bytes, None, 0).unwrap();
            assert!(
                !text.contains("SECRET"),
                "in the text layer; verify: {left:?}"
            );
            assert!(!reveals(&done.bytes, b"SECRET"), "in the bytes");
        }
    }
}

/// Gone, or a picture asked for.
pub(super) fn safe(bytes: &[u8], areas: &Areas) -> Option<Vec<u8>> {
    match apply(bytes, None, areas, &Rasters::new()) {
        Ok(done) => {
            let left = verify(&done.bytes, None, areas).unwrap();
            assert!(
                !reveals(&done.bytes, b"SECRET"),
                "in the bytes, verify {left:?}"
            );
            assert!(left.is_empty(), "{left:?}");
            Some(done.bytes)
        }
        Err(e) => {
            assert_eq!(e, EditError::NeedsPicture(vec![0]));
            None
        }
    }
}

/// Gives the resources to the page tree instead of the pages.
fn inherit(b: &mut Builder, resources: Dictionary) {
    for p in b.pages.clone() {
        b.doc.get_dictionary_mut(p).unwrap().remove(b"Resources");
    }
    b.set(b.root, "Resources", resources);
}

/// A structure tree with one element; the element.
pub(super) fn tagged(b: &mut Builder, page: ObjectId, k: Object, text: Option<&str>) -> ObjectId {
    let tree = b.doc.new_object_id();
    let mut e =
        dictionary! { "Type" => "StructElem", "S" => "P", "P" => tree, "Pg" => page, "K" => k };
    if let Some(text) = text {
        e.set("ActualText", literal(text));
    }
    let e = b.doc.add_object(e);
    let root = dictionary! { "Type" => "StructTreeRoot", "K" => e };
    b.doc.objects.insert(tree, root.into());
    b.set(b.catalog, "StructTreeRoot", tree);
    e
}

pub(super) fn marked() -> String {
    format!("/P <</MCID 0>> BDC BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET EMC")
}

/// One exactly over the word, wholly inside the area.
pub(super) fn small_form(content: &str) -> Stream {
    let mut fm = form(&I, Some(fonts()), content);
    fm.dict.set("BBox", numbers(&[142.0, 697.5, 178.0, 707.5]));
    fm
}

/// A picture of one grey for the first page.
pub(super) fn shade(value: u8) -> Rasters {
    let raster = Raster {
        width: 60,
        height: 80,
        rgb: vec![value; 60 * 80 * 3],
    };
    Rasters::from([(0, raster)])
}

#[test]
fn properties_written_into_inherited_resources() {
    let mut b = Builder::new();
    let text = format!("/Span /MC0 BDC BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET EMC");
    b.page(text, dictionary! {});
    b.page("BT /F1 10 Tf 100 700 Td (other) Tj ET", dictionary! {});
    let mut r = fonts();
    r.set(
        "Properties",
        dictionary! { "MC0" => dictionary! { "ActualText" => literal("SECRET") } },
    );
    inherit(&mut b, r);
    let done = go(&b.bytes(), &on_first(word()));
    assert!(!reveals(&done, b"SECRET"));
}

#[test]
fn elements_written_into_a_list() {
    let mut b = Builder::new();
    let page = b.page(marked(), fonts());
    let inner = dictionary! { "S" => "Span", "K" => 0, "ActualText" => literal("SECRET") };
    let list = b.doc.add_object(vec![Object::Dictionary(inner)]);
    tagged(&mut b, page, list.into(), None);
    let done = go(&b.bytes(), &on_first(word()));
    assert!(!reveals(&done, b"SECRET"));
}

#[test]
fn elements_in_odd_places() {
    for k in 0..3 {
        let mut b = Builder::new();
        let text = format!("/P <</MCID 0>> BDC BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET EMC");
        let page = b.page(text, fonts());
        let tree = b.doc.new_object_id();
        let inner = dictionary! { "S" => "Span", "K" => 0, "ActualText" => literal("SECRET"),
        "A" => dictionary! { "O" => "UserProperties", "P" => vec![
            dictionary! { "N" => literal("x"), "V" => literal("SECRET") }.into()] } };
        let e = match k {
            0 => dictionary! { "S" => "P", "P" => tree, "Pg" => page,
            "K" => vec![Object::Array(vec![inner.into()])] },
            1 => dictionary! { "S" => "P", "P" => tree, "Pg" => page,
            "K" => dictionary!{ "S" => "Sect", "K" => inner } },
            _ => {
                let mut i = inner;
                i.set("Pg", page);
                i
            }
        };
        let root = if k == 2 {
            // Known by the names alone.
            let id = b.doc.add_object(e);
            dictionary! { "Type" => "StructTreeRoot",
            "IDTree" => dictionary! { "Names" => vec![literal("a"), id.into()] } }
        } else {
            dictionary! { "Type" => "StructTreeRoot", "K" => e }
        };
        b.doc.objects.insert(tree, root.into());
        b.set(b.catalog, "StructTreeRoot", tree);
        safe(&b.bytes(), &on_first(word())).unwrap();
    }
}

#[test]
fn the_element_of_marks_in_a_form_that_goes() {
    let mut b = Builder::new();
    let fm = small_form("/P <</MCID 0>> BDC BT /F1 10 Tf 142 700 Td (SECRET) Tj ET EMC");
    let fm = b.doc.add_object(fm);
    let page = b.page(
        "/Fm Do",
        dictionary! { "XObject" => dictionary! { "Fm" => fm } },
    );
    let k = dictionary! { "Type" => "MCR", "Pg" => page, "Stm" => fm, "MCID" => 0 };
    tagged(&mut b, page, k.into(), Some("SECRET"));
    let done = go(&b.bytes(), &on_first(word()));
    assert!(!reveals(&done, b"SECRET"));
}

#[test]
fn the_element_of_marks_in_an_appearance_that_goes() {
    let mut b = Builder::new();
    let page = b.page("", fonts());
    let fm = small_form("/P <</MCID 0>> BDC BT /F1 10 Tf 142 700 Td (SECRET) Tj ET EMC");
    let fm = b.doc.add_object(fm);
    let note = b
        .doc
        .add_object(dictionary! { "Type" => "Annot", "Subtype" => "Stamp",
        "Rect" => numbers(&[142.0, 697.5, 178.0, 707.5]), "AP" => dictionary! { "N" => fm } });
    b.set(page, "Annots", vec![Object::Reference(note)]);
    let k = dictionary! { "Type" => "MCR", "Pg" => page, "Stm" => fm, "MCID" => 0 };
    tagged(&mut b, page, k.into(), Some("SECRET"));
    let done = go(&b.bytes(), &on_first(word()));
    assert!(!reveals(&done, b"SECRET"));
}

#[test]
fn a_widget_that_does_not_name_its_field() {
    let mut b = Builder::new();
    let page = b.page("", fonts());
    let w = b
        .doc
        .add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget",
        "Rect" => numbers(&[142.0, 697.5, 178.0, 707.5]) });
    let f = b
        .doc
        .add_object(dictionary! { "FT" => "Tx", "T" => literal("name"),
        "V" => literal("SECRET"), "Kids" => vec![Object::Reference(w)] });
    b.set(page, "Annots", vec![Object::Reference(w)]);
    let fields = dictionary! { "Fields" => vec![Object::Reference(f)] };
    b.set(b.catalog, "AcroForm", fields);
    let done = go(&b.bytes(), &on_first(word()));
    assert!(!reveals(&done, b"SECRET"));
}

#[test]
fn a_signature_that_the_permissions_name() {
    let mut b = Builder::new();
    let page = b.page("", fonts());
    let sig = b
        .doc
        .add_object(dictionary! { "Type" => "Sig", "Filter" => "Adobe.PPKLite",
        "Name" => literal("SECRET"), "ByteRange" => vec![0.into(), 1.into(), 2.into(), 3.into()],
        "Contents" => literal("xx") });
    let w = b.doc.add_object(
        dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig",
        "T" => literal("sig"), "V" => sig, "Rect" => numbers(&[142.0, 697.5, 178.0, 707.5]) },
    );
    b.set(page, "Annots", vec![Object::Reference(w)]);
    let fields = dictionary! { "Fields" => vec![Object::Reference(w)] };
    b.set(b.catalog, "AcroForm", fields);
    b.set(b.catalog, "Perms", dictionary! { "DocMDP" => sig });
    let done = go(&b.bytes(), &on_first(word()));
    assert!(!reveals(&done, b"SECRET"));
}

#[test]
fn one_field_written_twice() {
    let mut b = Builder::new();
    let page = b.page("", fonts());
    let mut w =
        |y: f64, name: Object| {
            b.doc.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
        "T" => name, "V" => literal("SECRET"), "Rect" => numbers(&[142.0, y, 178.0, y + 9.0]) })
        };
    let a = w(698.0, literal("name"));
    let wide: Vec<u8> = "\u{feff}name"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let c = w(300.0, Object::string_literal(wide));
    let list = vec![Object::Reference(a), c.into()];
    b.set(page, "Annots", list.clone());
    b.set(b.catalog, "AcroForm", dictionary! { "Fields" => list });
    let file = b.bytes();
    assert_eq!(
        check(&file, None, &on_first(word()))
            .unwrap()
            .removed
            .fields,
        1
    );
    safe(&file, &on_first(word())).unwrap();
}

#[test]
fn private_data_and_attachments() {
    let mut b = Builder::new();
    let page = b.page(format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET"), fonts());
    b.set(page, "PieceInfo", dictionary! { "X" => literal("SECRET") });
    b.set(page, "MM:Copy", literal("SECRET"));
    b.set(
        b.catalog,
        "PieceInfo",
        dictionary! { "X" => literal("SECRET") },
    );
    let data = b
        .doc
        .add_object(stream(dictionary! { "Type" => "EmbeddedFile" }, "SECRET"));
    let file = b.doc.add_object(
        dictionary! { "Type" => "Filespec", "F" => literal("SECRET.txt"),
        "EF" => dictionary! { "F" => data } },
    );
    let note = b.doc.add_object(
        dictionary! { "Type" => "Annot", "Subtype" => "FileAttachment",
        "Rect" => numbers(&[150.0, 698.0, 160.0, 707.0]), "FS" => file },
    );
    b.set(page, "Annots", vec![Object::Reference(note)]);
    let names = dictionary! { "EmbeddedFiles" => dictionary! {
    "Names" => vec![literal("a"), file.into()] } };
    b.set(b.catalog, "Names", names);
    safe(&b.bytes(), &on_first(word())).unwrap();
}

#[test]
fn bars_drawn_as_one_clip_path() {
    let bars: String = (0..8)
        .map(|i| format!("{} 699 2 6 re ", 144 + i * 4))
        .collect();
    let before = single(format!("q {bars} W n 0 g 100 600 300 200 re f Q"), fonts());
    let done = go(&before, &on_first(word()));
    assert!(!content(&done, 0).contains("148 699 2 6 re"));
}

#[test]
fn bars_drawn_through_a_clip_path_each() {
    // Every bar of a code as a clip of its own.
    let bars: String = (0..8)
        .map(|i| format!("q {} 699 2 6 re W n 100 600 300 200 re f Q ", 144 + i * 4))
        .collect();
    let done = go(&single(bars, fonts()), &on_first(word()));
    let text = content(&done, 0);
    assert!(!text.contains("148 699"), "{text}");
}

#[test]
fn dots_that_are_only_round_line_ends() {
    let before = single(
        "4 w 1 J 150 702 m h S 160 702 m 160 702 l S 300 300 m h S 400 300 m 400 300 l S",
        fonts(),
    );
    let done = go(&before, &on_first(word()));
    assert!(!content(&done, 0).contains("150 702"));
}

#[test]
fn drawn_glyphs_in_inherited_resources_of_a_page_that_becomes_a_picture() {
    let mut b = Builder::new();
    let glyph = stream(dictionary! {}, "500 0 d0 BT /F1 9 Tf (SECRET) Tj ET");
    let glyph = b.doc.add_object(glyph);
    let font = b.doc.add_object(dictionary! {
    "Type" => "Font", "Subtype" => "Type3", "FontBBox" => numbers(&[0.0, 0.0, 500.0, 700.0]),
    "FontMatrix" => numbers(&[0.001, 0.0, 0.0, 0.001, 0.0, 0.0]), "FirstChar" => 65,
    "Widths" => vec![Object::from(500)], "Resources" => fonts(),
    "Encoding" => dictionary! { "Differences" => vec![65.into(), "a".into()] },
    "CharProcs" => dictionary! { "a" => glyph } });
    b.page("BT /F3 10 Tf 150 700 Td (A) Tj ET", dictionary! {});
    b.page("", dictionary! {});
    inherit(
        &mut b,
        dictionary! { "Font" => dictionary! { "F3" => font } },
    );
    let done = apply(&b.bytes(), None, &on_first(word()), &shade(200)).unwrap();
    assert!(!reveals(&done.bytes, b"SECRET"));
}

#[test]
fn shadings_in_inherited_resources_of_a_page_that_becomes_a_picture() {
    let mut b = Builder::new();
    let data = b
        .doc
        .add_object(stream(dictionary! { "FunctionType" => 0 }, "SECRET"));
    let shading = b
        .doc
        .add_object(dictionary! { "ShadingType" => 2, "Function" => data });
    let pattern = b
        .doc
        .add_object(dictionary! { "PatternType" => 2, "Shading" => shading });
    let r = dictionary! { "Shading" => dictionary! { "S" => shading },
    "Pattern" => dictionary! { "P" => pattern } };
    b.page("/S sh", dictionary! {});
    b.page("", dictionary! {});
    inherit(&mut b, r);
    let done = apply(&b.bytes(), None, &on_first(word()), &shade(9)).unwrap();
    assert!(!reveals(&done.bytes, b"SECRET"));
}

/// Some programs give the form of a document the resources of a page.
#[test]
fn resources_that_the_form_of_the_document_names() {
    let mut b = Builder::new();
    let fm = small_form("BT /F1 10 Tf 142 700 Td (SECRET) Tj ET");
    let fm = b.doc.add_object(fm);
    let font = b.doc.add_object(courier());
    let r = b.doc.add_object(dictionary! {
    "Font" => dictionary! { "F1" => font }, "XObject" => dictionary! { "Fm" => fm } });
    let page = b.page("/Fm Do", dictionary! {});
    b.set(page, "Resources", r);
    let form = dictionary! { "Fields" => Vec::<Object>::new(), "DR" => r };
    b.set(b.catalog, "AcroForm", form);
    let done = go(&b.bytes(), &on_first(word()));
    assert!(!reveals(&done, b"SECRET") && reveals(&done, b"Courier"));
}

#[test]
fn a_pattern_that_painted_only_there() {
    let p = "/Pattern cs /P1 scn";
    for (text, stays) in [
        (format!("{p} 143 698 34 9 re f 0 g 10 10 5 5 re f"), false),
        (format!("q {p} 143 698 34 9 re f Q 10 10 5 5 re f"), false),
        (format!("{p} /Pattern CS /P1 SCN 143 698 34 9 re B"), false),
        (format!("{p} 143 698 34 9 re f 10 10 5 5 re f"), true),
        (format!("{p} BT /F1 10 Tf 142 700 Td (ABCDEF) Tj ET"), false),
        (
            format!("{p} BT /F1 10 Tf 142 700 Td (ABCDEFGH) Tj ET"),
            true,
        ),
    ] {
        for shared in [false, true] {
            let mut b = Builder::new();
            let id = b
                .doc
                .add_object(tiling("BT /F1 9 Tf 1 2 Td (SECRET) Tj ET"));
            let mut r = fonts();
            r.set("Pattern", dictionary! { "P1" => id });
            b.page(text.clone(), r.clone());
            if shared {
                b.page("", dictionary! {});
                inherit(&mut b, r);
            }
            let done = apply(&b.bytes(), None, &on_first(word()), &Rasters::new()).unwrap();
            assert_eq!(reveals(&done.bytes, b"SECRET"), stays, "{text} {shared}");
        }
    }
}

/// The map of its codes to text names the letters.
#[test]
fn a_font_made_for_the_word() {
    let mut b = Builder::new();
    let map = b
        .doc
        .add_object(stream(dictionary! {}, "begincmap SECRET endcmap"));
    let mut own = courier();
    own.set("ToUnicode", map);
    let own = b.doc.add_object(own);
    let mut r = fonts();
    r.set("Font", dictionary! { "F1" => courier(), "F2" => own });
    let r = b.doc.add_object(r);
    let text =
        "BT /F1 10 Tf 100 700 Td (public ) Tj /F2 10 Tf (NOTHIS) Tj /F1 10 Tf ( after) Tj ET";
    let p = b.page(text, dictionary! {});
    b.set(p, "Resources", r);
    let p = b.page("BT /F1 10 Tf 100 700 Td (other) Tj ET", dictionary! {});
    b.set(p, "Resources", r);
    let done = safe(&b.bytes(), &on_first(word())).unwrap();
    if let Some(text) = text_of(&done, None, 0) {
        assert_eq!(text.replace("  ", " "), "public after");
        assert_eq!(text_of(&done, None, 1).unwrap(), "other");
    }
}

/// Deflated data with a wrong checksum, or with a block of a kind that does not exist at the end.
pub(super) fn broken_end(data: &[u8], checksum_only: bool) -> Vec<u8> {
    use flate2::{Compress, Compression, FlushCompress};
    if checksum_only {
        let mut out = flate(data);
        *out.last_mut().unwrap() ^= 0x55;
        return out;
    }
    let mut c = Compress::new(Compression::default(), true);
    let mut out = Vec::with_capacity(data.len() + 1000);
    c.compress_vec(data, &mut out, FlushCompress::Sync).unwrap();
    out.push(0xFF);
    out
}

fn broken(checksum_only: bool, filler: usize) -> Vec<u8> {
    let mut b = Builder::new();
    let filler = "q Q 1 0 0 rg 0 g\n".repeat(filler);
    let text = format!("{filler}BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET ");
    let mut fm = form(&I, Some(fonts()), "");
    fm.dict.set("Filter", "FlateDecode");
    fm.set_content(broken_end(text.as_bytes(), checksum_only));
    let fm = b.doc.add_object(fm);
    b.page(
        "/Fm Do",
        dictionary! { "XObject" => dictionary! { "Fm" => fm } },
    );
    b.bytes()
}

#[test]
fn a_form_whose_data_end_badly() {
    for filler in [0, 10, 1000, 5000] {
        by_pdfium(&broken(false, filler));
    }
}

#[test]
fn a_form_with_a_wrong_checksum() {
    for filler in [0, 10, 1000, 5000] {
        by_pdfium(&broken(true, filler));
    }
}

/// PDFium starts a form without the stretch and the rise of the text around it.
#[test]
fn text_state_set_outside_of_a_form() {
    for state in ["50 Tz", "30 Ts", "2 Tc", "20 Tw", "40 Tz -20 Ts 3 Tc"] {
        state_before_a_form(state);
    }
}

fn state_before_a_form(state: &str) {
    let mut b = Builder::new();
    let text = "BT /F1 10 Tf 100 700 Td (a much longer public text before SECRET) Tj ET";
    let fm = b.doc.add_object(form(&I, Some(fonts()), text));
    b.page(
        format!("{state} /Fm Do"),
        dictionary! { "XObject" => dictionary! { "Fm" => fm } },
    );
    by_pdfium(&b.bytes());
}

pub(super) fn arial(widths: Vec<Object>, last: i64) -> Dictionary {
    let f = dictionary! { "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "Arial",
    "Encoding" => "WinAnsiEncoding", "FirstChar" => 32, "LastChar" => last, "Widths" => widths };
    dictionary! { "Font" => dictionary! { "F1" => f } }
}

#[test]
fn widths_beyond_the_last_char() {
    // Small letters are not covered by /LastChar.
    let before = single(
        "BT /F1 10 Tf 100 700 Td (iiiiiiiiiiiiiiiiiiii SECRET) Tj ET",
        arial(vec![Object::from(900); 95], 96),
    );
    by_pdfium(&before);
}

#[test]
fn a_width_given_twice() {
    let mut b = Builder::new();
    let cmap = "/CIDInit /ProcSet findresource begin begincmap 1 begincodespacerange <0000> <FFFF> \
                endcodespacerange 1 beginbfrange <0020> <007F> <0020> endbfrange endcmap";
    let cmap = b.doc.add_object(stream(dictionary! {}, cmap));
    let inner = dictionary! { "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "Arial",
    "CIDSystemInfo" => dictionary! {
        "Registry" => literal("Adobe"), "Ordering" => literal("Identity"), "Supplement" => 0 },
    "DW" => 500, "W" => vec![46.into(), 46.into(), 1000.into(), 46.into(), 46.into(), 100.into()] };
    let font = dictionary! { "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Arial",
    "Encoding" => "Identity-H", "ToUnicode" => cmap,
    "DescendantFonts" => vec![Object::Dictionary(inner)] };
    let wide: String = "................SECRET"
        .bytes()
        .map(|c| format!("00{c:02X}"))
        .collect();
    b.page(
        format!("BT /F1 10 Tf 100 700 Td <{wide}> Tj ET"),
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    by_pdfium(&b.bytes());
}

#[test]
fn large_offsets_lose_precision() {
    for big in ["50000000", "1000000000"] {
        let text = format!(
            "1 0 0 1 {big} 0 cm 1 0 0 1 130.7 0 cm 1 0 0 1 -{big} 0 cm \
             BT /F1 10 Tf 10 700 Td (SECRET) Tj ET"
        );
        by_pdfium(&single(text, fonts()));
    }
}

#[test]
fn a_form_drawn_with_two_names() {
    let mut b = Builder::new();
    let text = "BT /F1 10 Tf 100 300 Td (harmless) Tj ET";
    let a = b.doc.add_object(form(&I, Some(fonts()), text));
    let text = "BT /F1 10 Tf 142 700 Td (SECRET) Tj ET";
    let s = b.doc.add_object(form(&I, Some(fonts()), text));
    b.page("/A /S Do", dictionary! {});
    b.page("", dictionary! {});
    inherit(
        &mut b,
        dictionary! { "XObject" => dictionary! { "A" => a, "S" => s } },
    );
    by_pdfium(&b.bytes());
}

/// What one program takes for the data of a picture is text for another one.
#[test]
fn text_hidden_in_an_inline_picture() {
    let hidden = " EI Q BT /F1 10 Tf 142 700 Td (SECRET) Tj ET q ";
    let data = format!("{hidden:<100}");
    for dict in [
        "/IM true /CS /RGB /W 80 /H 10",
        "/Width 1 /W 10 /Height 1 /H 10 /CS /G /BPC 8",
        "/W 10 /Width 1 /H 10 /Height 1 /CS /G /BPC 8",
        "/W 1 /W 10 /H 1 /H 10 /CS /G /BPC 8",
    ] {
        let text = format!("q 10 0 0 10 300 300 cm BI {dict} ID {data} EI Q");
        let before = single(text, fonts());
        if seen_box(&before, "SECRET", false).is_some() {
            by_pdfium(&before);
        }
    }
}

#[test]
fn codes_that_are_not_the_letters() {
    let names = ["S", "E", "C", "R", "T"];
    let mut d: Vec<Object> = vec![97.into()];
    d.extend(names.iter().map(|n| Object::from(*n)));
    let f = dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    "Encoding" => dictionary! { "BaseEncoding" => "WinAnsiEncoding", "Differences" => d } };
    let before = single(
        "BT /F1 10 Tf 100 700 Td (public abcdbe after) Tj ET",
        dictionary! { "Font" => dictionary! { "F1" => f } },
    );
    let Some(list) = super::redact_fuzz_tests::characters(&before) else {
        return;
    };
    let text: String = list.iter().map(|c| c.0).collect();
    let at = text.find("SECRET").unwrap();
    let boxes = &list[at..at + 6];
    let area = rect(boxes[0].1.x0, 699.0, boxes[5].1.x1, 707.0);
    let done = apply(&before, None, &on_first(area), &Rasters::new()).unwrap();
    let after = text_of(&done.bytes, None, 0).unwrap();
    assert!(!after.contains("SEC") && !reveals(&done.bytes, b"abcdbe"));
}

#[test]
fn a_page_that_shares_its_content_with_another() {
    // The other page goes on showing it: only the areas go, not the same text elsewhere.
    let mut b = Builder::new();
    let first = b.page(format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET"), fonts());
    let second = b.page("", fonts());
    let c = b.doc.get_page_contents(first)[0];
    b.set(second, "Contents", c);
    let done = go(&b.bytes(), &on_first(word()));
    assert!(reveals(&done, b"SECRET"));
    assert!(!content(&done, 0).contains("SECRET") && content(&done, 1).contains("SECRET"));
}

/// PDFium counts such a page and `lopdf` does not: the area would be taken for the next page.
#[test]
fn a_page_whose_type_is_written_wrong() {
    let mut b = Builder::new();
    let cover = b.page("BT /F1 10 Tf 100 700 Td (cover) Tj ET", fonts());
    b.page(format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET"), fonts());
    b.set(cover, "Type", "page");
    let areas = Areas::from([(1, vec![word()])]);
    let error = apply(&b.bytes(), None, &areas, &Rasters::new()).unwrap_err();
    assert_eq!(error, EditError::Damaged);
}

/// A hybrid file: the table says that an object is free, and the stream for newer programs says
/// where it is.
#[test]
fn an_object_only_newer_programs_see() {
    let mut out = b"%PDF-1.5\n".to_vec();
    let mut places = [0; 8];
    let content = format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET");
    for (id, object) in [
        "<</Type/Catalog/Pages 2 0 R>>".into(),
        "<</Type/Pages/Count 1/Kids[3 0 R]>>".into(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 600 800]/Contents 4 0 R/Annots[6 0 R]\
         /Resources<</Font<</F1 5 0 R>>>>>>"
            .into(),
        format!("<</Length {}>>stream\n{content}\nendstream", content.len()),
        "<</Type/Font/Subtype/Type1/BaseFont/Courier>>".into(),
        "<</Type/Annot/Subtype/Text/Rect[150 698 160 707]/Contents(SECRET)>>".to_owned(),
    ]
    .iter()
    .enumerate()
    {
        places[id + 1] = out.len();
        out.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", id + 1).as_bytes());
    }
    let hidden = out.len();
    let mut entry = vec![1];
    entry.extend_from_slice(&(places[6] as u32).to_be_bytes());
    entry.push(0);
    out.extend_from_slice(
        b"7 0 obj\n<</Type/XRef/Size 8/W[1 4 1]/Index[6 1]/Length 6/Root 1 0 R>>stream\n",
    );
    out.extend_from_slice(&entry);
    out.extend_from_slice(b"\nendstream\nendobj\n");
    let table = out.len();
    out.extend_from_slice(b"xref\n0 8\n0000000006 65535 f \n");
    for (id, place) in places.iter().enumerate().skip(1) {
        let place = if id == 7 { hidden } else { *place };
        let line = match id {
            6 => "0000000000 00001 f \n".to_owned(),
            _ => format!("{place:010} 00000 n \n"),
        };
        out.extend_from_slice(line.as_bytes());
    }
    let end =
        format!("trailer\n<</Size 8/Root 1 0 R/XRefStm {hidden}>>\nstartxref\n{table}\n%%EOF\n");
    out.extend_from_slice(end.as_bytes());
    assert!(reveals(&out, b"SECRET"));
    safe(&out, &on_first(word())).unwrap();
}
