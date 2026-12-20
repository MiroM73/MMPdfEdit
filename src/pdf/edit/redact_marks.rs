//! The marks for redaction (#108) of a written file, and what applying them needs besides the core
//! (`redact/`): the areas of all `/Redact` annotations, the texts outside of the pages that may
//! repeat what is marked, a copy without its properties, and a page the core has to replace by a
//! picture. Pure, like the core.

use std::collections::{BTreeMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::clean::write_document;
use super::info::decode_text;
use super::redact::Areas;
use super::security::Security;
use super::{EditError, read_document};
use crate::pdf::annot::{PageGeometry, UserRect};
use crate::pdf::edit_parse::{self as parse, get, numbers, resolve};

/// The most bookmarks that are read (a damaged outline may be a circle).
const MAX_BOOKMARKS: usize = 100_000;

/// The marks of one page.
#[derive(Clone, Debug, PartialEq)]
pub struct PageMarks {
    pub geometry: PageGeometry,
    /// The areas of each mark in the unrotated user space of the page.
    pub marks: Vec<Vec<UserRect>>,
}

/// The marks of a file by page as shown (0-based).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    pub pages: BTreeMap<usize, PageMarks>,
    /// All pages of the file.
    pub count: usize,
}

impl Marks {
    pub fn total(&self) -> usize {
        self.pages.values().map(|p| p.marks.len()).sum()
    }

    pub fn areas(&self) -> Areas {
        let pages = self.pages.iter();
        pages.map(|(&page, p)| (page, p.marks.concat())).collect()
    }
}

fn is_mark(doc: &Document, dict: &Dictionary) -> bool {
    get(doc, dict, b"Subtype").and_then(|o| o.as_name().ok()) == Some(b"Redact")
}

/// The annotations of a page: their object (when they have one) and dictionary.
fn annotations<'a>(
    doc: &'a Document,
    page: &'a Dictionary,
) -> impl Iterator<Item = (Option<ObjectId>, &'a Dictionary)> {
    let list = get(doc, page, b"Annots").and_then(|o| o.as_array().ok());
    list.into_iter().flatten().filter_map(|object| {
        let dict = resolve(doc, object)?.as_dict().ok()?;
        Some((object.as_reference().ok(), dict))
    })
}

/// The areas of a mark: its `/QuadPoints`, else its `/Rect`.
fn areas_of(doc: &Document, dict: &Dictionary) -> Vec<UserRect> {
    let points = dict.get(b"QuadPoints").ok().and_then(|o| numbers(doc, o));
    let points = points.unwrap_or_default();
    let (quads, rest) = points.as_chunks::<8>();
    if !quads.is_empty() && rest.is_empty() {
        // The box around the corners, whatever their order and whatever way the text runs.
        return quads
            .iter()
            .map(|q| {
                let all = |from: usize| q.iter().copied().skip(from).step_by(2);
                UserRect {
                    x0: all(0).fold(f32::MAX, f32::min),
                    y0: all(1).fold(f32::MAX, f32::min),
                    x1: all(0).fold(f32::MIN, f32::max),
                    y1: all(1).fold(f32::MIN, f32::max),
                }
            })
            .collect();
    }
    let rect = dict.get(b"Rect").ok();
    rect.and_then(|o| parse::rectangle(doc, o))
        .into_iter()
        .collect()
}

/// Every mark of the file, also one that is not shown (hidden ones were made to be applied too).
/// One without an area is an error: it would be taken away as if it had been applied.
pub fn marks_of(bytes: &[u8], password: Option<&str>) -> Result<Marks, EditError> {
    let (doc, _) = read_document(bytes, password)?;
    let mut marks = Marks::default();
    let mut seen = HashSet::new();
    for (number, id) in doc.get_pages().into_values().enumerate() {
        marks.count += 1;
        let page = doc
            .get_dictionary(id)
            .map_err(|e| EditError::Unreadable(e.to_string()))?;
        // A page may be in the tree twice.
        if !seen.insert(id) {
            continue;
        }
        let mut list = Vec::new();
        for (_, dict) in annotations(&doc, page).filter(|(_, d)| is_mark(&doc, d)) {
            let areas = areas_of(&doc, dict);
            let usable = |r: &UserRect| r.width() >= 0.01 && r.height() >= 0.01;
            if areas.is_empty() || !areas.iter().all(usable) {
                return Err(EditError::EmptyMark(number));
            }
            list.push(areas);
        }
        if !list.is_empty() {
            let geometry = parse::page_geometry(&doc, page);
            let marks_here = PageMarks {
                geometry,
                marks: list,
            };
            marks.pages.insert(number, marks_here);
        }
    }
    Ok(marks)
}

