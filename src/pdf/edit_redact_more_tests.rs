//! Redaction (#108), continued: pictures, paths, annotations and fields.

use lopdf::{Document, Object, Stream, dictionary};

use super::redact::{Areas, RasterReason};
use super::redact_tests::{
    Builder, LINE, fonts, literal, numbers, on_first, reasons, rect, redacted, reveals, single,
    stream, word,
};
use super::*;

/// A picture of 100 x 100 pixels with noise that no filter makes shorter, all values over 32.
pub(super) fn noise(channels: usize) -> Vec<u8> {
    let mut state = 7u32;
    (0..100 * 100 * channels)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            32 + (state >> 16) as u8 % 224
        })
        .collect()
}

pub(super) fn flate(data: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

pub(super) fn picture(space: impl Into<Object>, bits: i64, filter: &str, data: Vec<u8>) -> Stream {
    let dict = dictionary! {
        "Type" => "XObject", "Subtype" => "Image", "Width" => 100, "Height" => 100,
        "ColorSpace" => space.into(), "BitsPerComponent" => bits, "Filter" => filter,
        "Metadata" => literal("SECRET-METADATA"),
    };
    stream(dict, data)
}

/// Draws the picture `Im` at (100, 600), two points for a pixel.
pub(super) const DRAW: &str = "q 200 0 0 200 100 600 cm /Im Do Q";

/// The columns 20 to 49 of the rows 30 to 59 (the first row is the top one).
fn part() -> UserRect {
    rect(140.0, 680.0, 200.0, 740.0)
}

pub(super) fn with_picture(stream: Stream, draw: &str) -> Vec<u8> {
    let mut builder = Builder::new();
    let id = builder.doc.add_object(stream);
    builder.page(
        draw,
        dictionary! { "XObject" => dictionary! { "Im" => id } },
    );
    builder.bytes()
}

/// The pictures of a file.
pub(super) fn pictures(bytes: &[u8]) -> Vec<Stream> {
    let doc = Document::load_mem(bytes).unwrap();
    doc.objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image"))
        .cloned()
        .collect()
}

/// Whether the pixel is one of those that are overwritten (one more on each side).
fn painted(at: usize, channels: usize) -> bool {
    let (row, column) = (at / channels / 100, at / channels % 100);
    (29..=60).contains(&row) && (19..=50).contains(&column)
}

#[test]
fn the_samples_of_a_picture_and_of_its_mask_are_overwritten() {
    let mut builder = Builder::new();
    let (colours, opacity) = (noise(3), noise(1));
    let mask = picture("DeviceGray", 8, "FlateDecode", flate(&opacity));
    let mask = builder.doc.add_object(mask);
    let other = builder
        .doc
        .add_object(picture("DeviceGray", 8, "FlateDecode", flate(&opacity)));
    let mut image = picture("DeviceRGB", 8, "FlateDecode", flate(&colours));
    image.dict.set("SMask", mask);
    let alternate = dictionary! { "Image" => other, "DefaultForPrinting" => true };
    image
        .dict
        .set("Alternates", vec![Object::Dictionary(alternate)]);
    let image = builder.doc.add_object(image);
    let resources = dictionary! { "XObject" => dictionary! { "Im" => image } };
    builder.page(DRAW, resources.clone());
    // Another page names the picture and does not draw it.
    builder.page("0 0 1 1 re f", resources);
    let before = builder.bytes();
    let done = redacted(&before, &on_first(part()));
    assert_eq!(done.removed.pictures, 1);
    assert!(!reveals(&done.bytes, b"SECRET"));
    let list = pictures(&done.bytes);
    assert_eq!(
        list.len(),
        2,
        "the old picture, its mask and the alternate are gone"
    );
    for new in list {
        let data = new.get_plain_content().unwrap();
        let old = if data.len() == colours.len() {
            &colours
        } else {
            &opacity
        };
        assert_eq!(data.len(), old.len());
        let channels = old.len() / 10_000;
        for (at, (a, b)) in old.iter().zip(&data).enumerate() {
            let expected = if painted(at, channels) { 0 } else { *a };
            assert_eq!(*b, expected, "{at}");
        }
    }
}

#[test]
fn a_jpeg_stays_a_jpeg_and_loses_the_area() {
    let mut data = Vec::new();
    // Stripes, so that something is lost: white, with black text-like lines.
    let pixels: Vec<u8> = (0..30_000)
        .map(|i| if i / 300 % 4 == 0 { 0 } else { 255 })
        .collect();
    jpeg_encoder::Encoder::new(&mut data, 95)
        .encode(&pixels, 100, 100, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    let before = with_picture(picture("DeviceRGB", 8, "DCTDecode", data.clone()), DRAW);
    let done = redacted(&before, &on_first(part()));
    let list = pictures(&done.bytes);
    assert_eq!(list.len(), 1);
    assert_eq!(
        list[0].dict.get(b"Filter").unwrap(),
        &Object::from("DCTDecode")
    );
    use zune_jpeg::zune_core::bytestream::ZCursor;
    let mut decoder = zune_jpeg::JpegDecoder::new(ZCursor::new(&list[0].content));
    let after = decoder.decode().unwrap();
    for (at, (a, b)) in pixels.iter().zip(&after).enumerate() {
        let (row, column) = (at / 300, at / 3 % 100);
        if painted(at, 3) {
            assert!(*b < 40, "{row} {column}: {b}");
        } else if !(24..=66).contains(&row) || !(14..=56).contains(&column) {
            assert!(a.abs_diff(*b) < 30, "{row} {column}: {a} {b}");
        }
    }
    // The size it claims is not its own, or its colours are read in an unusual way.
    let mut wrong = picture("DeviceRGB", 8, "DCTDecode", data.clone());
    wrong.dict.set("Width", 90);
    let mut odd = picture("DeviceRGB", 8, "DCTDecode", data);
    odd.dict
        .set("DecodeParms", dictionary! { "ColorTransform" => 0 });
    for image in [wrong, odd] {
        let file = with_picture(image, DRAW);
        assert_eq!(reasons(&file, &on_first(part())), [RasterReason::Picture]);
    }
}

#[test]
fn palettes_masks_and_few_bits() {
    let palette: Vec<u8> = (0..16u8).rev().flat_map(|i| [i * 16; 3]).collect();
    let palette = Object::String(palette, lopdf::StringFormat::Hexadecimal);
    let indexed = vec!["Indexed".into(), "DeviceRGB".into(), 15.into(), palette];
    let data = vec![0x21; 50 * 100];
    let before = with_picture(picture(indexed, 4, "FlateDecode", flate(&data)), DRAW);
    let done = redacted(&before, &on_first(part()));
    let after = pictures(&done.bytes)[0].get_plain_content().unwrap();
    // The darkest colour is the last one.
    assert_eq!(after[40 * 50 + 15], 0xFF);
    assert_eq!(after[10 * 50 + 15], 0x21);

    // A stencil: what is not painted is 1.
    let mut stencil = picture(Object::Null, 1, "LZWDecode", Vec::new());
    stencil.dict.remove(b"ColorSpace");
    stencil.dict.remove(b"Filter");
    stencil.dict.set("ImageMask", true);
    stencil.set_content(vec![0; 13 * 100]);
    let done = redacted(&with_picture(stencil, DRAW), &on_first(part()));
    let after = pictures(&done.bytes)[0].get_plain_content().unwrap();
    assert_eq!((after[40 * 13 + 4], after[10 * 13 + 4]), (0xFF, 0));
}

#[test]
fn a_picture_wholly_inside_goes_and_one_used_elsewhere_stays_there() {
    let mut builder = Builder::new();
    let data = noise(1);
    let image = picture("DeviceGray", 8, "FlateDecode", flate(&data));
    let image = builder.doc.add_object(image);
    let resources = dictionary! { "XObject" => dictionary! { "Im" => image } };
    builder.page(DRAW, resources.clone());
    builder.page(DRAW, resources);
    let before = builder.bytes();
    let all = rect(99.0, 599.0, 301.0, 801.0);
    let done = redacted(&before, &on_first(all));
    assert_eq!(pictures(&done.bytes)[0].get_plain_content().unwrap(), data);
    let first = super::clean::clean(&done.bytes, None, Some(&[0])).unwrap();
    assert!(pictures(&first.bytes).is_empty());
    let done = redacted(&before, &Areas::from([(0, vec![all]), (1, vec![all])]));
    assert!(pictures(&done.bytes).is_empty());
    // A part of it on the first page: a copy for that page.
    let done = redacted(&before, &on_first(part()));
    assert_eq!(pictures(&done.bytes).len(), 2);
}

#[test]
fn pictures_that_are_not_decoded_need_a_picture_of_the_page() {
    let data = vec![0; 100 * 100 * 8];
    let mut deep = picture("DeviceGray", 16, "FlateDecode", flate(&data));
    deep.dict.set("BitsPerComponent", 16);
    for image in [
        picture("DeviceGray", 1, "CCITTFaxDecode", vec![0; 99]),
        picture("DeviceGray", 1, "JBIG2Decode", vec![0; 99]),
        picture("DeviceRGB", 8, "JPXDecode", vec![0; 99]),
        picture("DeviceCMYK", 8, "FlateDecode", flate(&data)),
        // Too short.
        picture("DeviceGray", 8, "FlateDecode", flate(&data[..5000])),
        deep,
    ] {
        check(with_picture(image, DRAW));
    }
    // It is the mask that is not decoded.
    let mut builder = Builder::new();
    let mask = picture("DeviceGray", 1, "JBIG2Decode", vec![0; 99]);
    let mask = builder.doc.add_object(mask);
    let mut image = picture("DeviceGray", 8, "FlateDecode", flate(&data));
    image.dict.set("Mask", mask);
    let image = builder.doc.add_object(image);
    let resources = dictionary! { "XObject" => dictionary! { "Im" => image } };
    builder.page(DRAW, resources);
    check(builder.bytes());

    fn check(file: Vec<u8>) {
        assert_eq!(reasons(&file, &on_first(part())), [RasterReason::Picture]);
        // Beside the area, and wholly in it, its kind does not matter.
        assert_eq!(reasons(&file, &on_first(rect(10.0, 10.0, 20.0, 20.0))), []);
        assert_eq!(
            reasons(&file, &on_first(rect(0.0, 500.0, 600.0, 800.0))),
            []
        );
    }
}

#[test]
fn an_inline_picture_becomes_an_object() {
    // The data hold "EI" between blanks.
    let mut data = noise(1);
    data[5000..5004].copy_from_slice(b" EI ");
    data[4530..4536].copy_from_slice(b"SECRET");
    let mut content = b"q 200 0 0 200 100 600 cm BI /W 100 /H 100 /BPC 8 /CS /G ID ".to_vec();
    content.extend_from_slice(&data);
    content.extend_from_slice(b"\nEI Q BT /F1 10 Tf 10 10 Td (after) Tj ET");
    let before = single(content, fonts());
    assert!(reveals(&before, b"SECRET"));
    let done = redacted(&before, &on_first(part()));
    assert!(!reveals(&done.bytes, b"SECRET") && reveals(&done.bytes, b"after"));
    let after = pictures(&done.bytes)[0].get_plain_content().unwrap();
    assert!((0..10_000).all(|i| after[i] == if painted(i, 1) { 0 } else { data[i] }));
    // Beside the area it stays as it is.
    let done = redacted(&before, &on_first(rect(400.0, 100.0, 420.0, 120.0)));
    assert!(reveals(&done.bytes, b"SECRET") && pictures(&done.bytes).is_empty());
}

/// The content of the first page before the areas are drawn.
fn content(bytes: &[u8]) -> String {
    let doc = Document::load_mem(bytes).unwrap();
    let page = doc.get_pages()[&1];
    let text = String::from_utf8(doc.get_page_content(page)).unwrap();
    let end = text.rfind("Q\nq\n0 g\n").unwrap();
    text["q\n".len()..end].to_owned()
}

#[test]
fn lines_and_rectangles_are_cut() {
    let area = rect(100.0, 100.0, 200.0, 200.0);
    let cut = |text: &str| content(&redacted(&single(text, fonts()), &on_first(area)).bytes);
    // Through, into, inside and beside the area; the line width counts.
    for (before, after) in [
        (
            "0 w 50 150 m 250 150 l S",
            "0 w\n50 150 m\n100 150 l\n200 150 m\n250 150 l\nS\n",
        ),
        (
            "0 w 150 150 m 250 150 l S",
            "0 w\n200 150 m\n250 150 l\nS\n",
        ),
        (
            "4 w 150 150 m 250 150 l S",
            "4 w\n200 150 m\n250 150 l\nS\n",
        ),
        ("120 120 m 180 150 l 130 190 l S", ""),
        (
            "1 w 50 99.4 m 250 99.4 l S",
            "1 w\n50 99.4 m 250 99.4 l S\n",
        ),
        // The corner of a line stays a corner, also where a closed path starts.
        (
            "0 w 50 150 100 100 re S",
            "0 w\n150 200 m\n150 250 l\n50 250 l\n50 150 l\n100 150 l\nS\n",
        ),
        // Dashes go on as if the line was whole.
        (
            "0 w [3 2] 1 d 50 150 m 250 150 l S",
            "0 w\n[3 2] 1 d\n50 150 m\n100 150 l\nS\n[3 2] 151 d\n200 150 m\n250 150 l\nS\n[3 2] 1 d\n",
        ),
        // Filled: a background, a bar, a notch; another part of the path is not touched.
        ("0 0 600 800 re f", "0 0 600 800 re\nf\n"),
        (
            "50 140 200 20 re 300 300 9 9 re f",
            "50 140 m\n100 140 l\n100 160 l\n50 160 l\nh\n200 140 m\n250 140 l\n250 160 l\n200 160 l\nh\n300 300 m\n309 300 l\n309 309 l\n300 309 l\nh\nf\n",
        ),
        (
            "150 150 m 250 150 l 250 250 l 150 250 l h f*",
            "150 200 m\n200 200 l\n200 150 l\n250 150 l\n250 250 l\n150 250 l\nh\nf*\n",
        ),
        ("110 110 20 20 re f", ""),
        // A clip path without an edge in the area stays; another one is cut like a rectangle.
        ("10 10 400 400 re W n", "10 10 400 400 re\nW\nn\n"),
        (
            "150 150 100 100 re W n",
            "150 200 m\n200 200 l\n200 150 l\n250 150 l\n250 250 l\n150 250 l\nh\nW\nn\n",
        ),
    ] {
        assert_eq!(cut(before), normal(after), "{before}");
    }
}

/// The operators that stay are written one by one as they were.
fn normal(text: &str) -> String {
    text.replace(" m 250", " m\n250").replace(" l S", " l\nS")
}

#[test]
fn curves_and_slanted_shapes_at_an_area_need_a_picture() {
    let area = on_first(rect(100.0, 100.0, 200.0, 200.0));
    let mut resources = fonts();
    let mut pattern = stream(
        dictionary! { "PatternType" => 1, "PaintType" => 1, "TilingType" => 1, "XStep" => 5,
        "YStep" => 5, "BBox" => numbers(&[0.0, 0.0, 5.0, 5.0]), "Resources" => dictionary! {} },
        "0 0 1 1 re f",
    );
    pattern.dict.set("Type", "Pattern");
    let mut builder = Builder::new();
    let pattern = builder.doc.add_object(pattern);
    let group = dictionary! { "Subtype" => "Form", "BBox" => numbers(&[0.0, 0.0, 150.0, 150.0]) };
    let group = builder.doc.add_object(stream(group, "0 0 9 9 re f"));
    let mask = dictionary! { "S" => "Luminosity", "G" => group };
    resources.set("Pattern", dictionary! { "P" => pattern });
    resources.set(
        "ExtGState",
        dictionary! {
            "Mask" => dictionary! { "SMask" => mask }, "None" => dictionary! { "SMask" => "None" },
        },
    );
    let shading = dictionary! { "ShadingType" => 2 };
    resources.set("Shading", dictionary! { "S" => shading });
    let page = builder.page("", resources);
    let id = builder.doc.get_page_contents(page)[0];
    let doc = builder.finish();
    for (text, expected) in [
        (
            "50 50 m 60 160 170 180 250 150 c S",
            Some(RasterReason::Path),
        ),
        ("50 50 m 150 150 l 250 50 l f", Some(RasterReason::Path)),
        ("50 50 m 60 60 170 80 250 50 c S", None),
        ("110 110 m 120 150 150 150 190 190 c S", None),
        // Around the area without an edge in it.
        ("150 -200 m 600 150 l 150 500 l -300 150 l f", None),
        ("50 50 m 150 150 l 250 50 l W n", Some(RasterReason::Clip)),
        (
            "50 50 m 250 50 l 250 150 l 50 150 l h W n /S sh",
            Some(RasterReason::Shading),
        ),
        ("50 50 m 250 50 l 250 90 l 50 90 l h W n /S sh", None),
        ("/S sh", Some(RasterReason::Shading)),
        (
            "/Pattern cs /P scn 0 0 600 800 re f",
            Some(RasterReason::Pattern),
        ),
        (
            "/Pattern cs /P scn 0 0 60 80 re f 0 g 0 0 600 800 re f",
            None,
        ),
        ("/Mask gs", Some(RasterReason::SoftMask)),
        ("q 1 0 0 1 300 0 cm /Mask gs Q /None gs", None),
    ] {
        let mut doc = doc.clone();
        doc.objects.insert(id, stream(dictionary! {}, text).into());
        let file = super::tests::saved(doc);
        assert_eq!(
            reasons(&file, &area),
            expected.into_iter().collect::<Vec<_>>(),
            "{text}"
        );
        if expected.is_none() {
            redacted(&file, &area);
        }
    }
}

/// A page with every kind of annotation; the number is that of the page content.
fn with_annotations() -> Vec<u8> {
    let mut builder = Builder::new();
    let page = builder.page("BT /F1 10 Tf 100 100 Td (text) Tj ET", fonts());
    let second = builder.page("BT /F1 10 Tf 100 100 Td (text) Tj ET", fonts());
    let here = numbers(&[140.0, 690.0, 190.0, 710.0]);
    let away = numbers(&[10.0, 10.0, 50.0, 30.0]);
    let look = stream(
        dictionary! { "Subtype" => "Form", "BBox" => numbers(&[0.0, 0.0, 50.0, 20.0]),
        "Resources" => fonts() },
        "BT /F1 9 Tf (SECRET-LOOK) Tj ET",
    );
    let look = builder.doc.add_object(look);
    let ap = dictionary! { "N" => dictionary! { "On" => look } };
    let add = |builder: &mut Builder, kind: &str, rect: &Object, text: &str| {
        builder.doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => kind, "Rect" => rect.clone(),
            "Contents" => literal(text),
        })
    };
    let note = add(&mut builder, "Text", &here, "SECRET-NOTE");
    builder.set(note, "AP", ap);
    let popup = add(&mut builder, "Popup", &away, "SECRET-POPUP");
    builder.set(popup, "Parent", note);
    builder.set(note, "Popup", popup);
    let reply = add(&mut builder, "Text", &away, "SECRET-REPLY");
    builder.set(reply, "IRT", note);
    let again = add(&mut builder, "Text", &away, "SECRET-REPLY-TO-REPLY");
    builder.set(again, "IRT", reply);
    // Only its quadrilaterals are there.
    let mark = add(&mut builder, "Highlight", &away, "SECRET-MARK");
    let quad = [140.0, 705.0, 180.0, 705.0, 140.0, 695.0, 180.0, 695.0];
    builder.set(mark, "QuadPoints", numbers(&quad));
    let kept = add(&mut builder, "Text", &away, "KEPT-NOTE");
    let uri = dictionary! { "S" => "URI", "URI" => literal("http://SECRET-LINK") };
    let link =
        dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => here.clone(), "A" => uri };

    // A field with a widget here and one on the other page, in a group with another field.
    let group = builder.doc.new_object_id();
    let field = builder.doc.new_object_id();
    let widget = |builder: &mut Builder, rect: &Object| {
        let id = add(builder, "Widget", rect, "SECRET-WIDGET");
        builder.set(id, "Parent", field);
        id
    };
    let one = widget(&mut builder, &here);
    let two = widget(&mut builder, &away);
    let other = add(&mut builder, "Widget", &away, "KEPT-WIDGET");
    for (key, value) in [
        ("Parent", group.into()),
        ("T", literal("kept")),
        ("FT", "Tx".into()),
    ] {
        builder.set(other, key, value);
    }
    builder.doc.objects.insert(
        field,
        dictionary! {
            "T" => literal("SECRET-NAME"), "FT" => "Tx", "V" => literal("SECRET-VALUE"),
            "DV" => literal("SECRET-DEFAULT"), "Parent" => group,
            "Kids" => vec![one.into(), two.into()],
        }
        .into(),
    );
    builder.doc.objects.insert(
        group,
        dictionary! { "T" => literal("group"), "Kids" => vec![field.into(), other.into()] }.into(),
    );
    // A field alone in its group, and one that is its own widget.
    let lonely = builder.doc.new_object_id();
    let child = add(&mut builder, "Widget", &here, "SECRET-CHILD");
    builder.set(child, "Parent", lonely);
    builder.set(child, "T", literal("SECRET-CHILD-NAME"));
    builder.doc.objects.insert(
        lonely,
        dictionary! { "T" => literal("SECRET-GROUP"), "Kids" => vec![Object::Reference(child)] }
            .into(),
    );
    let xfa = builder
        .doc
        .add_object(stream(dictionary! {}, "<v>SECRET-XFA</v>"));
    let form = dictionary! {
        "Fields" => vec![group.into(), lonely.into()], "CO" => vec![field.into(), other.into()],
        "XFA" => xfa, "DR" => fonts(),
    };
    builder.set(builder.catalog, "AcroForm", form);
    // The structure names the link and the widget.
    let tree = builder.doc.new_object_id();
    let object = dictionary! { "Type" => "OBJR", "Obj" => note, "Pg" => page };
    let element = builder.doc.add_object(dictionary! {
        "Type" => "StructElem", "S" => "Annot", "P" => tree, "Alt" => literal("SECRET-ALT"),
        "K" => vec![Object::Dictionary(object), 5.into()],
    });
    let root = dictionary! { "Type" => "StructTreeRoot", "K" => element };
    builder.doc.objects.insert(tree, root.into());
    builder.set(builder.catalog, "StructTreeRoot", tree);

    let list: Vec<Object> = [note, popup, reply, again, mark, kept, one, child]
        .map(Object::Reference)
        .into_iter()
        .chain([Object::Dictionary(link)])
        .collect();
    let list = builder.doc.add_object(list);
    builder.set(page, "Annots", list);
    let others = vec![Object::Reference(two), other.into()];
    builder.set(second, "Annots", others);
    builder.bytes()
}

