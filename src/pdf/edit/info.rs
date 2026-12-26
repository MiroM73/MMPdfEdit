//! The document information (#91): Title, Author, Subject and Keywords in the `/Info` dictionary
//! and, when the file has one, in the XMP packet of the catalog (`/Metadata`), so that the
//! programs that prefer XMP show the same values. Pure helpers plus the lopdf glue the session
//! calls when it writes an update.

use std::time::SystemTime;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat};
use regex::Regex;

use super::EditError;
use super::write::{pdf_date, utf16};
use crate::pdf::stream_filters::{self, Plain};

/// The four entries that can be edited.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InfoFields {
    pub title: String,
    pub author: String,
    pub subject: String,
    pub keywords: String,
}

/// An edit of the entries: `base` is what the file has, `before` / `after` the values around the
/// change (undo applies `before`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InfoChange {
    pub base: InfoFields,
    pub before: InfoFields,
    pub after: InfoFields,
}

/// The `/Info` key of each field.
const KEYS: [&str; 4] = ["Title", "Author", "Subject", "Keywords"];

impl InfoFields {
    fn values(&self) -> [&str; 4] {
        [&self.title, &self.author, &self.subject, &self.keywords]
    }

    /// Single-line values (a line break in a title helps nobody); surrounding blanks dropped.
    pub fn cleaned(&self) -> Self {
        let one = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        Self {
            title: one(&self.title),
            author: one(&self.author),
            subject: one(&self.subject),
            keywords: one(&self.keywords),
        }
    }
}

/// A text string of a file as text: UTF-16BE or UTF-8 with a byte order mark, else
/// PDFDocEncoding (lopdf's table: it differs from Latin-1 in 0x18–0x1F and 0x80–0xA0, where
/// LaTeX writes the dashes and quotes of bookmark titles).
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    let string = Object::String(bytes.to_vec(), StringFormat::Literal);
    lopdf::decode_text_string(&string).unwrap_or_default()
}

/// A text string for a file: plain ASCII as it is, anything else as UTF-16BE with a byte order
/// mark (no PDFDocEncoding table needed).
pub fn encode_text(text: &str) -> Object {
    if text.is_ascii() {
        Object::String(text.as_bytes().to_vec(), StringFormat::Literal)
    } else {
        utf16(text)
    }
}

fn text_of(object: Option<&Object>) -> String {
    match object {
        Some(Object::String(bytes, _)) => decode_text(bytes),
        _ => String::new(),
    }
}

/// The `/Info` dictionary of the trailer (direct or through a reference) and where it is.
fn info_of(doc: &Document) -> (Option<ObjectId>, Option<Dictionary>) {
    match doc.trailer.get(b"Info") {
        Ok(Object::Reference(id)) => (Some(*id), doc.get_dictionary(*id).ok().cloned()),
        Ok(Object::Dictionary(dict)) => (None, Some(dict.clone())),
        _ => (None, None),
    }
}

/// The entries the file has.
pub fn read(doc: &Document) -> InfoFields {
    let (_, dict) = info_of(doc);
    let get = |key: &str| {
        let value = dict.as_ref().and_then(|d| d.get(key.as_bytes()).ok());
        // An entry may be an indirect string.
        let value = match value {
            Some(Object::Reference(id)) => doc.get_object(*id).ok(),
            other => other,
        };
        text_of(value)
    };
    InfoFields {
        title: get("Title"),
        author: get("Author"),
        subject: get("Subject"),
        keywords: get("Keywords"),
    }
}

