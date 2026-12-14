//! What a text annotation looks like in the file (#12): the embedded font and the appearance stream.
//! Pure: it only builds `lopdf` objects.
//!
//! PDF readers draw the appearance stream of an annotation, not its text, and PDFium's own streams
//! cannot show letters like `ť ľ ň`. So the stream is written here, with the user's font embedded as
//! a Type0 / CIDFontType2 font (Identity-H, with a `ToUnicode` map).
//!
//! Several annotations of one update share one font object, so the work has three steps:
//! 1. [`FontUse::add`] the text of every annotation that uses the font,
//! 2. [`FontUse::embed`] writes the font with just those glyphs (a *subset*),
//! 3. [`appearance`] writes the stream of each annotation with that font.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Arc;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};
use subsetter::GlyphRemapper;
use ttf_parser::{Face, GlyphId, Permissions, name_id};

use crate::pdf::annot::{FreeText, Line, Rotation, layout};

/// A tab is written as this many spaces.
const TAB_SPACES: usize = 4;
/// A `beginbfchar` block of a CMap may hold at most this many entries.
const CMAP_BLOCK: usize = 100;

/// Why a font cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontError {
    /// Not a font file, or a damaged one.
    Unreadable,
    /// Only TrueType outlines (`glyf`) are supported, not CFF.
    NotTrueType,
    /// Variable fonts are not supported.
    Variable,
    /// The licence flags of the font (`fsType`) do not allow it in a document.
    EmbeddingForbidden,
    /// The glyphs could not be extracted.
    Subset,
}

/// A TrueType font the program may embed.
#[derive(Clone)]
pub struct Font {
    data: Arc<Vec<u8>>,
    index: u32,
    /// PostScript name, safe to write as a PDF name.
    name: String,
    /// The licence allows to embed only the used glyphs.
    subset: bool,
}

impl std::fmt::Debug for Font {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Font({})", self.name)
    }
}

