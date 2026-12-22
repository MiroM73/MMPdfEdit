use super::*;
use crate::textflow::{Block, Flow, Kind};
use crate::textflow_write::{docx, html, rtf};

fn picture(tag: u8, format: PictureFormat, w_pt: i64, h_pt: i64) -> FlowPicture {
    FlowPicture {
        data: vec![tag, 1, 2, 3, 250, 251].into(),
        format,
        width_px: 40,
        height_px: 20,
        width_emu: w_pt * 12_700,
        height_emu: h_pt * 12_700,
    }
}

fn text(t: &str) -> Block {
    Block {
        kind: Kind::Paragraph,
        marker: String::new(),
        text: t.into(),
        hyphen: false,
        runs: Vec::new(),
    }
}

fn block(kind: Kind) -> Block {
    Block { kind, ..text("") }
}

/// A paragraph, a picture, a paragraph, then the same picture again and a JPEG.
fn flow() -> Flow {
    let a = picture(9, PictureFormat::Png, 200, 100);
    Flow {
        blocks: vec![
            text("Before"),
            block(Kind::Picture(0)),
            text("Between"),
            block(Kind::Picture(1)),
            block(Kind::Picture(2)),
        ],
        empty_pages: 0,
        default_family: None,
        pictures: vec![
            a.clone(),
            FlowPicture {
                width_emu: 100 * 12_700,
                height_emu: 50 * 12_700,
                ..a
            },
            picture(4, PictureFormat::Jpeg, 80, 40),
        ],
        tables: Vec::new(),
    }
}

#[test]
fn base64_has_the_padding_of_the_standard() {
    assert_eq!(base64(b""), "");
    assert_eq!(base64(b"f"), "Zg==");
    assert_eq!(base64(b"fo"), "Zm8=");
    assert_eq!(base64(b"foo"), "Zm9v");
    assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    assert_eq!(base64(&[0xFB, 0xFF, 0xFE]), "+//+");
}

#[test]
fn a_big_picture_is_made_smaller_in_proportion() {
    let big = picture(1, PictureFormat::Png, 902, 340);
    let (w, h) = fitted(&big);
    assert_eq!(w, 451 * 12_700);
    assert_eq!(h, 170 * 12_700);
    let tall = picture(1, PictureFormat::Png, 100, 1360);
    let (w, h) = fitted(&tall);
    assert_eq!(h, 680 * 12_700);
    assert_eq!(w, 50 * 12_700);
    // A small one stays as it is.
    assert_eq!(
        fitted(&picture(1, PictureFormat::Png, 100, 50)),
        (100 * 12_700, 50 * 12_700)
    );
}

#[test]
fn html_has_the_picture_as_a_data_uri_between_the_paragraphs() {
    let out = html(&flow(), "t");
    let before = out.find("<p>Before</p>").unwrap();
    let img = out.find("<img src=\"data:image/png;base64,").unwrap();
    let between = out.find("<p>Between</p>").unwrap();
    assert!(before < img && img < between, "{out}");
    assert!(out.contains("width=\"266\" height=\"133\""), "{out}");
    assert!(out.contains("data:image/jpeg;base64,"));
}

#[test]
fn rtf_has_the_picture_as_hex_after_its_header() {
    let out = rtf(&flow());
    let at = out
        .find("{\\pict\\pngblip\\picw40\\pich20\\picwgoal4000\\pichgoal2000")
        .unwrap();
    assert!(out[at..].contains("\n09010203fafb\n}\\par"), "{out}");
    assert!(out.contains("\\jpegblip"));
    assert!(out.find("Before").unwrap() < at && at < out.find("Between").unwrap());
    // Braces stay balanced.
    let open = out.matches('{').count();
    let close = out.matches('}').count();
    assert_eq!(open, close);
}

#[test]
fn a_long_picture_is_cut_into_lines_of_128_digits() {
    let mut big = picture(1, PictureFormat::Png, 10, 10);
    big.data = (0..200u32).map(|i| i as u8).collect::<Vec<u8>>().into();
    let out = crate::textflow_write_pictures::rtf(&big);
    let lines: Vec<&str> = out.lines().skip(1).collect();
    assert_eq!(lines[0].len(), 128);
    assert_eq!(lines[1].len(), 128);
    assert_eq!(lines[2].len(), 128);
    assert_eq!(lines[3].len(), 16);
}