/// `/Info` with the entries replaced: what the file has besides them (Creator, Producer, dates,
/// custom keys) stays; an empty field removes its entry; `ModDate` is `date`.
pub fn merged(old: Option<&Dictionary>, fields: &InfoFields, date: &str) -> Dictionary {
    let mut dict = old.cloned().unwrap_or_default();
    for (key, value) in KEYS.iter().zip(fields.values()) {
        if value.is_empty() {
            dict.remove(key.as_bytes());
        } else {
            dict.set(*key, encode_text(value));
        }
    }
    dict.set("ModDate", Object::string_literal(date));
    dict
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `D:20261211210000Z` as `2026-12-11T21:00:00Z` (XMP).
fn iso(pdf_date: &str) -> String {
    let d = pdf_date.trim_start_matches("D:");
    if d.len() < 14 || !d.is_char_boundary(14) {
        return String::new();
    }
    format!(
        "{}-{}-{}T{}:{}:{}Z",
        &d[0..4],
        &d[4..6],
        &d[6..8],
        &d[8..10],
        &d[10..12],
        &d[12..14]
    )
}

/// The shape of a property in the packet.
#[derive(Clone, Copy)]
enum Shape {
    /// `<rdf:Alt><rdf:li xml:lang="x-default">…`
    Alt,
    /// `<rdf:Seq><rdf:li>…`
    Seq,
    Plain,
}

fn element(tag: &str, shape: Shape, value: &str) -> String {
    let v = escape(value);
    match shape {
        Shape::Alt => {
            format!("<{tag}><rdf:Alt><rdf:li xml:lang=\"x-default\">{v}</rdf:li></rdf:Alt></{tag}>")
        }
        Shape::Seq => format!("<{tag}><rdf:Seq><rdf:li>{v}</rdf:li></rdf:Seq></{tag}>"),
        Shape::Plain => format!("<{tag}>{v}</{tag}>"),
    }
}

/// Sets one property of an XMP packet, in the form it has there (element or attribute); a missing
/// one is added to the first `rdf:Description` (when the packet declares its namespace); an empty
/// value removes it.
fn set_property(xml: &str, tag: &str, shape: Shape, value: &str) -> String {
    let name = regex::escape(tag);
    let el = Regex::new(&format!(
        r"(?s)<{name}(?:\s[^>]*)?/>|<{name}(?:\s[^>]*)?>.*?</{name}\s*>"
    ))
    .expect("a valid pattern");
    if el.is_match(xml) {
        let new = if value.is_empty() {
            String::new()
        } else {
            element(tag, shape, value)
        };
        return el.replace(xml, regex::NoExpand(&new)).into_owned();
    }
    let attr = Regex::new(&format!(r#"(?s)\s{name}\s*=\s*("[^"]*"|'[^']*')"#)).expect("a pattern");
    if attr.is_match(xml) {
        let new = if value.is_empty() {
            String::new()
        } else {
            format!(" {tag}=\"{}\"", escape(value))
        };
        return attr.replace(xml, regex::NoExpand(&new)).into_owned();
    }
    let prefix = tag.split(':').next().unwrap_or_default();
    if value.is_empty() || !xml.contains(&format!("xmlns:{prefix}=")) {
        return xml.to_owned();
    }
    // Before the end of the first description (`<rdf:Description …/>` stays as it is: its own
    // properties are attributes, a new element needs an open one).
    match xml.find("</rdf:Description>") {
        Some(at) => format!("{}{}{}", &xml[..at], element(tag, shape, value), &xml[at..]),
        None => xml.to_owned(),
    }
}

/// The packet with the four entries (and the modification date) as given.
pub fn update_xmp(xml: &str, fields: &InfoFields, pdf_date: &str) -> String {
    let mut out = set_property(xml, "dc:title", Shape::Alt, &fields.title);
    out = set_property(&out, "dc:creator", Shape::Seq, &fields.author);
    out = set_property(&out, "dc:description", Shape::Alt, &fields.subject);
    out = set_property(&out, "pdf:Keywords", Shape::Plain, &fields.keywords);
    set_property(&out, "xmp:ModifyDate", Shape::Plain, &iso(pdf_date))
}

/// How much of an XMP packet is unpacked.
pub(super) const MAX_XMP: usize = 16 << 20;

/// The XMP packet of `prev` with the entries of `fields`: its object and the new stream, `None`
/// when there is nothing to change. It is stored without any packing; how the file protects it
/// (`Crypt`) stays.
fn new_packet(
    prev: &Document,
    fields: &InfoFields,
    date: &str,
) -> Result<Option<(ObjectId, Stream)>, EditError> {
    let meta = prev
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|r| r.as_reference().ok())
        .and_then(|root| prev.get_dictionary(root).ok())
        .and_then(|catalog| catalog.get(b"Metadata").ok())
        .and_then(|m| m.as_reference().ok());
    let Some(meta) = meta else {
        return Ok(None);
    };
    let Ok(Object::Stream(stream)) = prev.get_object(meta) else {
        return Ok(None);
    };
    let lookup = |id| prev.objects.get(&id);
    if prev.encryption_state.is_some()
        && stream_filters::has_crypt_by_reference(&stream.dict, &lookup)
    {
        return Err(EditError::Unreadable(
            "a stream names its protection by reference".into(),
        ));
    }
    let bytes = match stream_filters::plain(stream, &lookup, MAX_XMP) {
        Plain::Read(bytes) => bytes,
        // Left as it is, as a packet that is no text.
        Plain::Unreadable => return Ok(None),
        // Writing the dictionary and not the packet would leave the two disagreeing.
        Plain::TooLarge => return Err(EditError::Write("the XMP metadata is too large".into())),
    };
    let Ok(xml) = std::str::from_utf8(&bytes) else {
        return Ok(None);
    };
    let new = update_xmp(xml, fields, date);
    if new == xml {
        return Ok(None);
    }
    let mut dict = stream.dict.clone();
    dict.remove(b"Length");
    stream_filters::keep_crypt_only(&mut dict, &stream.dict, &lookup);
    Ok(Some((meta, Stream::new(dict, new.into_bytes()))))
}

/// Writes the entries into `update` (an incremental update of `prev`): the `/Info` dictionary
/// (the same object when it is indirect, else a new one the trailer names) and the XMP packet.
/// On an error `update` is as it was.
pub fn write(update: &mut Document, prev: &Document, fields: &InfoFields) -> Result<(), EditError> {
    let date = pdf_date(SystemTime::now());
    let packet = new_packet(prev, fields, &date)?;
    let (id, old) = info_of(prev);
    let dict = merged(old.as_ref(), fields, &date);
    let id = id.unwrap_or_else(|| update.new_object_id());
    update.set_object(id, dict);
    update.trailer.set("Info", Object::Reference(id));
    if let Some((meta, stream)) = packet {
        update.set_object(meta, Object::Stream(stream));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    fn fields(title: &str, author: &str) -> InfoFields {
        InfoFields {
            title: title.into(),
            author: author.into(),
            ..Default::default()
        }
    }

    #[test]
    fn text_is_ascii_or_utf16_and_reads_back() {
        let plain = encode_text("Report 1");
        assert_eq!(
            plain,
            Object::String(b"Report 1".to_vec(), StringFormat::Literal)
        );
        let Object::String(bytes, _) = encode_text("Žltý kôň") else {
            panic!("not a string")
        };
        assert_eq!(&bytes[..2], &[0xFE, 0xFF]);
        assert_eq!(decode_text(&bytes), "Žltý kôň");
        assert_eq!(decode_text(b"caf\xE9"), "café");
        assert_eq!(decode_text(&[0xEF, 0xBB, 0xBF, b'o', b'k']), "ok");
    }

    #[test]
    fn the_other_entries_stay_and_an_empty_field_removes_its_entry() {
        let old = dictionary! {
            "Title" => Object::string_literal("Old"),
            "Producer" => Object::string_literal("Tool"),
            "Custom" => Object::string_literal("x"),
            "Author" => Object::string_literal("Somebody"),
        };
        let dict = merged(Some(&old), &fields("New", ""), "D:20260101000000Z");
        assert_eq!(text_of(dict.get(b"Title").ok()), "New");
        assert!(!dict.has(b"Author"));
        assert_eq!(text_of(dict.get(b"Producer").ok()), "Tool");
        assert_eq!(text_of(dict.get(b"Custom").ok()), "x");
        assert_eq!(text_of(dict.get(b"ModDate").ok()), "D:20260101000000Z");
        assert!(merged(None, &fields("", ""), "D:20260101000000Z").has(b"ModDate"));
    }

    #[test]
    fn cleaned_makes_one_line() {
        let f = InfoFields {
            title: "  A \n B\t".into(),
            ..Default::default()
        };
        assert_eq!(f.cleaned().title, "A B");
    }

    const XMP: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:pdf="http://ns.adobe.com/pdf/1.3/" xmlns:xmp="http://ns.adobe.com/xap/1.0/" pdf:Keywords="old, words"><dc:title><rdf:Alt><rdf:li xml:lang="x-default">Old</rdf:li></rdf:Alt></dc:title><xmp:ModifyDate>2020-01-01T00:00:00Z</xmp:ModifyDate></rdf:Description></rdf:RDF></x:xmpmeta>"#;

    #[test]
    fn xmp_elements_attributes_and_missing_properties() {
        let f = InfoFields {
            title: "Nový <názov> & Co".into(),
            author: "Ján".into(),
            subject: String::new(),
            keywords: "a, b".into(),
        };
        let out = update_xmp(XMP, &f, "D:20261211210000Z");
        assert!(out.contains("Nový &lt;názov&gt; &amp; Co</rdf:li>"));
        assert!(!out.contains(">Old<"));
        // The attribute form is kept as an attribute.
        assert!(out.contains(r#"pdf:Keywords="a, b""#));
        // A missing creator is added, a subject that was never there stays away.
        assert!(out.contains("<dc:creator><rdf:Seq><rdf:li>Ján</rdf:li></rdf:Seq></dc:creator>"));
        assert!(!out.contains("dc:description"));
        assert!(out.contains("<xmp:ModifyDate>2026-12-11T21:00:00Z</xmp:ModifyDate>"));
        // Empty removes: the title element and the keywords attribute go.
        let out = update_xmp(XMP, &InfoFields::default(), "D:20261211210000Z");
        assert!(!out.contains("dc:title"));
        assert!(!out.contains("Keywords"));
    }

    #[test]
    fn a_packet_without_the_namespace_is_left_alone() {
        let xml = "<x:xmpmeta><rdf:RDF><rdf:Description></rdf:Description></rdf:RDF></x:xmpmeta>";
        assert_eq!(update_xmp(xml, &fields("T", "A"), "D:20261211210000Z"), xml);
    }

    /// A file with an Info dictionary (direct, indirect or none) and maybe an XMP stream.
    fn document(info: u8, xmp: bool) -> Document {
        let mut doc = Document::with_version("1.5");
        let pages = doc.new_object_id();
        let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => pages };
        if xmp {
            let id = doc.add_object(Stream::new(
                dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
                XMP.as_bytes().to_vec(),
            ));
            catalog.set("Metadata", id);
        }
        let root = doc.add_object(catalog);
        doc.set_object(
            pages,
            dictionary! { "Type" => "Pages", "Kids" => vec![], "Count" => 0 },
        );
        doc.trailer.set("Root", root);
        let info_dict = dictionary! { "Title" => encode_text("Pôvodný"), "Producer" => Object::string_literal("P") };
        match info {
            1 => doc.trailer.set("Info", info_dict),
            2 => {
                let id = doc.add_object(info_dict);
                doc.trailer.set("Info", id);
            }
            _ => {}
        }
        doc
    }

    #[test]
    fn the_info_is_read_and_written_in_all_three_shapes() {
        for shape in [0u8, 1, 2] {
            let prev = document(shape, false);
            let expected = if shape == 0 { "" } else { "Pôvodný" };
            assert_eq!(read(&prev).title, expected, "shape {shape}");
            let mut update = Document::new();
            update.max_id = prev.max_id;
            write(&mut update, &prev, &fields("Žltá kniha", "Ján")).unwrap();
            let Ok(Object::Reference(id)) = update.trailer.get(b"Info") else {
                panic!("the update does not name /Info (shape {shape})")
            };
            let mut merged_doc = prev.clone();
            merged_doc.objects.extend(update.objects.clone());
            merged_doc.trailer.set("Info", Object::Reference(*id));
            let got = read(&merged_doc);
            assert_eq!(got, fields("Žltá kniha", "Ján"), "shape {shape}");
            if shape != 0 {
                let dict = merged_doc.get_dictionary(*id).unwrap();
                assert_eq!(text_of(dict.get(b"Producer").ok()), "P");
            }
        }
    }

    #[test]
    fn the_xmp_stream_is_rewritten_without_its_filter() {
        let prev = document(2, true);
        let mut update = Document::new();
        update.max_id = prev.max_id;
        write(&mut update, &prev, &fields("Nový", "A")).unwrap();
        let stream = update
            .objects
            .values()
            .find_map(|o| match o {
                Object::Stream(s) => Some(s),
                _ => None,
            })
            .expect("the packet is written");
        let text = String::from_utf8(stream.content.clone()).unwrap();
        assert!(text.contains(">Nový</rdf:li>"));
        assert!(!stream.dict.has(b"Filter"));
    }
}
