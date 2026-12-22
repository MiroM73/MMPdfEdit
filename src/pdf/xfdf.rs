//! XFDF (#102), the exchange format of comments: from the annotations of a document to XML and
//! back, and the summary of them. Both ways go through annotation dictionaries, so what is
//! imported is read by the same code as what a file has (`edit_parse`). Positions in XFDF are those
//! of PDF user space. Pure; the text comes from other people and is never trusted.

use std::collections::HashMap;
use std::fmt::Write as _;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::edit::utf16_string;
use super::edit_parse as parse;
pub use super::xfdf_data::ItemData;
use super::xfdf_data::{self, Budget};

/// More comments than this are not read.
pub const MAX_ITEMS: usize = 10_000;
/// More XML nodes than this are not read (each takes memory, also an empty element).
const MAX_NODES: u32 = 4_000_000;
/// A larger file is not read (#135: the data of pictures and attached files is in it).
pub const MAX_BYTES: u64 = 256 * 1024 * 1024;

/// The font an item of a text box names (`/MMFont`, else `/DS`).
pub fn font_of(item: &Item) -> Option<String> {
    if item.dict.get(b"Subtype").and_then(Object::as_name).ok()? != b"FreeText" {
        return None;
    }
    if let Ok(name) = item.dict.get(b"MMFont").and_then(Object::as_name) {
        return Some(String::from_utf8_lossy(name).into_owned());
    }
    let style = parse::text(&Document::new(), &item.dict, b"DS")?;
    parse::default_style(&style).font
}

pub fn set_font(item: &mut Item, font: &str) {
    item.dict
        .set("MMFont", Object::Name(font.as_bytes().to_vec()));
}

/// XFDF element name and PDF `/Subtype`.
const KINDS: [(&str, &str); 15] = [
    ("text", "Text"),
    ("freetext", "FreeText"),
    ("highlight", "Highlight"),
    ("underline", "Underline"),
    ("strikeout", "StrikeOut"),
    ("squiggly", "Squiggly"),
    ("square", "Square"),
    ("circle", "Circle"),
    ("line", "Line"),
    ("polygon", "Polygon"),
    ("polyline", "PolyLine"),
    ("ink", "Ink"),
    ("stamp", "Stamp"),
    ("fileattachment", "FileAttachment"),
    ("caret", "Caret"),
];

/// Attributes that are a PDF text string under another name.
const TEXTS: [(&str, &str); 4] = [
    ("title", "T"),
    ("subject", "Subj"),
    ("state", "State"),
    ("statemodel", "StateModel"),
];

const FLAGS: [(&str, i64); 8] = [
    ("invisible", 1),
    ("hidden", 2),
    ("print", 4),
    ("nozoom", 8),
    ("norotate", 16),
    ("noview", 32),
    ("readonly", 64),
    ("locked", 128),
];

/// One comment on its way between a document and XFDF.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// 0-based.
    pub page: usize,
    /// The annotation dictionary without references to other objects.
    pub dict: Dictionary,
    /// `/NM`, what tells a comment from another one.
    pub name: String,
    /// The `name` of the comment this one replies to.
    pub reply_to: Option<String>,
    /// The picture, appearance or file of a stamp or an attachment (#135); only an export asks
    /// for it.
    pub data: Option<ItemData>,
}

/// What a file has.
#[derive(Debug, Default)]
pub struct Read {
    pub items: Vec<Item>,
    /// Elements that are no comment we know, or are broken.
    pub unknown: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum XfdfError {
    /// Not XML, not XFDF, or with a document type (which could define entities).
    NotXfdf,
    TooLarge,
}

fn element_of(subtype: &[u8]) -> Option<&'static str> {
    KINDS
        .iter()
        .find(|(_, s)| s.as_bytes() == subtype)
        .map(|(e, _)| *e)
}

fn number(value: f32) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    text.to_owned()
}

fn joined(values: &[f32]) -> String {
    values
        .iter()
        .map(|&v| number(v))
        .collect::<Vec<_>>()
        .join(",")
}

/// Text for XML content and attribute values. Characters XML cannot carry are left out.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\r' => out.push_str("&#13;"),
            '\t' | '\n' => out.push(c),
            c if c < ' ' || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}