fn unzipped(flow: &Flow) -> Vec<(String, Vec<u8>)> {
    crate::update::unzip(&docx(flow, "t").unwrap()).unwrap()
}

#[test]
fn docx_has_the_media_the_relationships_and_the_drawings() {
    let files = unzipped(&flow());
    let get = |name: &str| {
        files
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, d)| d.clone())
    };
    // Every XML part is well-formed.
    for (name, data) in &files {
        if name.ends_with(".xml") || name.ends_with(".rels") {
            roxmltree::Document::parse(std::str::from_utf8(data).unwrap())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
    // The same bytes are one file whatever the size; the JPEG is another.
    let media: Vec<&str> = files
        .iter()
        .map(|(n, _)| n.as_str())
        .filter(|n| n.starts_with("word/media/"))
        .collect();
    assert_eq!(
        media,
        vec!["word/media/image1.png", "word/media/image2.jpeg"]
    );
    assert_eq!(
        get("word/media/image1.png").unwrap(),
        vec![9, 1, 2, 3, 250, 251]
    );

    let types = String::from_utf8(get("[Content_Types].xml").unwrap()).unwrap();
    assert!(types.contains("<Default Extension=\"png\" ContentType=\"image/png\"/>"));
    assert!(types.contains("<Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/>"));

    let rels = String::from_utf8(get("word/_rels/document.xml.rels").unwrap()).unwrap();
    let rel_doc = roxmltree::Document::parse(&rels).unwrap();
    let targets: Vec<(String, String)> = rel_doc
        .descendants()
        .filter(|n| n.attribute("Type").is_some_and(|t| t.ends_with("/image")))
        .map(|n| {
            (
                n.attribute("Id").unwrap().to_owned(),
                n.attribute("Target").unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        targets,
        vec![
            ("rIdImg1".to_owned(), "media/image1.png".to_owned()),
            ("rIdImg2".to_owned(), "media/image2.jpeg".to_owned())
        ]
    );
    // Every relationship points to a file of the package.
    for (_, target) in &targets {
        assert!(files.iter().any(|(n, _)| *n == format!("word/{target}")));
    }

    let document = String::from_utf8(get("word/document.xml").unwrap()).unwrap();
    let doc = roxmltree::Document::parse(&document).unwrap();
    let blips: Vec<String> = doc
        .descendants()
        .filter(|n| n.tag_name().name() == "blip")
        .map(|n| {
            n.attribute((
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
                "embed",
            ))
            .unwrap()
            .to_owned()
        })
        .collect();
    assert_eq!(blips, vec!["rIdImg1", "rIdImg1", "rIdImg2"]);
    // The ids of the drawings are unique.
    let mut ids: Vec<&str> = doc
        .descendants()
        .filter(|n| n.tag_name().name() == "docPr")
        .map(|n| n.attribute("id").unwrap())
        .collect();
    assert_eq!(ids.len(), 3);
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 3);
    // The size of the first one is its size on the page.
    let extent = doc
        .descendants()
        .find(|n| n.tag_name().name() == "extent")
        .unwrap();
    assert_eq!(extent.attribute("cx"), Some("2540000"));
    assert_eq!(extent.attribute("cy"), Some("1270000"));
    // The paragraphs and the pictures are in the order of the flow.
    let body: Vec<String> = doc
        .descendants()
        .find(|n| n.tag_name().name() == "body")
        .unwrap()
        .children()
        .filter(|n| n.tag_name().name() == "p")
        .map(|p| {
            if p.descendants().any(|n| n.tag_name().name() == "drawing") {
                "[picture]".to_owned()
            } else {
                p.descendants()
                    .filter(|n| n.is_text())
                    .filter_map(|n| n.text())
                    .collect::<String>()
            }
        })
        .collect();
    assert_eq!(
        body,
        vec!["Before", "[picture]", "Between", "[picture]", "[picture]"]
    );
}

#[test]
fn docx_without_pictures_has_no_media() {
    let mut plain = flow();
    plain.blocks.retain(|b| !matches!(b.kind, Kind::Picture(_)));
    plain.pictures.clear();
    let files = unzipped(&plain);
    assert!(files.iter().all(|(n, _)| !n.starts_with("word/media/")));
    let types = files
        .iter()
        .find(|(n, _)| n == "[Content_Types].xml")
        .map(|(_, d)| String::from_utf8(d.clone()).unwrap())
        .unwrap();
    assert!(!types.contains("image/"));
}
