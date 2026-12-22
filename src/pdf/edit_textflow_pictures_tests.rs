//! The pictures of the text flow (#193) of real PDFs read by PDFium: a figure between two
//! paragraphs, a scan with an invisible text layer, a rotated page, a soft mask, a picture in a
//! form and a picture stored as strips. The tests are skipped without `pdfium.dll`.
use super::*;
use crate::pdf::PagePicture;
use crate::pdf::text::PageText;
use crate::textflow::{Flow, FlowBuilder, Kind};
use crate::textflow_pictures::{MAX_TOTAL_BYTES, encode_page};

/// An RGB image of `w` x `h` pixels in one colour.
fn image(doc: &mut lopdf::Document, w: i64, h: i64, rgb: [u8; 3]) -> ObjectId {
    let data: Vec<u8> = (0..w * h).flat_map(|_| rgb).collect();
    doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => w, "Height" => h,
            "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
        },
        data,
    ))
}

/// A page (of `document`: 300 x 200, visible 280 x 180) with the content stream and the
/// XObjects `Im1`... that `build` makes.
fn page_pdf(
    rotate: i64,
    build: impl FnOnce(&mut lopdf::Document) -> (String, Vec<(&'static str, ObjectId)>),
) -> Vec<u8> {
    let mut doc = document(1, rotate);
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let (stream, xobjects) = build(&mut doc);
    let content = doc.add_object(Stream::new(Dictionary::new(), stream.into_bytes()));
    let mut names = Dictionary::new();
    for (name, id) in xobjects {
        names.set(name, id);
    }
    let page = doc.page_iter().next().unwrap();
    let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    dict.set("Contents", content);
    dict.set(
        "Resources",
        dictionary! {
            "Font" => dictionary! { "F1" => font },
            "XObject" => names,
        },
    );
    saved(doc)
}

/// The text and the pictures of page 0, `None` without PDFium.
fn read(bytes: &[u8]) -> Option<(PageText, Vec<PagePicture>)> {
    let path = std::env::temp_dir().join(format!(
        "mmpdfedit-flow-pictures-{}-{:?}.pdf",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::write(&path, bytes).unwrap();
    let _engine = lock_engine();
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        let _ = std::fs::remove_file(&path);
        return None;
    };
    backend.open(1, &path, None).unwrap();
    let text = backend.page_text_styled(1, 0).unwrap();
    let pictures = backend.page_pictures(1, 0).unwrap();
    backend.close(1);
    let _ = std::fs::remove_file(&path);
    Some((text, pictures))
}

/// The flow of the page: the text and the pictures as the export builds it.
fn flow_of(text: &PageText, pictures: &[PagePicture], size: (f32, f32)) -> Flow {
    let mut builder = FlowBuilder::new();
    builder.add_page_sized(text, &[], Some(size));
    builder.add_pictures(encode_page(pictures, MAX_TOTAL_BYTES).0);
    builder.finish()
}

fn shape(flow: &Flow) -> Vec<String> {
    flow.blocks
        .iter()
        .map(|b| match b.kind {
            Kind::Picture(n) => format!("[{n}]"),
            _ => b.text.clone(),
        })
        .collect()
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1.5
}

/// The centre pixel of a picture.
fn centre(p: &PagePicture) -> [u8; 4] {
    let at = ((p.height / 2) * p.width + p.width / 2) as usize * 4;
    [p.rgba[at], p.rgba[at + 1], p.rgba[at + 2], p.rgba[at + 3]]
}

/// A figure of 100 x 50 points at (80, 90) of the user space, which is (70, 50) on the page
/// seen from its crop box.
const FIGURE: &str = "q 100 0 0 50 80 90 cm /Im1 Do Q\n";

#[test]
fn a_figure_between_two_paragraphs_stays_between_them() {
    let bytes = page_pdf(0, |doc| {
        let figure = image(doc, 20, 10, [255, 0, 0]);
        let stream = format!(
            "BT /F1 10 Tf 20 170 Td (First paragraph sits above the figure.) Tj ET\n\
             BT /F1 10 Tf 20 158 Td (Its second line ends here too.) Tj ET\n{FIGURE}\
             BT /F1 10 Tf 20 60 Td (Second paragraph sits below the figure.) Tj ET\n\
             BT /F1 10 Tf 20 48 Td (Its second line ends here as well.) Tj ET\n"
        );
        (stream, vec![("Im1", figure)])
    });
    let Some((text, pictures)) = read(&bytes) else {
        return;
    };
    assert_eq!(pictures.len(), 1);
    let p = &pictures[0];
    assert!(
        near(p.rect.x0, 70.0)
            && near(p.rect.y0, 50.0)
            && near(p.rect.x1, 170.0)
            && near(p.rect.y1, 100.0),
        "{:?}",
        p.rect
    );
    // The pixels of the image over its box: 20 x 10, not enlarged.
    assert_eq!((p.width, p.height), (20, 10));
    assert!(p.opaque);
    assert_eq!(centre(p), [255, 0, 0, 255]);
    let flow = flow_of(&text, &pictures, (280.0, 180.0));
    assert_eq!(
        shape(&flow),
        vec![
            "First paragraph sits above the figure. Its second line ends here too.",
            "[0]",
            "Second paragraph sits below the figure. Its second line ends here as well."
        ]
    );
    assert_eq!(flow.pictures[0].width_emu, 100 * 12_700);
}

#[test]
fn a_scan_with_an_invisible_text_layer_gives_the_text_only() {
    let bytes = page_pdf(0, |doc| {
        let scan = image(doc, 28, 18, [230, 230, 220]);
        let stream = "q 280 0 0 180 10 10 cm /Im1 Do Q\n\
             BT 3 Tr /F1 10 Tf 20 100 Td (Recognised words of the scan.) Tj ET\n"
            .to_owned();
        (stream, vec![("Im1", scan)])
    });
    let Some((text, pictures)) = read(&bytes) else {
        return;
    };
    assert!(pictures.is_empty());
    let flow = flow_of(&text, &pictures, (280.0, 180.0));
    assert_eq!(shape(&flow), vec!["Recognised words of the scan."]);
    assert!(flow.pictures.is_empty());
}

#[test]
fn a_rotated_page_gives_the_box_as_it_is_seen() {
    let bytes = page_pdf(90, |doc| {
        let figure = image(doc, 20, 10, [0, 0, 255]);
        (FIGURE.to_owned(), vec![("Im1", figure)])
    });
    let Some((_, pictures)) = read(&bytes) else {
        return;
    };
    assert_eq!(pictures.len(), 1);
    let p = &pictures[0];
    // Turned a quarter clockwise: the page is 180 wide and 280 high, and the box 50 x 100.
    assert!(
        near(p.rect.x0, 80.0)
            && near(p.rect.y0, 70.0)
            && near(p.rect.x1, 130.0)
            && near(p.rect.y1, 170.0),
        "{:?}",
        p.rect
    );
    assert_eq!((p.width, p.height), (10, 20));
    assert_eq!(centre(p), [0, 0, 255, 255]);
}

#[test]
fn a_soft_mask_gives_a_picture_with_transparency() {
    let bytes = page_pdf(0, |doc| {
        let mut data = Vec::new();
        for _ in 0..10 {
            data.extend((0..20).map(|x| if x < 10 { 0u8 } else { 255 }));
        }
        let mask = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 20, "Height" => 10,
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
            },
            data,
        ));
        let figure = image(doc, 20, 10, [0, 200, 0]);
        doc.get_object_mut(figure)
            .unwrap()
            .as_stream_mut()
            .unwrap()
            .dict
            .set("SMask", mask);
        (FIGURE.to_owned(), vec![("Im1", figure)])
    });
    let Some((_, pictures)) = read(&bytes) else {
        return;
    };
    assert_eq!(pictures.len(), 1);
    let p = &pictures[0];
    assert!(!p.opaque);
    let alpha = |x: u32, y: u32| p.rgba[((y * p.width + x) * 4 + 3) as usize];
    assert_eq!(alpha(2, 5), 0);
    assert_eq!(alpha(17, 5), 255);
    // It is stored as a PNG with its alpha.
    let (bytes, format) = crate::textflow_pictures::encode(p).unwrap();
    assert_eq!(format, crate::textflow_pictures::PictureFormat::Png);
    assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
}