fn hex_colour(values: &[f32]) -> Option<String> {
    let [r, g, b] = parse::colour(values)?;
    Some(format!("#{r:02X}{g:02X}{b:02X}"))
}

fn annotations(doc: &Document) -> Vec<(usize, Option<ObjectId>, &Dictionary)> {
    let mut out = Vec::new();
    for (page, (_, id)) in doc.get_pages().into_iter().enumerate() {
        let Ok(dict) = doc.get_dictionary(id) else {
            continue;
        };
        let list = parse::get(doc, dict, b"Annots").and_then(|o| o.as_array().ok());
        for item in list.into_iter().flatten() {
            let Some(annot) = parse::resolve(doc, item).and_then(|o| o.as_dict().ok()) else {
                continue;
            };
            out.push((page, item.as_reference().ok(), annot));
        }
    }
    out
}

/// The name a comment has in XFDF: its `/NM`, or one made of its object number.
pub fn name_of(doc: &Document, id: Option<ObjectId>, dict: &Dictionary) -> String {
    parse::text(doc, dict, b"NM")
        .filter(|n| !n.is_empty())
        .or_else(|| id.map(|id| format!("pdf-{}-{}", id.0, id.1)))
        .unwrap_or_default()
}

/// The comments of a document, as they are written to XFDF: every value copied, no references.
pub fn collect(doc: &Document) -> Vec<Item> {
    collect_with(doc, None).0
}

/// [`collect`] with the pictures, appearances and files of stamps and attachments (#135), for an
/// export; the count is that of the comments whose data is left out (too large or too complex).
pub fn collect_with_data(doc: &Document) -> (Vec<Item>, usize) {
    collect_with(doc, Some(xfdf_data::READ_BUDGET))
}

fn collect_with(doc: &Document, mut budget: Option<usize>) -> (Vec<Item>, usize) {
    let mut left_out = 0;
    let all = annotations(doc);
    let names: HashMap<ObjectId, String> = all
        .iter()
        .filter_map(|&(_, id, dict)| Some((id?, name_of(doc, id, dict))))
        .collect();
    let mut out = Vec::new();
    for (page, id, dict) in all {
        let subtype = parse::get(doc, dict, b"Subtype").and_then(|o| o.as_name().ok());
        if subtype.and_then(element_of).is_none() {
            continue;
        }
        let mut copy = Dictionary::new();
        for key in [
            "Subtype",
            "Rect",
            "C",
            "IC",
            "T",
            "Subj",
            "M",
            "F",
            "Contents",
            "CA",
            "BS",
            "Border",
            "QuadPoints",
            "L",
            "LE",
            "InkList",
            "Vertices",
            "Name",
            "State",
            "StateModel",
            "IT",
            "CL",
            "RD",
            "DA",
            "DS",
            "Q",
            "MMFont",
            "Rotate",
            // The scale of a measurement (#200); written as attributes of our own.
            "Measure",
            "MMMeasure",
            // How a stamp of ours was turned (#132).
            "MMStamp",
        ] {
            if let Some(value) = parse::get(doc, dict, key.as_bytes()) {
                copy.set(key, direct(doc, value, 0));
            }
        }
        let data = match (&mut budget, subtype) {
            (Some(left), Some(subtype)) => {
                xfdf_data::of(doc, dict, subtype, left).unwrap_or_else(|()| {
                    left_out += 1;
                    None
                })
            }
            _ => None,
        };
        out.push(Item {
            page,
            data,
            name: name_of(doc, id, dict),
            reply_to: dict
                .get(b"IRT")
                .and_then(Object::as_reference)
                .ok()
                .and_then(|parent| names.get(&parent).cloned()),
            dict: copy,
        });
    }
    (out, left_out)
}

/// A value with what it refers to put in its place.
fn direct(doc: &Document, value: &Object, depth: usize) -> Object {
    let Some(value) = parse::resolve(doc, value).filter(|_| depth < 8) else {
        return Object::Null;
    };
    match value {
        Object::Array(items) => {
            Object::Array(items.iter().map(|o| direct(doc, o, depth + 1)).collect())
        }
        Object::Dictionary(dict) => {
            let mut out = Dictionary::new();
            for (key, value) in dict.iter() {
                out.set(key.clone(), direct(doc, value, depth + 1));
            }
            Object::Dictionary(out)
        }
        Object::Stream(_) => Object::Null,
        other => other.clone(),
    }
}

