//! A cleaned copy of a document (#60) and the pages of a document as a file of their own (#16,
//! Extract Pages): the whole file is written again from the objects that the **current** pages
//! reach, so what was deleted – a page, a comment, a typed box, an older revision – is not in the
//! bytes any more. A normal Save only appends.
//!
//! Pure and independent of the engine: `bytes` is the file as it stands now (the base followed by
//! the update of a session, which lopdf reads across `/Prev`).

use std::collections::{HashMap, HashSet};

use lopdf::xref::XrefType;
use lopdf::{Dictionary, Document, Object, ObjectId, SaveOptions};

use super::info::MAX_XMP;
use super::ocrlayer::{Layers, add_text_layer};
use super::pages::{inherited_raw, tree_root};
use super::security::{Security, authorise, target_state};
use super::{EditError, read_document};
use crate::pdf::appearance::Font;
use crate::pdf::stream_filters::{self, Plain};

/// What of an array holds elements that are *removed* when they name something that is gone (a list
/// of things); any other array keeps its place and gets a null (a destination `[page /Fit]`, the
/// pairs of a name tree, which must stay in pairs).
const LISTS: [&[u8]; 4] = [b"Kids", b"Annots", b"Fields", b"K"];

/// How deep a tree of form fields may be before it counts as a cycle.
const MAX_FIELD_DEPTH: usize = 64;

/// How deep the structure tree of a tagged PDF may be before it counts as a cycle.
const MAX_STRUCT_DEPTH: usize = 256;

/// What a copy draws into the content of its pages and removes as annotations (#102, #123).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flatten {
    /// The comments.
    pub comments: bool,
    /// The form: the widgets are drawn as they look, the fields and the `/AcroForm` are gone.
    pub form: bool,
}

impl Flatten {
    pub const NOTHING: Self = Self {
        comments: false,
        form: false,
    };
    pub const COMMENTS: Self = Self {
        comments: true,
        form: false,
    };
    pub const FORM: Self = Self {
        comments: false,
        form: true,
    };

    fn any(self) -> bool {
        self.comments || self.form
    }
}

/// A cleaned copy.
#[derive(Debug, PartialEq)]
pub struct Cleaned {
    pub bytes: Vec<u8>,
    /// How many signatures the file had: writing it again made them invalid.
    pub signatures: usize,
    /// Pages that had text already and got no text layer (#20).
    pub ocr_skipped: usize,
}

/// The file `bytes` written again without anything the pages shown now do not reach. `keep` names
/// the pages (0-based, in the order they are to have) that make the copy, `None` keeps them all.
/// An encrypted file stays encrypted with the same passwords and permissions; `password` opens it.
#[cfg(test)]
pub fn clean(
    bytes: &[u8],
    password: Option<&str>,
    keep: Option<&[usize]>,
) -> Result<Cleaned, EditError> {
    clean_with(bytes, password, keep, &Security::Keep)
}

/// [`clean`] that also changes the passwords and permissions of the file (#19): `security` says
/// what the copy gets. Only the owner password may change them: it is checked first.
#[cfg(test)]
pub fn clean_with(
    bytes: &[u8],
    password: Option<&str>,
    keep: Option<&[usize]>,
    security: &Security,
) -> Result<Cleaned, EditError> {
    rewrite(bytes, password, keep, security, &[], false)
}

/// The whole rewrite: [`clean_with`] that also puts the invisible text of recognised pages on
/// their pages (#20, `layers`, pages as shown).
pub fn rewrite(
    bytes: &[u8],
    password: Option<&str>,
    keep: Option<&[usize]>,
    security: &Security,
    layers: &Layers,
    flatten_comments: bool,
) -> Result<Cleaned, EditError> {
    let flatten = Flatten {
        comments: flatten_comments,
        form: false,
    };
    rewrite_flattened_with(bytes, password, keep, security, layers, flatten, &|| None)
}

/// [`rewrite`] that draws the comments, the form or both into the pages (#102, #123).
#[cfg(test)]
pub fn rewrite_flattened(
    bytes: &[u8],
    password: Option<&str>,
    keep: Option<&[usize]>,
    security: &Security,
    layers: &Layers,
    flatten: Flatten,
) -> Result<Cleaned, EditError> {
    rewrite_flattened_with(bytes, password, keep, security, layers, flatten, &|| None)
}