#[test]
fn a_picture_inside_a_form_is_found() {
    let bytes = page_pdf(0, |doc| {
        let figure = image(doc, 20, 10, [255, 128, 0]);
        let mut form = Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 100.into(), 50.into()],
                "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 80.into(), 90.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "Im1" => figure } },
            },
            b"q 100 0 0 50 0 0 cm /Im1 Do Q".to_vec(),
        );
        form.allows_compression = false;
        let form = doc.add_object(form);
        ("/Fm1 Do\n".to_owned(), vec![("Fm1", form)])
    });
    let Some((_, pictures)) = read(&bytes) else {
        return;
    };
    assert_eq!(pictures.len(), 1);
    let p = &pictures[0];
    assert!(
        near(p.rect.x0, 70.0)
            && near(p.rect.y0, 50.0)
            && near(p.rect.x1, 170.0)
            && near(p.rect.y1, 100.0),
        "{:?}",
        p.rect
    );
    assert_eq!(centre(p), [255, 128, 0, 255]);
}

#[test]
fn the_strips_of_one_picture_are_one_picture() {
    let bytes = page_pdf(0, |doc| {
        let strip = image(doc, 20, 2, [10, 120, 240]);
        let mut stream = String::new();
        for k in 0..5 {
            stream.push_str(&format!("q 100 0 0 10 80 {} cm /Im1 Do Q\n", 90 + 10 * k));
        }
        (stream, vec![("Im1", strip)])
    });
    let Some((_, pictures)) = read(&bytes) else {
        return;
    };
    assert_eq!(
        pictures.len(),
        1,
        "{:?}",
        pictures.iter().map(|p| p.rect).collect::<Vec<_>>()
    );
    let p = &pictures[0];
    assert!(
        near(p.rect.x0, 70.0)
            && near(p.rect.y0, 50.0)
            && near(p.rect.x1, 170.0)
            && near(p.rect.y1, 100.0),
        "{:?}",
        p.rect
    );
    assert_eq!(centre(p), [10, 120, 240, 255]);
}

#[test]
fn a_page_without_a_picture_gives_none() {
    let bytes = page_pdf(0, |_| {
        (
            "BT /F1 10 Tf 20 100 Td (Only text here.) Tj ET\n".to_owned(),
            Vec::new(),
        )
    });
    let Some((_, pictures)) = read(&bytes) else {
        return;
    };
    assert!(pictures.is_empty());
}
