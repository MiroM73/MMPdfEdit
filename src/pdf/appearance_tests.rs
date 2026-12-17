//! Tests of `appearance.rs`. The font is the one egui carries, so they need no installed fonts.

use std::path::PathBuf;

use eframe::egui::FontDefinitions;
use lopdf::StringFormat;

use super::*;
use crate::pdf::annot::{PageGeometry, UserRect};
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};
use crate::pdf::text::TextRect;
use crate::pdf::{Bitmap, PdfBackend, RenderSpec, Tile, dark::Dark};

const SLOVAK: &str = "Čťľňĺŕôžšď ČŤĽŇĹŔÔŽŠĎ";

fn font_bytes() -> Vec<u8> {
    let fonts = FontDefinitions::default();
    fonts.font_data["Ubuntu-Light"]
        .font
        .as_ref()
        .as_ref()
        .to_vec()
}

fn font() -> Font {
    Font::new(Arc::new(font_bytes()), 0).unwrap()
}

/// Where the table `tag` starts in a TrueType file, and where its entry of the directory is.
fn table(data: &[u8], tag: &[u8; 4]) -> (usize, usize) {
    let count = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let entry = (0..count)
        .map(|i| 12 + 16 * i)
        .find(|&at| &data[at..at + 4] == tag)
        .unwrap();
    let offset = u32::from_be_bytes(data[entry + 8..entry + 12].try_into().unwrap());
    (offset as usize, entry)
}

fn with_fs_type(flags: u16) -> Vec<u8> {
    let mut data = font_bytes();
    let (os2, _) = table(&data, b"OS/2");
    // The version decides which flags count; `fsType` follows three other fields.
    data[os2..os2 + 2].copy_from_slice(&4u16.to_be_bytes());
    data[os2 + 8..os2 + 10].copy_from_slice(&flags.to_be_bytes());
    data
}