/// Whether a mark is left anywhere in the file, on a page or not.
pub fn has_marks(bytes: &[u8], password: Option<&str>) -> Result<bool, EditError> {
    let (doc, _) = read_document(bytes, password)?;
    let object = doc
        .objects
        .values()
        .any(|o| o.as_dict().is_ok_and(|d| is_mark(&doc, d)));
    let listed = || {
        doc.get_pages().into_values().any(|id| {
            let page = doc.get_dictionary(id);
            page.is_ok_and(|page| annotations(&doc, page).any(|(_, d)| is_mark(&doc, d)))
        })
    };
    Ok(object || listed())
}

/// The file with something at the end of these pages that cannot be read, so that the core
/// replaces each of them by a picture: what is wrong with them only the engine sees.
pub fn force_picture(
    bytes: &[u8],
    password: Option<&str>,
    pages: &[usize],
) -> Result<Vec<u8>, EditError> {
    let (mut doc, _) = read_document(bytes, password)?;
    let order: Vec<ObjectId> = doc.get_pages().into_values().collect();
    for &number in pages {
        let &id = order.get(number).ok_or(EditError::NoSuchTarget)?;
        // A string without an end.
        let unreadable = doc.add_object(Stream::new(Dictionary::new(), b"\n(".to_vec()));
        let page = doc
            .get_dictionary(id)
            .map_err(|_| EditError::NoSuchTarget)?;
        let mut contents = match page.get(b"Contents") {
            Ok(entry) => match resolve(&doc, entry) {
                Some(Object::Array(list)) => list.clone(),
                _ => vec![entry.clone()],
            },
            Err(_) => Vec::new(),
        };
        contents.push(Object::Reference(unreadable));
        let mut page = page.clone();
        page.set("Contents", contents);
        doc.objects.insert(id, page.into());
    }
    write_document(doc, None, &Security::Keep, false)
}

/// The file with the content of its pages alone, for the pictures of them: no annotation, no
/// form field.
pub fn content_only(bytes: &[u8], password: Option<&str>) -> Result<Vec<u8>, EditError> {
    let (mut doc, _) = read_document(bytes, password)?;
    for id in doc.get_pages().into_values() {
        let page = doc.get_dictionary_mut(id);
        page.map_err(|_| EditError::NoSuchTarget)?.remove(b"Annots");
    }
    if let Ok(catalog) = doc.catalog_mut() {
        catalog.remove(b"AcroForm");
    }
    write_document(doc, None, &Security::Keep, false)
}

fn catalog(doc: &Document) -> Option<&Dictionary> {
    get(doc, &doc.trailer, b"Root")?.as_dict().ok()
}

/// The file has document information or an XMP packet.
pub fn has_properties(bytes: &[u8], password: Option<&str>) -> Result<bool, EditError> {
    let (doc, _) = read_document(bytes, password)?;
    let info = get(&doc, &doc.trailer, b"Info").and_then(|o| o.as_dict().ok());
    Ok(info.is_some_and(|d| !d.is_empty()) || catalog(&doc).is_some_and(|c| c.has(b"Metadata")))
}

/// The file without its document information (every entry, also those of other programs) and
/// without the XMP packet, which repeats it.
pub fn without_properties(bytes: &[u8], password: Option<&str>) -> Result<Vec<u8>, EditError> {
    let (mut doc, _) = read_document(bytes, password)?;
    doc.trailer.remove(b"Info");
    if let Ok(catalog) = doc.catalog_mut() {
        catalog.remove(b"Metadata");
    }
    write_document(doc, None, &Security::Keep, false)
}

/// Where a text that is not on a page was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    Bookmark,
    /// The document information or the XMP packet.
    Property,
    /// The name or the description of an attached file.
    Attachment,
    Comment,
    Field,
}

