//! The data of stamps, pictures and files in XFDF (#135), without PDFium: the form as a tree, its
//! XML text, the encodings, files of other programs and hostile ones.

use lopdf::{ObjectId, dictionary};

use super::*;
use crate::pdf::xfdf;

fn text_of(s: &str) -> impl Iterator<Item = &str> {
    std::iter::once(s)
}

fn stream(doc: &mut Document, dict: Dictionary, data: &[u8]) -> ObjectId {
    doc.add_object(Stream::new(dict, data.to_vec()))
}

fn has(dict: &Dict, key: &str) -> bool {
    dict.contains_key(key.as_bytes())
}

fn sub<'a>(dict: &'a Dict, key: &str) -> &'a Dict {
    match dict.get(key.as_bytes()) {
        Some(Node::Dict(d)) => d,
        other => panic!("{key}: {other:?}"),
    }
}

/// A form that draws a picture and text, and has everything it must not keep.
fn form_with_junk() -> (Document, ObjectId) {
    let mut doc = Document::new();
    let meta = stream(&mut doc, dictionary! { "Type" => "Metadata" }, b"<xmp/>");
    let layer =
        doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("L") });
    let action =
        dictionary! { "S" => "JavaScript", "JS" => Object::string_literal("app.alert(1)") };
    let image = stream(
        &mut doc,
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 2, "Height" => 2,
            "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
            "Metadata" => meta, "OC" => layer,
            "F" => Object::string_literal("C:\\secret.bin"), "FFilter" => "FlateDecode",
        },
        &[200; 12],
    );
    let postscript = stream(
        &mut doc,
        dictionary! { "Type" => "XObject", "Subtype" => "PS" },
        b"%!PS",
    );
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let page = doc.add_object(dictionary! { "Type" => "Page" });
    let state = doc.add_object(dictionary! {
        "Type" => "ExtGState", "ca" => 0.5, "Neighbour" => page,
    });
    let form = stream(
        &mut doc,
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 100.into(), 50.into()],
            "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 0.into(), 0.into()],
            "Resources" => dictionary! {
                "XObject" => dictionary! { "Im" => image, "Im2" => image, "Ps" => postscript },
                "Font" => dictionary! { "F1" => font },
                "ExtGState" => dictionary! { "GS0" => state },
                "Properties" => dictionary! { "MC0" => layer },
            },
            "OC" => layer, "AA" => dictionary! { "E" => action.clone() }, "A" => action,
            "Metadata" => meta, "StructParent" => 3,
            "LastModified" => Object::string_literal("D:2026"),
            "F" => Object::string_literal("other.bin"),
        },
        b"q 1 0 0 1 0 0 cm /Im Do Q",
    );
    (doc, form)
}

#[test]
fn a_form_is_taken_with_what_it_draws_and_nothing_else() {
    let (doc, id) = form_with_junk();
    let form = StampForm::take(&doc, id).unwrap();
    let (dict, data) = form.parts();
    assert_eq!(&data[..], b"q 1 0 0 1 0 0 cm /Im Do Q");
    for gone in [
        "OC",
        "AA",
        "A",
        "Metadata",
        "StructParent",
        "LastModified",
        "F",
        "Length",
    ] {
        assert!(!has(dict, gone), "{gone}");
    }
    let resources = sub(dict, "Resources");
    assert!(!has(resources, "Properties"));
    let objects = sub(resources, "XObject");
    // The picture is kept (twice, by name), the PostScript is not.
    assert!(has(objects, "Im") && has(objects, "Im2") && !has(objects, "Ps"));
    let Some(Node::Stream(image, _)) = objects.get(&b"Im"[..]) else {
        panic!("no picture");
    };
    for gone in ["Metadata", "OC", "F", "FFilter"] {
        assert!(!has(image, gone), "{gone}");
    }
    assert!(has(image, "Width") && has(image, "ColorSpace"));
    // A reference to a page ends as nothing.
    let state = sub(sub(resources, "ExtGState"), "GS0");
    assert!(has(state, "ca") && !has(state, "Neighbour"));
    assert!(has(sub(resources, "Font"), "F1"));
}