fn note(rect: TextRect, text: &str) -> FreeText {
    FreeText {
        page: 0,
        rect,
        text: text.into(),
        font: "Ubuntu-Light".into(),
        size: 16.0,
        color: [0; 3],
        fill: None,
        border: None,
        callout: None,
    }
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> TextRect {
    TextRect { x0, y0, x1, y1 }
}

/// The content of a stream, uncompressed.
fn content(doc: &Document, id: ObjectId) -> String {
    let stream = doc.get_object(id).unwrap().as_stream().unwrap();
    let bytes = stream
        .decompressed_content()
        .unwrap_or_else(|_| stream.content.clone());
    String::from_utf8_lossy(&bytes).into_owned()
}

fn dictionary_of(doc: &Document, id: ObjectId) -> &Dictionary {
    doc.get_object(id).unwrap().as_dict().unwrap()
}

#[test]
fn fonts_that_must_not_be_embedded_are_refused() {
    let refused = |data: Vec<u8>| Font::new(Arc::new(data), 0).err();
    assert_eq!(refused(b"not a font".to_vec()), Some(FontError::Unreadable));
    // Restricted licence, and "bitmaps only".
    assert_eq!(
        refused(with_fs_type(0x0002)),
        Some(FontError::EmbeddingForbidden)
    );
    assert_eq!(
        refused(with_fs_type(0x0200)),
        Some(FontError::EmbeddingForbidden)
    );
    let mut no_outlines = font_bytes();
    let (_, entry) = table(&no_outlines, b"glyf");
    no_outlines[entry..entry + 4].copy_from_slice(b"zzzz");
    assert_eq!(refused(no_outlines), Some(FontError::NotTrueType));
    assert_eq!(refused(with_fs_type(0x0008)), None);
}

#[test]
fn only_the_used_glyphs_are_embedded() {
    let font = font();
    let embed = |texts: &[&str]| {
        let mut doc = Document::new();
        let mut uses = FontUse::new(&font);
        for t in texts {
            uses.add(t);
        }
        let embedded = uses.embed(&mut doc).unwrap();
        (doc, embedded)
    };
    let (doc, embedded) = embed(&[SLOVAK, "ab"]);
    let type0 = dictionary_of(&doc, embedded.id);
    let name = type0.get(b"BaseFont").unwrap().as_name().unwrap();
    let name = String::from_utf8_lossy(name).into_owned();
    assert!(name.ends_with("+Ubuntu-Light"), "{name}");
    assert_eq!(name.find('+'), Some(6));

    let to_unicode = type0.get(b"ToUnicode").unwrap().as_reference().unwrap();
    let cmap = content(&doc, to_unicode);
    for c in SLOVAK.chars().filter(|c| *c != ' ') {
        assert!(cmap.contains(&format!("<{:04X}>\n", u32::from(c))), "{c}");
    }
    // The subset is a small part of the font.
    let file = doc
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .find(|s| s.dict.has(b"Length1"))
        .unwrap();
    let length = file.dict.get(b"Length1").unwrap().as_i64().unwrap();
    assert!((length as usize) < font_bytes().len() / 4, "{length}");

    // The order of the texts does not matter; other glyphs give another name.
    let (again, same) = embed(&["ab", SLOVAK]);
    assert_eq!(
        dictionary_of(&again, same.id).get(b"BaseFont").unwrap(),
        type0.get(b"BaseFont").unwrap()
    );
    let (other, different) = embed(&["ab"]);
    assert_ne!(
        dictionary_of(&other, different.id)
            .get(b"BaseFont")
            .unwrap(),
        type0.get(b"BaseFont").unwrap()
    );
}

#[test]
fn a_font_that_forbids_subsetting_is_embedded_whole() {
    let data = with_fs_type(0x0100);
    let size = data.len() as i64;
    let font = Font::new(Arc::new(data), 0).unwrap();
    let mut doc = Document::new();
    let mut uses = FontUse::new(&font);
    uses.add("a");
    let embedded = uses.embed(&mut doc).unwrap();
    let name = dictionary_of(&doc, embedded.id).get(b"BaseFont").unwrap();
    assert_eq!(name.as_name().unwrap(), b"Ubuntu-Light");
    assert!(doc.objects.values().any(|o| {
        o.as_stream()
            .is_ok_and(|s| s.dict.get(b"Length1").and_then(Object::as_i64).ok() == Some(size))
    }));
    // The glyphs keep their numbers.
    let face = font.face();
    let gid = face.glyph_index('a').unwrap().0;
    assert_eq!(embedded.encode(&face, "a"), format!("{gid:04X}"));
}

#[test]
fn missing_characters_are_reported_and_drawn_as_boxes() {
    let font = font();
    assert_eq!(font.missing(SLOVAK), BTreeSet::new());
    assert_eq!(font.missing("a\u{4E00}\n\tb"), BTreeSet::from(['\u{4E00}']));
    let mut uses = FontUse::new(&font);
    uses.add("a\u{4E00}");
    let embedded = uses.embed(&mut Document::new()).unwrap();
    assert!(embedded.encode(&font.face(), "\u{4E00}") == "0000");
}

#[test]
fn the_layout_uses_the_widths_of_the_file() {
    let font = font();
    let face = font.face();
    let width: f32 = "word"
        .chars()
        .map(|c| thousandths(&face, glyph(&face, c)) as f32 * 0.01)
        .sum();
    assert_eq!(font.layout("word word", 10.0, width).len(), 2);
    assert_eq!(font.layout("word", 10.0, width - 0.1).len(), 2);
}

#[test]
fn the_stream_has_one_text_operator_per_line() {
    let font = font();
    let mut doc = Document::new();
    let text = "prvý riadok\n\ntretí";
    let mut uses = FontUse::new(&font);
    uses.add(text);
    let embedded = uses.embed(&mut doc).unwrap();
    let mut boxed = note(rect(0.0, 0.0, 200.0, 80.0), text);
    boxed.fill = Some([255, 255, 0]);
    boxed.border = Some(crate::pdf::annot::Border {
        width: 1.0,
        color: [255, 0, 0],
    });
    let id = appearance(&mut doc, &boxed, &font, &embedded, Rotation::None);
    let stream = content(&doc, id);
    assert_eq!(stream.matches(" Tj").count(), 2, "{stream}");
    assert!(stream.contains("1 1 0 rg 0 0 200 80 re f"), "{stream}");
    assert!(
        stream.contains("1 0 0 RG 1 w 0.5 0.5 199 79 re S"),
        "{stream}"
    );
    assert_eq!(number(-0.0001), "0");
    assert_eq!(number(12.5), "12.5");
}

/// A one-page 300 x 200 file, rotated and cropped, with a black square drawn at `square` and, when
/// given, a text box with our appearance at `text`.
fn page_file(rotate: i64, square: UserRect, text: Option<TextRect>) -> Vec<u8> {
    let media = UserRect::new(0.0, 0.0, 300.0, 200.0);
    let crop = UserRect::new(20.0, 10.0, 280.0, 190.0);
    let geometry = PageGeometry::new(media, Some(crop), Rotation::from_degrees(rotate));
    let boxed =
        |r: UserRect| -> Vec<Object> { [r.x0, r.y0, r.x1, r.y1].map(Object::from).to_vec() };

    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let drawing = format!(
        "0 g {} {} {} {} re f",
        square.x0,
        square.y0,
        square.width(),
        square.height()
    );
    let contents = doc.add_object(Stream::new(Dictionary::new(), drawing.into_bytes()));
    let mut page = dictionary! {
        "Type" => "Page",
        "Parent" => pages,
        "MediaBox" => boxed(media),
        "CropBox" => boxed(crop),
        "Rotate" => rotate,
        "Contents" => contents,
    };
    if let Some(view) = text {
        let font = font();
        let words = note(view, "Slovo ľťž");
        let mut uses = FontUse::new(&font);
        uses.add(&words.text);
        let embedded = uses.embed(&mut doc).unwrap();
        let ap = appearance(&mut doc, &words, &font, &embedded, geometry.rotate);
        let annot = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "FreeText",
            "F" => 4,
            "Rect" => boxed(geometry.rect_to_user(view)),
            "Contents" => Object::String(b"Slovo".to_vec(), StringFormat::Literal),
            "AP" => dictionary! { "N" => ap },
        });
        page.set("Annots", vec![Object::Reference(annot)]);
    }
    let page = doc.add_object(page);
    doc.objects.insert(
        pages,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()] }.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Renders the page at one pixel per point.