impl Font {
    /// `index` picks the face of a font collection (`.ttc`), 0 otherwise.
    pub fn new(data: Arc<Vec<u8>>, index: u32) -> Result<Self, FontError> {
        let face = Face::parse(&data, index).map_err(|_| FontError::Unreadable)?;
        if face.tables().glyf.is_none() {
            return Err(FontError::NotTrueType);
        }
        if face.is_variable() {
            return Err(FontError::Variable);
        }
        let licensed = matches!(
            face.permissions(),
            Some(Permissions::Installable | Permissions::Editable | Permissions::PreviewAndPrint)
        );
        let subset = face.is_subsetting_allowed();
        // The whole file of a collection cannot be embedded as one font.
        let whole_is_a_collection = !subset && data.starts_with(b"ttcf");
        if !licensed || !face.is_outline_embedding_allowed() || whole_is_a_collection {
            return Err(FontError::EmbeddingForbidden);
        }
        let name = postscript_name(&face);
        Ok(Self {
            data,
            index,
            name,
            subset,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The font file and the face in it (the editor on the page draws with the same font).
    pub fn file(&self) -> (&[u8], u32) {
        (&self.data, self.index)
    }

    pub(crate) fn face(&self) -> Face<'_> {
        // The same bytes and index were parsed in `new`.
        Face::parse(&self.data, self.index).expect("the font was checked when it was loaded")
    }

    /// Distance between two baselines.
    pub fn line_height(&self, size: f32) -> f32 {
        let face = self.face();
        let units =
            i32::from(face.ascender()) - i32::from(face.descender()) + i32::from(face.line_gap());
        units as f32 / f32::from(face.units_per_em()) * size
    }

    /// The line breaks of `text` in a box where a line may be `width` points wide. The widths are
    /// the rounded ones that are written into the file, so every reader agrees on them.
    pub fn layout(&self, text: &str, size: f32, width: f32) -> Vec<Line> {
        let face = self.face();
        layout(text, width, |c| {
            shown(c)
                .map(|c| thousandths(&face, glyph(&face, c)) as f32 * size / 1000.0)
                .sum()
        })
    }

    /// The width of the longest line of `text` laid out in `width` points.
    pub fn widest_line(&self, text: &str, size: f32, width: f32) -> f32 {
        let face = self.face();
        self.layout(text, size, width)
            .iter()
            .map(|line| {
                let units: i64 = text[line.start..line.end]
                    .chars()
                    .flat_map(shown)
                    .map(|c| thousandths(&face, glyph(&face, c)))
                    .sum();
                units as f32 * size / 1000.0
            })
            .fold(0.0, f32::max)
    }

    /// The characters of `text` the font has no glyph for (they show as an empty box).
    pub fn missing(&self, text: &str) -> BTreeSet<char> {
        let face = self.face();
        text.chars()
            .flat_map(shown)
            .filter(|&c| face.glyph_index(c).is_none())
            .collect()
    }
}

/// What is drawn for a character of the text: nothing for line breaks and other control characters.
fn shown(c: char) -> impl Iterator<Item = char> {
    let (c, times) = match c {
        '\t' => (' ', TAB_SPACES),
        c if c.is_control() => (c, 0),
        c => (c, 1),
    };
    std::iter::repeat_n(c, times)
}

/// Glyph 0 (`.notdef`) stands for a missing character.
fn glyph(face: &Face, c: char) -> u16 {
    face.glyph_index(c).map_or(0, |g| g.0)
}

/// A length of the font in the 1/1000 em of PDF font dictionaries.
fn scaled(face: &Face, units: i32) -> i64 {
    (f64::from(units) * 1000.0 / f64::from(face.units_per_em())).round() as i64
}

fn thousandths(face: &Face, gid: u16) -> i64 {
    let advance = face.glyph_hor_advance(GlyphId(gid)).unwrap_or(0);
    scaled(face, i32::from(advance))
}

fn postscript_name(face: &Face) -> String {
    let name = face
        .names()
        .into_iter()
        .filter(|n| n.name_id == name_id::POST_SCRIPT_NAME)
        .find_map(|n| n.to_string())
        .unwrap_or_default();
    let safe: String = name
        .chars()
        .filter(|c| c.is_ascii_graphic() && !"()<>[]{}/%#+".contains(*c))
        .collect();
    if safe.is_empty() { "Font".into() } else { safe }
}

/// The glyphs of one font that the annotations of an update need.
pub struct FontUse<'a> {
    font: &'a Font,
    /// Glyph of the font -> the character it stands for (`None`: the box of missing characters).
    glyphs: BTreeMap<u16, Option<char>>,
}

impl<'a> FontUse<'a> {
    pub fn new(font: &'a Font) -> Self {
        Self {
            font,
            glyphs: BTreeMap::from([(0, None)]),
        }
    }

    pub fn add(&mut self, text: &str) {
        let face = self.font.face();
        for c in text.chars().flat_map(shown) {
            let gid = glyph(&face, c);
            if gid != 0 {
                // Several characters may share a glyph: keep one, whatever the order of the texts.
                let kept = self.glyphs.entry(gid).or_insert(Some(c));
                *kept = kept.map(|k| k.min(c));
            }
        }
    }

