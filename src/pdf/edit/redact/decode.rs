//! The filters of a stream, read strictly (#108). `lopdf` gives back what it got before an error as
//! if that were all, and the text after it would stay without anybody knowing; here data that do
//! not decode to their end are an error. Where programs read the parameters of a filter in
//! different ways the stream counts as unreadable too.

use std::io::Write as _;

use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use lopdf::{Dictionary, Document, Object, Stream};

use crate::pdf::edit_parse::{get, number, resolve};

/// More filters than this on one stream are no accident.
const MAX_FILTERS: usize = 8;

/// One filter with its parameters as whole numbers.
pub struct Step {
    pub name: Vec<u8>,
    params: Dictionary,
}

impl Step {
    pub fn is_jpeg(&self) -> bool {
        matches!(&self.name[..], b"DCTDecode" | b"DCT")
    }

    /// A parameter that changes what the data are.
    fn value(&self, key: &[u8], usual: i64) -> i64 {
        let value = self.params.get(key).and_then(Object::as_i64);
        value.unwrap_or(usual)
    }

    /// Whether the parameters say anything that matters for the filter.
    pub fn has_effect(&self) -> bool {
        match &self.name[..] {
            b"FlateDecode" | b"Fl" => self.value(b"Predictor", 1) > 1,
            b"LZWDecode" | b"LZW" => {
                self.value(b"Predictor", 1) > 1 || self.value(b"EarlyChange", 1) != 1
            }
            b"DCTDecode" | b"DCT" => self.params.has(b"ColorTransform"),
            _ => false,
        }
    }
}

fn params(doc: &Document, object: Option<&Object>) -> Dictionary {
    let mut out = Dictionary::new();
    let dict = object.and_then(|o| resolve(doc, o)?.as_dict().ok());
    for key in [
        "Predictor",
        "Colors",
        "BitsPerComponent",
        "Columns",
        "EarlyChange",
        "ColorTransform",
    ] {
        let value = dict.and_then(|d| number(doc, d.get(key.as_bytes()).ok()?));
        if let Some(value) = value {
            out.set(key, value as i64);
        }
    }
    out
}

/// The filters of a stream in the order they are undone. `None`: they cannot be read, or not every
/// program reads them the same way.
pub fn steps(doc: &Document, dict: &Dictionary) -> Option<Vec<Step>> {
    let with = get(doc, dict, b"DecodeParms");
    let step = |name: &Object, object: Option<&Object>| {
        Some(Step {
            name: resolve(doc, name)?.as_name().ok()?.to_vec(),
            params: params(doc, object),
        })
    };
    let list = match get(doc, dict, b"Filter") {
        None => return Some(Vec::new()),
        Some(Object::Array(list)) => list,
        Some(name) => {
            // A list of parameters for a single filter: some programs take the first, others none.
            let (own, odd) = match with {
                Some(Object::Array(list)) => (list.first(), true),
                other => (other, false),
            };
            let step = step(name, own)?;
            return (!odd || !step.has_effect()).then(|| vec![step]);
        }
    };
    if list.len() > MAX_FILTERS {
        return None;
    }
    let mut steps = Vec::new();
    for (i, name) in list.iter().enumerate() {
        let (own, odd) = match with {
            Some(Object::Array(list)) => (list.get(i), false),
            other => (other, true),
        };
        let step = step(name, own)?;
        if odd && step.has_effect() {
            return None;
        }
        steps.push(step);
    }
    Some(steps)
}

/// Undoes the filters. `None`: the data do not decode to their end, or are more than `limit`.
pub fn run(steps: &[Step], data: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut data = std::borrow::Cow::Borrowed(data);
    for step in steps {
        let out = match &step.name[..] {
            b"FlateDecode" | b"Fl" => predicted(step, inflated(&data, limit)?, limit)?,
            b"LZWDecode" | b"LZW" => {
                let early = step.value(b"EarlyChange", 1) != 0;
                predicted(step, unpacked(&data, early, limit)?, limit)?
            }
            b"ASCII85Decode" | b"A85" => {
                // What follows the end is not part of the data.
                let end = data.iter().position(|&b| b == b'~').unwrap_or(data.len());
                let start = data[..end].iter().position(|b| !b.is_ascii_whitespace());
                by_lopdf(step, &data[start.unwrap_or(end)..end], limit)?
            }
            _ => by_lopdf(step, &data, limit)?,
        };
        data = out.into();
    }
    (data.len() <= limit).then(|| data.into_owned())
}