fn render(backend: &mut PdfiumBackend, doc: u64, bytes: &[u8]) -> Bitmap {
    let name = format!("mmpdfedit-appearance-{doc}-{}.pdf", std::process::id());
    let file = Temp(std::env::temp_dir().join(name));
    std::fs::write(&file.0, bytes).unwrap();
    let size = backend.open(doc, &file.0, None).unwrap().pages[0];
    let (width, height) = (size.width.round() as u32, size.height.round() as u32);
    let bitmap = backend
        .render(&RenderSpec {
            doc,
            page: 0,
            width,
            height,
            tile: Tile {
                x: 0,
                y: 0,
                w: width,
                h: height,
            },
            dark: Dark::Off,
            revision: 0,
            turn: crate::pageview::Turn::R0,
        })
        .unwrap();
    backend.close(doc);
    bitmap
}

/// The box around the dark pixels of a bitmap for which `keep` is true.
fn ink(bitmap: &Bitmap, keep: impl Fn(f32, f32) -> bool) -> Option<TextRect> {
    let mut found: Option<TextRect> = None;
    for (i, pixel) in bitmap.rgba.chunks(4).enumerate() {
        let x = (i % bitmap.width as usize) as f32;
        let y = (i / bitmap.width as usize) as f32;
        if pixel[0] < 128 && keep(x, y) {
            let dot = rect(x, y, x + 1.0, y + 1.0);
            found = Some(found.map_or(dot, |f| f.union(&dot)));
        }
    }
    found
}

/// Needs `pdfium.dll` (skipped without it). On a cropped page with every rotation: PDFium shows a
/// drawing where `PageGeometry` says, and our text upright inside its box.
#[test]
fn pdfium_agrees_with_the_geometry_and_shows_the_text_upright() {
    let _engine = lock_engine();
    let mut backend = match PdfiumBackend::load() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("skipped, no PDFium: {e}");
            return;
        }
    };
    let square = UserRect::new(40.0, 30.0, 70.0, 45.0);
    let view = rect(60.0, 60.0, 160.0, 90.0);
    for (i, rotate) in [0, 90, 180, 270].into_iter().enumerate() {
        let geometry = PageGeometry::new(
            UserRect::new(0.0, 0.0, 300.0, 200.0),
            Some(UserRect::new(20.0, 10.0, 280.0, 190.0)),
            Rotation::from_degrees(rotate),
        );
        let bitmap = render(
            &mut backend,
            i as u64 + 1,
            &page_file(rotate, square, Some(view)),
        );
        let (width, height) = geometry.view_size();
        assert_eq!(
            (bitmap.width, bitmap.height),
            (width as u32, height as u32),
            "{rotate}"
        );

        let inside = |r: TextRect, x: f32, y: f32| r.distance(x, y) <= 1.0;
        let expected = geometry.rect_to_view(square);
        let drawn = ink(&bitmap, |x, y| !inside(view, x, y)).expect("the square");
        let off = (drawn.x0 - expected.x0)
            .abs()
            .max((drawn.y0 - expected.y0).abs())
            .max((drawn.x1 - expected.x1).abs())
            .max((drawn.y1 - expected.y1).abs());
        assert!(off <= 1.0, "{rotate}: {drawn:?} != {expected:?}");

        let text = ink(&bitmap, |x, y| inside(view, x, y)).expect("the text");
        // Upright: a word is much wider than tall and starts at the top left of the box.
        assert!(
            text.x1 - text.x0 > 3.0 * (text.y1 - text.y0),
            "{rotate}: {text:?}"
        );
        assert!(text.x0 - view.x0 < 6.0, "{rotate}: {text:?}");
        assert!(text.y0 - view.y0 < 9.0, "{rotate}: {text:?}");
    }
}
