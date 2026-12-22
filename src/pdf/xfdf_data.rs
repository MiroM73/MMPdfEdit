//! The data of stamps, pictures and attached files in XFDF (#135), both ways: `<data>` of a file,
//! `<appearance>` (the base64 of an XML text that describes the `/AP` dictionary, as Acrobat
//! writes it) and `<imagedata>` of a stamp. Pure. The file comes from strangers: every length,
//! name, nesting and reference in it is checked, and nothing is read that is not asked for.

use std::io::{Read as _, Write as _};
use std::sync::Arc;

use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use lopdf::{Dictionary, Document, Object, Stream};

use super::attach;
use super::picture::EncodedImage;
use super::stamp_form::{self, Dict, Node, StampForm};
use super::xfdf::{Item, escape};

/// What an item carries besides its attributes.
#[derive(Clone, Debug, PartialEq)]
pub enum ItemData {
    /// An attached file: its name and its bytes (decoded).
    File { name: String, bytes: Arc<Vec<u8>> },
    /// A picture of a stamp (`<imagedata>`, read only).
    Image(Arc<EncodedImage>),
    /// The appearance of a stamp.
    Form(Arc<StampForm>),
}

/// The decoded data of all items of a file together is at most this large.
pub const READ_BUDGET: usize = 512 * 1024 * 1024;
/// What an export may write as text for the data of all its items.
pub const WRITE_BUDGET: usize = 240 * 1024 * 1024;
/// The XML text of one appearance.
const APPEARANCE_CAP: usize = 2 * stamp_form::MAX_BYTES + 16 * 1024 * 1024;
/// The bytes of a picture of `<imagedata>`.
const IMAGE_CAP: usize = 64 * 1024 * 1024;

/// What an export has left for data, and how many items had to go without.
#[derive(Debug)]
pub struct Budget {
    pub left: usize,
    pub left_out: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            left: WRITE_BUDGET,
            left_out: 0,
        }
    }
}

// ----------------------------------------------------------------------------- reading text

fn attr<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name().eq_ignore_ascii_case(name))
        .map(|a| a.value())
}

fn child<'a, 'i>(node: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case(name))
}

fn text_parts<'a>(node: roxmltree::Node<'a, '_>) -> impl Iterator<Item = &'a str> {
    node.descendants()
        .filter(|d| d.is_text())
        .filter_map(|d| d.text())
}

/// Hexadecimal digits, white space ignored; `None` for anything else, an odd count or more than
/// `limit` bytes.
pub(super) fn hex_decode<'a>(
    parts: impl Iterator<Item = &'a str>,
    limit: usize,
) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut high = None;
    for part in parts {
        for b in part.bytes() {
            let v = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                b' ' | b'\t' | b'\r' | b'\n' => continue,
                _ => return None,
            };
            match high.take() {
                None => high = Some(v),
                Some(h) => {
                    if out.len() >= limit {
                        return None;
                    }
                    out.push(h << 4 | v);
                }
            }
        }
    }
    high.is_none().then_some(out)
}

/// Base64 (RFC 4648), white space ignored; a missing padding is forgiven, anything else that is
/// not of the alphabet is not.
pub(super) fn base64_decode<'a>(
    parts: impl Iterator<Item = &'a str>,
    limit: usize,
) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::new();
    let (mut acc, mut count, mut pad) = (0u32, 0u8, 0u8);
    for part in parts {
        for b in part.bytes() {
            let v = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => {
                    pad += 1;
                    continue;
                }
                b' ' | b'\t' | b'\r' | b'\n' => continue,
                _ => return None,
            };
            if pad > 0 {
                return None;
            }
            acc = acc << 6 | u32::from(v);
            count += 1;
            if count == 4 {
                if out.len() + 3 > limit {
                    return None;
                }
                out.extend([(acc >> 16) as u8, (acc >> 8) as u8, acc as u8]);
                (acc, count) = (0, 0);
            }
        }
    }
    let tail = match count {
        0 => 0,
        2 => 1,
        3 => 2,
        _ => return None,
    };
    if pad != 0 && pad != (4 - count) % 4 || out.len() + tail > limit {
        return None;
    }
    match count {
        2 => out.push((acc >> 4) as u8),
        3 => out.extend([(acc >> 10) as u8, (acc >> 2) as u8]),
        _ => {}
    }
    Some(out)
}

