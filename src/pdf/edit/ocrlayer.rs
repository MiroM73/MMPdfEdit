//! The invisible text layer of recognised pages (#20): the scan stays as it is and every word
//! the OCR found is written again as text in render mode 3 (neither filled nor stroked), at the
//! place and the width of the word on the picture. Find, Select Text and Copy then work.
//!
//! Applied by `clean_with` to the loaded document, so one load and one write (the encryption
//! of the file included) cover it. Pure: no engine, no rendering.

use std::collections::HashMap;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use super::EditError;
use super::pages::inherited_raw;
use crate::ocr::OcrPage;
use crate::pdf::annot::PageGeometry;
use crate::pdf::edit_parse::page_geometry;

/// The codes a simple font can have: 1-255 (0 is left out).
const CODES: usize = 255;
/// The width of every glyph of the font (1/1000 of the font size): the text is stretched to the
/// word with `Tz`, so this only has to be the same for all glyphs.
const GLYPH_WIDTH: i64 = 500;

/// The recognised pages: the page (0-based, as shown) and what was found on it.
pub type Layers = [(usize, OcrPage)];

/// The characters of the fonts of the layer: a simple font has 255 codes, so a document with more
/// distinct characters gets more fonts.
#[derive(Default)]
struct Fonts {
    /// For every font: the characters by code - 1.
    chars: Vec<Vec<char>>,
    /// Where a character is: (font, code).
    index: HashMap<char, (usize, u8)>,
}

impl Fonts {
    fn code(&mut self, ch: char) -> (usize, u8) {
        if let Some(&found) = self.index.get(&ch) {
            return found;
        }
        if self.chars.last().is_none_or(|f| f.len() >= CODES) {
            self.chars.push(Vec::new());
        }
        let font = self.chars.len() - 1;
        self.chars[font].push(ch);
        let code = self.chars[font].len() as u8;
        self.index.insert(ch, (font, code));
        (font, code)
    }
}

/// A font object with the characters it has: `/ToUnicode` tells what each code is.
fn font_object(doc: &mut Document, chars: &[char], number: usize) -> ObjectId {
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<00> <FF>\nendcodespacerange\n",
    );
    for block in chars.chunks(100).enumerate() {
        let (n, block) = block;
        cmap.push_str(&format!("{} beginbfchar\n", block.len()));
        for (i, ch) in block.iter().enumerate() {
            let code = n * 100 + i + 1;
            let mut utf16 = [0u16; 2];
            let hex: String = ch
                .encode_utf16(&mut utf16)
                .iter()
                .map(|u| format!("{u:04X}"))
                .collect();
            cmap.push_str(&format!("<{code:02X}> <{hex}>\n"));
        }
        cmap.push_str("endbfchar\n");
    }
    cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    let to_unicode = doc.add_object(Stream::new(Dictionary::new(), cmap.into_bytes()));
    let descriptor = doc.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => format!("MMPdfEditOcr{number}"),
        "Flags" => 32,
        "FontBBox" => vec![0.into(), (-200).into(), 1000.into(), 800.into()],
        "ItalicAngle" => 0,
        "Ascent" => 800,
        "Descent" => -200,
        "CapHeight" => 700,
        "StemV" => 80,
    });
    // Every code is the glyph "H" of whatever font PDFium puts in its place: a code without a
    // glyph has an empty box, and a text object without one is dropped from the page text when
    // the text runs along an axis other than x. The glyph is never seen (render mode 3); the
    // characters are told by /ToUnicode.
    let mut differences = vec![Object::Integer(1)];
    differences.extend(std::iter::repeat_n(
        Object::Name(b"H".to_vec()),
        chars.len(),
    ));
    let encoding = dictionary! {
        "Type" => "Encoding",
        "Differences" => differences,
    };
    doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "Encoding" => encoding,
        "BaseFont" => format!("MMPdfEditOcr{number}"),
        "FirstChar" => 0,
        "LastChar" => 255,
        "Widths" => vec![Object::Integer(GLYPH_WIDTH); 256],
        "FontDescriptor" => descriptor,
        "ToUnicode" => to_unicode,
    })
}