/// [`rewrite_flattened`] that can draw the fields of a form with `/NeedAppearances true` again (#198):
/// `font` gives what their values are drawn with, it is asked only for such a form. Without a font the
/// form is refused when a field has to be drawn again.
pub fn rewrite_flattened_with(
    bytes: &[u8],
    password: Option<&str>,
    keep: Option<&[usize]>,
    security: &Security,
    layers: &Layers,
    flatten: Flatten,
    font: &dyn Fn() -> Option<Font>,
) -> Result<Cleaned, EditError> {
    authorise(bytes, security)?;
    let (mut doc, damaged) = read_document(bytes, password)?;
    if damaged {
        // What a rebuilt table found cannot be told from what was left behind.
        return Err(EditError::Damaged);
    }
    let signatures = count_signatures(&doc);
    let ocr_skipped = add_text_layer(&mut doc, layers)?;
    let bytes = write_flattened(doc, keep, security, flatten, font)?;
    Ok(Cleaned {
        bytes,
        signatures,
        ocr_skipped,
    })
}

/// Refuses a document of which something in use was not decrypted as the file means it. For a
/// rewrite that copies or takes out content, right after reading.
pub(super) fn refuse_wrongly_read(doc: &Document) -> Result<(), EditError> {
    if stream_filters::uses_any(doc, &stream_filters::wrongly_read(doc)) {
        return Err(EditError::Unreadable(
            "the file could not be decrypted completely".into(),
        ));
    }
    Ok(())
}

/// How many signatures the file has; a rewrite cannot keep them valid.
pub(super) fn count_signatures(doc: &Document) -> usize {
    doc.objects
        .values()
        .filter(|object| match object {
            Object::Dictionary(dict) => dict.has(b"ByteRange") && dict.has(b"Contents"),
            _ => false,
        })
        .count()
}

/// Writes a loaded document again with the pages `keep` (all: `None`) and only what they reach.
/// Split (#105) calls it on a copy of the document for every part.
pub(super) fn write_document(
    doc: Document,
    keep: Option<&[usize]>,
    security: &Security,
    flatten_comments: bool,
) -> Result<Vec<u8>, EditError> {
    let flatten = Flatten {
        comments: flatten_comments,
        form: false,
    };
    write_flattened(doc, keep, security, flatten, &|| None)
}