/// The text of an element as bytes: every character is a byte.
fn ascii_decode<'a>(parts: impl Iterator<Item = &'a str>, limit: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for c in parts.flat_map(str::chars) {
        if out.len() >= limit {
            return None;
        }
        out.push(u8::try_from(u32::from(c)).ok()?);
    }
    Some(out)
}

fn decode<'a>(
    encoding: &str,
    parts: impl Iterator<Item = &'a str>,
    limit: usize,
) -> Option<Vec<u8>> {
    match encoding.trim().to_ascii_lowercase().as_str() {
        "" | "hex" => hex_decode(parts, limit),
        "base64" => base64_decode(parts, limit),
        "ascii" => ascii_decode(parts, limit),
        _ => None,
    }
}

fn inflate(raw: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    ZlibDecoder::new(raw)
        .take(limit as u64 + 1)
        .read_to_end(&mut out)
        .ok()?;
    (out.len() <= limit).then_some(out)
}

// ----------------------------------------------------------------------------- reading items

/// The data of the element `node` (`element` is its XFDF name), or `None`. A stamp's turn
/// (`mm-angle`, `mm-size`) is put into `dict` as `/MMStamp`. `budget` is what is left for the decoded
/// data of the file.
pub fn read(
    node: roxmltree::Node<'_, '_>,
    element: &str,
    dict: &mut Dictionary,
    budget: &mut usize,
) -> Option<ItemData> {
    match element {
        "stamp" => {
            if let Some(form) = child(node, "appearance").and_then(|a| appearance(a, budget)) {
                set_turn(node, dict);
                return Some(ItemData::Form(Arc::new(form)));
            }
            picture(child(node, "imagedata")?, budget).map(ItemData::Image)
        }
        "fileattachment" => file(node, budget),
        _ => None,
    }
}

fn set_turn(node: roxmltree::Node<'_, '_>, dict: &mut Dictionary) {
    let angle = attr(node, "mm-angle").and_then(|a| a.trim().parse::<f64>().ok());
    let size = attr(node, "mm-size").map(|s| {
        s.split([',', ';'])
            .map(|v| v.trim().parse::<f64>().ok().filter(|v| v.is_finite()))
            .collect::<Option<Vec<f64>>>()
    });
    if let (Some(angle), Some(Some(size))) = (angle.filter(|a| a.is_finite()), size)
        && size.len() == 2
    {
        let mut own = Dictionary::new();
        own.set("Angle", Object::Real(angle));
        own.set(
            "Size",
            size.into_iter().map(Object::Real).collect::<Vec<_>>(),
        );
        dict.set("MMStamp", own);
    }
}

fn file(node: roxmltree::Node<'_, '_>, budget: &mut usize) -> Option<ItemData> {
    let data = child(node, "data")?;
    let limit = usize::try_from(attach::MAX_FILE)
        .unwrap_or(usize::MAX)
        .min(*budget);
    let raw = decode(
        attr(data, "encoding").unwrap_or(""),
        text_parts(data),
        limit,
    )?;
    let filtered = attr(data, "mode").is_some_and(|m| m.trim().eq_ignore_ascii_case("filtered"));
    let filter = attr(data, "filter").map_or("", str::trim);
    let bytes = if filtered || filter.is_empty() || filter.eq_ignore_ascii_case("identity") {
        raw
    } else if filter.eq_ignore_ascii_case("FlateDecode") || filter.eq_ignore_ascii_case("Fl") {
        inflate(&raw, limit)?
    } else {
        // A filter we do not undo: the file cannot be made.
        return None;
    };
    *budget -= bytes.len();
    let name = attach::safe_name(attr(node, "file").unwrap_or_default());
    Some(ItemData::File {
        name,
        bytes: Arc::new(bytes),
    })
}

fn picture(node: roxmltree::Node<'_, '_>, budget: &mut usize) -> Option<Arc<EncodedImage>> {
    let text: String = text_parts(node).collect();
    let text = text.trim();
    // `data:image/png;base64,…`, or the base64 alone.
    let body = match text.strip_prefix("data:") {
        Some(rest) => {
            let (head, body) = rest.split_once(',')?;
            head.to_ascii_lowercase()
                .ends_with(";base64")
                .then_some(body)?
        }
        None => text,
    };
    let limit = IMAGE_CAP.min(*budget);
    let bytes = base64_decode(std::iter::once(body), limit)?;
    *budget -= bytes.len();
    EncodedImage::from_file(bytes, 0).ok().map(Arc::new)
}

