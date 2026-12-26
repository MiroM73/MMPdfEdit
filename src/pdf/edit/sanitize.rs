//! Sanitize Document (#111): a copy of a file without what the owner does not want to share –
//! metadata, attachments, comments, form fields, scripts, links, thumbnails, bookmarks. Older
//! revisions never survive: the copy is written again from the objects the pages reach (`clean.rs`).
//!
//! Pure and independent of the engine. [`survey`] and [`sanitize`] share one code path ([`strip`]):
//! the survey strips a copy of everything and counts what it removed, so the number shown next to an
//! item is what the item removes.
//!
//! Hidden layers and hidden text (#184) are in the content of the pages: `hidden/` removes them, from the
//! whole document at once and before the other items. They may be *blocked*: what cannot be taken out
//! for certain is an error with the pages, not a file. [`sanitize`] reads what it wrote again and looks
//! for both once more. [`strip`] is about the other items only.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::clean::{Cleaned, count_signatures, write_document};
use super::hidden::{self, Blocked, Reason};
use super::security::{Security, authorise};
use super::{EditError, read_document};
use crate::pdf::edit_parse::{get, resolve};
use crate::pdf::protocol::CancelToken;

/// How deep nested objects and chains of actions are followed (a damaged file may be a circle).
const MAX_DEPTH: usize = 64;

/// The most nodes of a name tree or of the bookmarks that are counted.
const MAX_NODES: usize = 100_000;

/// One thing that can be removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// Document information, XMP, and the private data of other programs.
    Metadata,
    /// Attached files (also the attachment comments).
    Attachments,
    /// Comments and markup, not links and fields.
    Comments,
    /// The interactive form: its fields and what was typed into them.
    Forms,
    /// JavaScript and the additional actions of pages, fields and the document.
    Scripts,
    /// Links on the pages.
    Links,
    /// The small pictures of the pages.
    Thumbnails,
    /// The bookmarks.
    Bookmarks,
    /// The content of layers that are switched off, and their names.
    HiddenLayers,
    /// Text that is neither filled nor stroked, as the search layer of a scan.
    HiddenText,
}

impl Item {
    pub const ALL: [Item; 10] = [
        Item::Metadata,
        Item::Attachments,
        Item::Comments,
        Item::Forms,
        Item::Scripts,
        Item::Links,
        Item::Thumbnails,
        Item::Bookmarks,
        Item::HiddenLayers,
        Item::HiddenText,
    ];

    const fn bit(self) -> u16 {
        1 << self as u16
    }

    /// Whether the window has it checked when something of it was found: what only makes the
    /// document less interactive (links, form fields, bookmarks) is the owner's own choice, and so
    /// is the text that makes a scan searchable.
    pub fn default_on(self) -> bool {
        !matches!(
            self,
            Item::Forms | Item::Links | Item::Bookmarks | Item::HiddenText
        )
    }
}

/// A set of items.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Items(u16);

impl Items {
    pub const fn all() -> Self {
        Self((1 << Item::ALL.len()) - 1)
    }

    pub const fn contains(self, item: Item) -> bool {
        self.0 & item.bit() != 0
    }

    pub fn set(&mut self, item: Item, on: bool) {
        if on {
            self.0 |= item.bit();
        } else {
            self.0 &= !item.bit();
        }
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// What a file holds of each item, and how many revisions it was saved in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    counts: [usize; Item::ALL.len()],
    /// Hidden layers and hidden text that cannot be removed.
    blocked_layers: Option<Blocked>,
    blocked_text: Option<Blocked>,
    /// Older revisions that are in the bytes (a normal Save of a changed file appends one).
    pub previous_revisions: usize,
}

impl Found {
    pub fn count(&self, item: Item) -> usize {
        self.counts[item as usize]
    }

    /// Why an item cannot be removed from this file, although it may have something of it.
    pub fn blocked(&self, item: Item) -> Option<&Blocked> {
        match item {
            Item::HiddenLayers => self.blocked_layers.as_ref(),
            Item::HiddenText => self.blocked_text.as_ref(),
            _ => None,
        }
    }

    fn add(&mut self, item: Item, count: usize) {
        self.counts[item as usize] += count;
    }