/// The XFDF file of the comments.
#[cfg(test)]
pub fn write(items: &[Item]) -> String {
    write_counted(items).0
}

/// [`write`], and how many comments had their data left out because the file would be too large.
pub fn write_counted(items: &[Item]) -> (String, usize) {
    let doc = Document::new();
    let mut budget = Budget::default();
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <xfdf xmlns=\"http://ns.adobe.com/xfdf/\" xml:space=\"preserve\">\n<annots>\n",
    );
    for item in items {
        let dict = &item.dict;
        let name = |key: &[u8]| {
            dict.get(key)
                .and_then(Object::as_name)
                .ok()
                .map(|n| String::from_utf8_lossy(n).into_owned())
        };
        let Some(element) = dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .ok()
            .and_then(element_of)
        else {
            continue;
        };
        let numbers = |key: &[u8]| dict.get(key).ok().and_then(|o| parse::numbers(&doc, o));
        let text = |key: &[u8]| parse::text(&doc, dict, key);
        let mut attributes: Vec<(&str, String)> = vec![("page", item.page.to_string())];
        if let Some(r) = numbers(b"Rect") {
            attributes.push(("rect", joined(&r)));
        }
        if let Some(c) = numbers(b"C").and_then(|c| hex_colour(&c)) {
            attributes.push(("color", c));
        }
        if let Some(c) = numbers(b"IC").and_then(|c| hex_colour(&c)) {
            attributes.push(("interior-color", c));
        }
        attributes.push(("name", item.name.clone()));
        for (attribute, key) in TEXTS {
            if let Some(value) = text(key.as_bytes()) {
                attributes.push((attribute, value));
            }
        }
        if let Some(date) = text(b"M") {
            attributes.push(("date", date));
        }
        if let Ok(flags) = dict.get(b"F").and_then(Object::as_i64) {
            let set: Vec<&str> = FLAGS
                .iter()
                .filter(|(_, bit)| flags & bit != 0)
                .map(|(n, _)| *n)
                .collect();
            attributes.push(("flags", set.join(",")));
        }
        if let Some(opacity) = dict.get(b"CA").ok().and_then(|o| parse::number(&doc, o)) {
            attributes.push(("opacity", number(opacity)));
        }
        let style = dict.get(b"BS").and_then(Object::as_dict).ok();
        let width = style
            .and_then(|bs| bs.get(b"W").ok())
            .and_then(|o| parse::number(&doc, o))
            .or_else(|| numbers(b"Border").and_then(|b| b.get(2).copied()));
        if let Some(width) = width {
            attributes.push(("width", number(width)));
        }
        if let Some(bs) = style
            && bs.get(b"S").and_then(Object::as_name).ok() == Some(&b"D"[..])
        {
            attributes.push(("style", "dash".into()));
            if let Some(d) = bs.get(b"D").ok().and_then(|o| parse::numbers(&doc, o)) {
                attributes.push(("dashes", joined(&d)));
            }
        }
        if let Some(q) = numbers(b"QuadPoints") {
            attributes.push(("coords", joined(&q)));
        }
        if let Some(l) = numbers(b"L")
            && l.len() == 4
        {
            attributes.push(("start", joined(&l[..2])));
            attributes.push(("end", joined(&l[2..])));
        }
        match dict.get(b"LE") {
            Ok(Object::Array(ends)) => {
                for (attribute, end) in ["head", "tail"].into_iter().zip(ends) {
                    if let Ok(n) = end.as_name() {
                        attributes.push((attribute, String::from_utf8_lossy(n).into_owned()));
                    }
                }
            }
            Ok(Object::Name(n)) => {
                attributes.push(("head", String::from_utf8_lossy(n).into_owned()));
            }
            _ => {}
        }
        if let Some(icon) = name(b"Name") {
            attributes.push(("icon", icon));
        }
        if let Some(intent) = name(b"IT") {
            attributes.push(("IT", intent));
        }
        if let Some(cl) = numbers(b"CL") {
            attributes.push(("callout", joined(&cl)));
        }
        if let Some(rd) = numbers(b"RD") {
            attributes.push(("fringe", joined(&rd)));
        }
        if let Some(font) = name(b"MMFont") {
            attributes.push(("mm-font", font));
        }
        // The scale of a measurement (#125, #200): ISO 19444-1 has no form of it we could confirm,
        // so two attributes of our own carry it (millimetres per point with all digits and the
        // unit, and whether this program made the shape, which decides if it is editable).
        if matches!(element, "line" | "polyline" | "polygon")
            && let Some(scale) = dict
                .get(b"Measure")
                .ok()
                .and_then(|m| crate::pdf::measure::read(&doc, m))
        {
            attributes.push(("mm-measure", scale.to_attr()));
            if dict.get(b"MMMeasure").is_ok() {
                attributes.push(("mm-measure-own", "1".into()));
            }
        }
        if let Some(turn) = dict
            .get(b"Rotate")
            .ok()
            .and_then(|o| parse::number(&doc, o))
        {
            attributes.push(("rotation", number(turn)));
        }
        if let Some(parent) = &item.reply_to {
            attributes.push(("inreplyto", parent.clone()));
            attributes.push(("replyType", "reply".into()));
        }
        let (data_attributes, data_text) = xfdf_data::write(item, &mut budget);
        attributes.extend(data_attributes);

        let _ = write!(out, "<{element}");
        for (key, value) in attributes {
            let _ = write!(out, " {key}=\"{}\"", escape(&value));
        }
        out.push('>');
        if let Some(contents) = text(b"Contents") {
            let contents = contents.replace("\r\n", "\n").replace('\r', "\n");
            let _ = write!(out, "<contents>{}</contents>", escape(&contents));
        }
        if let Some(da) = text(b"DA") {
            let _ = write!(
                out,
                "<defaultappearance>{}</defaultappearance>",
                escape(&da)
            );
        }
        if let Some(ds) = text(b"DS") {
            let _ = write!(out, "<defaultstyle>{}</defaultstyle>", escape(&ds));
        }
        if let Ok(Object::Array(strokes)) = dict.get(b"InkList") {
            out.push_str("<inklist>");
            for stroke in strokes {
                let points = parse::numbers(&doc, stroke).unwrap_or_default();
                let gesture: Vec<String> = points
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| joined(p))
                    .collect();
                let _ = write!(out, "<gesture>{}</gesture>", gesture.join(";"));
            }
            out.push_str("</inklist>");
        }
        if let Some(vertices) = numbers(b"Vertices") {
            let points: Vec<String> = vertices
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| joined(p))
                .collect();
            let _ = write!(out, "<vertices>{}</vertices>", points.join(";"));
        }
        out.push_str(&data_text);
        let _ = writeln!(out, "</{element}>");
    }
    out.push_str("</annots>\n</xfdf>\n");
    (out, budget.left_out)
}

