//! Pictures written into a content stream (#108, `BI ... ID ... EI`): their dictionary as one of a
//! picture object, and where their data end.

use flate2::{Decompress, FlushDecompress, Status};
use lopdf::{Dictionary, Document, Object};

use super::images::{MAX_SAMPLES, Space, dimension, is_stencil, jpeg_segment};
use super::lexer::Value;

/// The dictionary of an inline picture as one of a picture object. `named` finds a colour space
/// of the resources.
pub fn inline_dictionary(
    items: &[(Vec<u8>, Value)],
    named: impl Fn(&[u8]) -> Option<Object>,
) -> Option<Dictionary> {
    let mut dict = Dictionary::new();
    dict.set("Type", "XObject");
    dict.set("Subtype", "Image");
    for (key, value) in items {
        let key: &[u8] = match &key[..] {
            b"W" => b"Width",
            b"H" => b"Height",
            b"BPC" => b"BitsPerComponent",
            b"CS" => b"ColorSpace",
            b"F" => b"Filter",
            b"DP" => b"DecodeParms",
            b"D" => b"Decode",
            b"IM" => b"ImageMask",
            b"I" => b"Interpolate",
            // The length of the data (PDF 2.0) is worked out.
            b"L" | b"Length" => continue,
            other => other,
        };
        // Which of two counts is not the same in all programs.
        if dict.has(key) {
            return None;
        }
        let mut value = object(value);
        if key == b"ColorSpace" {
            value = match value {
                Object::Name(name) => match &name[..] {
                    b"G" | b"DeviceGray" => "DeviceGray".into(),
                    b"RGB" | b"DeviceRGB" => "DeviceRGB".into(),
                    b"CMYK" | b"DeviceCMYK" => "DeviceCMYK".into(),
                    _ => named(&name)?,
                },
                Object::Array(mut list) => {
                    let long = [
                        (&b"I"[..], "Indexed"),
                        (b"G", "DeviceGray"),
                        (b"RGB", "DeviceRGB"),
                    ];
                    for item in &mut list {
                        let full = long
                            .iter()
                            .find(|(short, _)| item.as_name().is_ok_and(|n| n == *short));
                        if let Some((_, full)) = full {
                            *item = (*full).into();
                        }
                    }
                    Object::Array(list)
                }
                other => other,
            };
        }
        dict.set(key, value);
    }
    Some(dict)
}

fn object(value: &Value) -> Object {
    match value {
        Value::Null => Object::Null,
        Value::Bool(v) => Object::Boolean(*v),
        Value::Number(v) if v.fract() == 0.0 => Object::Integer(*v as i64),
        Value::Number(v) => Object::Real(*v),
        Value::Text(bytes) => Object::String(bytes.clone(), lopdf::StringFormat::Hexadecimal),
        Value::Name(name) => Object::Name(name.clone()),
        Value::List(items) => Object::Array(items.iter().map(object).collect()),
        Value::Dict(items) => Object::Dictionary(
            items
                .iter()
                .map(|(key, value)| (key.clone(), object(value)))
                .collect(),
        ),
    }
}

/// How long the data of an inline picture are: worked out from the picture or from the data
/// themselves, never by looking for `EI` (which may be a part of them). `None`: not certain.
pub fn inline_length(doc: &Document, dict: &Dictionary, rest: &[u8]) -> Option<usize> {
    // With a colour space PDFium counts other data than other programs.
    if is_stencil(doc, dict) && dict.has(b"ColorSpace") {
        return None;
    }
    let filter = match dict.get(b"Filter") {
        Ok(Object::Array(list)) => list.first().map(Object::as_name).transpose().ok()?,
        Ok(other) => Some(other.as_name().ok()?),
        Err(_) => None,
    };
    match filter {
        None => {
            let side = |key| dimension(doc, dict, key).ok();
            let (bits, components) = if is_stencil(doc, dict) {
                let bits = side(b"BitsPerComponent").unwrap_or(1);
                if bits != 1 {
                    return None;
                }
                (1, 1)
            } else {
                let space = Space::read(doc, dict.get(b"ColorSpace").ok()?)?;
                (side(b"BitsPerComponent")?, space.components())
            };
            let stride = (side(b"Width")? * components * bits).div_ceil(8);
            Some(stride * side(b"Height")?)
        }
        Some(b"FlateDecode" | b"Fl") => {
            let mut state = Decompress::new(true);
            let mut sink = vec![0; 1 << 16];
            loop {
                let (read, written) = (state.total_in(), state.total_out());
                let input = rest.get(read as usize..)?;
                let status = state
                    .decompress(input, &mut sink, FlushDecompress::None)
                    .ok()?;
                if status == Status::StreamEnd {
                    return usize::try_from(state.total_in()).ok();
                }
                let stuck = state.total_in() == read && state.total_out() == written;
                if stuck || state.total_out() > MAX_SAMPLES as u64 {
                    return None;
                }
            }
        }
        Some(b"DCTDecode" | b"DCT") => jpeg_length(rest),
        Some(b"ASCIIHexDecode" | b"AHx") => Some(rest.iter().position(|b| *b == b'>')? + 1),
        Some(b"ASCII85Decode" | b"A85") => Some(rest.windows(2).position(|w| w == b"~>")? + 2),
        Some(b"RunLengthDecode" | b"RL") => {
            let mut at = 0;
            loop {
                match *rest.get(at)? {
                    128 => return Some(at + 1),
                    run @ 0..=127 => at += usize::from(run) + 2,
                    _ => at += 2,
                }
            }
        }
        _ => None,
    }
}

/// Where a JPEG ends: after its end marker, which is looked for outside of the segments.
fn jpeg_length(bytes: &[u8]) -> Option<usize> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2;
    loop {
        if bytes.get(at..at + 2)? == [0xFF, 0xD9] {
            return Some(at + 2);
        }
        let (marker, _, end) = jpeg_segment(bytes, at)?;
        at = end;
        if marker == 0xDA {
            while !matches!(bytes.get(at..at + 2)?, [0xFF, m] if !matches!(m, 0 | 0xD0..=0xD7)) {
                at += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::images::deflated;
    use super::*;
    use lopdf::dictionary;

    #[test]
    fn the_end_of_inline_data_is_worked_out() {
        let doc = Document::new();
        let gray = dictionary! { "Width" => 3, "Height" => 2, "BitsPerComponent" => 8,
        "ColorSpace" => "DeviceGray" };
        assert_eq!(inline_length(&doc, &gray, b" EI EI"), Some(6));
        let data = deflated(b"abc EI abc").unwrap();
        let mut rest = data.clone();
        rest.extend_from_slice(b"\nEI Q");
        let with = |name: &str| dictionary! { "Filter" => name };
        assert_eq!(inline_length(&doc, &with("Fl"), &rest), Some(data.len()));
        assert_eq!(inline_length(&doc, &with("AHx"), b"00 EI 00> EI"), Some(9));
        assert_eq!(
            inline_length(&doc, &with("RL"), &[2, 1, 2, 3, 255, 9, 128, 32]),
            Some(7)
        );
        assert_eq!(inline_length(&doc, &with("CCF"), b"abc EI"), None);
        assert_eq!(inline_length(&doc, &with("Fl"), b"no flate"), None);
    }
}