fn write_flattened(
    mut doc: Document,
    keep: Option<&[usize]>,
    security: &Security,
    what: Flatten,
    font: &dyn Fn() -> Option<Font>,
) -> Result<Vec<u8>, EditError> {
    // What a protected file says about its objects, asked while all of them are there.
    let wrong = stream_filters::wrongly_read(&doc);
    let strings_filter = stream_filters::strings_filter_to_keep(&doc);
    let refuse = || {
        Err(EditError::Unreadable(
            "the file could not be decrypted completely".into(),
        ))
    };
    // Drawing into the pages copies content, so it is asked before that too.
    if (what.any() || what.form) && stream_filters::uses_any(&doc, &wrong) {
        return refuse();
    }
    let shown: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let pages: Vec<ObjectId> = match keep {
        Some(keep) => keep
            .iter()
            .map(|&page| shown.get(page).copied().ok_or(EditError::NoSuchTarget))
            .collect::<Result<_, _>>()?,
        None => shown,
    };
    if pages.is_empty() {
        return Err(EditError::NoSuchTarget);
    }
    if keep.is_some() {
        flatten(&mut doc, &pages)?;
        keep_labels(&mut doc, keep.unwrap_or_default());
    }

    if what.form && super::refresh_looks::needs_appearances(&doc) {
        super::refresh_looks::refresh(&mut doc, &pages, font().as_ref())?;
    }
    if what.any() {
        super::flatten_comments::flatten(&mut doc, &pages, what)?;
    }
    if what.form {
        // The fields, their values and the signatures they hold are reachable only from here.
        if let Ok(catalog) = doc.catalog_mut() {
            catalog.remove(b"AcroForm");
        }
    }

    let mut dead = dead_objects(&doc, &pages);
    empty_fields(&doc, &mut dead);
    dead_structure(&doc, &mut dead);
    for object in doc.objects.values_mut() {
        scrub(object, &dead, b"");
    }
    scrub_dict(&mut doc.trailer, &dead);
    // Only the table of this copy: nothing before it, nothing hybrid.
    doc.trailer.remove(b"Prev");
    doc.trailer.remove(b"XRefStm");
    // Nor what a cross-reference stream leaves in the trailer: the writer makes its own, and in an
    // encrypted file what stays in the trailer is not encrypted.
    for key in [
        &b"Type"[..],
        b"W",
        b"Index",
        b"Filter",
        b"DecodeParms",
        b"Length",
    ] {
        doc.trailer.remove(key);
    }
    doc.prune_objects();
    if stream_filters::uses_any(&doc, &wrong) {
        return refuse();
    }
    stream_filters::keep_file_part_streams(&mut doc.objects);
    if matches!(security, Security::Change(_)) {
        // Another protection: what the streams say about the old one does not hold for it.
        stream_filters::detach(&mut doc.objects);
        doc.prune_objects();
    }
    let mut encrypted = target_state(security, doc.encryption_state.as_ref())?;
    // Objects are written one by one: their strings take the filter of the object streams.
    if let (Security::Keep, Some(state), Some(name)) = (security, &mut encrypted, strings_filter) {
        state.set_default_string_filter(name);
    }
    if encrypted.is_some() {
        trailer_to_objects(&mut doc);
    }
    doc.renumber_objects();

    // PDF/A-1 is PDF 1.4: no cross-reference streams (ISO 19005-1, 6.1.4), so no object streams.
    let pdfa1 = declares_pdfa1(&doc);
    if pdfa1 {
        doc.reference_table.cross_reference_type = XrefType::CrossReferenceTable;
    }
    let mut out = Vec::new();
    let written = match &encrypted {
        Some(state) => {
            doc.encrypt(state)
                .map_err(|e| EditError::Write(e.to_string()))?;
            // The cross-reference stream and the object streams are written unencrypted by the
            // writer; the plain table keeps every object where its key expects it.
            doc.save_to(&mut out).map_err(|e| e.to_string())
        }
        None if pdfa1 => doc.save_to(&mut out).map_err(|e| e.to_string()),
        None => {
            let options = SaveOptions::builder()
                .use_object_streams(true)
                .use_xref_streams(true)
                .build();
            doc.save_with_options(&mut out, options)
                .map_err(|e| e.to_string())
        }
    };
    written.map_err(EditError::Write)?;
    Ok(out)
}

/// Encryption covers the objects, not the trailer: `/Info` and every other entry that holds
/// strings becomes an object of its own.
fn trailer_to_objects(doc: &mut Document) {
    // `/ID` is never encrypted, `/Size` is a number.
    const STAYS: [&[u8]; 3] = [b"ID", b"Encrypt", b"Size"];
    let moved: Vec<Vec<u8>> = doc
        .trailer
        .iter()
        .filter(|(key, value)| {
            let info = key.as_slice() == b"Info" && matches!(value, Object::Dictionary(_));
            !STAYS.contains(&key.as_slice()) && (info || holds_strings(value))
        })
        .map(|(key, _)| key.clone())
        .collect();
    for key in moved {
        if let Some(value) = doc.trailer.remove(&key) {
            let id = doc.add_object(value);
            doc.trailer.set(key, id);
        }
    }
}

/// Whether there is a string written in `object` itself.
fn holds_strings(object: &Object) -> bool {
    match object {
        Object::String(..) => true,
        Object::Array(items) => items.iter().any(holds_strings),
        Object::Dictionary(dict) => dict.iter().any(|(_, value)| holds_strings(value)),
        _ => false,
    }
}

