//! Stamps and pictures in the file (#99), looked at with PDFium.

use std::sync::Arc;

use super::*;
use crate::pdf::picture::EncodedImage;
use crate::pdf::stamp::{Stamp, StampLook};

fn stamp(rect: TextRect, look: StampLook) -> Annot {
    Annot::Stamp(Stamp {
        page: 0,
        rect,
        opacity: 1.0,
        comment: String::new(),
        look,
        angle: 0.0,
    })
}

/// Red and green on top, blue and see-through at the bottom.
fn four_colours() -> Arc<EncodedImage> {
    let pixels = [230, 0, 0, 255, 0, 230, 0, 255, 0, 0, 230, 255, 0, 0, 0, 0];
    Arc::new(EncodedImage::from_pixels(2, 2, 4, pixels.to_vec(), 0).unwrap())
}

/// A JPEG of noise, so that its size is that of its pixels.
fn noise_jpeg(side: u16, orientation: u8) -> Vec<u8> {
    let mut seed = 7u32;
    let pixels: Vec<u8> = (0..usize::from(side) * usize::from(side))
        .flat_map(|i| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            // Red on the left, blue on the right.
            let grain = (seed >> 24) as u8 % 40;
            if i % usize::from(side) < usize::from(side) / 2 {
                [200 + grain, grain, grain]
            } else {
                [grain, grain, 200 + grain]
            }
        })
        .collect();
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 90)
        .encode(&pixels, side, side, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01".to_vec();
    exif.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, orientation, 0, 0]);
    let mut segment = vec![0xFF, 0xE1];
    segment.extend((exif.len() as u16 + 2).to_be_bytes());
    segment.extend(exif);
    out.splice(2..2, segment);
    out
}

/// The colours a quarter in from the corners: top left, top right, bottom left, bottom right.
fn quarters(drawn: &Pixels<'_>, r: TextRect) -> [[u8; 3]; 4] {
    let (w, h) = ((r.x1 - r.x0) / 4.0, (r.y1 - r.y0) / 4.0);
    [
        drawn.at(r.x0 + w, r.y0 + h),
        drawn.at(r.x1 - w, r.y0 + h),
        drawn.at(r.x0 + w, r.y1 - h),
        drawn.at(r.x1 - w, r.y1 - h),
    ]
}

fn colour_name([r, g, b]: [u8; 3]) -> char {
    match (r > 150, g > 150, b > 150) {
        (true, true, true) => 'w',
        (true, false, false) => 'r',
        (false, true, false) => 'g',
        (false, false, true) => 'b',
        _ => '?',
    }
}

#[test]
fn a_picture_is_upright_on_turned_pages_and_stays_so_when_moved() {
    for rotate in [0, 90, 180, 270] {
        let (width, height) = geometry(rotate).view_size();
        let area = rect(width - 90.0, height - 70.0, width - 30.0, height - 10.0);
        let placed = stamp(area, StampLook::Image(four_colours()));
        let Some((_, after)) = write_and_look(rotate, placed.clone()) else {
            return;
        };
        let names = |bytes: &[u8], at| quarters(&Pixels::new(bytes, width), at).map(colour_name);
        assert_eq!(names(&after.drawn, area), ['r', 'g', 'b', 'w'], "{rotate}");

        // Read back it keeps its appearance, and that goes where the box goes.
        let base = saved(document(1, rotate));
        let mut first = session(&base, None);
        first.apply(None, Some(placed)).unwrap();
        let bytes = whole(&mut first);
        let mut again = session(&bytes, None);
        let listed = again.annotations().remove(0);
        let Annot::Stamp(mut moved) = listed.annot else {
            panic!("not a stamp");
        };
        assert!(matches!(moved.look, StampLook::Kept(Some(_))));
        moved.rect = rect(width - 130.0, height - 110.0, width - 40.0, height - 20.0);
        again
            .apply(Some(listed.key), Some(Annot::Stamp(moved.clone())))
            .unwrap();
        let tail = again.tail().unwrap().bytes.len();
        assert!(
            tail < 2048,
            "{rotate}: the picture was written again, {tail} bytes"
        );
        let bytes = whole(&mut again);
        let seen = look(&bytes, None, 0).unwrap();
        assert_eq!(
            names(&seen.drawn, moved.rect),
            ['r', 'g', 'b', 'w'],
            "{rotate} moved"
        );
    }
}

