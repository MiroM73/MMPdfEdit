//! Redaction (#108), part A: text, pictures and drawings under marked areas are **removed** from a
//! document, not covered. Pure: no engine and no UI; the design is in `docs/issues/107-redaction.md`.
//!
//! - [`check`] changes nothing and says what would happen and which pages have to become pictures,
//! - [`apply`] writes the new file,
//! - [`verify`] reads a written file again and lists what is still in the areas.
//!
//! The rule everywhere is *fail closed*: what the code does not understand for certain is not
//! guessed, the page is replaced by a picture ([`RasterReason`] says why). The new file is written
//! from scratch like a cleaned copy (`clean.rs`), so no older revision is in it, and an object
//! that held something removed leaves the file unless something else still draws it (`live.rs`).
//!
//! | file | what |
//! |---|---|
//! | `lexer.rs` | strict reading of a content stream; operators keep their bytes |
//! | `walk.rs`, `walk/` | the graphics state, forms, pictures, marked content; writes the new stream |
//! | `text.rs`, `fonts.rs` | the glyphs and where they are |
//! | `paths.rs` | lines, rectangles, clip paths |
//! | `images.rs`, `inline.rs` | samples of pictures and their masks |
//! | `annots.rs`, `structure.rs` | comments, links, fields; the texts of the structure tree |
//! | `raster.rs` | a page that becomes a picture |

// The program calls this from part B of #108 (marking and applying) on; until then only tests do.
#![allow(dead_code)]

mod annots;
mod fonts;
mod geom;
mod images;
mod inline;
mod lexer;
mod live;
mod paths;
mod raster;
mod structure;
mod text;
mod walk;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::clean::{count_signatures, scrub, write_document};
use super::pages::inherited_raw;
use super::security::Security;
use super::{EditError, read_document};
use crate::pdf::annot::UserRect;
use crate::pdf::edit_parse::{get, resolve};
use geom::Rect;
pub use raster::Raster;
use structure::{Losses, Lost};
use walk::Walker;

/// The areas by page as shown (0-based), in the unrotated user space of the page.
pub type Areas = BTreeMap<usize, Vec<UserRect>>;
/// The pictures of pages that cannot be redacted otherwise, by page as shown.
pub type Rasters = BTreeMap<usize, Raster>;

/// The smallest side of an area, in points.
const MIN_SIDE: f64 = 0.01;
/// How much smaller the areas are for checking a written file: what was cut ends at their edge.
const INSET: f64 = 0.05;

/// Why a page has to become a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RasterReason {
    /// The content, or a form on the page, cannot be read to its end.
    Unreadable,
    /// The page is too large to be looked through.
    Limit,
    /// The content is written in a way programs read differently.
    Unusual,
    /// Text at an area in a font whose advances are not certain (an encoding by a CMap, vertical
    /// writing, missing widths).
    Font,
    /// Text in an area whose glyphs are drawings (Type 3).
    DrawnFont,
    /// Text in an area that is used as a clip path.
    ClipText,
    /// A picture in an area of a kind that is not decoded.
    Picture,
    /// A curve or a slanted filled shape with an edge in an area.
    Path,
    /// A clip path that is no rectangle with an edge in an area.
    Clip,
    /// A shading that can paint in an area.
    Shading,
    /// A pattern that paints in an area.
    Pattern,
    /// A soft mask over an area.
    SoftMask,
    /// Forms that contain themselves, or too many in each other.
    FormLoop,
}

/// What is removed. On a page that becomes a picture everything goes; what is counted there is
/// what was found in the areas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    pub characters: usize,
    /// Pictures removed or partly painted over.
    pub pictures: usize,
    /// Paths and forms removed or cut.
    pub drawings: usize,
    pub comments: usize,
    pub fields: usize,
    pub links: usize,
}

impl Removed {
    fn add(&mut self, other: Removed) {
        self.characters += other.characters;
        self.pictures += other.pictures;
        self.drawings += other.drawings;
        self.comments += other.comments;
        self.fields += other.fields;
        self.links += other.links;
    }
}

/// What [`apply`] would do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Survey {
    /// The pages that need a picture, with the reasons.
    pub rasters: BTreeMap<usize, BTreeSet<RasterReason>>,
    pub removed: Removed,
    /// The signatures that become invalid.
    pub signatures: usize,
}