/// Finite numbers separated by commas or semicolons.
fn list(value: &str) -> Option<Vec<f32>> {
    value
        .split([',', ';'])
        .map(|v| v.trim().parse::<f32>().ok().filter(|v| v.is_finite()))
        .collect()
}

fn array(values: &[f32]) -> Object {
    Object::Array(values.iter().map(|&v| Object::Real(f64::from(v))).collect())
}

fn colour_array(value: &str) -> Option<Object> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let part = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    let parts = [part(0)?, part(2)?, part(4)?].map(|v| f32::from(v) / 255.0);
    Some(array(&parts))
}

fn name_object(value: &str) -> Object {
    Object::Name(value.as_bytes().to_vec())
}

fn item(
    node: roxmltree::Node<'_, '_>,
    element: &str,
    subtype: &str,
    budget: &mut usize,
) -> Option<Item> {
    let attribute = |name: &str| node.attribute(name);
    let child = |name: &str| {
        node.children()
            .find(|c| c.is_element() && c.tag_name().name() == name)
    };
    let content = |name: &str| {
        child(name).map(|c| {
            let text: String = c
                .descendants()
                .filter_map(|d| d.is_text().then(|| d.text()).flatten())
                .collect();
            text
        })
    };
    let page = attribute("page")?.trim().parse().ok()?;
    let rect = list(attribute("rect")?).filter(|r| r.len() == 4)?;
    let mut dict = Dictionary::new();
    dict.set("Subtype", name_object(subtype));
    dict.set("Rect", array(&rect));
    if let Some(c) = attribute("color").and_then(colour_array) {
        dict.set("C", c);
    }
    if let Some(c) = attribute("interior-color").and_then(colour_array) {
        dict.set("IC", c);
    }
    for (name, key) in TEXTS {
        if let Some(value) = attribute(name) {
            dict.set(key, utf16_string(value));
        }
    }
    if let Some(date) = attribute("date") {
        dict.set("M", utf16_string(date));
    }
    let flags = attribute("flags").map_or(4, |f| {
        f.split(',')
            .filter_map(|f| FLAGS.iter().find(|(n, _)| *n == f.trim()))
            .fold(0, |all, (_, bit)| all | bit)
    });
    dict.set("F", flags);
    if let Some(&[opacity]) = attribute("opacity").and_then(list).as_deref() {
        dict.set("CA", Object::Real(f64::from(opacity.clamp(0.0, 1.0))));
    }
    if let Some(&[width]) = attribute("width").and_then(list).as_deref() {
        let dashed = attribute("style") == Some("dash");
        let mut bs = Dictionary::new();
        bs.set("W", Object::Real(f64::from(width)));
        bs.set("S", name_object(if dashed { "D" } else { "S" }));
        if dashed {
            let dashes = attribute("dashes").and_then(list).unwrap_or(vec![3.0]);
            bs.set("D", array(&dashes));
        }
        dict.set("BS", bs);
    }
    for (name, key) in [
        ("coords", "QuadPoints"),
        ("callout", "CL"),
        ("fringe", "RD"),
    ] {
        if let Some(values) = attribute(name).and_then(list) {
            dict.set(key, array(&values));
        }
    }
    if let (Some(from), Some(to)) = (
        attribute("start").and_then(list),
        attribute("end").and_then(list),
    ) {
        dict.set("L", array(&[from, to].concat()));
    }
    let (head, tail) = (attribute("head"), attribute("tail"));
    if head.is_some() || tail.is_some() {
        if subtype == "FreeText" {
            dict.set("LE", name_object(head.unwrap_or("None")));
        } else {
            let ends = [head, tail].map(|e| name_object(e.unwrap_or("None")));
            dict.set("LE", ends.to_vec());
        }
    }
    for (name, key) in [("icon", "Name"), ("IT", "IT"), ("mm-font", "MMFont")] {
        if let Some(value) = attribute(name) {
            dict.set(key, name_object(value));
        }
    }
    // The scale of a measurement: only on the shapes that have one, validated, and the dictionary
    // is built as the program builds its own.
    if matches!(subtype, "Line" | "PolyLine" | "Polygon")
        && let Some(scale) = attribute("mm-measure").and_then(crate::pdf::measure::Scale::from_attr)
    {
        dict.set("Measure", scale.measure_dict());
        if attribute("mm-measure-own") == Some("1") {
            dict.set("MMMeasure", 1_i64);
            if subtype == "Line" {
                // What this program writes for a distance (`shape_ap.rs`).
                dict.set("Cap", true);
                dict.set("CP", name_object("Inline"));
            }
        }
    }
    if let Some(&[turn]) = attribute("rotation").and_then(list).as_deref() {
        dict.set("Rotate", turn as i64);
    }
    // `/Contents` is plain text; a file with rich text only gives its letters.
    if let Some(text) = content("contents").or_else(|| content("contents-richtext")) {
        let text = text.replace("\r\n", "\n").replace('\n', "\r");
        dict.set("Contents", utf16_string(&text));
    }
    if let Some(da) = content("defaultappearance") {
        dict.set("DA", Object::string_literal(da));
    }
    if let Some(ds) = content("defaultstyle") {
        dict.set("DS", utf16_string(&ds));
    }
    if let Some(ink) = child("inklist") {
        let strokes: Option<Vec<Object>> = ink
            .children()
            .filter(|c| c.is_element())
            .map(|g| g.text().and_then(list).map(|points| array(&points)))
            .collect();
        dict.set("InkList", strokes?);
    }
    if let Some(vertices) = child("vertices")
        .and_then(|v| v.text())
        .and_then(list)
        .filter(|v| v.len() >= 4 && v.len() % 2 == 0)
    {
        dict.set("Vertices", array(&vertices));
    }
    let data = xfdf_data::read(node, element, &mut dict, budget);
    Some(Item {
        page,
        name: attribute("name").unwrap_or_default().to_owned(),
        reply_to: attribute("inreplyto").map(str::to_owned),
        dict,
        data,
    })
}