#[test]
fn a_jpeg_is_shown_as_its_orientation_says_and_is_in_the_file_once() {
    let jpeg = noise_jpeg(64, 6);
    let size = jpeg.len();
    let image = Arc::new(EncodedImage::from_file(jpeg, 0).unwrap());
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let area = rect(150.0, 80.0, 214.0, 144.0);
    s.apply(None, Some(stamp(area, StampLook::Image(image.clone()))))
        .unwrap();
    let one = s.tail().unwrap().bytes.len();
    assert!(one < size + 2048, "{one} for a picture of {size}");
    let other = rect(20.0, 80.0, 84.0, 144.0);
    s.apply(None, Some(stamp(other, StampLook::Image(image))))
        .unwrap();
    let two = s.tail().unwrap().bytes.len();
    assert!(two < one + 2048, "{two}: the second is the same picture");
    let bytes = whole(&mut s);
    let Some(seen) = look(&bytes, None, 0) else {
        return;
    };
    let width = geometry(0).view_size().0;
    // Turned a quarter clockwise: what was left is on top.
    let [a, b, c, d] = quarters(&Pixels::new(&seen.drawn, width), area).map(colour_name);
    assert_eq!([a, b, c, d], ['r', 'r', 'b', 'b']);
}

#[test]
fn a_large_jpeg_goes_in_smaller_and_still_turned() {
    // #133: shrunk and encoded again, the EXIF orientation of the original still applies.
    let jpeg = noise_jpeg(1024, 6);
    let size = jpeg.len();
    let image = Arc::new(EncodedImage::from_file(jpeg, 128).unwrap());
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let area = rect(150.0, 80.0, 214.0, 144.0);
    s.apply(None, Some(stamp(area, StampLook::Image(image))))
        .unwrap();
    let tail = s.tail().unwrap().bytes.len();
    assert!(tail < size / 20, "{tail} for a picture of {size}");
    let bytes = whole(&mut s);
    let Some(seen) = look(&bytes, None, 0) else {
        return;
    };
    let width = geometry(0).view_size().0;
    let [a, b, c, d] = quarters(&Pixels::new(&seen.drawn, width), area).map(colour_name);
    assert_eq!([a, b, c, d], ['r', 'r', 'b', 'b']);
}

#[test]
fn a_text_stamp_is_framed_and_read_back_as_it_is_drawn() {
    for rotate in [0, 90, 180, 270] {
        let (width, height) = geometry(rotate).view_size();
        let font = font();
        let layout = crate::pdf::stamp::text_layout(&font, "APPROVED", "2026-12-14");
        let area = rect(
            width - 10.0 - layout.width,
            height - 10.0 - layout.height,
            width - 10.0,
            height - 10.0,
        );
        let look = StampLook::Text {
            label: "APPROVED".into(),
            line: "2026-12-14".into(),
            color: [230, 0, 0],
            font: font.name().to_owned(),
        };
        let Some((_, after)) = write_and_look(rotate, stamp(area, look)) else {
            return;
        };
        let drawn = Pixels::new(&after.drawn, width);
        let found = drawn
            .bounds(|x, y, p| x > area.x0 - 3.0 && y > area.y0 - 3.0 && red(x, y, p))
            .unwrap();
        assert!(
            (found.x0 - area.x0).abs() < 3.0
                && (found.y0 - area.y0).abs() < 3.0
                && (found.x1 - area.x1).abs() < 3.0
                && (found.y1 - area.y1).abs() < 3.0,
            "{rotate}: {found:?} is not {area:?}"
        );
    }
}

/// A stamp without an appearance has nothing we could move.
#[test]
fn a_stamp_without_an_appearance_keeps_its_place() {
    let mut doc = document(1, 0);
    let annot = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Stamp",
        "Rect" => vec![100.into(), 100.into(), 150.into(), 130.into()],
    });
    let pages = doc.get_pages();
    let page = doc
        .get_object_mut(pages[&1])
        .unwrap()
        .as_dict_mut()
        .unwrap();
    page.set("Annots", vec![Object::Reference(annot)]);
    let s = session(&saved(doc), None);
    let listed = s.annotations().remove(0);
    assert_eq!(listed.access, Access::Comment);
    assert!(matches!(listed.annot, Annot::Other(o) if o.subtype == "Stamp"));
}

