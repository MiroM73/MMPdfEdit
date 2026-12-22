//! Stamps, pictures and attached files through XFDF (#135), looked at with PDFium.

use std::sync::Arc;

use super::*;
use crate::pdf::attach::{AttachedFile, Attachment, Icon};
use crate::pdf::edit::{Imported, comments_with_data};
use crate::pdf::picture::EncodedImage;
use crate::pdf::stamp::{Stamp, StampLook, text_layout};
use crate::pdf::xfdf::{self, ItemData};

/// The bytes of the attached file: not compressible.
fn payload() -> Vec<u8> {
    let mut state = 12345u32;
    (0..40_000)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (state >> 24) as u8
        })
        .collect()
}

/// A JPEG whose EXIF says it is turned a quarter clockwise (orientation 6): red on the left.
fn turned_jpeg() -> Vec<u8> {
    let side = 32usize;
    let pixels: Vec<u8> = (0..side * side)
        .flat_map(|i| {
            if i % side < side / 2 {
                [220, 10, 10]
            } else {
                [10, 10, 220]
            }
        })
        .collect();
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 95)
        .encode(
            &pixels,
            side as u16,
            side as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .unwrap();
    let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01".to_vec();
    exif.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0]);
    let mut segment = vec![0xFF, 0xE1];
    segment.extend((exif.len() as u16 + 2).to_be_bytes());
    segment.extend(exif);
    out.splice(2..2, segment);
    out
}

fn four_colours() -> Arc<EncodedImage> {
    let pixels = [230, 0, 0, 255, 0, 230, 0, 255, 0, 0, 230, 255, 0, 0, 0, 0];
    Arc::new(EncodedImage::from_pixels(2, 2, 4, pixels.to_vec(), 0).unwrap())
}

fn stamp(area: TextRect, look: StampLook, angle: f32, comment: &str) -> Annot {
    Annot::Stamp(Stamp {
        page: 0,
        rect: area,
        opacity: 1.0,
        comment: comment.into(),
        look,
        angle,
    })
}

/// A file with a picture (PNG with transparency), a JPEG with a turn, a text stamp, a turned
/// picture and an attached file.
fn stamped(rotate: i64) -> (Vec<u8>, Vec<u8>) {
    let base = saved(document(1, rotate));
    let mut s = session(&base, None);
    let font = font();
    let layout = text_layout(&font, "APPROVED", "2026-12-22");
    let jpeg = EncodedImage::from_file(turned_jpeg(), 0).unwrap();
    assert_eq!(jpeg.orientation, 6);
    let look = StampLook::Text {
        label: "APPROVED".into(),
        line: "2026-12-22".into(),
        color: [200, 0, 0],
        font: font.name().to_owned(),
    };
    let text_area = rect(
        10.0,
        60.0,
        10.0 + layout.width.min(150.0),
        60.0 + layout.height,
    );
    for annot in [
        stamp(
            rect(10.0, 10.0, 50.0, 50.0),
            StampLook::Image(four_colours()),
            0.0,
            "png",
        ),
        stamp(
            rect(60.0, 10.0, 100.0, 50.0),
            StampLook::Image(Arc::new(jpeg)),
            0.0,
            "jpeg",
        ),
        stamp(text_area, look, 0.0, "text"),
        stamp(
            rect(110.0, 120.0, 160.0, 160.0),
            StampLook::Image(four_colours()),
            30.0,
            "turned",
        ),
        Annot::Attachment(Attachment {
            page: 0,
            rect: rect(130.0, 10.0, 150.0, 30.0),
            icon: Icon::Paperclip,
            color: [255, 220, 0],
            comment: "file".into(),
            file: AttachedFile::New {
                name: "data.bin".into(),
                data: Arc::new(payload()),
            },
        }),
    ] {
        s.apply(None, Some(annot)).unwrap();
    }
    (base, whole(&mut s))
}

fn exported(bytes: &[u8]) -> (String, usize) {
    let (items, left_out) = comments_with_data(bytes, None).unwrap();
    let (text, too_large) = xfdf::write_counted(&items);
    (text, left_out + too_large)
}