/// Reads an XFDF file.
pub fn read(bytes: &[u8]) -> Result<Read, XfdfError> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(XfdfError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| XfdfError::NotXfdf)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // A document type is refused, so no entity is ever expanded; the nodes are counted.
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_NODES,
        ..Default::default()
    };
    let tree =
        roxmltree::Document::parse_with_options(text, options).map_err(|_| XfdfError::NotXfdf)?;
    let root = tree.root_element();
    if root.tag_name().name() != "xfdf" {
        return Err(XfdfError::NotXfdf);
    }
    let mut out = Read::default();
    let mut budget = xfdf_data::READ_BUDGET;
    let annots = root
        .children()
        .filter(|c| c.tag_name().name() == "annots")
        .flat_map(|a| a.children())
        .filter(|c| c.is_element());
    for node in annots {
        if out.items.len() >= MAX_ITEMS {
            return Err(XfdfError::TooLarge);
        }
        let kind = KINDS.iter().find(|(e, _)| *e == node.tag_name().name());
        match kind.and_then(|(element, subtype)| item(node, element, subtype, &mut budget)) {
            Some(item) => out.items.push(item),
            None => out.unknown += 1,
        }
    }
    Ok(out)
}

/// One comment of a summary (the text and HTML files here and the printed PDF of
/// `summary_pdf.rs` all list the same entries).
pub struct Entry {
    /// 0-based.
    pub page: usize,
    pub kind: &'static str,
    pub author: String,
    pub text: String,
    /// `text` is the review state: a reply that only sets it.
    pub state_only: bool,
    pub reply: bool,
}