/// Whether the XMP packet of the catalog says the file is PDF/A part 1 (`pdfaid:part`, written
/// as an element or as an attribute).
fn declares_pdfa1(doc: &Document) -> bool {
    let Some(Object::Stream(stream)) = doc
        .catalog()
        .ok()
        .and_then(|catalog| catalog.get(b"Metadata").ok())
        .and_then(|meta| doc.dereference(meta).ok())
        .map(|(_, object)| object)
    else {
        return false;
    };
    // A packet too large to look at counts as PDF/A-1: a classic table is valid in any file.
    let lookup = |id| doc.objects.get(&id);
    let mut bytes = match stream_filters::plain(stream, &lookup, MAX_XMP) {
        Plain::Read(bytes) => bytes.into_owned(),
        Plain::Unreadable if stream.content.len() <= MAX_XMP => stream.content.clone(),
        Plain::Unreadable | Plain::TooLarge => return true,
    };
    // The packet may be UTF-16 or UTF-32: what is looked for is ASCII, so the zero bytes go.
    bytes.retain(|&b| b != 0);
    let xml = String::from_utf8_lossy(&bytes);
    xml.split("pdfaid:part").skip(1).any(|after| {
        let after = after.trim_start();
        let value = if let Some(element) = after.strip_prefix('>') {
            element
        } else if let Some(attribute) = after.strip_prefix('=') {
            let attribute = attribute.trim_start();
            match attribute.strip_prefix(['"', '\'']) {
                Some(value) => value,
                None => return false,
            }
        } else {
            return false;
        };
        let value = value.trim_start();
        value
            .strip_prefix('1')
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()))
    })
}

/// The tree below the root with just `pages` in the order given: each page takes what it inherits
/// from the nodes it leaves.
fn flatten(doc: &mut Document, pages: &[ObjectId]) -> Result<(), EditError> {
    let damaged = || EditError::Unreadable("the page tree cannot be read".into());
    let root = tree_root(doc).ok_or_else(damaged)?;
    let mut changes: Vec<(ObjectId, Dictionary)> = Vec::new();
    for &id in pages {
        let old = doc.get_dictionary(id).map_err(|_| damaged())?;
        let mut dict = old.clone();
        for key in [&b"Resources"[..], b"MediaBox", b"CropBox", b"Rotate"] {
            if !dict.has(key)
                && let Some(value) = inherited_raw(doc, old, key)
            {
                dict.set(key, value);
            }
        }
        dict.set("Parent", root);
        changes.push((id, dict));
    }
    for (id, dict) in changes {
        doc.objects.insert(id, Object::Dictionary(dict));
    }
    let mut dict = doc.get_dictionary(root).map_err(|_| damaged())?.clone();
    dict.set(
        "Kids",
        pages
            .iter()
            .map(|&id| Object::Reference(id))
            .collect::<Vec<_>>(),
    );
    dict.set("Count", pages.len() as i64);
    doc.objects.insert(root, Object::Dictionary(dict));
    Ok(())
}

/// The labels of the kept pages follow them (#71): `keep` are the indexes in the file as it was read.
/// A tree that cannot be read is dropped; a file without labels stays without.
fn keep_labels(doc: &mut Document, keep: &[usize]) {
    let ranges = match super::labels::read(doc) {
        Ok(None) => return,
        Ok(Some(old)) => {
            let order: Vec<Option<usize>> = keep.iter().map(|&page| Some(page)).collect();
            Some(super::labels::write(&super::labels::relabel(&old, &order)))
        }
        Err(()) => None,
    };
    if let Ok(catalog) = doc.catalog_mut() {
        match ranges {
            Some(tree) => catalog.set("PageLabels", tree),
            None => {
                catalog.remove(b"PageLabels");
            }
        }
    }
}

/// The pages that are not among `pages` and the annotations that no page of `pages` shows: nothing
/// may keep pointing at them, or what they hold would stay in the file.
pub(super) fn dead_objects(doc: &Document, pages: &[ObjectId]) -> HashSet<ObjectId> {
    let mut shown = HashSet::new();
    for &page in pages {
        let Ok(dict) = doc.get_dictionary(page) else {
            continue;
        };
        let list = dict.get(b"Annots").ok().and_then(|o| match o {
            Object::Reference(id) => doc.get_object(*id).ok(),
            other => Some(other),
        });
        for item in list.and_then(|o| o.as_array().ok()).into_iter().flatten() {
            if let Ok(id) = item.as_reference() {
                shown.insert(id);
                // The popup of a comment belongs to it.
                if let Ok(popup) = doc
                    .get_dictionary(id)
                    .and_then(|d| d.get(b"Popup"))
                    .and_then(Object::as_reference)
                {
                    shown.insert(popup);
                }
            }
        }
    }
    let kept: HashSet<ObjectId> = pages.iter().copied().collect();
    doc.objects
        .iter()
        .filter_map(|(&id, object)| {
            let Object::Dictionary(dict) = object else {
                return None;
            };
            let is_page = dict.get(b"Type").and_then(Object::as_name).ok() == Some(b"Page");
            let is_annotation = dict.has(b"Subtype") && dict.has(b"Rect");
            ((is_page && !kept.contains(&id)) || (is_annotation && !shown.contains(&id)))
                .then_some(id)
        })
        .collect()
}