#[test]
fn annotations_go_with_all_that_belongs_to_them() {
    let before = with_annotations();
    let done = redacted(&before, &on_first(word()));
    assert!(!reveals(&done.bytes, b"SECRET"));
    for rest in ["KEPT-NOTE", "KEPT-WIDGET", "group"] {
        assert!(reveals(&done.bytes, rest.as_bytes()), "{rest}");
    }
    let removed = done.removed;
    assert_eq!((removed.comments, removed.links, removed.fields), (4, 1, 2));
    let doc = Document::load_mem(&done.bytes).unwrap();
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let count = |page| doc.get_page_annotations(page).map_or(0, |list| list.len());
    assert_eq!((count(pages[0]), count(pages[1])), (1, 1));
    let form = doc.catalog().unwrap().get(b"AcroForm").unwrap();
    let form = doc.dereference(form).unwrap().1.as_dict().unwrap();
    for (key, length) in [(&b"Fields"[..], 1), (b"CO", 1)] {
        assert_eq!(form.get(key).unwrap().as_array().unwrap().len(), length);
    }
    assert!(!form.has(b"XFA"));
    // Beside them nothing goes but the XFA form, which may repeat the text of a page.
    let done = redacted(&before, &on_first(rect(400.0, 400.0, 410.0, 410.0)));
    assert_eq!(done.removed, Default::default());
    assert!(reveals(&done.bytes, b"SECRET-VALUE") && !reveals(&done.bytes, b"SECRET-XFA"));
}

