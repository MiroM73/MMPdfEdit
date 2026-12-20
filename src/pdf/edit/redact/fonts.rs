//! What redaction has to know of a font (#108): how far each code moves the text and where its
//! glyph can be. Nothing is guessed: a font whose advances are not certain says so, and the text
//! written with it is treated as "may be anywhere along its line".

use lopdf::{Dictionary, Document, Object};

use super::geom::{Matrix, Rect};
use crate::pdf::edit_parse::{get, number, numbers, resolve};

/// A glyph narrower than this (in em) says nothing about the place of its ink: an accent drawn
/// over the letter before it has no width at all.
const NARROW: f64 = 0.12;
/// How far the ink of such a glyph may be from its origin.
const LOOSE: f64 = 0.5;
/// Ascent and descent when the font has none that make sense.
const ASCENT: f64 = 0.95;
const DESCENT: f64 = -0.25;
/// The widest a glyph is taken for when the font does not say.
const WIDEST: f64 = 3.0;
/// The most widths read from one `/W`.
const MAX_WIDTHS: usize = 1 << 20;
/// A code of a composite font that `/W` does not name.
const UNSET: f32 = f32::INFINITY;

enum Widths {
    /// By code; `None`: the file does not say.
    Simple(Box<[Option<f64>; 256]>),
    /// Two-byte codes that are the CIDs (`Identity-H`), as far as `/W` goes, and the width of all
    /// others. No number: the file says two things.
    Wide(Vec<f32>, f32),
    Unknown,
}

pub struct Font {
    widths: Widths,
    /// Ascent and descent (in em).
    band: (f64, f64),
    /// Type 3: where its glyphs can be, in the units of the text.
    drawn: Option<Rect>,
    /// The widest glyph, for text whose codes are not understood.
    pub widest: f64,
    /// The text may run in another direction.
    pub vertical: bool,
    /// Nobody knows how large its glyphs are.
    pub wild: bool,
}

/// One code of a string.
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    /// How many bytes it has.
    pub bytes: usize,
    /// The advance for a font size of 1.
    pub width: f64,
    /// Word spacing applies.
    pub space: bool,
}

impl Font {
    /// A font of which nothing is known.
    pub fn unknown() -> Self {
        Font {
            widths: Widths::Unknown,
            band: (ASCENT, DESCENT),
            drawn: None,
            widest: WIDEST,
            vertical: true,
            wild: false,
        }
    }

    /// How much work it was to read.
    pub fn cost(&self) -> usize {
        match &self.widths {
            Widths::Wide(widths, _) => 100 + widths.len(),
            _ => 100,
        }
    }

    pub fn read(doc: &Document, dict: &Dictionary) -> Self {
        let kind = get(doc, dict, b"Subtype").and_then(|o| o.as_name().ok());
        match kind {
            Some(b"Type1" | b"MMType1" | b"TrueType") => Self::simple(doc, dict),
            Some(b"Type0") => Self::composite(doc, dict).unwrap_or_else(Self::unknown),
            Some(b"Type3") => Self::drawn(doc, dict).unwrap_or_else(|| Font {
                wild: true,
                ..Self::unknown()
            }),
            _ => Self::unknown(),
        }
    }

    fn simple(doc: &Document, dict: &Dictionary) -> Self {
        let descriptor = get(doc, dict, b"FontDescriptor").and_then(|o| o.as_dict().ok());
        let mut widths = Box::new([None; 256]);
        if dict.has(b"Widths") {
            read_widths(doc, dict, 1.0 / 1000.0, &mut widths);
            let missing = descriptor
                .and_then(|d| d.get(b"MissingWidth").ok())
                .and_then(|o| number(doc, o))
                .map(|w| f64::from(w) / 1000.0);
            for width in widths.iter_mut() {
                *width = width.or(missing);
            }
            beyond_last(doc, dict, &mut widths);
        } else if !descriptor.is_some_and(|d| {
            let files = [&b"FontFile"[..], b"FontFile2", b"FontFile3"];
            files.iter().any(|key| d.has(key))
        }) {
            // One in the file may have the name of a standard font and other widths.
            standard_widths(doc, dict, &mut widths);
        }
        Font {
            widths: Widths::Simple(widths),
            band: band(doc, descriptor),
            drawn: None,
            widest: WIDEST,
            vertical: false,
            wild: false,
        }
    }