/// A redacted file.
#[derive(Debug, PartialEq, Eq)]
pub struct Redacted {
    pub bytes: Vec<u8>,
    /// The pages that became pictures.
    pub rastered: Vec<usize>,
    pub removed: Removed,
    pub signatures: usize,
}

/// Something that is still in an area of a written file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leftover {
    pub page: usize,
    /// What was found.
    pub found: Removed,
    /// What could not be looked into; not empty is as bad as something found.
    pub unknown: BTreeSet<RasterReason>,
}

/// What would be removed and which pages need a picture. Changes nothing.
pub fn check(bytes: &[u8], password: Option<&str>, areas: &Areas) -> Result<Survey, EditError> {
    let mut work = Work::read(bytes, password, areas)?;
    work.walk(None)?;
    let gone = annots::find(&work.doc, &work.order, &work.areas);
    work.removed.add(gone.removed);
    Ok(Survey {
        rasters: work.reasons,
        removed: work.removed,
        signatures: count_signatures(&work.doc),
    })
}

/// The document without what is in the areas, which are black in it. `rasters` are the pictures of
/// the pages [`check`] names; one that is missing is [`EditError::NeedsPicture`]. An encrypted file
/// stays encrypted with the same passwords.
pub fn apply(
    bytes: &[u8],
    password: Option<&str>,
    areas: &Areas,
    rasters: &Rasters,
) -> Result<Redacted, EditError> {
    let mut work = Work::read(bytes, password, areas)?;
    let signatures = count_signatures(&work.doc);
    work.walk(Some(rasters))?;
    if !work.missing.is_empty() {
        return Err(EditError::NeedsPicture(work.missing.into_iter().collect()));
    }
    let gone = annots::find(&work.doc, &work.order, &work.areas);
    work.removed.add(gone.removed);
    work.replaced.extend(annots::appearances(&work.doc, &gone));
    annots::remove(&mut work.doc, &work.order, &gone);
    let losses = Losses {
        pages: &work.lost,
        annotations: &gone.ids,
        objects: &work.replaced,
    };
    structure::strip(&mut work.doc, &losses);

    // What nothing draws any more leaves the file, whoever still names it.
    let live = live::live(&work.doc, &work.order, &work.replaced);
    let mut dead: HashSet<ObjectId> = work.replaced.difference(&live).copied().collect();
    dead.extend(gone.ids);
    let mut doc = work.doc;
    for object in doc.objects.values_mut() {
        scrub(object, &dead, b"");
    }
    doc.objects.retain(|id, _| !dead.contains(id));
    let bytes = write_document(doc, None, &Security::Keep, false)?;
    Ok(Redacted {
        bytes,
        rastered: work.reasons.into_keys().collect(),
        removed: work.removed,
        signatures,
    })
}

/// What is still in the areas of a written file; empty: nothing. The page numbers are those of
/// the file that was redacted (its pages stay in order).
pub fn verify(
    bytes: &[u8],
    password: Option<&str>,
    areas: &Areas,
) -> Result<Vec<Leftover>, EditError> {
    let mut work = Work::read(bytes, password, areas)?;
    for list in work.areas.values_mut() {
        for area in list {
            let side = (area.x1 - area.x0).min(area.y1 - area.y0);
            *area = area.grown(-INSET.min(side / 4.0));
        }
    }
    let mut list = Vec::new();
    for (&id, numbers) in &work.pages {
        let (areas, next) = (&work.areas[&id], work.doc.max_id + 1);
        let mut walker = Walker::new(&work.doc, areas, next, resources(&work.doc, id));
        walker.verify = true;
        let result = walk_page(&mut walker, id);
        let mut unknown = std::mem::take(&mut walker.reasons);
        unknown.extend(result.err());
        let mut found = walker.removed;
        let only = HashMap::from([(id, areas.clone())]);
        found.add(annots::find(&work.doc, &[id], &only).removed);
        if found != Removed::default() || !unknown.is_empty() {
            list.push(Leftover {
                page: numbers[0],
                found,
                unknown,
            });
        }
    }
    list.sort_by_key(|leftover| leftover.page);
    Ok(list)
}