    /// The items something was found of, as the window checks them at the start.
    pub fn suggested(&self) -> Items {
        let mut items = Items::default();
        for item in Item::ALL {
            items.set(item, self.count(item) > 0 && item.default_on());
        }
        items
    }
}

/// What `bytes` holds of everything [`sanitize`] can remove.
#[cfg(test)]
pub fn survey(bytes: &[u8], password: Option<&str>) -> Result<Found, EditError> {
    survey_until(bytes, password, &CancelToken::default())
}

/// [`survey`] that ends early, with an error, when `cancel` is set.
pub fn survey_until(
    bytes: &[u8],
    password: Option<&str>,
    cancel: &CancelToken,
) -> Result<Found, EditError> {
    let (mut doc, damaged) = read_document(bytes, password)?;
    super::clean::refuse_wrongly_read(&doc)?;
    if damaged {
        return Err(EditError::Damaged);
    }
    let layers = hidden::strip(&doc, true, false, cancel).map(|done| done.layers);
    let text = hidden::strip(&doc, false, true, cancel).map(|done| done.runs);
    if cancel.is_cancelled() {
        return Err(EditError::Unreadable("it was stopped".into()));
    }
    let mut found = strip(&mut doc, Items::all());
    match layers {
        Ok(count) => found.add(Item::HiddenLayers, count),
        Err(blocked) => found.blocked_layers = Some(blocked),
    }
    match text {
        Ok(count) => found.add(Item::HiddenText, count),
        Err(blocked) => found.blocked_text = Some(blocked),
    }
    found.previous_revisions = revisions(bytes);
    Ok(found)
}

/// The file `bytes` written again without the `items`; what is not chosen stays.
pub fn sanitize(
    bytes: &[u8],
    password: Option<&str>,
    items: Items,
    security: &Security,
) -> Result<Cleaned, EditError> {
    authorise(bytes, security)?;
    let (mut doc, damaged) = read_document(bytes, password)?;
    super::clean::refuse_wrongly_read(&doc)?;
    if damaged {
        // What a rebuilt table found cannot be told from what was left behind.
        return Err(EditError::Damaged);
    }
    let signatures = count_signatures(&doc);
    let (layers, text) = (
        items.contains(Item::HiddenLayers),
        items.contains(Item::HiddenText),
    );
    let never = CancelToken::default();
    let clear = |doc: &mut Document| {
        let without = hidden::strip(doc, layers, text, &never).map_err(EditError::Hidden)?;
        if let Some(new) = without.doc {
            *doc = new;
        }
        Ok(())
    };
    // Before the other items: the actions of the document count for what is shown.
    clear(&mut doc)?;
    strip(&mut doc, items);
    // They may have taken the last thing away that named a hidden layer.
    clear(&mut doc)?;
    let bytes = write_document(doc, None, security, false)?;
    if layers || text {
        let password = match security {
            Security::Keep => password,
            Security::Change(change) => change.new.as_ref().map(|new| new.open.as_str()),
        };
        check(&bytes, password, layers, text)?;
    }
    Ok(Cleaned {
        bytes,
        signatures,
        ocr_skipped: 0,
    })
}

/// Reads a written file again: something hidden that is still in it makes it no result.
fn check(bytes: &[u8], password: Option<&str>, layers: bool, text: bool) -> Result<(), EditError> {
    let (doc, _) = read_document(bytes, password)?;
    let left =
        hidden::strip(&doc, layers, text, &CancelToken::default()).map_err(EditError::Hidden)?;
    if left.layers > 0 || left.runs > 0 {
        return Err(EditError::Hidden(Blocked::because(Reason::Left)));
    }
    Ok(())
}

/// How many revisions came before the last one: the sections that end with `startxref`. A
/// linearized file has two of them in one revision.
fn revisions(bytes: &[u8]) -> usize {
    const MARK: &[u8] = b"startxref";
    let sections = bytes.windows(MARK.len()).filter(|w| *w == MARK).count();
    let head = &bytes[..bytes.len().min(2048)];
    let linearized = head.windows(11).any(|w| w == b"/Linearized");
    sections.saturating_sub(1 + usize::from(linearized))
}

/// Removes the `items` from the loaded document and counts what went. Not what is hidden in the
/// content of the pages (`hidden/`).
pub(super) fn strip(doc: &mut Document, items: Items) -> Found {
    let mut found = Found::default();
    let scripts = script_objects(doc);

    // What is counted before it is cut off.
    if items.contains(Item::Metadata) {
        let entries = get(doc, &doc.trailer, b"Info")
            .and_then(|o| o.as_dict().ok())
            .map_or(0, Dictionary::len);
        found.add(Item::Metadata, entries);
        doc.trailer.remove(b"Info");
    }
    let files = catalog_tree(doc, b"EmbeddedFiles");
    let javascript = catalog_tree(doc, b"JavaScript");
    let bookmarks = bookmark_count(doc);

    pages(doc, items, &mut found);
    catalog(doc, items, &mut found, (files, javascript, bookmarks));

    for object in doc.objects.values_mut() {
        let mut walker = Walker {
            items,
            scripts: &scripts,
            found: &mut found,
        };
        walker.object(object, 0);
    }
    found
}

/// The entries of the name tree `key` of the catalog.
fn catalog_tree(doc: &Document, key: &[u8]) -> usize {
    let names = doc
        .catalog()
        .ok()
        .and_then(|c| get(doc, c, b"Names"))
        .and_then(|o| o.as_dict().ok());
    let Some(root) = names.and_then(|n| get(doc, n, key)) else {
        return 0;
    };
    let mut seen = HashSet::new();
    let mut budget = MAX_NODES;
    tree_len(doc, root, 0, &mut seen, &mut budget)
}

fn tree_len(
    doc: &Document,
    node: &Object,
    depth: usize,
    seen: &mut HashSet<ObjectId>,
    budget: &mut usize,
) -> usize {
    if depth > MAX_DEPTH || *budget == 0 {
        return 0;
    }
    *budget -= 1;
    if let Object::Reference(id) = node
        && !seen.insert(*id)
    {
        return 0;
    }
    let Some(Object::Dictionary(dict)) = resolve(doc, node) else {
        return 0;
    };
    let own = get(doc, dict, b"Names")
        .and_then(|o| o.as_array().ok())
        .map_or(0, |a| a.len() / 2);
    let kids: usize = get(doc, dict, b"Kids")
        .and_then(|o| o.as_array().ok())
        .into_iter()
        .flatten()
        .map(|kid| tree_len(doc, kid, depth + 1, seen, budget))
        .sum();
    own + kids
}

/// The items of the outline, with their children.
fn bookmark_count(doc: &Document) -> usize {
    let Some(root) = doc
        .catalog()
        .ok()
        .and_then(|c| get(doc, c, b"Outlines"))
        .and_then(|o| o.as_dict().ok())
    else {
        return 0;
    };
    let mut seen = HashSet::new();
    let mut stack: Vec<&Object> = root.get(b"First").ok().into_iter().collect();
    let mut count = 0;
    while let Some(node) = stack.pop() {
        if count >= MAX_NODES {
            break;
        }
        let Object::Reference(id) = node else {
            continue;
        };
        if !seen.insert(*id) {
            continue;
        }
        let Ok(dict) = doc.get_dictionary(*id) else {
            continue;
        };
        count += 1;
        stack.extend(dict.get(b"First").ok());
        stack.extend(dict.get(b"Next").ok());
    }
    count
}

/// The indirect actions that run JavaScript, or that lead to one by `/Next`.
fn script_objects(doc: &Document) -> HashSet<ObjectId> {
    doc.objects
        .iter()
        .filter(
            |(_, object)| matches!(object, Object::Dictionary(d) if d.has(b"S") || d.has(b"JS")),
        )
        .filter(|(id, _)| runs_script(doc, &Object::Reference(**id), 0))
        .map(|(id, _)| *id)
        .collect()
}

fn runs_script(doc: &Document, action: &Object, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    let Some(Object::Dictionary(dict)) = resolve(doc, action) else {
        return false;
    };
    if is_script_dict(dict) {
        return true;
    }
    match dict.get(b"Next") {
        Ok(Object::Array(next)) => next.iter().any(|n| runs_script(doc, n, depth + 1)),
        Ok(next) => runs_script(doc, next, depth + 1),
        Err(_) => false,
    }
}

fn is_script_dict(dict: &Dictionary) -> bool {
    dict.has(b"JS") || dict.get(b"S").and_then(Object::as_name).ok() == Some(b"JavaScript")
}

/// The same as [`runs_script`] for an action found while cutting, when the document cannot be
/// read any more: `known` are the indirect actions found before.
fn leads_to_script(action: &Object, known: &HashSet<ObjectId>, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    match action {
        Object::Reference(id) => known.contains(id),
        Object::Dictionary(dict) => {
            is_script_dict(dict)
                || dict
                    .get(b"Next")
                    .is_ok_and(|n| leads_to_script(n, known, depth + 1))
        }
        Object::Array(list) => list.iter().any(|n| leads_to_script(n, known, depth + 1)),
        _ => false,
    }
}

/// What kind of annotation goes with which item; `false`: not counted (the popup of a comment).
fn classify(subtype: &[u8]) -> Option<(Item, bool)> {
    Some(match subtype {
        b"FileAttachment" => (Item::Attachments, true),
        b"Link" => (Item::Links, true),
        b"Widget" => (Item::Forms, true),
        b"Popup" => (Item::Comments, false),
        b"Text" | b"FreeText" | b"Line" | b"Square" | b"Circle" | b"Polygon" | b"PolyLine"
        | b"Highlight" | b"Underline" | b"Squiggly" | b"StrikeOut" | b"Stamp" | b"Caret"
        | b"Ink" | b"Sound" => (Item::Comments, true),
        _ => return None,
    })
}

/// The annotations of every page: those of a chosen item leave the page (and with it, the file).
fn pages(doc: &mut Document, items: Items, found: &mut Found) {
    let ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    for id in ids {
        let Ok(page) = doc.get_dictionary(id) else {
            continue;
        };
        let Some(list) = get(doc, page, b"Annots").and_then(|o| o.as_array().ok()) else {
            continue;
        };
        let mut kept = Vec::with_capacity(list.len());
        let mut removed = false;
        for entry in list {
            let class = resolve(doc, entry)
                .and_then(|o| o.as_dict().ok())
                .and_then(|d| d.get(b"Subtype").and_then(Object::as_name).ok())
                .and_then(classify);
            match class {
                Some((item, counted)) if items.contains(item) => {
                    removed = true;
                    if counted {
                        found.add(item, 1);
                    }
                }
                _ => kept.push(entry.clone()),
            }
        }
        if !removed {
            continue;
        }
        if let Ok(page) = doc.get_dictionary_mut(id) {
            if kept.is_empty() {
                page.remove(b"Annots");
            } else {
                page.set("Annots", Object::Array(kept));
            }
        }
    }
}

/// The dictionary a catalog entry stands for, whether it is direct or an object.
fn entry_mut<'a>(doc: &'a mut Document, key: &[u8]) -> Option<&'a mut Dictionary> {
    let target = doc.catalog().ok()?.get(key).ok()?.clone();
    match target {
        Object::Reference(id) => doc.get_dictionary_mut(id).ok(),
        Object::Dictionary(_) => doc
            .catalog_mut()
            .ok()?
            .get_mut(key)
            .ok()?
            .as_dict_mut()
            .ok(),
        _ => None,
    }
}