/// The text of an entry as a summary shows it.
pub fn shown(e: &Entry, labels: &Labels) -> String {
    if e.state_only {
        (labels.word)(&e.text)
    } else {
        e.text.clone()
    }
}

pub fn entries(items: &[Item]) -> Vec<Entry> {
    let doc = Document::new();
    items
        .iter()
        .filter_map(|item| {
            let subtype = item.dict.get(b"Subtype").and_then(Object::as_name).ok()?;
            let read = |key: &[u8]| parse::text(&doc, &item.dict, key).unwrap_or_default();
            let state = read(b"State");
            let mut text = read(b"Contents").replace("\r\n", "\n").replace('\r', "\n");
            let state_only = text.trim().is_empty();
            if state_only {
                text = state;
            }
            Some(Entry {
                page: item.page,
                kind: match item.dict.get(b"IT").and_then(Object::as_name) {
                    Ok(b"FreeTextCallout") => "callout",
                    // Measurements (#125).
                    Ok(b"LineDimension") => "distance",
                    Ok(b"PolyLineDimension") => "perimeter",
                    Ok(b"PolygonDimension") => "area",
                    _ => element_of(subtype)?,
                },
                author: read(b"T"),
                text,
                state_only,
                reply: item.reply_to.is_some(),
            })
        })
        .collect()
}

/// The words of a summary in the language of the program.
pub struct Labels {
    pub title: String,
    pub page: String,
    /// The word for the XFDF name of a kind of comment, or for a review state.
    pub word: fn(&str) -> String,
}

/// The comments as a plain list: page, kind, author, text.
pub fn summary_text(items: &[Item], labels: &Labels) -> String {
    let mut out = format!("{}\n", labels.title);
    let mut page = None;
    for e in entries(items) {
        if page != Some(e.page) {
            page = Some(e.page);
            let _ = write!(out, "\n{} {}\n", labels.page, e.page + 1);
        }
        let indent = if e.reply { "    " } else { "  " };
        let _ = writeln!(out, "{indent}[{}] {}", (labels.word)(e.kind), e.author);
        for line in shown(&e, labels).lines() {
            let _ = writeln!(out, "{indent}  {line}");
        }
    }
    out
}