#[test]
fn a_value_inherited_from_above_goes_too() {
    let mut builder = Builder::new();
    let page = builder.page("", fonts());
    let top = builder.doc.new_object_id();
    let widget = builder.doc.add_object(dictionary! {
        "Subtype" => "Widget", "Rect" => numbers(&[140.0, 690.0, 190.0, 710.0]),
        "T" => literal("low"), "Parent" => top, "FT" => "Tx",
    });
    builder.doc.objects.insert(
        top,
        dictionary! { "T" => literal("top"), "V" => literal("SECRET-ABOVE"),
        "Kids" => vec![Object::Reference(widget)] }
        .into(),
    );
    builder.set(page, "Annots", vec![Object::Reference(widget)]);
    let form = dictionary! { "Fields" => vec![Object::Reference(top)] };
    let form = builder.doc.add_object(form);
    builder.set(builder.catalog, "AcroForm", form);
    let done = redacted(&builder.bytes(), &on_first(word()));
    assert!(!reveals(&done.bytes, b"SECRET"));
    assert_eq!(done.removed.fields, 1);
}

#[test]
fn an_element_that_only_the_parent_tree_knows() {
    let mut builder = Builder::new();
    let content = format!("/P <</MCID 1>> BDC BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET EMC");
    let page = builder.page(content, fonts());
    let tree = builder.doc.new_object_id();
    let element = |builder: &mut Builder, text: &str| {
        builder.doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => "P", "P" => tree, "ActualText" => literal(text),
        })
    };
    let kept = element(&mut builder, "KEPT-TEXT");
    let lost = element(&mut builder, "SECRET-TEXT");
    let marks = builder
        .doc
        .add_object(vec![Object::Reference(kept), lost.into()]);
    let leaf = dictionary! { "Nums" => vec![7.into(), Object::Reference(marks)] };
    let leaf = builder.doc.add_object(leaf);
    let root = dictionary! {
        "Type" => "StructTreeRoot", "ParentTree" => dictionary! { "Kids" => vec![Object::Reference(leaf)] },
    };
    builder.doc.objects.insert(tree, root.into());
    builder.set(builder.catalog, "StructTreeRoot", tree);
    builder.set(page, "StructParents", 7);
    let done = redacted(&builder.bytes(), &on_first(word()));
    assert!(!reveals(&done.bytes, b"SECRET") && reveals(&done.bytes, b"KEPT-TEXT"));
}