/// A form field whose widgets are all gone is gone too: it would stay in `/Fields` with its value.
fn empty_fields(doc: &Document, dead: &mut HashSet<ObjectId>) {
    let fields: Vec<ObjectId> = doc
        .catalog()
        .ok()
        .and_then(|catalog| catalog.get(b"AcroForm").ok())
        .and_then(|form| match form {
            Object::Reference(id) => doc.get_dictionary(*id).ok(),
            other => other.as_dict().ok(),
        })
        .and_then(|form| form.get(b"Fields").ok())
        .and_then(|list| match list {
            Object::Reference(id) => doc.get_object(*id).ok(),
            other => Some(other),
        })
        .and_then(|list| list.as_array().ok())
        .map(|list| list.iter().filter_map(|o| o.as_reference().ok()).collect())
        .unwrap_or_default();
    for field in fields {
        field_is_gone(doc, field, dead, 0);
    }
}

/// Whether the field `id` is gone: it is, or it had children and each of them is.
fn field_is_gone(doc: &Document, id: ObjectId, dead: &mut HashSet<ObjectId>, depth: usize) -> bool {
    if dead.contains(&id) {
        return true;
    }
    if depth >= MAX_FIELD_DEPTH {
        return false;
    }
    let kids: Vec<ObjectId> = doc
        .get_dictionary(id)
        .ok()
        .and_then(|field| field.get(b"Kids").ok())
        .and_then(|kids| kids.as_array().ok())
        .map(|kids| kids.iter().filter_map(|o| o.as_reference().ok()).collect())
        .unwrap_or_default();
    if kids.is_empty() {
        return false;
    }
    let mut left = false;
    for kid in kids {
        left |= !field_is_gone(doc, kid, dead, depth + 1);
    }
    if !left {
        dead.insert(id);
    }
    !left
}

/// The structure elements of a tagged PDF that have nothing left to describe: an element whose page
/// is gone and whose content and child elements are all gone too (#74). It may carry text of its
/// own (`/ActualText`, `/Alt`, `/E`, `/T`) that would otherwise stay in the copy.
fn dead_structure(doc: &Document, dead: &mut HashSet<ObjectId>) {
    let Some(root) = doc
        .catalog()
        .ok()
        .and_then(|catalog| catalog.get(b"StructTreeRoot").ok())
        .and_then(|root| match root {
            Object::Reference(id) => doc.get_dictionary(*id).ok(),
            other => other.as_dict().ok(),
        })
    else {
        return;
    };
    let mut memo = HashMap::new();
    for item in children(doc, root) {
        if let Object::Reference(id) = item {
            element_is_gone(doc, id, None, dead, &mut memo, 0);
        }
    }
}

/// The items of the `/K` of a structure element or of the tree root, one by one.
fn children(doc: &Document, dict: &Dictionary) -> Vec<Object> {
    match dict.get(b"K") {
        Ok(Object::Array(items)) => items.clone(),
        Ok(Object::Reference(id)) => match doc.get_object(*id) {
            Ok(Object::Array(items)) => items.clone(),
            Ok(_) => vec![Object::Reference(*id)],
            Err(_) => Vec::new(),
        },
        Ok(other) => vec![other.clone()],
        Err(_) => Vec::new(),
    }
}