/// The document while it is worked on.
struct Work {
    doc: Document,
    /// All pages in order.
    order: Vec<ObjectId>,
    /// The pages with areas and their numbers (a page may be in the tree twice).
    pages: BTreeMap<ObjectId, Vec<usize>>,
    areas: HashMap<ObjectId, Vec<Rect>>,
    removed: Removed,
    reasons: BTreeMap<usize, BTreeSet<RasterReason>>,
    /// The pages that need a picture and have none.
    missing: BTreeSet<usize>,
    replaced: HashSet<ObjectId>,
    lost: HashMap<ObjectId, Lost>,
}

impl Work {
    fn read(bytes: &[u8], password: Option<&str>, areas: &Areas) -> Result<Self, EditError> {
        let (doc, damaged) = read_document(bytes, password)?;
        if damaged {
            // What a rebuilt table found cannot be told from what was left behind.
            return Err(EditError::Damaged);
        }
        let doc = direct(doc);
        let order: Vec<ObjectId> = doc.get_pages().into_values().collect();
        let mut pages: BTreeMap<ObjectId, Vec<usize>> = BTreeMap::new();
        let mut by_page: HashMap<ObjectId, Vec<Rect>> = HashMap::new();
        for (&number, list) in areas.iter().filter(|(_, list)| !list.is_empty()) {
            let &id = order.get(number).ok_or(EditError::NoSuchTarget)?;
            for &area in list {
                let area = Rect::from(area);
                let sides = [area.x1 - area.x0, area.y1 - area.y0];
                // An area that is none must not pass for one that was redacted.
                if !sides.iter().all(|s| s.is_finite() && *s >= MIN_SIDE) {
                    return Err(EditError::NoSuchTarget);
                }
                by_page.entry(id).or_default().push(area);
            }
            pages.entry(id).or_default().push(number);
        }
        if pages.is_empty() {
            return Err(EditError::Unchanged);
        }
        Ok(Work {
            doc,
            order,
            pages,
            areas: by_page,
            removed: Removed::default(),
            reasons: BTreeMap::new(),
            missing: BTreeSet::new(),
            replaced: HashSet::new(),
            lost: HashMap::new(),
        })
    }

    /// Walks the pages with areas and writes them again; with `None` it only looks.
    fn walk(&mut self, rasters: Option<&Rasters>) -> Result<(), EditError> {
        // The numbers of new objects are never those of old ones.
        let mut next = self.doc.max_id + 1;
        for (id, numbers) in self.pages.clone() {
            let areas = self.areas[&id].clone();
            let mut walker = Walker::new(&self.doc, &areas, next, resources(&self.doc, id));
            let result = walk_page(&mut walker, id);
            next = walker.next_id();
            let mut reasons = std::mem::take(&mut walker.reasons);
            self.removed.add(walker.removed);
            let (objects, replaced, marks) = (walker.objects, walker.replaced, walker.lost);
            let page = match result {
                Ok(page) if reasons.is_empty() => Some(page),
                Ok(_) => None,
                Err(reason) => {
                    reasons.insert(reason);
                    None
                }
            };
            for number in &numbers {
                if page.is_none() {
                    self.reasons.insert(*number, reasons.clone());
                }
            }
            let Some(rasters) = rasters else {
                continue;
            };
            let old = self
                .doc
                .get_dictionary(id)
                .map_err(|_| EditError::NoSuchTarget)?
                .clone();
            self.replaced.extend(contents(&self.doc, &old));
            let lost = self.lost.entry(id).or_default();
            let (content, resources) = match page {
                Some(page) => {
                    self.doc.objects.extend(objects);
                    self.replaced.extend(replaced);
                    lost.marks = marks;
                    page
                }
                None => {
                    let Some(picture) = numbers.iter().find_map(|n| rasters.get(n)) else {
                        self.missing.extend(&numbers);
                        continue;
                    };
                    let resources = resources(&self.doc, id);
                    gather_resources(&self.doc, &resources, &mut self.replaced);
                    lost.all = true;
                    let image = raster::picture(&self.doc, &old, picture, &areas)?;
                    let place = raster::placement(&self.doc, &old);
                    self.doc.objects.insert((next, 0), image.into());
                    let mut list = Dictionary::new();
                    list.set("Page", Object::Reference((next, 0)));
                    next += 1;
                    let mut resources = Dictionary::new();
                    resources.set("XObject", list);
                    (format!("{place} cm\n/Page Do\n").into_bytes(), resources)
                }
            };
            let mut stream = Stream::new(Dictionary::new(), with_areas(&content, &areas));
            stream
                .compress()
                .map_err(|e| EditError::Write(e.to_string()))?;
            self.doc.objects.insert((next, 0), stream.into());
            let mut page = old;
            page.set("Contents", Object::Reference((next, 0)));
            next += 1;
            page.set("Resources", resources);
            // A small picture of the page, data of other programs about it, its source.
            for key in [&b"Thumb"[..], b"PieceInfo", b"Metadata", b"AF"] {
                page.remove(key);
            }
            self.doc.objects.insert(id, page.into());
            self.doc.max_id = next;
        }
        Ok(())
    }
}