/// The decoded bytes of a stream that is no picture. `None`: it cannot be decoded, is too large or
/// its data are in another file.
pub fn decoded(doc: &Document, stream: &Stream, limit: usize) -> Option<Vec<u8>> {
    if stream.dict.has(b"F") {
        return None;
    }
    run(&steps(doc, &stream.dict)?, &stream.content, limit)
}

fn by_lopdf(step: &Step, data: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut dict = Dictionary::new();
    dict.set("Filter", Object::Name(step.name.clone()));
    dict.set("DecodeParms", step.params.clone());
    let stream = Stream::new(dict, data.to_vec());
    stream.get_plain_content_with_limit(limit).ok()
}

/// The data of a zlib stream that has an end. A wrong checksum behind them changes nothing: every
/// program shows what was decoded.
fn inflated(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    if data.is_empty() {
        return Some(Vec::new());
    }
    let &[method, flags, ref body @ ..] = data else {
        return None;
    };
    let check = u16::from_be_bytes([method, flags]);
    if method & 15 != 8 || check % 31 != 0 || flags & 32 != 0 {
        return None;
    }
    let mut state = Decompress::new(false);
    let mut out = Vec::new();
    let mut part = vec![0; 1 << 16];
    loop {
        let (read, written) = (state.total_in(), state.total_out());
        let input = body.get(usize::try_from(read).ok()?..)?;
        let status = state
            .decompress(input, &mut part, FlushDecompress::None)
            .ok()?;
        let new = usize::try_from(state.total_out() - written).ok()?;
        if out.len() + new > limit {
            return None;
        }
        out.extend_from_slice(&part[..new]);
        if status == Status::StreamEnd {
            return Some(out);
        }
        if state.total_in() == read && new == 0 {
            return None;
        }
    }
}

/// The data of an LZW stream. It may end without its end code, but not in a code that means nothing.
fn unpacked(data: &[u8], early: bool, limit: usize) -> Option<Vec<u8>> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    let mut out: Vec<u8> = Vec::new();
    // Every entry is a part of what was written: where it starts and how long it is.
    let mut table: Vec<(usize, usize)> = Vec::new();
    let mut last: Option<(usize, usize)> = None;
    let (mut bits, mut held, mut width) = (0u32, 0u32, 9u32);
    for &byte in data {
        held = (held << 8) | u32::from(byte);
        bits += 8;
        if bits < width {
            continue;
        }
        bits -= width;
        let code = ((held >> bits) & ((1 << width) - 1)) as usize;
        held &= (1 << bits) - 1;
        if code == END {
            return Some(out);
        }
        if code == CLEAR {
            table.clear();
            (last, width) = (None, 9);
            continue;
        }
        let at = out.len();
        let length = match (code, last) {
            (0..=255, _) => {
                out.push(code as u8);
                1
            }
            (_, None) => return None,
            (_, Some(before)) => {
                let (start, length) = match table.get(code - 258) {
                    Some(&entry) => entry,
                    // The entry that this very code makes: the last text and its first byte.
                    None if code - 258 == table.len() => (before.0, before.1 + 1),
                    None => return None,
                };
                if at + length > limit {
                    return None;
                }
                for i in start..start + length {
                    let byte = *out.get(i)?;
                    out.push(byte);
                }
                length
            }
        };
        if let Some((start, length)) = last {
            // The last text and the byte after it are next to each other in the output.
            if table.len() < 4096 - 258 {
                table.push((start, length + 1));
            }
        }
        last = Some((at, length));
        let next = table.len() + 258 + 1 + usize::from(early);
        width = match next {
            0..=512 => 9,
            513..=1024 => 10,
            1025..=2048 => 11,
            _ => 12,
        };
        if out.len() > limit {
            return None;
        }
    }
    Some(out)
}