    fn composite(doc: &Document, dict: &Dictionary) -> Option<Self> {
        let encoding = get(doc, dict, b"Encoding")?.as_name().ok()?;
        let list = get(doc, dict, b"DescendantFonts")?.as_array().ok()?;
        let font = resolve(doc, list.first()?)?.as_dict().ok()?;
        let default = match font.get(b"DW") {
            Ok(o) => number(doc, o)?,
            Err(_) => 1000.0,
        };
        let default = default / 1000.0;
        let mut widths: Vec<f32> = Vec::new();
        // Of two widths for one CID some programs take the first and others the last.
        let mut set = |cid: usize, width: f32| -> Option<()> {
            if cid > usize::from(u16::MAX) {
                return None;
            }
            if widths.len() <= cid {
                widths.resize(cid + 1, UNSET);
            }
            let slot = &mut widths[cid];
            *slot = if *slot == UNSET || *slot == width {
                width
            } else {
                f32::NAN
            };
            Some(())
        };
        if let Some(list) = get(doc, font, b"W") {
            let list = list.as_array().ok()?;
            let mut left = MAX_WIDTHS;
            let mut at = 0;
            let code = |o: &Object| {
                let code = number(doc, o).filter(|v| (0.0..65_536.0).contains(v))?;
                Some(code as usize)
            };
            while at < list.len() {
                let first = code(&list[at])?;
                let second = resolve(doc, list.get(at + 1)?)?;
                if let Ok(run) = second.as_array() {
                    left = left.checked_sub(run.len())?;
                    for (i, width) in run.iter().enumerate() {
                        set(first + i, number(doc, width)? / 1000.0)?;
                    }
                    at += 2;
                } else {
                    let last = code(second)?;
                    let width = number(doc, list.get(at + 2)?)? / 1000.0;
                    left = left.checked_sub((last + 1).checked_sub(first)?)?;
                    for cid in first..=last {
                        set(cid, width)?;
                    }
                    at += 3;
                }
            }
        }
        let descriptor = get(doc, font, b"FontDescriptor").and_then(|o| o.as_dict().ok());
        let known = widths.iter().filter(|w| w.is_finite());
        let widest = known.fold(default.abs().max(1.0), |m, w| m.max(w.abs()));
        // The predefined encodings end with the direction they write in. Which glyph a code is
        // is only known for the simplest one.
        let simple = encoding == b"Identity-H";
        Some(Font {
            widths: if simple {
                Widths::Wide(widths, default)
            } else {
                Widths::Unknown
            },
            band: band(doc, descriptor),
            drawn: None,
            widest: widest.into(),
            vertical: !encoding.ends_with(b"H"),
            wild: false,
        })
    }

    /// A Type 3 font: its glyphs are drawings. They are never rewritten, only placed.
    fn drawn(doc: &Document, dict: &Dictionary) -> Option<Self> {
        let matrix: [f32; 6] = numbers(doc, dict.get(b"FontMatrix").ok()?)?
            .try_into()
            .ok()?;
        let matrix = Matrix(matrix.map(f64::from));
        if matrix.0[1] != 0.0 || !matrix.is_finite() {
            return None;
        }
        let bounds: [f32; 4] = numbers(doc, dict.get(b"FontBBox").ok()?)?.try_into().ok()?;
        let [a, b, c, d] = bounds.map(f64::from);
        let bounds = Rect::of(&matrix.quad(Rect::new(a, b, c, d)))?;
        let (w, h) = (bounds.x1 - bounds.x0, bounds.y1 - bounds.y0);
        // Many files leave the box empty; then nobody knows how large a glyph is.
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        let mut widths = Box::new([None; 256]);
        read_widths(doc, dict, matrix.0[0], &mut widths);
        beyond_last(doc, dict, &mut widths);
        // A width of nothing: some programs take the one the drawing of the glyph states.
        for width in widths.iter_mut() {
            *width = width.filter(|w| *w != 0.0);
        }
        Some(Font {
            widths: Widths::Simple(widths),
            band: (ASCENT, DESCENT),
            // Nothing cuts a glyph to the box the font claims.
            drawn: Some(bounds.grown(w.max(h))),
            widest: WIDEST,
            vertical: false,
            wild: false,
        })
    }

    pub fn is_drawn(&self) -> bool {
        self.drawn.is_some()
    }