    /// Adds the font objects to `doc`. The same glyphs give the same bytes every time.
    pub fn embed(self, doc: &mut Document) -> Result<EmbeddedFont, FontError> {
        let font = self.font;
        let face = font.face();
        // Glyph of the font -> glyph (= CID) in the embedded file.
        let (cids, file, name) = if font.subset {
            let mut remapper = GlyphRemapper::new();
            let cids: BTreeMap<u16, u16> = self
                .glyphs
                .keys()
                .map(|&g| (g, remapper.remap(g)))
                .collect();
            let file = subsetter::subset(&font.data, font.index, &remapper)
                .map_err(|_| FontError::Subset)?;
            let tag = subset_tag(&font.name, font.data.len(), cids.keys().copied());
            (cids, file, format!("{tag}+{}", font.name))
        } else {
            let cids = self.glyphs.keys().map(|&g| (g, g)).collect();
            (cids, font.data.to_vec(), font.name.clone())
        };

        let length = file.len() as i64;
        let file = doc.add_object(compressed(dictionary! { "Length1" => length }, file));

        let bbox = face.global_bounding_box();
        let bbox: Vec<Object> = [bbox.x_min, bbox.y_min, bbox.x_max, bbox.y_max]
            .map(|v| scaled(&face, v.into()).into())
            .to_vec();
        let mut flags = 4; // symbolic: the glyphs are addressed by number
        if face.is_monospaced() {
            flags |= 1;
        }
        if face.is_italic() {
            flags |= 64;
        }
        let ascent = scaled(&face, face.ascender().into());
        let cap_height = face
            .capital_height()
            .map_or(ascent, |v| scaled(&face, v.into()));
        // The stem width is not in a TrueType font; the usual estimate from the weight.
        let stem = 50 + i64::from(face.weight().to_number() / 65).pow(2);
        let descriptor = doc.add_object(dictionary! {
            "Type" => "FontDescriptor",
            "FontName" => name.as_str(),
            "Flags" => flags,
            "FontBBox" => bbox,
            "ItalicAngle" => face.italic_angle(),
            "Ascent" => ascent,
            "Descent" => scaled(&face, face.descender().into()),
            "CapHeight" => cap_height,
            "StemV" => stem,
            "FontFile2" => file,
        });

        let widths: Vec<Object> = cids
            .iter()
            .flat_map(|(&gid, &cid)| {
                let width = Object::Integer(thousandths(&face, gid));
                [Object::Integer(cid.into()), Object::Array(vec![width])]
            })
            .collect();
        let descendant = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "CIDFontType2",
            "BaseFont" => name.as_str(),
            "CIDSystemInfo" => dictionary! {
                "Registry" => Object::string_literal("Adobe"),
                "Ordering" => Object::string_literal("Identity"),
                "Supplement" => 0,
            },
            "FontDescriptor" => descriptor,
            "CIDToGIDMap" => "Identity",
            "W" => widths,
        });

        let characters: Vec<(u16, char)> = self
            .glyphs
            .iter()
            .filter_map(|(gid, c)| Some((cids[gid], (*c)?)))
            .collect();
        let to_unicode = doc.add_object(compressed(
            Dictionary::new(),
            to_unicode(&characters).into_bytes(),
        ));

        let id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type0",
            "BaseFont" => name.as_str(),
            "Encoding" => "Identity-H",
            "DescendantFonts" => vec![descendant.into()],
            "ToUnicode" => to_unicode,
        });
        Ok(EmbeddedFont { id, cids })
    }
}

/// A font written into the document.
pub struct EmbeddedFont {
    pub id: ObjectId,
    cids: BTreeMap<u16, u16>,
}

impl EmbeddedFont {
    /// `text` as the hexadecimal string of a `Tj` operator. Characters that were not
    /// [added](FontUse::add) show as missing.
    pub(crate) fn encode(&self, face: &Face, text: &str) -> String {
        let mut hex = String::new();
        for c in text.chars().flat_map(shown) {
            let cid = self.cids.get(&glyph(face, c)).copied().unwrap_or(0);
            let _ = write!(hex, "{cid:04X}");
        }
        hex
    }
}