fn predicted(step: &Step, data: Vec<u8>, limit: usize) -> Option<Vec<u8>> {
    match step.value(b"Predictor", 1) {
        ..=1 | 3..=9 => Some(data),
        2 | 10..=15 => {
            // Only the decoder of a whole stream does this in `lopdf`.
            let mut dict = Dictionary::new();
            dict.set("Filter", "FlateDecode");
            dict.set("DecodeParms", step.params.clone());
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::none());
            encoder.write_all(&data).ok()?;
            let length = data.len();
            drop(data);
            let stream = Stream::new(dict, encoder.finish().ok()?);
            let out = stream.get_plain_content_with_limit(limit).ok()?;
            (out.is_empty() == (length == 0)).then_some(out)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    fn lzw(codes: &[u32]) -> Vec<u8> {
        // Short tests: nine bits for every code.
        let text: String = codes.iter().map(|c| format!("{c:09b}")).collect();
        let bits = text.as_bytes().chunks(8);
        bits.map(|b| {
            let b = std::str::from_utf8(b).unwrap();
            u8::from_str_radix(&format!("{b:0<8}"), 2).unwrap()
        })
        .collect()
    }

    #[test]
    fn lzw_is_read_to_its_end_or_not_at_all() {
        // The example of the specification.
        let data = lzw(&[256, 45, 258, 258, 65, 259, 66, 257]);
        let out = unpacked(&data, true, 100).unwrap();
        assert_eq!(out, [45, 45, 45, 45, 45, 65, 45, 45, 45, 66]);
        assert!(unpacked(&data, true, 5).is_none());
        assert!(unpacked(&lzw(&[256, 45, 300, 257]), true, 100).is_none());
        assert!(unpacked(&lzw(&[256, 258, 257]), true, 100).is_none());
    }

    #[test]
    fn long_lzw_data_agree_with_lopdf() {
        // Codes of all widths: every code is a new byte, so the table grows by one each time.
        for early in [true, false] {
            let mut text = String::new();
            let mut table = 258;
            text.push_str(&format!("{:09b}", 256));
            let mut count = 0usize;
            while table < 4000 {
                let width = match table + usize::from(early) {
                    0..=511 => 9,
                    512..=1023 => 10,
                    1024..=2047 => 11,
                    _ => 12,
                };
                text.push_str(&format!("{:0width$b}", count * 7 % 256));
                // The first code after a clear adds nothing.
                table += usize::from(count > 0);
                count += 1;
            }
            let data: Vec<u8> = text
                .as_bytes()
                .chunks(8)
                .map(|b| {
                    let b = std::str::from_utf8(b).unwrap();
                    u8::from_str_radix(&format!("{b:0<8}"), 2).unwrap()
                })
                .collect();
            let expected: Vec<u8> = (0..count).map(|i| (i * 7 % 256) as u8).collect();
            let out = unpacked(&data, early, 1 << 20).unwrap();
            assert_eq!(out[..count], expected[..], "{early}");
            let dict = dictionary! { "Filter" => "LZWDecode",
            "DecodeParms" => dictionary! { "EarlyChange" => i64::from(early) } };
            let theirs = Stream::new(dict, data).get_plain_content().unwrap();
            assert_eq!(theirs[..count], expected[..], "{early}");
        }
    }

    #[test]
    fn parameters_that_programs_read_differently() {
        let doc = Document::new();
        let predictor = || dictionary! { "Predictor" => 12, "Columns" => 4 };
        let name = || Object::from("FlateDecode");
        let ok = |dict: Dictionary| steps(&doc, &dict).is_some();
        assert!(ok(
            dictionary! { "Filter" => name(), "DecodeParms" => predictor() }
        ));
        assert!(ok(dictionary! { "Filter" => vec![name()],
        "DecodeParms" => vec![predictor().into()] }));
        assert!(!ok(dictionary! { "Filter" => name(),
        "DecodeParms" => vec![predictor().into()] }));
        assert!(!ok(
            dictionary! { "Filter" => vec![name()], "DecodeParms" => predictor() }
        ));
        // Without an effect the shape does not matter.
        assert!(ok(
            dictionary! { "Filter" => name(), "DecodeParms" => vec![Object::Null] }
        ));
    }
}