/// Whether the structure element `id` is gone: its page is, and so is everything below it. A gone
/// element is added to `dead`. `page` is the page of the element above (`/Pg` is inherited by the
/// content of the elements below). What cannot be told is kept.
fn element_is_gone(
    doc: &Document,
    id: ObjectId,
    page: Option<ObjectId>,
    dead: &mut HashSet<ObjectId>,
    memo: &mut HashMap<ObjectId, bool>,
    depth: usize,
) -> bool {
    if dead.contains(&id) {
        return true;
    }
    if let Some(&known) = memo.get(&id) {
        return known;
    }
    if depth >= MAX_STRUCT_DEPTH {
        return false;
    }
    // A cycle meets itself here and is kept.
    memo.insert(id, false);
    let Ok(dict) = doc.get_dictionary(id) else {
        return false;
    };
    let page = dict
        .get(b"Pg")
        .ok()
        .and_then(|pg| pg.as_reference().ok())
        .or(page);
    let page_gone = page.is_some_and(|page| dead.contains(&page));
    let items = children(doc, dict);
    let mut all_gone = if items.is_empty() { page_gone } else { true };
    // Every child is visited: one that stays does not keep the others from being found gone.
    for item in &items {
        let item_gone = match item {
            // A marked content id: the content is on the page of the element.
            Object::Integer(_) => page_gone,
            Object::Reference(kid) => match doc.get_dictionary(*kid) {
                Ok(kid_dict) => match kid_dict.get(b"Type").and_then(Object::as_name) {
                    Ok(b"MCR") => reference_is_gone(kid_dict.get(b"Pg"), page, dead),
                    Ok(b"OBJR") => {
                        let object = kid_dict.get(b"Obj").ok();
                        object.is_some_and(|object| gone(object, dead))
                            || reference_is_gone(kid_dict.get(b"Pg"), page, dead)
                    }
                    _ => element_is_gone(doc, *kid, page, dead, memo, depth + 1),
                },
                Err(_) => false,
            },
            Object::Dictionary(inline) => match inline.get(b"Type").and_then(Object::as_name) {
                Ok(b"MCR") => reference_is_gone(inline.get(b"Pg"), page, dead),
                Ok(b"OBJR") => {
                    inline.get(b"Obj").is_ok_and(|object| gone(object, dead))
                        || reference_is_gone(inline.get(b"Pg"), page, dead)
                }
                _ => false,
            },
            _ => false,
        };
        all_gone &= item_gone;
    }
    memo.insert(id, all_gone);
    if all_gone {
        dead.insert(id);
    }
    all_gone
}

/// Whether the page of a content item is gone: its own `/Pg`, else the one of its element.
fn reference_is_gone(
    own: Result<&Object, lopdf::Error>,
    inherited: Option<ObjectId>,
    dead: &HashSet<ObjectId>,
) -> bool {
    match own.ok().and_then(|pg| pg.as_reference().ok()).or(inherited) {
        Some(page) => dead.contains(&page),
        None => false,
    }
}

fn gone(object: &Object, dead: &HashSet<ObjectId>) -> bool {
    matches!(object, Object::Reference(id) if dead.contains(id))
}

/// Takes every reference to a dead object out of `object`: from a list it leaves the list, from a
/// dictionary the entry, and from any other array it leaves a null (so a destination keeps its
/// shape).
pub(super) fn scrub(object: &mut Object, dead: &HashSet<ObjectId>, key: &[u8]) {
    match object {
        Object::Array(items) => {
            if LISTS.contains(&key) {
                items.retain(|item| !gone(item, dead));
            } else {
                for item in items.iter_mut().filter(|item| gone(item, dead)) {
                    *item = Object::Null;
                }
            }
            // What is inside an element is not a list of the kind its array is.
            for item in items.iter_mut() {
                scrub(item, dead, b"");
            }
        }
        Object::Dictionary(dict) => scrub_dict(dict, dead),
        Object::Stream(stream) => scrub_dict(&mut stream.dict, dead),
        _ => {}
    }
}

fn scrub_dict(dict: &mut Dictionary, dead: &HashSet<ObjectId>) {
    let pointing: Vec<Vec<u8>> = dict
        .iter()
        .filter(|(_, value)| gone(value, dead))
        .map(|(key, _)| key.clone())
        .collect();
    for key in pointing {
        dict.remove(&key);
    }
    for (key, value) in dict.iter_mut() {
        scrub(value, dead, key);
    }
}