    /// The glyphs of a string; `None` when the advance of one of them is not certain.
    pub fn glyphs(&self, text: &[u8]) -> Option<Vec<Glyph>> {
        let sane = |w: f64| (w.is_finite() && w.abs() <= 100.0).then_some(w);
        match &self.widths {
            Widths::Simple(widths) => text
                .iter()
                .map(|&code| {
                    Some(Glyph {
                        bytes: 1,
                        width: sane(widths[usize::from(code)]?)?,
                        space: code == 32,
                    })
                })
                .collect(),
            Widths::Wide(widths, default) => {
                let (codes, rest) = text.as_chunks::<2>();
                if !rest.is_empty() {
                    return None;
                }
                codes
                    .iter()
                    .map(|&code| {
                        let cid = usize::from(u16::from_be_bytes(code));
                        let width = widths.get(cid).filter(|w| **w != UNSET);
                        Some(Glyph {
                            bytes: 2,
                            width: sane(f64::from(*width.unwrap_or(default)))?,
                            // Only the single-byte code 32 is a word space.
                            space: false,
                        })
                    })
                    .collect()
            }
            Widths::Unknown => None,
        }
    }

    /// Where the ink of a glyph can be, for a font size of 1.
    pub fn cell(&self, width: f64) -> Rect {
        if let Some(cell) = self.drawn {
            return cell;
        }
        let (top, bottom) = self.band;
        if width.abs() < NARROW {
            return Rect::new(-LOOSE, bottom, LOOSE, top);
        }
        Rect::new(0.0, bottom, width, top)
    }
}

/// `/FirstChar` and `/Widths`.
fn read_widths(doc: &Document, dict: &Dictionary, unit: f64, widths: &mut [Option<f64>; 256]) {
    let first = match dict.get(b"FirstChar") {
        Ok(o) => number(doc, o)
            .filter(|v| (0.0..256.0).contains(v))
            .map(|v| v as usize),
        Err(_) => Some(0),
    };
    let list = get(doc, dict, b"Widths").and_then(|o| o.as_array().ok());
    let (Some(first), Some(list)) = (first, list) else {
        return;
    };
    for (slot, width) in widths.iter_mut().skip(first).zip(list) {
        *slot = number(doc, width).map(|w| f64::from(w) * unit);
    }
}

/// Widths of codes after `/LastChar` count for some programs only.
fn beyond_last(doc: &Document, dict: &Dictionary, widths: &mut [Option<f64>; 256]) {
    let Ok(last) = dict.get(b"LastChar") else {
        return;
    };
    let last = number(doc, last).map_or(0, |v| v.clamp(0.0, 255.0) as usize);
    let first = dict.get(b"FirstChar").ok().and_then(|o| number(doc, o));
    let count = get(doc, dict, b"Widths").and_then(|o| Some(o.as_array().ok()?.len()));
    let end = first.unwrap_or(0.0).max(0.0) as usize + count.unwrap_or(0);
    if last + 1 < end {
        widths[(last + 1).min(256)..end.min(256)].fill(None);
    }
}

/// Ascent and descent in em. What the font says counts when it makes sense; some fonts say 0 or
/// the height of the whole family of scripts.
fn band(doc: &Document, descriptor: Option<&Dictionary>) -> (f64, f64) {
    let value = |key: &[u8]| {
        descriptor
            .and_then(|d| d.get(key).ok())
            .and_then(|o| number(doc, o))
            .map(|v| f64::from(v) / 1000.0)
    };
    let ascent = match value(b"Ascent") {
        Some(a) if (0.5..=1.3).contains(&a) => a.max(0.75),
        Some(a) if a > 1.3 => 1.3,
        _ => ASCENT,
    };
    // Some programs write the descent without its sign.
    let descent = match value(b"Descent").map(|d| -d.abs()) {
        Some(d) if (-0.6..=-0.1).contains(&d) => d.min(-0.2),
        Some(d) if d < -0.6 => -0.6,
        _ => DESCENT,
    };
    (ascent, descent)
}