/// A string of codes for `Tj`.
fn hex_string(codes: &[u8]) -> String {
    let hex: String = codes.iter().map(|c| format!("{c:02X}")).collect();
    format!("<{hex}>")
}

/// A number for a content stream.
fn n(value: f32) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-" || text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// The content of one page's layer: one text object per line, a word at a time. Characters get
/// their codes from `fonts`; the fonts the page needs come back with it.
fn page_layer(page: &OcrPage, geometry: PageGeometry, fonts: &mut Fonts) -> (String, Vec<usize>) {
    let (view_w, view_h) = geometry.view_size();
    // Points per pixel.
    let (sx, sy) = (
        view_w / page.width.max(1) as f32,
        view_h / page.height.max(1) as f32,
    );
    // Where the view's right (x) and up (y) go in user space.
    let origin = geometry.to_user(0.0, 0.0);
    let right = geometry.to_user(1.0, 0.0);
    let down = geometry.to_user(0.0, 1.0);
    let ex = (right.0 - origin.0, right.1 - origin.1);
    let ey = (origin.0 - down.0, origin.1 - down.1);
    let mut out = String::from("q\nBT\n3 Tr\n");
    let mut used = Vec::new();
    for line in &page.lines {
        let words: Vec<_> = line
            .words
            .iter()
            .filter(|w| !w.text.trim().is_empty() && w.w > 0.0 && w.h > 0.0)
            .collect();
        for (i, word) in words.iter().enumerate() {
            let size = word.h * sy;
            let chars: Vec<char> = word.text.chars().filter(|c| !c.is_control()).collect();
            if chars.is_empty() || size <= 0.0 {
                continue;
            }
            // A space after every word but the last of the line: Find and Copy see two words.
            let mut coded: Vec<(usize, u8)> = chars.iter().map(|&c| fonts.code(c)).collect();
            if i + 1 < words.len() {
                coded.push(fonts.code(' '));
            }
            // A word is in one font: the font of its first character takes them all, and a
            // character the font does not have is a space.
            let font = coded[0].0;
            let codes: Vec<u8> = coded
                .iter()
                .map(|&(f, c)| if f == font { c } else { fonts.code(' ').1 })
                .collect();
            if !used.contains(&font) {
                used.push(font);
            }
            let glyphs = chars.len() as f32;
            let natural = glyphs * GLYPH_WIDTH as f32 / 1000.0 * size;
            let scale = (word.w * sx / natural * 100.0).clamp(1.0, 10_000.0);
            // The baseline: a fifth of the box above its bottom.
            let (vx, vy) = (word.x * sx, (word.y + word.h) * sy - size * 0.2);
            let (ux, uy) = geometry.to_user(vx, vy);
            out.push_str(&format!(
                "/OcrF{font} {} Tf {} Tz {} {} {} {} {} {} Tm {} Tj\n",
                n(size),
                n(scale),
                n(ex.0),
                n(ex.1),
                n(ey.0),
                n(ey.1),
                n(ux),
                n(uy),
                hex_string(&codes)
            ));
        }
    }
    out.push_str("ET\nQ\n");
    (out, used)
}

/// A name that the resources of a page do not have yet.
fn free_name(font_dict: &Dictionary, wanted: &str) -> String {
    let mut name = wanted.to_owned();
    let mut n = 0;
    while font_dict.has(name.as_bytes()) {
        n += 1;
        name = format!("{wanted}_{n}");
    }
    name
}

/// The resources of a page as a dictionary of its own (inherited or shared ones are copied).
fn own_resources(doc: &Document, page: &Dictionary) -> Dictionary {
    let object = match inherited_raw(doc, page, b"Resources") {
        Some(Object::Reference(id)) => doc.get_object(id).ok().cloned(),
        other => other,
    };
    match object {
        Some(Object::Dictionary(d)) => d,
        _ => Dictionary::new(),
    }
}