#[test]
fn stamps_pictures_and_files_go_through_xfdf_and_look_the_same() {
    for rotate in [0, 90] {
        let (base, bytes) = stamped(rotate);
        let (file, left_out) = exported(&bytes);
        assert_eq!(left_out, 0);
        let read = xfdf::read(file.as_bytes()).unwrap();
        assert_eq!((read.items.len(), read.unknown), (5, 0), "{rotate}");
        assert!(read.items.iter().all(|i| i.data.is_some()), "{rotate}");

        let mut s = session(&base, None);
        let (applied, report) = s.import(&read.items, "");
        assert_eq!(
            report,
            Imported {
                added: 5,
                present: 0,
                unsupported: 0
            },
            "{rotate}"
        );
        assert!(applied.iter().all(|a| a.before.is_none()));
        // The same file again adds nothing.
        let (again, report) = s.import(&read.items, "");
        assert_eq!((again.len(), report.present), (0, 5), "{rotate}");
        let imported = whole(&mut s);

        // The file comes out byte for byte the same.
        let (items, _) = comments_with_data(&imported, None).unwrap();
        let files: Vec<_> = items
            .iter()
            .filter_map(|i| match &i.data {
                Some(ItemData::File { name, bytes }) => Some((name.clone(), bytes.to_vec())),
                _ => None,
            })
            .collect();
        assert_eq!(files, [("data.bin".to_owned(), payload())], "{rotate}");

        // The turn of the stamp stays a turn we can change.
        let listed = session(&imported, None).annotations();
        let turns: Vec<f32> = listed
            .iter()
            .filter_map(|l| match &l.annot {
                Annot::Stamp(s) => Some(s.angle),
                _ => None,
            })
            .collect();
        assert_eq!(
            turns.iter().filter(|a| (**a - 30.0).abs() < 0.01).count(),
            1,
            "{rotate}"
        );

        let (Some(one), Some(two)) = (look(&bytes, None, 0), look(&imported, None, 0)) else {
            return;
        };
        let differ = one
            .drawn
            .as_chunks::<4>()
            .0
            .iter()
            .zip(two.drawn.as_chunks::<4>().0)
            .filter(|(a, b)| a.iter().zip(*b).any(|(&x, &y)| x.abs_diff(y) > 24))
            .count();
        assert!(differ == 0, "{rotate}: {differ} pixels differ");
        assert!(one.drawn != one.bare, "{rotate}: nothing was drawn");
    }
}

/// The appearance of another program: base64 of an XML text, the data of the stream decoded. Blue on
/// the left half, a picture (red) on the right half.
fn foreign_appearance(extra: &str) -> String {
    let xml = format!(
        r#"<DICT KEY="AP"><STREAM KEY="N">
        <NAME KEY="Subtype" VAL="Form"/><NAME KEY="Type" VAL="XObject"/>
        <ARRAY KEY="BBox"><FIXED VAL="0"/><FIXED VAL="0"/><FIXED VAL="40"/><FIXED VAL="30"/></ARRAY>
        <DICT KEY="Resources"><DICT KEY="XObject"><STREAM KEY="Im">
          <NAME KEY="Type" VAL="XObject"/><NAME KEY="Subtype" VAL="Image"/>
          <INT KEY="Width" VAL="2"/><INT KEY="Height" VAL="2"/>
          <NAME KEY="ColorSpace" VAL="DeviceRGB"/><INT KEY="BitsPerComponent" VAL="8"/>
          <DATA MODE="FILTERED" ENCODING="HEX">ff0000 ff0000 ff0000 ff0000</DATA></STREAM></DICT></DICT>{extra}
        <DATA MODE="FILTERED" ENCODING="HEX">{}</DATA></STREAM></DICT>"#,
        b"0 0 1 rg 0 0 20 30 re f q 20 0 0 30 20 0 cm /Im Do Q"
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    crate::textflow_write_pictures::base64(xml.as_bytes())
}

#[test]
fn files_of_other_programs_are_imported_and_drawn() {
    let png = {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, 2, 2);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0, 200, 0].repeat(4)).unwrap();
        writer.finish().unwrap();
        out
    };
    let picture = crate::textflow_write_pictures::base64(&png);
    let file = format!(
        r#"<?xml version="1.0"?><xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
        <stamp page="0" rect="20,100,80,130" name="a" flags="print" opacity="1"><appearance>{}</appearance></stamp>
        <stamp page="0" rect="120,100,160,140" name="b" flags="print"><imagedata>data:image/png;base64,{picture}</imagedata></stamp>
        </annots></xfdf>"#,
        foreign_appearance("")
    );
    let read = xfdf::read(file.as_bytes()).unwrap();
    assert_eq!(read.items.len(), 2);
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let (_, report) = s.import(&read.items, "");
    assert_eq!((report.added, report.unsupported), (2, 0));
    let bytes = whole(&mut s);
    let Some(seen) = look(&bytes, None, 0) else {
        return;
    };
    let width = geometry(0).view_size().0;
    let pixels = Pixels::new(&seen.drawn, width);
    // `rect` is in user space; the view starts at the top left of the crop box (10, 190).
    let (blue, red) = (pixels.at(20.0, 75.0), pixels.at(60.0, 75.0));
    let green = pixels.at(130.0, 70.0);
    assert!(blue[2] > 200 && blue[0] < 50, "{blue:?}");
    assert!(red[0] > 200 && red[2] < 50, "{red:?}");
    assert!(green[1] > 150 && green[0] < 50, "{green:?}");
}