/// The document without objects that are only a reference to another one: an object has one number
/// then, and "nothing names it any more" can be told.
fn direct(mut doc: Document) -> Document {
    let aliases: HashMap<ObjectId, Object> = doc
        .objects
        .iter()
        .filter(|(_, object)| matches!(object, Object::Reference(_)))
        .map(|(&id, object)| {
            let target = match doc.dereference(object) {
                Ok((Some(target), _)) => Object::Reference(target),
                _ => Object::Null,
            };
            (id, target)
        })
        .collect();
    if !aliases.is_empty() {
        for object in doc.objects.values_mut() {
            replace(object, &aliases);
        }
        doc.objects.retain(|id, _| !aliases.contains_key(id));
        for (_, value) in doc.trailer.iter_mut() {
            replace(value, &aliases);
        }
    }
    doc
}

fn replace(object: &mut Object, aliases: &HashMap<ObjectId, Object>) {
    match object {
        Object::Reference(id) => {
            if let Some(target) = aliases.get(id) {
                *object = target.clone();
            }
        }
        Object::Array(items) => items.iter_mut().for_each(|o| replace(o, aliases)),
        Object::Dictionary(dict) => dict.iter_mut().for_each(|(_, o)| replace(o, aliases)),
        Object::Stream(stream) => {
            let entries = stream.dict.iter_mut();
            entries.for_each(|(_, o)| replace(o, aliases));
        }
        _ => {}
    }
}

/// The content with the areas painted over, outside of every state of the content.
fn with_areas(content: &[u8], areas: &[Rect]) -> Vec<u8> {
    let mut out = b"q\n".to_vec();
    out.extend_from_slice(content);
    out.extend_from_slice(b"Q\nq\n0 g\n");
    // One outline around all of them: where two overlap there is no edge.
    for outline in geom::union(areas) {
        for (i, (x, y)) in outline.iter().enumerate() {
            let operator = if i == 0 { "m" } else { "l" };
            let line = format!("{} {} {operator}\n", lexer::number(*x), lexer::number(*y));
            out.extend_from_slice(line.as_bytes());
        }
        out.extend_from_slice(b"h\n");
    }
    out.extend_from_slice(b"f\nQ\n");
    out
}

/// The content streams of a page.
fn contents(doc: &Document, page: &Dictionary) -> Vec<ObjectId> {
    let Ok(entry) = page.get(b"Contents") else {
        return Vec::new();
    };
    match resolve(doc, entry) {
        Some(Object::Array(list)) => list.iter().filter_map(|o| o.as_reference().ok()).collect(),
        Some(Object::Stream(_)) => entry.as_reference().into_iter().collect(),
        _ => Vec::new(),
    }
}

fn walk_page(walker: &mut Walker, id: ObjectId) -> walk::Walked<(Vec<u8>, Dictionary)> {
    let doc = walker.doc;
    let page = doc
        .get_dictionary(id)
        .map_err(|_| RasterReason::Unreadable)?;
    // The streams are one: an operator may go over the border, a word may not.
    let mut content = Vec::new();
    for id in contents(doc, page) {
        if let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) {
            content.extend(walker.decoded(stream)?);
            content.push(b'\n');
        }
    }
    walker.page(&content)
}

/// The resources of a page, its own or inherited.
fn resources(doc: &Document, id: ObjectId) -> Dictionary {
    doc.get_dictionary(id)
        .ok()
        .and_then(|page| inherited_raw(doc, page, b"Resources"))
        .and_then(|raw| resolve(doc, &raw)?.as_dict().ok().cloned())
        .unwrap_or_default()
}