/// #101: a copy of a stamp of the file is drawn by the same appearance.
#[test]
fn a_copied_stamp_of_the_file_shares_its_appearance() {
    let base = saved(document(1, 0));
    let mut first = session(&base, None);
    let area = rect(150.0, 80.0, 190.0, 120.0);
    let placed = stamp(area, StampLook::Image(four_colours()));
    first.apply(None, Some(placed)).unwrap();
    let bytes = whole(&mut first);
    let mut again = session(&bytes, None);
    let Annot::Stamp(mut copy) = again.annotations().remove(0).annot else {
        panic!("not a stamp");
    };
    copy.rect = rect(20.0, 80.0, 60.0, 120.0);
    let other = Stamp {
        look: StampLook::Kept(Some((9999, 0))),
        ..copy.clone()
    };
    assert!(again.apply(None, Some(Annot::Stamp(other))).is_err());
    again.apply(None, Some(Annot::Stamp(copy.clone()))).unwrap();
    assert!(again.tail().unwrap().bytes.len() < 2048);
    let bytes = whole(&mut again);
    let width = geometry(0).view_size().0;
    let Some(seen) = look(&bytes, None, 0) else {
        return;
    };
    for r in [area, copy.rect] {
        let names = quarters(&Pixels::new(&seen.drawn, width), r).map(colour_name);
        assert_eq!(names, ['r', 'g', 'b', 'w']);
    }
}

/// #259: a handwritten signature is an image stamp with its ink as the mask, printed, and the
/// page shows around the ink: no white box.
#[test]
fn a_handwritten_signature_has_a_mask_is_printed_and_leaves_the_page_visible() {
    use crate::handwriting::{self, strokes};
    // A blue line across a green page.
    let ink = strokes::rasterise(&[vec![(0.0, 0.0), (100.0, 40.0)]], 6.0).unwrap();
    let image = Arc::new(ink.image(handwriting::colour(true)).unwrap());
    let mut doc = document(1, 0);
    for page in doc.get_pages().into_values() {
        let content = doc.get_page_contents(page)[0];
        let stream = doc
            .get_object_mut(content)
            .unwrap()
            .as_stream_mut()
            .unwrap();
        stream.set_plain_content(b"0 0.8 0 rg 0 0 300 200 re f".to_vec());
    }
    let base = saved(doc);
    let mut s = session(&base, None);
    let (w, h) = handwriting::page_size(image.shown_size());
    let area = rect(100.0, 80.0, 100.0 + w, 80.0 + h);
    s.apply(None, Some(stamp(area, StampLook::Image(image))))
        .unwrap();
    let bytes = whole(&mut s);

    let file = lopdf::Document::load_mem(&bytes).unwrap();
    let dicts = || file.objects.values().filter_map(|o| o.as_dict().ok());
    let annot = dicts()
        .find(|d| d.get(b"Subtype").and_then(|s| s.as_name()).ok() == Some(b"Stamp"))
        .expect("the stamp");
    assert_eq!(annot.get(b"F").unwrap().as_i64().unwrap() & 4, 4, "Print");
    assert!(
        file.objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .any(|s| s.dict.has(b"SMask")),
        "the mask"
    );

    let Some(seen) = look(&bytes, None, 0) else {
        return;
    };
    let pixels = Pixels::new(&seen.drawn, geometry(0).view_size().0);
    let [r, g, b] = pixels.at((area.x0 + area.x1) / 2.0, (area.y0 + area.y1) / 2.0);
    assert!(b > 120 && g < 100 && r < 100, "ink: {r} {g} {b}");
    // The other two corners of the box are the page.
    for (x, y) in [
        (area.x1 - 3.0, area.y0 + 3.0),
        (area.x0 + 3.0, area.y1 - 3.0),
    ] {
        let [r, g, b] = pixels.at(x, y);
        assert!(
            g > 150 && r < 80 && b < 80,
            "the page at {x} {y}: {r} {g} {b}"
        );
    }
}