/// Whether the content of a page shows text (an operator `Tj`, `TJ`, `'` or `"`): a page that
/// does has its text already, and a second layer would double every hit of Find.
pub fn page_has_text(doc: &Document, page: ObjectId) -> bool {
    let Ok(content) = doc.get_page_content_with_limit(page, 64 << 20) else {
        return false;
    };
    let ends = |b: u8| matches!(b, b')' | b']' | b'>' | b' ' | b'\n' | b'\r' | b'\t');
    content
        .windows(3)
        .any(|w| ends(w[0]) && (w[1] == b'T' && (w[2] == b'j' || w[2] == b'J')))
        && content.windows(2).any(|w| w == b"BT")
}

/// Puts the layers on their pages. `layers` names pages as shown (0-based). Pages that have text
/// already are left as they are; how many they were comes back.
pub fn add_text_layer(doc: &mut Document, layers: &Layers) -> Result<usize, EditError> {
    if layers.iter().all(|(_, page)| page.is_empty()) {
        return Ok(0);
    }
    let mut skipped = 0;
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let mut fonts = Fonts::default();
    let q = doc.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
    let big_q = doc.add_object(Stream::new(Dictionary::new(), b"Q\n".to_vec()));
    // The content of every page and the fonts it uses; the font objects come last.
    let mut work: Vec<(ObjectId, String, Vec<usize>)> = Vec::new();
    for (index, recognised) in layers {
        let id = *pages.get(*index).ok_or(EditError::NoSuchTarget)?;
        if recognised.is_empty() {
            continue;
        }
        if page_has_text(doc, id) {
            skipped += 1;
            continue;
        }
        let page = doc
            .get_dictionary(id)
            .map_err(|_| EditError::NoSuchTarget)?;
        let geometry = page_geometry(doc, page);
        let (content, used) = page_layer(recognised, geometry, &mut fonts);
        work.push((id, content, used));
    }
    let font_ids: Vec<ObjectId> = fonts
        .chars
        .iter()
        .enumerate()
        .map(|(number, chars)| font_object(doc, chars, number))
        .collect();
    for (id, content, used) in work {
        let layer = doc.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
        let page = doc
            .get_dictionary(id)
            .map_err(|_| EditError::NoSuchTarget)?;
        // The original content, between `q` and `Q` so that it cannot leave a state behind.
        let mut contents = vec![Object::Reference(q)];
        match page.get(b"Contents") {
            Ok(Object::Array(parts)) => contents.extend(parts.iter().cloned()),
            Ok(Object::Reference(r)) => match doc.get_object(*r) {
                Ok(Object::Array(parts)) => contents.extend(parts.iter().cloned()),
                _ => contents.push(Object::Reference(*r)),
            },
            _ => {}
        }
        contents.push(Object::Reference(big_q));
        contents.push(Object::Reference(layer));
        // The resources: a copy with the fonts of the layer under names that are free.
        let mut resources = own_resources(doc, page);
        let mut font_dict = match resources.get(b"Font") {
            Ok(Object::Dictionary(d)) => d.clone(),
            Ok(Object::Reference(r)) => doc.get_dictionary(*r).cloned().unwrap_or_default(),
            _ => Dictionary::new(),
        };
        let mut content = String::from_utf8_lossy(&stream_text(doc, layer)).into_owned();
        for font in used {
            let name = free_name(&font_dict, &format!("OcrF{font}"));
            font_dict.set(name.as_bytes(), Object::Reference(font_ids[font]));
            if name != format!("OcrF{font}") {
                content = content.replace(&format!("/OcrF{font} "), &format!("/{name} "));
            }
        }
        resources.set("Font", font_dict);
        if let Ok(Object::Stream(stream)) = doc.get_object_mut(layer) {
            stream.set_content(content.into_bytes());
        }
        let page = doc
            .get_dictionary_mut(id)
            .map_err(|_| EditError::NoSuchTarget)?;
        page.set("Contents", contents);
        page.set("Resources", resources);
    }
    Ok(skipped)
}

fn stream_text(doc: &Document, id: ObjectId) -> Vec<u8> {
    match doc.get_object(id) {
        Ok(Object::Stream(s)) => s.content.clone(),
        _ => Vec::new(),
    }
}