/// Notes an object that is drawn and all that it draws itself.
fn gather(doc: &Document, id: ObjectId, into: &mut HashSet<ObjectId>) {
    let mut seen = HashSet::new();
    let mut waiting = vec![id];
    while let Some(id) = waiting.pop() {
        if !seen.insert(id) {
            continue;
        }
        into.insert(id);
        let dict = match doc.get_object(id) {
            Ok(Object::Stream(stream)) => &stream.dict,
            Ok(Object::Dictionary(dict)) => dict,
            _ => continue,
        };
        for key in [&b"SMask"[..], b"Mask", b"Alternates"] {
            match get(doc, dict, key) {
                Some(Object::Stream(_)) => {
                    waiting.extend(dict.get(key).ok().and_then(|o| o.as_reference().ok()));
                }
                Some(Object::Array(list)) => {
                    let images = list
                        .iter()
                        .filter_map(|o| resolve(doc, o)?.as_dict().ok())
                        .filter_map(|d| d.get(b"Image").ok()?.as_reference().ok());
                    waiting.extend(images);
                }
                _ => {}
            }
        }
        if let Some(own) = get(doc, dict, b"Resources").and_then(|o| o.as_dict().ok()) {
            named(doc, own, &mut waiting);
        }
    }
}

/// The same for all that a dictionary of resources names.
fn gather_resources(doc: &Document, resources: &Dictionary, into: &mut HashSet<ObjectId>) {
    let mut list = Vec::new();
    named(doc, resources, &mut list);
    for id in list {
        gather(doc, id, into);
    }
}

/// The drawings and the properties a dictionary of resources names. Fonts and colour spaces stay:
/// they say nothing about a single page.
fn named(doc: &Document, resources: &Dictionary, list: &mut Vec<ObjectId>) {
    let entries = |kind: &[u8]| get(doc, resources, kind).and_then(|o| o.as_dict().ok());
    for kind in [&b"XObject"[..], b"Pattern", b"Properties"] {
        for (_, value) in entries(kind).into_iter().flatten() {
            // A layer is not content, and the list of layers names it.
            let layer = resolve(doc, value)
                .and_then(|o| o.as_dict().ok())
                .and_then(|d| get(doc, d, b"Type")?.as_name().ok())
                .is_some_and(|name| matches!(name, b"OCG" | b"OCMD"));
            list.extend(value.as_reference().ok().filter(|_| !layer));
        }
    }
    for (_, state) in entries(b"ExtGState").into_iter().flatten() {
        let mask = resolve(doc, state)
            .and_then(|o| o.as_dict().ok())
            .and_then(|d| get(doc, d, b"SMask")?.as_dict().ok());
        list.extend(mask.and_then(|m| m.get(b"G").ok()?.as_reference().ok()));
    }
}

#[cfg(test)]
pub(super) use walk_tests::{placed, strings};

#[cfg(test)]
mod walk_tests {
    use super::*;

    /// The glyphs outside of the areas of a page with their places, as the walk finds them.
    pub fn placed(bytes: &[u8], page: usize, areas: &[UserRect]) -> Vec<(Vec<u8>, (f64, f64))> {
        let (doc, _) = read_document(bytes, None).unwrap();
        let id = *doc.get_pages().values().nth(page).unwrap();
        let areas: Vec<Rect> = areas.iter().map(|a| Rect::from(*a)).collect();
        let mut walker = Walker::new(&doc, &areas, doc.max_id + 1, resources(&doc, id));
        walk_page(&mut walker, id).unwrap();
        walker.placed
    }

    /// The strings of a content one after the other, as far as it can be read.
    pub fn strings(content: &[u8]) -> Vec<u8> {
        fn add(value: &lexer::Value, out: &mut Vec<u8>) {
            match value {
                lexer::Value::Text(text) => out.extend_from_slice(text),
                lexer::Value::List(items) => items.iter().for_each(|v| add(v, out)),
                _ => {}
            }
        }
        let mut lexer = lexer::Lexer::new(content);
        let mut out = Vec::new();
        while let Ok(Some(op)) = lexer.next_op() {
            op.operands.iter().for_each(|v| add(v, &mut out));
        }
        out
    }
}