/// The widths of one of the standard 14 fonts, which a file need not write.
fn standard_widths(doc: &Document, dict: &Dictionary, widths: &mut [Option<f64>; 256]) {
    let Some(name) = get(doc, dict, b"BaseFont").and_then(|o| o.as_name().ok()) else {
        return;
    };
    let table = match name {
        b"Helvetica" | b"Helvetica-Oblique" | b"Arial" | b"ArialMT" | b"Arial-ItalicMT" => {
            &HELVETICA
        }
        b"Helvetica-Bold" | b"Helvetica-BoldOblique" | b"Arial-BoldMT" | b"Arial-BoldItalicMT" => {
            &HELVETICA_BOLD
        }
        b"Times-Roman" | b"TimesNewRomanPSMT" => &TIMES,
        b"Times-Bold" | b"TimesNewRomanPS-BoldMT" => &TIMES_BOLD,
        b"Times-Italic" | b"TimesNewRomanPS-ItalicMT" => &TIMES_ITALIC,
        b"Times-BoldItalic" | b"TimesNewRomanPS-BoldItalicMT" => &TIMES_BOLD_ITALIC,
        b"Courier"
        | b"Courier-Bold"
        | b"Courier-Oblique"
        | b"Courier-BoldOblique"
        | b"CourierNewPSMT" => {
            widths.fill(Some(0.6));
            return;
        }
        _ => return,
    };
    // By the code of Windows-1252.
    let width = |code: u8| match table.get(usize::from(code).checked_sub(32)?) {
        Some(&w) if w > 0 => Some(f64::from(w) / 1000.0),
        _ => None,
    };
    let encoding = get(doc, dict, b"Encoding");
    let base = match encoding {
        Some(Object::Dictionary(d)) => get(doc, d, b"BaseEncoding"),
        other => other,
    };
    let windows = base.and_then(|o| o.as_name().ok()) == Some(b"WinAnsiEncoding");
    for code in 32..=255u8 {
        widths[usize::from(code)] = match code {
            _ if windows => width(code),
            // The encoding of the font itself has curved quotes here; above ASCII the encodings
            // have little in common.
            39 => width(0x92),
            96 => width(0x91),
            32..=126 => width(code),
            _ => None,
        };
    }
    let differences = encoding
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| get(doc, d, b"Differences"))
        .and_then(|o| o.as_array().ok());
    let mut code = 0usize;
    for item in differences.into_iter().flatten() {
        match resolve(doc, item) {
            Some(Object::Integer(v)) => code = usize::try_from(*v).unwrap_or(256),
            Some(Object::Name(name)) => {
                if let Some(slot) = widths.get_mut(code) {
                    *slot = ascii_of(name).and_then(width);
                }
                code += 1;
            }
            _ => {}
        }
    }
}

/// The ASCII character of a glyph name. Others are not needed: a font with them has `/Widths`, or
/// its text is of uncertain width.
fn ascii_of(name: &[u8]) -> Option<u8> {
    const NAMES: [(&[u8], u8); 42] = [
        (b"space", b' '),
        (b"exclam", b'!'),
        (b"quotedbl", b'"'),
        (b"numbersign", b'#'),
        (b"dollar", b'$'),
        (b"percent", b'%'),
        (b"ampersand", b'&'),
        (b"quotesingle", b'\''),
        (b"parenleft", b'('),
        (b"parenright", b')'),
        (b"asterisk", b'*'),
        (b"plus", b'+'),
        (b"comma", b','),
        (b"hyphen", b'-'),
        (b"period", b'.'),
        (b"slash", b'/'),
        (b"zero", b'0'),
        (b"one", b'1'),
        (b"two", b'2'),
        (b"three", b'3'),
        (b"four", b'4'),
        (b"five", b'5'),
        (b"six", b'6'),
        (b"seven", b'7'),
        (b"eight", b'8'),
        (b"nine", b'9'),
        (b"colon", b':'),
        (b"semicolon", b';'),
        (b"less", b'<'),
        (b"equal", b'='),
        (b"greater", b'>'),
        (b"question", b'?'),
        (b"at", b'@'),
        (b"bracketleft", b'['),
        (b"backslash", b'\\'),
        (b"bracketright", b']'),
        (b"asciicircum", b'^'),
        (b"underscore", b'_'),
        (b"grave", b'`'),
        (b"braceleft", b'{'),
        (b"bar", b'|'),
        (b"braceright", b'}'),
    ];
    match name {
        [letter] if letter.is_ascii_alphabetic() => Some(*letter),
        b"asciitilde" => Some(b'~'),
        _ => NAMES.iter().find(|(n, _)| *n == name).map(|(_, c)| *c),
    }
}

// The widths of the standard fonts by the codes 32 to 255 of Windows-1252, in 1/1000 of an em (0:
// no character). Taken from Arial and Times New Roman, which were made with the same metrics.