/// The same as a web page; everything from the document is escaped.
pub fn summary_html(items: &[Item], labels: &Labels) -> String {
    let mut out = format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>{0}</title>\n\
         <style>body{{font-family:sans-serif}} .c{{margin:.5em 0}} .r{{margin-left:2em}} \
         .t{{white-space:pre-wrap}} small{{color:#666}}</style></head><body>\n<h1>{0}</h1>\n",
        escape(&labels.title)
    );
    let mut page = None;
    for e in entries(items) {
        if page != Some(e.page) {
            page = Some(e.page);
            let _ = writeln!(out, "<h2>{} {}</h2>", escape(&labels.page), e.page + 1);
        }
        let class = if e.reply { "c r" } else { "c" };
        let _ = writeln!(
            out,
            "<div class=\"{class}\"><b>{}</b> <small>{}</small><div class=\"t\">{}</div></div>",
            escape(&e.author),
            escape(&(labels.word)(e.kind)),
            escape(&shown(&e, labels))
        );
    }
    out.push_str("</body></html>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
<square page="1" rect="10,20,30,40" color="#FF0000" name="a" title="M &amp; M" width="2" flags="print">
<contents><![CDATA[<b> one]]>&#13;two</contents></square>
<text page="0" rect="1,2,3,4" name="b" inreplyto="a" state="Accepted" statemodel="Review"/>
<square page="0" rect="1,2,3,nan" name="bad"/>
<sound page="0" rect="1,2,3,4"/>
</annots></xfdf>"##;

    #[test]
    fn a_file_is_read_and_written_back() {
        let read = read(FILE.as_bytes()).unwrap();
        assert_eq!((read.items.len(), read.unknown), (2, 2));
        assert_eq!(read.items[0].page, 1);
        assert_eq!(read.items[1].reply_to.as_deref(), Some("a"));
        let again = super::read(write(&read.items).as_bytes()).unwrap();
        assert_eq!(again.items, read.items);
        let labels = Labels {
            title: "Comments".into(),
            page: "Page".into(),
            word: str::to_owned,
        };
        let text = summary_text(&read.items, &labels);
        assert!(text.contains("Page 2") && text.contains("M & M") && text.contains("<b> one"));
        assert!(text.contains("Accepted"));
        let html = summary_html(&read.items, &labels);
        assert!(html.contains("M &amp; M") && html.contains("&lt;b&gt; one"));
        assert!(!html.contains("<b> one"));
    }

    #[test]
    fn the_vertices_of_a_polygon_are_written_and_read_in_the_standard_form() {
        let file = r#"<xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
<polygon page="0" rect="0,0,50,50" name="p"><vertices>0,0;50,0;25,50</vertices></polygon>
<polyline page="0" rect="0,0,50,50" name="q"><vertices>0,0;50</vertices></polyline>
</annots></xfdf>"#;
        let read = read(file.as_bytes()).unwrap();
        // The second one has an odd list: it comes without vertices.
        assert_eq!(read.items.len(), 2);
        let first = read.items[0]
            .dict
            .get(b"Vertices")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(first.len(), 6);
        assert!(read.items[1].dict.get(b"Vertices").is_err());
        let out = write(&read.items);
        assert!(out.contains("<vertices>0,0;50,0;25,50</vertices>"), "{out}");
        assert_eq!(super::read(out.as_bytes()).unwrap().items, read.items);
    }

    #[test]
    fn a_document_type_and_other_files_are_refused() {
        let bomb = "<!DOCTYPE xfdf [<!ENTITY a \"aaaa\">]><xfdf><annots/></xfdf>";
        assert_eq!(read(bomb.as_bytes()).unwrap_err(), XfdfError::NotXfdf);
        assert_eq!(read(b"<html/>").unwrap_err(), XfdfError::NotXfdf);
        assert_eq!(read(b"%PDF-1.7").unwrap_err(), XfdfError::NotXfdf);
        assert_eq!(read(&[0xff, 0xfe]).unwrap_err(), XfdfError::NotXfdf);
    }

    /// Measurements are named by what they measure, not by the shape they are drawn with.
    #[test]
    fn a_summary_names_measurements() {
        let item = |subtype: &str, intent: &str| {
            let mut read = read(FILE.as_bytes()).unwrap().items.remove(0);
            read.dict.set("Subtype", subtype);
            read.dict.set("IT", intent);
            read
        };
        let kinds: Vec<&str> = entries(&[
            item("Line", "LineDimension"),
            item("PolyLine", "PolyLineDimension"),
            item("Polygon", "PolygonDimension"),
        ])
        .iter()
        .map(|e| e.kind)
        .collect();
        assert_eq!(kinds, ["distance", "perimeter", "area"]);
    }
}