/// Six capital letters that mark a subset; they differ when the glyphs differ, and (by the size of
/// the file) most likely when the font was updated.
fn subset_tag(name: &str, size: usize, glyphs: impl Iterator<Item = u16>) -> String {
    // FNV-1a: stable between runs, unlike the hashers of the standard library.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let bytes = name.bytes().chain(size.to_be_bytes());
    for byte in bytes.chain(glyphs.flat_map(u16::to_be_bytes)) {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    (0..6)
        .map(|i| char::from(b'A' + (hash / 26u64.pow(i) % 26) as u8))
        .collect()
}

fn to_unicode(characters: &[(u16, char)]) -> String {
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    for block in characters.chunks(CMAP_BLOCK) {
        let _ = writeln!(cmap, "{} beginbfchar", block.len());
        for (cid, c) in block {
            let _ = write!(cmap, "<{cid:04X}> <");
            for unit in c.encode_utf16(&mut [0; 2]) {
                let _ = write!(cmap, "{unit:04X}");
            }
            cmap.push_str(">\n");
        }
        cmap.push_str("endbfchar\n");
    }
    cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    cmap
}

pub(crate) fn compressed(dict: Dictionary, content: Vec<u8>) -> Stream {
    let mut stream = Stream::new(dict, content);
    // An uncompressed stream is just as valid.
    let _ = stream.compress();
    stream
}

pub(crate) fn colour([r, g, b]: [u8; 3]) -> String {
    let part = |v: u8| number(f32::from(v) / 255.0);
    format!("{} {} {}", part(r), part(g), part(b))
}

/// A number of a content stream: three decimals, without trailing zeros.
pub(crate) fn number(v: f32) -> String {
    let text = format!("{v:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// Adds the appearance stream of `note` to `doc` and returns it. `embedded` must come from a
/// [`FontUse`] of `font` that was given the text of the note. `rotate` is the rotation of the page.
pub fn appearance(
    doc: &mut Document,
    note: &FreeText,
    font: &Font,
    embedded: &EmbeddedFont,
    rotate: Rotation,
) -> ObjectId {
    // The size of the box as it is shown: the content is laid out upright in it.
    let width = note.rect.x1 - note.rect.x0;
    let height = note.rect.y1 - note.rect.y0;
    let (w, h) = (number(width), number(height));
    let mut content = String::from("q\n");
    // A callout: the line first, then the box at its place within the whole.
    let whole = note
        .callout
        .map_or(note.rect, |callout| callout.bounds(note.rect));
    if let Some(callout) = note.callout {
        let local =
            |(x, y): (f32, f32)| format!("{} {}", number(x - whole.x0), number(whole.y1 - y));
        let color = note.border.map_or(note.color, |b| b.color);
        let [left, right] = callout.head();
        let _ = writeln!(
            content,
            "q {} RG {} w 1 J 1 j {} m {} l {} l S {} m {} l {} l S Q",
            colour(color),
            number(crate::pdf::callout::LINE),
            local(callout.start(note.rect)),
            local(callout.knee),
            local(callout.end),
            local(left),
            local(callout.end),
            local(right),
        );
        let _ = writeln!(
            content,
            "1 0 0 1 {} {} cm",
            number(note.rect.x0 - whole.x0),
            number(whole.y1 - note.rect.y1)
        );
    }
    if let Some(fill) = note.fill {
        let _ = writeln!(content, "{} rg 0 0 {w} {h} re f", colour(fill));
    }
    if let Some(border) = note.border.filter(|b| b.width > 0.0) {
        let line = border.width;
        let _ = writeln!(
            content,
            "{} RG {} w {} {} {} {} re S",
            colour(border.color),
            number(line),
            number(line / 2.0),
            number(line / 2.0),
            number(width - line),
            number(height - line),
        );
    }
    // Text that does not fit is cut at the edge of the box.
    let _ = writeln!(content, "0 0 {w} {h} re W n");
    let _ = writeln!(
        content,
        "BT\n/F1 {} Tf\n{} rg",
        number(note.size),
        colour(note.color)
    );
    let face = font.face();
    let ascent = f32::from(face.ascender()) / f32::from(face.units_per_em()) * note.size;
    let x = number(note.inset());
    let mut baseline = height - note.inset() - ascent;
    for line in font.layout(&note.text, note.size, note.text_width()) {
        let hex = embedded.encode(&face, &note.text[line.start..line.end]);
        if !hex.is_empty() {
            let _ = writeln!(content, "1 0 0 1 {x} {} Tm <{hex}> Tj", number(baseline));
        }
        baseline -= font.line_height(note.size);
    }
    content.push_str("ET\nQ\n");

    let matrix: Vec<Object> = rotate.matrix().map(Object::Integer).to_vec();
    doc.add_object(compressed(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![
                0.into(),
                0.into(),
                (whole.x1 - whole.x0).into(),
                (whole.y1 - whole.y0).into(),
            ],
            "Matrix" => matrix,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => embedded.id } },
        },
        content.into_bytes(),
    ))
}

#[cfg(test)]
#[path = "appearance_tests.rs"]
mod tests;