/// What is in the catalog: name trees, the form, the outline.
fn catalog(
    doc: &mut Document,
    items: Items,
    found: &mut Found,
    (files, javascript, bookmarks): (usize, usize, usize),
) {
    if let Some(names) = entry_mut(doc, b"Names") {
        if items.contains(Item::Attachments) && names.remove(b"EmbeddedFiles").is_some() {
            // A tree that cannot be counted (too deep) is still something that was found.
            found.add(Item::Attachments, files.max(1));
        }
        if items.contains(Item::Scripts) && names.remove(b"JavaScript").is_some() {
            found.add(Item::Scripts, javascript.max(1));
        }
    }
    // The XML form of an XFA file holds scripts and the data; a file with it and no field at all is
    // still found.
    if items.contains(Item::Scripts)
        && let Some(form) = entry_mut(doc, b"AcroForm")
        && form.remove(b"XFA").is_some()
    {
        found.add(Item::Scripts, 1);
    }
    // What the file does by itself when it is opened: all of it but a jump to a place.
    if items.contains(Item::Scripts)
        && doc
            .catalog()
            .ok()
            .and_then(|c| c.get(b"OpenAction").ok())
            .is_some_and(|action| !is_jump(doc, action))
        && let Ok(root) = doc.catalog_mut()
    {
        root.remove(b"OpenAction");
        found.add(Item::Scripts, 1);
    }
    let fields = match doc.catalog().ok().and_then(|c| get(doc, c, b"AcroForm")) {
        Some(Object::Dictionary(form)) => get(doc, form, b"Fields")
            .and_then(|o| o.as_array().ok())
            .map_or(0, Vec::len),
        _ => 0,
    };
    let Ok(root) = doc.catalog_mut() else {
        return;
    };
    if items.contains(Item::Attachments) && root.remove(b"Collection").is_some() {
        found.add(Item::Attachments, 1);
    }
    if items.contains(Item::Forms)
        && root.remove(b"AcroForm").is_some()
        && found.count(Item::Forms) == 0
    {
        // A form without a field on any page (an XFA form has none at all).
        found.add(Item::Forms, fields.max(1));
    }
    if items.contains(Item::Bookmarks) {
        if root.remove(b"Outlines").is_some() {
            found.add(Item::Bookmarks, bookmarks.max(1));
        }
        if root.get(b"PageMode").and_then(Object::as_name).ok() == Some(b"UseOutlines") {
            root.set("PageMode", Object::Name(b"UseNone".to_vec()));
        }
    }
}