#[test]
fn a_form_goes_through_xml_and_into_a_document_unchanged() {
    let (doc, id) = form_with_junk();
    let form = StampForm::take(&doc, id).unwrap();
    let xml = form_xml(&form);
    assert!(
        xml.starts_with("<DICT KEY=\"AP\"><STREAM KEY=\"N\">"),
        "{xml}"
    );
    assert_eq!(read_form(xml.as_bytes()).as_ref(), Some(&form));
    // Into a document and back: a stream used twice is written once.
    let mut other = Document::new();
    let id = form.add_to(&mut other);
    let streams = other
        .objects
        .values()
        .filter(|o| matches!(o, Object::Stream(_)))
        .count();
    assert_eq!(streams, 2, "the form and its picture");
    assert_eq!(StampForm::take(&other, id).as_ref(), Some(&form));
    // The values of an appearance are what the file had.
    let Ok(Object::Stream(root)) = other.get_object(id) else {
        panic!("no form");
    };
    assert_eq!(
        root.dict.get(b"Length").and_then(Object::as_i64).ok(),
        Some(25)
    );
}

#[test]
fn what_leads_back_into_the_form_or_out_to_the_document_is_dropped() {
    let (mut doc, id) = form_with_junk();
    // The form draws itself, and a font points at the catalog.
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog" });
    let font = doc.add_object(dictionary! { "Type" => "Font", "Root" => catalog });
    if let Ok(Object::Stream(form)) = doc.get_object_mut(id) {
        let resources = form
            .dict
            .get_mut(b"Resources")
            .and_then(Object::as_dict_mut)
            .unwrap();
        resources
            .get_mut(b"XObject")
            .and_then(Object::as_dict_mut)
            .unwrap()
            .set("Self", Object::Reference(id));
        resources
            .get_mut(b"Font")
            .and_then(Object::as_dict_mut)
            .unwrap()
            .set("F2", Object::Reference(font));
    }
    let form = StampForm::take(&doc, id).unwrap();
    let resources = sub(form.parts().0, "Resources");
    assert!(!has(sub(resources, "XObject"), "Self"));
    assert!(!has(sub(sub(resources, "Font"), "F2"), "Root"));
}