fn appearance(node: roxmltree::Node<'_, '_>, budget: &mut usize) -> Option<StampForm> {
    let xml = base64_decode(text_parts(node), APPEARANCE_CAP.min(*budget))?;
    *budget -= xml.len();
    read_form(&xml)
}

// ----------------------------------------------------------------------------- the form as XML

struct Build {
    doc: Document,
    nodes: usize,
    bytes: usize,
}

impl Build {
    fn enter(&mut self, depth: usize) -> Option<()> {
        self.nodes += 1;
        (self.nodes <= stamp_form::MAX_NODES * 2 && depth <= stamp_form::MAX_DEPTH + 2)
            .then_some(())
    }

    fn spend(&mut self, bytes: usize) -> Option<()> {
        self.bytes = self.bytes.saturating_add(bytes);
        (self.bytes <= stamp_form::MAX_BYTES).then_some(())
    }

    fn object(&mut self, node: roxmltree::Node<'_, '_>, depth: usize) -> Option<Object> {
        self.enter(depth)?;
        let value = attr(node, "VAL");
        let tag = node.tag_name().name().to_ascii_uppercase();
        Some(match tag.as_str() {
            "DICT" => Object::Dictionary(self.entries(node, depth)?),
            "ARRAY" => {
                let mut items = Vec::new();
                for item in node.children().filter(|c| c.is_element()) {
                    items.push(self.object(item, depth + 1)?);
                }
                Object::Array(items)
            }
            "STREAM" => self.stream(node, depth)?,
            "NAME" => {
                let name = value?;
                self.spend(name.len())?;
                Object::Name(name.as_bytes().to_vec())
            }
            "INT" => Object::Integer(value?.trim().parse().ok()?),
            "FIXED" => Object::Real(value?.trim().parse().ok().filter(|v: &f64| v.is_finite())?),
            "BOOL" => Object::Boolean(value?.trim().eq_ignore_ascii_case("true")),
            "STRING" => {
                let bytes = match attr(node, "HEX") {
                    Some(hex) => hex_decode(std::iter::once(hex), stamp_form::MAX_BYTES)?,
                    None => string_bytes(value.unwrap_or_default()),
                };
                self.spend(bytes.len())?;
                Object::String(bytes, lopdf::StringFormat::Literal)
            }
            _ => Object::Null,
        })
    }

    /// The elements with a `KEY` below `node`, except the data of a stream.
    fn entries(&mut self, node: roxmltree::Node<'_, '_>, depth: usize) -> Option<Dictionary> {
        let mut dict = Dictionary::new();
        for item in node.children().filter(|c| c.is_element()) {
            if item.tag_name().name().eq_ignore_ascii_case("DATA") {
                continue;
            }
            let Some(key) = attr(item, "KEY") else {
                self.enter(depth + 1)?;
                continue;
            };
            let value = self.object(item, depth + 1)?;
            dict.set(key.as_bytes().to_vec(), value);
        }
        Some(dict)
    }

    fn stream(&mut self, node: roxmltree::Node<'_, '_>, depth: usize) -> Option<Object> {
        let mut dict = self.entries(node, depth)?;
        let mut filtered = false;
        let mut bytes = Vec::new();
        if let Some(data) = child(node, "DATA") {
            filtered =
                attr(data, "MODE").is_some_and(|m| m.trim().eq_ignore_ascii_case("FILTERED"));
            let left = stamp_form::MAX_BYTES.saturating_sub(self.bytes);
            bytes = decode(
                attr(data, "ENCODING").unwrap_or("hex"),
                text_parts(data),
                left,
            )?;
            self.spend(bytes.len())?;
        }
        if filtered {
            // Decoded already: stored as it is, without a filter.
            dict.remove(b"Filter");
            dict.remove(b"DecodeParms");
        }
        let mut stream = Stream::new(dict, bytes);
        stream.allows_compression = false;
        Some(Object::Reference(self.doc.add_object(stream)))
    }
}

/// The characters of a string as bytes (those above 255 as UTF-8).
fn string_bytes(value: &str) -> Vec<u8> {
    if value.chars().all(|c| u32::from(c) < 256) {
        value.chars().map(|c| c as u32 as u8).collect()
    } else {
        value.as_bytes().to_vec()
    }
}