/// An open action that only shows a place: a destination, or a `GoTo` with nothing after it.
fn is_jump(doc: &Document, action: &Object) -> bool {
    match resolve(doc, action) {
        Some(Object::Array(_)) => true,
        Some(Object::Dictionary(dict)) => {
            dict.get(b"S").and_then(Object::as_name).ok() == Some(b"GoTo")
                && !dict.has(b"Next")
                && !is_script_dict(dict)
        }
        _ => false,
    }
}

/// Goes through every object of the file for what hangs on dictionaries anywhere.
struct Walker<'a> {
    items: Items,
    scripts: &'a HashSet<ObjectId>,
    found: &'a mut Found,
}

impl Walker<'_> {
    fn object(&mut self, object: &mut Object, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        match object {
            Object::Dictionary(dict) => self.dict(dict, depth),
            Object::Stream(stream) => self.dict(&mut stream.dict, depth),
            Object::Array(list) => {
                for item in list {
                    self.object(item, depth + 1);
                }
            }
            _ => {}
        }
    }

    fn dict(&mut self, dict: &mut Dictionary, depth: usize) {
        if self.items.contains(Item::Metadata) {
            for key in [&b"Metadata"[..], b"PieceInfo", b"LastModified"] {
                if dict.remove(key).is_some() {
                    self.found.add(Item::Metadata, 1);
                }
            }
        }
        if self.items.contains(Item::Thumbnails) && dict.remove(b"Thumb").is_some() {
            self.found.add(Item::Thumbnails, 1);
        }
        if self.items.contains(Item::Attachments)
            && let Some(files) = dict.remove(b"AF")
        {
            let count = files.as_array().map_or(1, Vec::len);
            self.found.add(Item::Attachments, count);
        }
        if self.items.contains(Item::Scripts) {
            if let Some(extra) = dict.remove(b"AA") {
                let count = extra.as_dict().map_or(1, Dictionary::len);
                self.found.add(Item::Scripts, count);
            }
            for key in [&b"A"[..], b"OpenAction"] {
                if dict
                    .get(key)
                    .is_ok_and(|action| leads_to_script(action, self.scripts, 0))
                {
                    dict.remove(key);
                    self.found.add(Item::Scripts, 1);
                }
            }
        }
        for (_, value) in dict.iter_mut() {
            self.object(value, depth + 1);
        }
    }
}