#[test]
fn a_form_that_is_too_deep_too_large_or_has_no_box_is_refused() {
    let nest = |depth: usize| {
        let (mut doc, id) = form_with_junk();
        let mut inner = Object::Dictionary(Dictionary::new());
        for _ in 0..depth {
            inner = Object::Dictionary(dictionary! { "Deeper" => inner });
        }
        let font = doc.add_object(dictionary! { "Type" => "Font", "Extra" => inner });
        if let Ok(Object::Stream(form)) = doc.get_object_mut(id) {
            let resources = form
                .dict
                .get_mut(b"Resources")
                .and_then(Object::as_dict_mut)
                .unwrap();
            resources.set("Font", dictionary! { "F9" => font });
        }
        let taken = StampForm::take(&doc, id);
        // Dropping a document that is 10 000 levels deep would overflow the stack of the test; the
        // taking of it must not.
        std::mem::forget(doc);
        taken
    };
    assert!(nest(6).is_some());
    assert!(nest(stamp_form::MAX_DEPTH + 2).is_none());
    assert!(nest(10_000).is_none());

    let (mut doc, id) = form_with_junk();
    let many: Vec<Object> = (0..stamp_form::MAX_NODES as i64 + 5)
        .map(Object::Integer)
        .collect();
    let font = doc.add_object(dictionary! { "Type" => "Font", "Widths" => many });
    if let Ok(Object::Stream(form)) = doc.get_object_mut(id) {
        let resources = form
            .dict
            .get_mut(b"Resources")
            .and_then(Object::as_dict_mut);
        resources.unwrap().set("Font", dictionary! { "F9" => font });
    }
    assert!(StampForm::take(&doc, id).is_none(), "too many objects");

    let (mut doc, id) = form_with_junk();
    let big = stream(
        &mut doc,
        dictionary! { "Subtype" => "Image", "Width" => 1, "Height" => 1 },
        &vec![0; stamp_form::MAX_BYTES + 1],
    );
    if let Ok(Object::Stream(form)) = doc.get_object_mut(id) {
        let resources = form
            .dict
            .get_mut(b"Resources")
            .and_then(Object::as_dict_mut);
        resources
            .unwrap()
            .set("XObject", dictionary! { "Big" => big });
    }
    assert!(StampForm::take(&doc, id).is_none(), "too many bytes");

    for (name, dict) in [
        ("no box", dictionary! { "Subtype" => "Form" }),
        (
            "empty box",
            dictionary! { "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 0.into(), 9.into()] },
        ),
        (
            "an image",
            dictionary! { "Subtype" => "Image", "BBox" => vec![0.into(), 0.into(), 9.into(), 9.into()] },
        ),
    ] {
        let mut doc = Document::new();
        let id = stream(&mut doc, dict, b"");
        assert!(StampForm::take(&doc, id).is_none(), "{name}");
    }
    // Not a stream at all.
    let mut doc = Document::new();
    let id = doc.add_object(dictionary! { "Subtype" => "Form" });
    assert!(StampForm::take(&doc, id).is_none());
}

#[test]
fn an_appearance_of_other_programs_is_read() {
    // Mixed case, a box of fixed numbers, text that is already decoded, an action to be dropped.
    let xml = r#"<DICT KEY="AP"><Stream KEY="N">
        <name KEY="Subtype" VAL="Form"/><NAME KEY="FormType" VAL="Form"/>
        <ARRAY KEY="BBox"><FIXED VAL="0.0"/><FIXED VAL="0"/><INT VAL="40"/><FIXED VAL="20.5"/></ARRAY>
        <DICT KEY="Resources"><DICT KEY="ProcSet"/></DICT>
        <DICT KEY="A"><NAME KEY="S" VAL="JavaScript"/><STRING KEY="JS" VAL="app.alert(1)"/></DICT>
        <NAME KEY="Filter" VAL="FlateDecode"/>
        <Data Mode="Filtered" Encoding="Hex">30 20 30 20 31 20 72 67 0a 30 20 30 20 34 30 20 32 30 20 72 65 20 66</Data>
        </Stream></DICT>"#;
    let form = read_form(xml.as_bytes()).unwrap();
    let (dict, data) = form.parts();
    assert_eq!(&data[..], b"0 0 1 rg\n0 0 40 20 re f");
    // Decoded, so the filter is gone; the action is gone too.
    assert!(!has(dict, "Filter") && !has(dict, "A"));
    let encoded = crate::textflow_write_pictures::base64(xml.as_bytes());
    let file = format!(
        r#"<xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
        <stamp page="0" rect="10,10,60,40" name="s"><appearance>{encoded}</appearance></stamp>
        </annots></xfdf>"#
    );
    let read = xfdf::read(file.as_bytes()).unwrap();
    assert_eq!(read.items.len(), 1);
    assert!(matches!(read.items[0].data, Some(ItemData::Form(_))));
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    let pixels: Vec<u8> = (0..width * height)
        .flat_map(|i| [i as u8, 0, 200, 128])
        .collect();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();
    out
}

#[test]
fn a_picture_comes_as_a_data_url_or_plain_base64() {
    let encoded = crate::textflow_write_pictures::base64(&png(4, 2));
    for body in [
        format!("data:image/png;base64,{encoded}"),
        encoded.clone(),
        format!(
            "  data:image/png;BASE64,{}\n  {}\n",
            &encoded[..20],
            &encoded[20..]
        ),
    ] {
        let file = format!(
            r#"<xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
            <stamp page="0" rect="10,10,60,40"><imagedata>{body}</imagedata></stamp>
            </annots></xfdf>"#
        );
        let read = xfdf::read(file.as_bytes()).unwrap();
        let Some(ItemData::Image(image)) = &read.items[0].data else {
            panic!("{body}");
        };
        assert_eq!((image.width, image.height), (4, 2));
    }
    // Not a picture, a data URL that is not base64, damaged text.
    for body in [
        "data:image/png,abcd",
        "not base64!",
        "AAAA",
        "data:text/plain;base64,AAAA",
    ] {
        let file = format!(
            r#"<xfdf><annots><stamp page="0" rect="1,1,9,9"><imagedata>{body}</imagedata></stamp></annots></xfdf>"#
        );
        let read = xfdf::read(file.as_bytes()).unwrap();
        assert!(read.items[0].data.is_none(), "{body}");
    }
}

fn attachment(name: &str, bytes: Vec<u8>) -> Item {
    let mut dict = Dictionary::new();
    dict.set("Subtype", "FileAttachment");
    dict.set("Rect", vec![10.into(), 10.into(), 30.into(), 30.into()]);
    Item {
        page: 0,
        dict,
        name: "a".into(),
        reply_to: None,
        data: Some(ItemData::File {
            name: name.into(),
            bytes: Arc::new(bytes),
        }),
    }
}

#[test]
fn a_file_goes_through_xfdf_byte_for_byte() {
    let noise = noise(70_000);
    for bytes in [noise, vec![7; 50_000], Vec::new(), b"x".to_vec()] {
        let item = attachment("Zmluva č. 1.pdf", bytes);
        let (text, left_out) = xfdf::write_counted(std::slice::from_ref(&item));
        assert_eq!(left_out, 0);
        assert!(text.contains("mimetype=\"application/pdf\""), "{text:.300}");
        let read = xfdf::read(text.as_bytes()).unwrap();
        assert_eq!(read.items.len(), 1);
        assert_eq!(read.items[0].data, item.data);
    }
}

fn file_item(data: &str, attributes: &str) -> Option<ItemData> {
    let file = format!(
        r#"<xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
        <fileattachment page="0" rect="1,1,20,20" {attributes}>{data}</fileattachment>
        </annots></xfdf>"#
    );
    xfdf::read(file.as_bytes()).unwrap().items.remove(0).data
}

fn file_bytes(data: Option<ItemData>) -> Option<(String, Vec<u8>)> {
    match data? {
        ItemData::File { name, bytes } => Some((name, bytes.to_vec())),
        other => panic!("{other:?}"),
    }
}

#[test]
fn files_of_other_programs_are_read() {
    let zipped = deflate(b"hello hello hello hello").unwrap();
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02X}")).collect::<String>();
    let cases = [
        // Acrobat: stored bytes with their filter.
        (
            format!(
                r#"<data MODE="raw" encoding="hex" length="{}" filter="FlateDecode">{}</data>"#,
                zipped.len(),
                hex(&zipped)
            ),
            "hello hello hello hello",
        ),
        // Not compressed, no filter.
        (
            format!(
                r#"<data MODE="raw" encoding="hex">{}</data>"#,
                hex(b"plain")
            ),
            "plain",
        ),
        // Already decoded, though the filter is named.
        (
            format!(
                r#"<DATA mode="filtered" encoding="hex" filter="FlateDecode">{}</DATA>"#,
                hex(b"decoded")
            ),
            "decoded",
        ),
        (
            r#"<data encoding="ascii">text file</data>"#.into(),
            "text file",
        ),
        (r#"<data encoding="base64">aGk=</data>"#.into(), "hi"),
        // White space inside the hex.
        (
            format!("<data>{} \n {}</data>", hex(b"ab"), hex(b"cd")),
            "abcd",
        ),
    ];
    for (data, expected) in cases {
        let got = file_bytes(file_item(
            &data,
            r#"file="a.txt" mimetype="text/plain" size="1""#,
        ));
        assert_eq!(
            got,
            Some(("a.txt".into(), expected.as_bytes().to_vec())),
            "{data}"
        );
    }
}

#[test]
fn a_hostile_file_has_no_data_or_a_harmless_name() {
    let one =
        |data: &str, name: &str| file_bytes(file_item(data, &format!(r#"file="{name}" size="5""#)));
    // A name with a path or a stream is made a plain name; the size it declares is not trusted.
    let (name, bytes) = one(
        r#"<data encoding="ascii">abc</data>"#,
        "..\\..\\Startup\\x.bat:s",
    )
    .unwrap();
    assert_eq!((name.as_str(), &bytes[..]), ("x.bats", &b"abc"[..]));
    // A filter we do not undo, odd hex, characters that are no hex, a missing element.
    let lzw = r#"<data MODE="raw" filter="LZWDecode">00</data>"#;
    assert_eq!(one(lzw, "a"), None);
    for text in [
        "<data>abc</data>",
        "<data>zz</data>",
        "<data encoding=\"utf-9\">aa</data>",
        "",
    ] {
        assert_eq!(one(text, "a"), None, "{text}");
    }
    // A bomb: a small stored size that inflates past what is allowed.
    let bomb = deflate(&vec![0; 4_000_000]).unwrap();
    assert!(bomb.len() < 10_000);
    assert_eq!(inflate(&bomb, 1_000_000), None);
    assert_eq!(inflate(&bomb, 4_000_000).map(|v| v.len()), Some(4_000_000));
    // The budget of a file: what is over it is not decoded.
    let file = format!(r#"<data encoding="hex">{}</data>"#, "ab".repeat(100));
    let xml = format!("<fileattachment file=\"a\">{file}</fileattachment>");
    let tree = roxmltree::Document::parse(&xml).unwrap();
    let mut dict = Dictionary::new();
    let mut budget = 50;
    assert!(
        read(
            tree.root_element(),
            "fileattachment",
            &mut dict,
            &mut budget
        )
        .is_none()
    );
    let mut budget = 100;
    assert!(
        read(
            tree.root_element(),
            "fileattachment",
            &mut dict,
            &mut budget
        )
        .is_some()
    );
    assert_eq!(budget, 0);
}

#[test]
fn endless_nesting_does_no_harm() {
    // In the file itself.
    let deep = format!(
        "<xfdf><annots>{}{}</annots></xfdf>",
        "<a>".repeat(200_000),
        "</a>".repeat(200_000)
    );
    let _ = xfdf::read(deep.as_bytes());
    // In the description of an appearance.
    let nest = |n: usize| {
        format!(
            "<DICT KEY=\"AP\"><STREAM KEY=\"N\"><NAME KEY=\"Subtype\" VAL=\"Form\"/>\
             <ARRAY KEY=\"BBox\"><INT VAL=\"0\"/><INT VAL=\"0\"/><INT VAL=\"9\"/><INT VAL=\"9\"/></ARRAY>\
             <DICT KEY=\"Resources\"><DICT KEY=\"Font\">{}{}</DICT></DICT></STREAM></DICT>",
            "<DICT KEY=\"x\">".repeat(n),
            "</DICT>".repeat(n)
        )
    };
    assert!(read_form(nest(3).as_bytes()).is_some());
    assert!(read_form(nest(stamp_form::MAX_DEPTH + 4).as_bytes()).is_none());
    assert!(read_form(nest(100_000).as_bytes()).is_none());
    assert!(read_form(b"<DICT").is_none());
    assert!(read_form(b"<!DOCTYPE a [<!ENTITY b 'c'>]><DICT KEY=\"AP\"/>").is_none());
}

#[test]
fn what_does_not_fit_into_the_budget_is_written_without_data_and_counted() {
    let big = attachment("big.bin", noise(5000));
    let small = attachment("small.txt", b"hi".to_vec());
    let mut budget = Budget {
        left: 3000,
        left_out: 0,
    };
    let (attributes, text) = write(&big, &mut budget);
    assert!(attributes.is_empty() && text.is_empty());
    assert_eq!(budget.left_out, 1);
    let (attributes, text) = write(&small, &mut budget);
    assert!(!attributes.is_empty() && text.contains("<data "));
    assert_eq!(budget.left_out, 1);
    assert!(budget.left < 3000);
}

#[test]
fn the_decoders_are_strict() {
    assert_eq!(
        hex_decode(text_of("0a 0B\n ff"), 10),
        Some(vec![10, 11, 255])
    );
    assert_eq!(hex_decode(text_of("0a0"), 10), None);
    assert_eq!(hex_decode(text_of("0g"), 10), None);
    assert_eq!(hex_decode(text_of("0a0b0c"), 2), None);
    assert_eq!(
        base64_decode(text_of("aGVsbG8="), 10),
        Some(b"hello".to_vec())
    );
    assert_eq!(
        base64_decode(text_of("aGVs bG8"), 10),
        Some(b"hello".to_vec())
    );
    assert_eq!(base64_decode(text_of("aGVsbG8=="), 10), None);
    assert_eq!(base64_decode(text_of("aGVs*G8="), 10), None);
    assert_eq!(base64_decode(text_of("a"), 10), None);
    assert_eq!(base64_decode(text_of("=aGVs"), 10), None);
    assert_eq!(base64_decode(text_of("aGVsbG8="), 3), None);
    let data: Vec<u8> = (0..=255).collect();
    let encoded = crate::textflow_write_pictures::base64(&data);
    assert_eq!(base64_decode(text_of(&encoded), 1000), Some(data));
}

/// Bytes that do not compress.
fn noise(len: usize) -> Vec<u8> {
    let mut state = 12345u32;
    (0..len)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (state >> 24) as u8
        })
        .collect()
}

/// `/A` and `/F` are refused as entries, but they are also good names of fonts and glyphs.
#[test]
fn names_of_fonts_and_glyphs_are_not_taken_for_refused_entries() {
    let mut doc = Document::new();
    let glyph = |doc: &mut Document| {
        doc.add_object(Stream::new(
            Dictionary::new(),
            b"0 0 0 0 9 9 d1 0 0 9 9 re f".to_vec(),
        ))
    };
    let (a, f) = (glyph(&mut doc), glyph(&mut doc));
    let font = doc.add_object(lopdf::dictionary! {
        "Type" => "Font", "Subtype" => "Type3", "A" => "dropped",
        "CharProcs" => lopdf::dictionary! { "A" => a, "F" => f },
    });
    let form = doc.add_object(Stream::new(
        lopdf::dictionary! {
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
            "Resources" => lopdf::dictionary! {
                "Font" => lopdf::dictionary! { "F" => font },
                "ExtGState" => lopdf::dictionary! { "A" => lopdf::dictionary! { "ca" => 1 } },
            },
        },
        b"BT /F 9 Tf (AF) Tj ET".to_vec(),
    ));
    let taken = StampForm::take(&doc, form).unwrap();
    // The same through XML.
    for form in [read_form(form_xml(&taken).as_bytes()).unwrap(), taken] {
        let dict = |node: &Node| match node {
            Node::Dict(dict) => dict.clone(),
            other => panic!("{other:?}"),
        };
        let resources = dict(&form.parts().0[&b"Resources"[..]]);
        assert!(dict(&resources[&b"ExtGState"[..]]).contains_key(&b"A"[..]));
        let font = dict(&dict(&resources[&b"Font"[..]])[&b"F"[..]]);
        assert!(!font.contains_key(&b"A"[..]));
        assert_eq!(dict(&font[&b"CharProcs"[..]]).len(), 2);
    }
}