#[test]
fn a_hostile_stamp_is_cleaned_or_refused_and_the_rest_is_imported() {
    let action = r#"<DICT KEY="A"><NAME KEY="S" VAL="JavaScript"/><STRING KEY="JS" VAL="app.alert(1)"/></DICT>
        <DICT KEY="AA"><DICT KEY="E"><NAME KEY="S" VAL="JavaScript"/></DICT></DICT>
        <STRING KEY="F" VAL="C:\secret.bin"/><NAME KEY="OC" VAL="Layer"/>"#;
    let file = format!(
        r##"<xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
        <stamp page="0" rect="20,100,80,130" name="clean"><appearance>{}</appearance></stamp>
        <stamp page="0" rect="20,20,80,50" name="broken"><appearance>!!not base64!!</appearance></stamp>
        <stamp page="0" rect="90,20,99,50" name="nodata"/>
        <fileattachment page="0" rect="120,20,140,40" name="bomb" file="a.bin"><data filter="LZWDecode">00</data></fileattachment>
        <fileattachment page="0" rect="120,60,140,80" name="path" file="..\..\evil.exe"><data encoding="ascii">MZ</data></fileattachment>
        <square page="0" rect="150,100,190,140" name="square" color="#FF0000" width="2"/>
        </annots></xfdf>"##,
        foreign_appearance(action)
    );
    let read = xfdf::read(file.as_bytes()).unwrap();
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let (_, report) = s.import(&read.items, "");
    // The cleaned stamp, the file with a plain name, and the square; the other three are refused.
    assert_eq!(
        report,
        Imported {
            added: 3,
            present: 0,
            unsupported: 3
        }
    );
    let bytes = whole(&mut s);
    let text = String::from_utf8_lossy(&bytes);
    for bad in ["JavaScript", "app.alert", "secret.bin", "/Layer", "/AA"] {
        assert!(!text.contains(bad), "{bad}");
    }
    let (items, _) = comments_with_data(&bytes, None).unwrap();
    let names: Vec<String> = items
        .iter()
        .filter_map(|i| match &i.data {
            Some(ItemData::File { name, .. }) => Some(name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["evil.exe"]);
}

/// A stamp that is already in the file (kept, as it was written by the program) is exported with
/// its appearance, also when the file went through the program once more.
#[test]
fn a_stamp_the_program_saved_is_exported_again() {
    let (base, bytes) = stamped(0);
    let (file, _) = exported(&bytes);
    let mut s = session(&base, None);
    s.import(&xfdf::read(file.as_bytes()).unwrap().items, "");
    let second = whole(&mut s);
    // The second generation is exported and imported once more.
    let (file_two, left_out) = exported(&second);
    assert_eq!(left_out, 0);
    let items = xfdf::read(file_two.as_bytes()).unwrap().items;
    assert_eq!(items.len(), 5);
    let mut s = session(&base, None);
    assert_eq!(s.import(&items, "").1.added, 5);
}