fn string(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<String> {
    match get(doc, dict, key)? {
        Object::String(bytes, _) => Some(decode_text(bytes)),
        _ => None,
    }
    .filter(|text| !text.trim().is_empty())
}

/// The texts of a file that are not on its pages. Left out are the comments and fields in the
/// `areas`, which go with them.
pub fn texts_of(
    bytes: &[u8],
    password: Option<&str>,
    areas: &Areas,
) -> Result<Vec<(Place, String)>, EditError> {
    let (doc, _) = read_document(bytes, password)?;
    let mut texts = Vec::new();
    bookmarks(&doc, &mut texts);
    if let Some(info) = get(&doc, &doc.trailer, b"Info").and_then(|o| o.as_dict().ok()) {
        for (key, _) in info {
            texts.extend(string(&doc, info, key).map(|text| (Place::Property, text)));
        }
    }
    let packet = catalog(&doc)
        .and_then(|c| get(&doc, c, b"Metadata")?.as_stream().ok())
        .and_then(|s| s.get_plain_content().ok());
    if let Some(packet) = packet {
        texts.push((
            Place::Property,
            plain_xml(&String::from_utf8_lossy(&packet)),
        ));
    }
    let mut gone = HashSet::new();
    for (number, id) in doc.get_pages().into_values().enumerate() {
        let Ok(page) = doc.get_dictionary(id) else {
            continue;
        };
        for (object, dict) in annotations(&doc, page).filter(|(_, d)| !is_mark(&doc, d)) {
            let rect = dict.get(b"Rect").ok();
            let rect = rect.and_then(|o| parse::rectangle(&doc, o));
            let marked = areas.get(&number).into_iter().flatten();
            let goes = rect.is_some_and(|r| marked.clone().any(|a| overlap(&r, a)));
            if goes {
                let parent = dict.get(b"Parent").and_then(Object::as_reference).ok();
                gone.extend(object);
                gone.extend(parent);
            } else if get(&doc, dict, b"Subtype").and_then(|o| o.as_name().ok()) != Some(b"Widget")
            {
                let parts = [&b"Contents"[..], b"T", b"Subj"];
                let parts = parts.iter().filter_map(|key| string(&doc, dict, key));
                texts.extend(parts.map(|text| (Place::Comment, text)));
            }
        }
    }
    for (id, object) in &doc.objects {
        let Ok(dict) = object.as_dict() else {
            continue;
        };
        if dict.has(b"EF") {
            let parts = [&b"UF"[..], b"F", b"Desc"];
            let parts = parts.iter().filter_map(|key| string(&doc, dict, key));
            texts.extend(parts.map(|text| (Place::Attachment, text)));
        } else if dict.has(b"V") && (dict.has(b"FT") || dict.has(b"T")) && !gone.contains(id) {
            texts.extend(string(&doc, dict, b"V").map(|text| (Place::Field, text)));
        }
    }
    texts.sort();
    texts.dedup();
    Ok(texts)
}

pub fn overlap(a: &UserRect, b: &UserRect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

fn bookmarks(doc: &Document, texts: &mut Vec<(Place, String)>) {
    let Some(root) = catalog(doc).and_then(|c| get(doc, c, b"Outlines")?.as_dict().ok()) else {
        return;
    };
    let next = |dict: &Dictionary, key| dict.get(key).and_then(Object::as_reference).ok();
    let mut waiting: Vec<ObjectId> = next(root, b"First").into_iter().collect();
    let mut seen = HashSet::new();
    while let Some(id) = waiting.pop() {
        if seen.len() >= MAX_BOOKMARKS || !seen.insert(id) {
            continue;
        }
        let Ok(dict) = doc.get_dictionary(id) else {
            continue;
        };
        texts.extend(string(doc, dict, b"Title").map(|text| (Place::Bookmark, text)));
        waiting.extend(next(dict, b"Next"));
        waiting.extend(next(dict, b"First"));
    }
}

/// The texts between the tags of an XMP packet and in their attributes.
fn plain_xml(xml: &str) -> String {
    let mut out = String::new();
    for c in xml.chars() {
        // Names of elements and of attributes stay; they repeat nothing of a document.
        out.push(if matches!(c, '<' | '>' | '"' | '\'') {
            ' '
        } else {
            c
        });
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}