#[rustfmt::skip]
const HELVETICA: [u16; 224] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278,
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556,
    1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778,
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556,
    333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556,
    556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584, 0,
    556, 0, 222, 556, 333, 1000, 556, 556, 333, 1000, 667, 333, 1000, 0, 611, 0,
    0, 222, 222, 333, 333, 350, 556, 1000, 333, 1000, 500, 333, 944, 0, 500, 667,
    278, 333, 556, 556, 556, 556, 260, 556, 333, 737, 370, 556, 584, 333, 737, 552,
    400, 549, 333, 333, 333, 576, 537, 333, 333, 333, 365, 556, 834, 834, 834, 611,
    667, 667, 667, 667, 667, 667, 1000, 722, 667, 667, 667, 667, 278, 278, 278, 278,
    722, 722, 778, 778, 778, 778, 778, 584, 778, 722, 722, 722, 722, 667, 667, 611,
    556, 556, 556, 556, 556, 556, 889, 500, 556, 556, 556, 556, 278, 278, 278, 278,
    556, 556, 556, 556, 556, 556, 556, 549, 611, 556, 556, 556, 556, 500, 556, 500,
];
#[rustfmt::skip]
const HELVETICA_BOLD: [u16; 224] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278,
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611,
    975, 722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778,
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 333, 278, 333, 584, 556,
    333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611,
    611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584, 0,
    556, 0, 278, 556, 500, 1000, 556, 556, 333, 1000, 667, 333, 1000, 0, 611, 0,
    0, 278, 278, 500, 500, 350, 556, 1000, 333, 1000, 556, 333, 944, 0, 500, 667,
    278, 333, 556, 556, 556, 556, 280, 556, 333, 737, 370, 556, 584, 333, 737, 552,
    400, 549, 333, 333, 333, 576, 556, 333, 333, 333, 365, 556, 834, 834, 834, 611,
    722, 722, 722, 722, 722, 722, 1000, 722, 667, 667, 667, 667, 278, 278, 278, 278,
    722, 722, 778, 778, 778, 778, 778, 584, 778, 722, 722, 722, 722, 667, 667, 611,
    556, 556, 556, 556, 556, 556, 889, 556, 556, 556, 556, 556, 278, 278, 278, 278,
    611, 611, 611, 611, 611, 611, 611, 549, 611, 611, 611, 611, 611, 556, 611, 556,
];
#[rustfmt::skip]
const TIMES: [u16; 224] = [
    250, 333, 408, 500, 500, 833, 778, 180, 333, 333, 500, 564, 250, 333, 250, 278,
    500, 500, 500, 500, 500, 500, 500, 500, 500, 500, 278, 278, 564, 564, 564, 444,
    921, 722, 667, 667, 722, 611, 556, 722, 722, 333, 389, 722, 611, 889, 722, 722,
    556, 722, 667, 556, 611, 722, 722, 944, 722, 722, 611, 333, 278, 333, 469, 500,
    333, 444, 500, 444, 500, 444, 333, 500, 500, 278, 278, 500, 278, 778, 500, 500,
    500, 500, 333, 389, 278, 500, 500, 722, 500, 500, 444, 480, 200, 480, 541, 0,
    500, 0, 333, 500, 444, 1000, 500, 500, 333, 1000, 556, 333, 889, 0, 611, 0,
    0, 333, 333, 444, 444, 350, 500, 1000, 333, 980, 389, 333, 722, 0, 444, 722,
    250, 333, 500, 500, 500, 500, 200, 500, 333, 760, 276, 500, 564, 333, 760, 500,
    400, 549, 300, 300, 333, 576, 453, 333, 333, 300, 310, 500, 750, 750, 750, 444,
    722, 722, 722, 722, 722, 722, 889, 667, 611, 611, 611, 611, 333, 333, 333, 333,
    722, 722, 722, 722, 722, 722, 722, 564, 722, 722, 722, 722, 722, 722, 556, 500,
    444, 444, 444, 444, 444, 444, 667, 444, 444, 444, 444, 444, 278, 278, 278, 278,
    500, 500, 500, 500, 500, 500, 500, 549, 500, 500, 500, 500, 500, 500, 500, 500,
];
#[rustfmt::skip]
const TIMES_BOLD: [u16; 224] = [
    250, 333, 555, 500, 500, 1000, 833, 278, 333, 333, 500, 570, 250, 333, 250, 278,
    500, 500, 500, 500, 500, 500, 500, 500, 500, 500, 333, 333, 570, 570, 570, 500,
    930, 722, 667, 722, 722, 667, 611, 778, 778, 389, 500, 778, 667, 944, 722, 778,
    611, 778, 722, 556, 667, 722, 722, 1000, 722, 722, 667, 333, 278, 333, 581, 500,
    333, 500, 556, 444, 556, 444, 333, 500, 556, 278, 333, 556, 278, 833, 556, 500,
    556, 556, 444, 389, 333, 556, 500, 722, 500, 500, 444, 394, 220, 394, 520, 0,
    500, 0, 333, 500, 500, 1000, 500, 500, 333, 1000, 556, 333, 1000, 0, 667, 0,
    0, 333, 333, 500, 500, 350, 500, 1000, 333, 1000, 389, 333, 722, 0, 444, 722,
    250, 333, 500, 500, 500, 500, 220, 500, 333, 747, 300, 500, 570, 333, 747, 500,
    400, 549, 300, 300, 333, 576, 540, 333, 333, 300, 330, 500, 750, 750, 750, 500,
    722, 722, 722, 722, 722, 722, 1000, 722, 667, 667, 667, 667, 389, 389, 389, 389,
    722, 722, 778, 778, 778, 778, 778, 570, 778, 722, 722, 722, 722, 722, 611, 556,
    500, 500, 500, 500, 500, 500, 722, 444, 444, 444, 444, 444, 278, 278, 278, 278,
    500, 556, 500, 500, 500, 500, 500, 549, 500, 556, 556, 556, 556, 500, 556, 500,
];
#[rustfmt::skip]
const TIMES_ITALIC: [u16; 224] = [
    250, 333, 420, 500, 500, 833, 778, 214, 333, 333, 500, 675, 250, 333, 250, 278,
    500, 500, 500, 500, 500, 500, 500, 500, 500, 500, 333, 333, 675, 675, 675, 500,
    920, 611, 611, 667, 722, 611, 611, 722, 722, 333, 444, 667, 556, 833, 667, 722,
    611, 722, 611, 500, 556, 722, 611, 833, 611, 556, 556, 389, 278, 389, 422, 500,
    333, 500, 500, 444, 500, 444, 278, 500, 500, 278, 278, 444, 278, 722, 500, 500,
    500, 500, 389, 389, 278, 500, 444, 667, 444, 444, 389, 400, 275, 400, 541, 0,
    500, 0, 333, 500, 556, 889, 500, 500, 333, 1000, 500, 333, 944, 0, 556, 0,
    0, 333, 333, 556, 556, 350, 500, 889, 333, 980, 389, 333, 667, 0, 389, 556,
    250, 389, 500, 500, 500, 500, 275, 500, 333, 760, 276, 500, 675, 333, 760, 500,
    400, 549, 300, 300, 333, 576, 523, 250, 333, 300, 310, 500, 750, 750, 750, 500,
    611, 611, 611, 611, 611, 611, 889, 667, 611, 611, 611, 611, 333, 333, 333, 333,
    722, 667, 722, 722, 722, 722, 722, 675, 722, 722, 722, 722, 722, 556, 611, 500,
    500, 500, 500, 500, 500, 500, 667, 444, 444, 444, 444, 444, 278, 278, 278, 278,
    500, 500, 500, 500, 500, 500, 500, 549, 500, 500, 500, 500, 500, 444, 500, 444,
];
#[rustfmt::skip]
const TIMES_BOLD_ITALIC: [u16; 224] = [
    250, 389, 555, 500, 500, 833, 778, 278, 333, 333, 500, 570, 250, 333, 250, 278,
    500, 500, 500, 500, 500, 500, 500, 500, 500, 500, 333, 333, 570, 570, 570, 500,
    832, 667, 667, 667, 722, 667, 667, 722, 778, 389, 500, 667, 611, 889, 722, 722,
    611, 722, 667, 556, 611, 722, 667, 889, 667, 611, 611, 333, 278, 333, 570, 500,
    333, 500, 500, 444, 500, 444, 333, 500, 556, 278, 278, 500, 278, 778, 556, 500,
    500, 500, 389, 389, 278, 556, 444, 667, 500, 444, 389, 348, 220, 348, 570, 0,
    500, 0, 333, 500, 500, 1000, 500, 500, 333, 1000, 556, 333, 944, 0, 611, 0,
    0, 333, 333, 500, 500, 350, 500, 1000, 333, 1000, 389, 333, 722, 0, 389, 611,
    250, 389, 500, 500, 500, 500, 220, 500, 333, 747, 266, 500, 606, 333, 747, 500,
    400, 549, 300, 300, 333, 576, 500, 250, 333, 300, 300, 500, 750, 750, 750, 500,
    667, 667, 667, 667, 667, 667, 944, 667, 667, 667, 667, 667, 389, 389, 389, 389,
    722, 722, 722, 722, 722, 722, 722, 570, 722, 722, 722, 722, 722, 611, 611, 500,
    500, 500, 500, 500, 500, 500, 722, 444, 444, 444, 444, 444, 278, 278, 278, 278,
    500, 556, 500, 500, 500, 500, 500, 549, 500, 556, 556, 556, 556, 444, 500, 444,
];

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    #[test]
    fn a_standard_font_needs_no_widths() {
        let doc = Document::new();
        let font = Font::read(
            &doc,
            &dictionary! { "Subtype" => "Type1", "BaseFont" => "Helvetica" },
        );
        let sum: f64 = font.glyphs(b"AWi ").unwrap().iter().map(|g| g.width).sum();
        assert!((sum - (0.667 + 0.944 + 0.222 + 0.278)).abs() < 1e-9);
        // Above ASCII its own encoding is not the one of the table.
        assert!(font.glyphs(&[0xE1]).is_none());
        let encoding = dictionary! {
            "BaseEncoding" => "WinAnsiEncoding",
            "Differences" => vec![65.into(), "i".into(), "ccaron".into()],
        };
        let font = Font::read(
            &doc,
            &dictionary! { "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => encoding },
        );
        assert!((font.glyphs(b"A").unwrap()[0].width - 0.222).abs() < 1e-9);
        assert!(font.glyphs(b"B").is_none());
        assert!(font.glyphs(&[0xE1]).is_some());
    }

    #[test]
    fn missing_widths_are_not_guessed() {
        let doc = Document::new();
        let mut dict = dictionary! {
            "Subtype" => "TrueType", "BaseFont" => "Abc", "FirstChar" => 65,
            "Widths" => vec![500.into(), Object::Real(612.5)],
        };
        let font = Font::read(&doc, &dict);
        assert_eq!(font.glyphs(b"AB").unwrap()[1].width, 0.6125);
        assert!(font.glyphs(b"C").is_none());
        dict.set(
            "FontDescriptor",
            dictionary! { "MissingWidth" => 250, "Ascent" => 0 },
        );
        let font = Font::read(&doc, &dict);
        assert_eq!(font.glyphs(b"C").unwrap()[0].width, 0.25);
        // An ascent of 0 is no ascent, and an accent is over the letter before it.
        assert_eq!(font.cell(0.5).y1, ASCENT);
        assert!(font.cell(0.0).x0 < 0.0);
    }

    #[test]
    fn widths_of_a_composite_font() {
        let doc = Document::new();
        let font = |encoding: &str, w: Vec<Object>| {
            let inner = dictionary! { "Subtype" => "CIDFontType2", "DW" => 700, "W" => w };
            let dict = dictionary! {
                "Subtype" => "Type0", "Encoding" => encoding,
                "DescendantFonts" => vec![Object::Dictionary(inner)],
            };
            Font::read(&doc, &dict)
        };
        let w = vec![
            3.into(),
            vec![250.into(), 300.into()].into(),
            10.into(),
            12.into(),
            400.into(),
        ];
        let f = font("Identity-H", w.clone());
        let width = |cid: u8| f.glyphs(&[0, cid]).unwrap()[0].width;
        for (cid, expected) in [(3, 0.25), (4, 0.3), (12, 0.4), (13, 0.7)] {
            assert!((width(cid) - expected).abs() < 1e-6);
        }
        assert!(!f.glyphs(&[0, 32]).unwrap()[0].space);
        // Half a code, another way of writing or of encoding.
        assert!(f.glyphs(&[0, 3, 0]).is_none());
        assert!(font("Identity-V", w.clone()).glyphs(&[0, 3]).is_none());
        assert!(font("UniGB-UCS2-H", w).glyphs(&[0, 3]).is_none());
        // Widths that end in the middle, or run past the last code.
        assert!(font("Identity-H", vec![3.into()]).glyphs(&[0, 3]).is_none());
        let long = vec![0.into(), 70_000.into(), 1.into()];
        assert!(font("Identity-H", long).glyphs(&[0, 3]).is_none());
    }
}