/// The form an `<appearance>` text describes (`<DICT KEY="AP"><STREAM KEY="N">…`).
pub(super) fn read_form(xml: &[u8]) -> Option<StampForm> {
    let text = std::str::from_utf8(xml).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: 400_000,
        ..Default::default()
    };
    let tree = roxmltree::Document::parse_with_options(text, options).ok()?;
    let root = tree.descendants().find(|n| {
        n.is_element()
            && n.tag_name().name().eq_ignore_ascii_case("STREAM")
            && attr(*n, "KEY").is_some_and(|k| k.eq_ignore_ascii_case("N"))
    })?;
    let mut build = Build {
        doc: Document::new(),
        nodes: 0,
        bytes: 0,
    };
    let Object::Reference(id) = build.stream(root, 0)? else {
        return None;
    };
    StampForm::take(&build.doc, id)
}

// ----------------------------------------------------------------------------- writing

fn esc(text: &str) -> String {
    escape(text).replace('\n', "&#10;")
}

fn open(out: &mut String, tag: &str, key: Option<&[u8]>) -> bool {
    match key {
        None => {
            out.push('<');
            out.push_str(tag);
            true
        }
        Some(key) => match std::str::from_utf8(key) {
            Ok(key) => {
                out.push('<');
                out.push_str(tag);
                out.push_str(" KEY=\"");
                out.push_str(&esc(key));
                out.push('"');
                true
            }
            // A key that is no text cannot be written.
            Err(_) => false,
        },
    }
}

fn write_node(out: &mut String, key: Option<&[u8]>, node: &Node) {
    use std::fmt::Write as _;
    match node {
        Node::Plain(object) => {
            let (tag, value) = match object {
                Object::Boolean(b) => ("BOOL", b.to_string()),
                Object::Integer(i) => ("INT", i.to_string()),
                Object::Real(r) => ("FIXED", r.to_string()),
                Object::Name(n) => ("NAME", esc(&String::from_utf8_lossy(n))),
                Object::String(s, _) => {
                    if !open(out, "STRING", key) {
                        return;
                    }
                    if s.iter().all(|b| (0x20..0x7f).contains(b)) {
                        let _ = write!(out, " VAL=\"{}\"/>", esc(&String::from_utf8_lossy(s)));
                    } else {
                        out.push_str(" HEX=\"");
                        push_hex(out, s);
                        out.push_str("\"/>");
                    }
                    return;
                }
                _ => {
                    if open(out, "NULL", key) {
                        out.push_str("/>");
                    }
                    return;
                }
            };
            if open(out, tag, key) {
                let _ = write!(out, " VAL=\"{value}\"/>");
            }
        }
        Node::Array(items) => {
            if open(out, "ARRAY", key) {
                out.push('>');
                for item in items {
                    write_node(out, None, item);
                }
                out.push_str("</ARRAY>");
            }
        }
        Node::Dict(dict) => {
            if open(out, "DICT", key) {
                out.push('>');
                for (name, value) in dict {
                    write_node(out, Some(name), value);
                }
                out.push_str("</DICT>");
            }
        }
        Node::Stream(dict, data) => write_stream(out, key, dict, data),
    }
}

fn write_stream(out: &mut String, key: Option<&[u8]>, dict: &Dict, data: &[u8]) {
    use std::fmt::Write as _;
    if !open(out, "STREAM", key) {
        return;
    }
    out.push('>');
    let _ = write!(out, "<INT KEY=\"Length\" VAL=\"{}\"/>", data.len());
    for (name, value) in dict {
        write_node(out, Some(name), value);
    }
    out.push_str("<DATA MODE=\"RAW\" ENCODING=\"HEX\">");
    push_hex(out, data);
    out.push_str("</DATA></STREAM>");
}

fn push_hex(out: &mut String, data: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    out.reserve(data.len() * 2);
    for &b in data {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 15)]));
    }
}

/// The XML text that describes the `/AP` dictionary of a stamp with this form.
pub(super) fn form_xml(form: &StampForm) -> String {
    let (dict, data) = form.parts();
    let mut out = String::from("<DICT KEY=\"AP\">");
    write_stream(&mut out, Some(b"N"), dict, data);
    out.push_str("</DICT>");
    out
}

fn mime(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
    match extension.to_ascii_lowercase().as_str() {
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        "htm" | "html" => "text/html",
        "xml" => "text/xml",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        _ => "application/octet-stream",
    }
}

fn deflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).ok()?;
    encoder.finish().ok()
}

/// The attributes and the child elements (as text) that carry the data of `item`. An item whose
/// data does not fit into what the budget has left is written without (and counted).
pub fn write(item: &Item, budget: &mut Budget) -> (Vec<(&'static str, String)>, String) {
    use std::fmt::Write as _;
    let none = (Vec::new(), String::new());
    match &item.data {
        Some(ItemData::File { name, bytes }) => {
            let packed = deflate(bytes);
            let (stored, filter): (&[u8], _) = match &packed {
                Some(p) if p.len() < bytes.len() => (p, " filter=\"FlateDecode\""),
                _ => (bytes, ""),
            };
            let cost = stored.len() * 2 + 128;
            if cost > budget.left {
                budget.left_out += 1;
                return none;
            }
            budget.left -= cost;
            let mut text = format!(
                "<data MODE=\"raw\" encoding=\"hex\" length=\"{}\"{filter}>",
                stored.len()
            );
            push_hex(&mut text, stored);
            text.push_str("</data>");
            let attributes = vec![
                ("file", name.clone()),
                ("mimetype", mime(name).to_owned()),
                ("size", bytes.len().to_string()),
            ];
            (attributes, text)
        }
        Some(ItemData::Form(form)) => {
            // The hex of the data in base64 is about 2.7 times its size.
            if form.bytes().saturating_mul(8) / 3 > budget.left {
                budget.left_out += 1;
                return none;
            }
            let xml = form_xml(form);
            let base64 = crate::textflow_write_pictures::base64(xml.as_bytes());
            if base64.len() > budget.left {
                budget.left_out += 1;
                return none;
            }
            budget.left -= base64.len();
            let mut text = String::from("<appearance>");
            text.push_str(&base64);
            let _ = write!(text, "</appearance>");
            let mut attributes = Vec::new();
            if let Ok(own) = item.dict.get(b"MMStamp").and_then(Object::as_dict)
                && let (Ok(angle), Ok(Object::Array(size))) = (
                    own.get(b"Angle").and_then(Object::as_float),
                    own.get(b"Size"),
                )
            {
                let size: Vec<String> = size
                    .iter()
                    .filter_map(|v| v.as_float().ok())
                    .map(|v| format!("{v}"))
                    .collect();
                attributes.push(("mm-angle", format!("{angle}")));
                attributes.push(("mm-size", size.join(",")));
            }
            (attributes, text)
        }
        Some(ItemData::Image(_)) | None => none,
    }
}

/// What an export writes for the stamp or attached file `dict` of `doc`: `Ok(None)` when it has
/// nothing to carry, `Err` when it has but the data is too complex or too large (the comment
/// goes without, and is counted). `budget` is what is left of the memory for all data.
pub fn of(
    doc: &Document,
    dict: &Dictionary,
    subtype: &[u8],
    budget: &mut usize,
) -> Result<Option<ItemData>, ()> {
    use super::attach::AttachedFile;
    use super::edit_parse as parse;
    match subtype {
        b"Stamp" => {
            let Some(ap) = parse::get(doc, dict, b"AP").and_then(|o| o.as_dict().ok()) else {
                return Ok(None);
            };
            let Ok(Object::Reference(id)) = ap.get(b"N") else {
                return Ok(None);
            };
            if !matches!(doc.get_object(*id), Ok(Object::Stream(_))) {
                return Ok(None);
            }
            let form = StampForm::take(doc, *id).ok_or(())?;
            *budget = budget.checked_sub(form.bytes()).ok_or(())?;
            Ok(Some(ItemData::Form(Arc::new(form))))
        }
        b"FileAttachment" => {
            let Some(AttachedFile::Kept { name, stream, .. }) = attach::read(doc, dict) else {
                return Ok(None);
            };
            // What is stored is not more than what it is decoded to (it is a bomb otherwise).
            let stored = match doc.get_object(stream) {
                Ok(Object::Stream(s)) => s.content.len(),
                _ => return Ok(None),
            };
            if stored > *budget {
                return Err(());
            }
            let bytes = attach::extract(doc, stream).ok_or(())?;
            *budget = budget.checked_sub(bytes.len()).ok_or(())?;
            Ok(Some(ItemData::File {
                name: attach::safe_name(&name),
                bytes: Arc::new(bytes),
            }))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
#[path = "xfdf_data_tests.rs"]
mod tests;
