//! Pages that come from another file or are made blank (#16), ready to be put into a session.
//!
//! The other file is read **off the worker** (`ImportSet::from_file` runs on a thread of its own):
//! the inheritable keys of every page are written onto it, what ties it to its file (`/Parent`,
//! structure, bookmarks' targets, links, form widgets) is cut off **before** the objects it needs
//! are collected, and these are numbered `1..=n`. The session only adds the offset it reserves
//! (`EditSession::insert_set`), so the worker never parses the other file.

use std::collections::{BTreeMap, HashMap, HashSet};

use lopdf::{Dictionary, Object, ObjectId};

use super::merge_form::{LinkedSet, Linker};
use super::pages::inherited_raw;
use super::{EditError, read_document};
use crate::pdf::annot::{PageGeometry, Rotation, UserRect};
use crate::pdf::edit_parse as parse;

/// What of a page's own dictionary ties it to the file it is in.
const PAGE_ONLY_HERE: [&[u8]; 6] = [
    b"Parent",
    b"StructParents",
    b"B",
    b"AA",
    b"Thumb",
    b"PieceInfo",
];

/// What of an annotation refers to other objects of its file. (`/IRT` stays when the annotation it
/// replies to goes along too.)
const ANNOTATION_ONLY_HERE: [&[u8]; 5] = [b"P", b"Popup", b"Parent", b"StructParent", b"AA"];

/// Annotations that are not carried over: they need what the other file has (a link's target, a
/// field of its form, a popup of a comment that is not carried).
const NOT_CARRIED: [&[u8]; 3] = [b"Link", b"Widget", b"Popup"];

/// Pages with the objects they need, numbered `1..=size` (a page is an object of its own).
#[derive(Clone, Debug, PartialEq)]
pub struct ImportSet {
    /// Every object but the dictionaries of the pages.
    pub(super) objects: BTreeMap<ObjectId, Object>,
    /// The pages in order: their object, dictionary and what they look like.
    pub(super) pages: Vec<ImportedPage>,
    /// The highest number used: the ids this set takes from the document.
    pub(super) size: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedPage {
    pub(super) id: ObjectId,
    pub(super) dict: Dictionary,
    pub(super) geometry: PageGeometry,
}

impl ImportSet {
    /// One page with no content, `width` x `height` points, not turned.
    pub fn blank(width: f32, height: f32) -> Self {
        let mut dict = Dictionary::new();
        dict.set("Type", Object::Name(b"Page".to_vec()));
        dict.set(
            "MediaBox",
            vec![0.into(), 0.into(), width.into(), height.into()],
        );
        dict.set(
            "CropBox",
            vec![0.into(), 0.into(), width.into(), height.into()],
        );
        dict.set("Resources", Dictionary::new());
        dict.set("Rotate", 0);
        let rect = UserRect {
            x0: 0.0,
            y0: 0.0,
            x1: width,
            y1: height,
        };
        Self {
            objects: BTreeMap::new(),
            pages: vec![ImportedPage {
                id: (1, 0),
                dict,
                geometry: PageGeometry::new(rect, None, Rotation::None),
            }],
            size: 1,
        }
    }

    /// The pages `pages` (0-based, in this order) of the file `bytes`. A file that needs a password
    /// is refused (`EditError::Encrypted`); one that is damaged is read as far as it goes.
    #[cfg(test)] // the program reads a file with `Source`, in two steps
    pub fn from_file(
        bytes: &[u8],
        password: Option<&str>,
        pages: &[usize],
    ) -> Result<Self, EditError> {
        Source::open(bytes, password)?.take(pages)
    }

    /// Puts the comments of pages of `from` onto the pages of the set (Replace Pages with *Keep
    /// the comments*, #103): page `k` of the set gets those of the page `pages[k]` of `from`
    /// (`None`: nothing), after the ones it brings itself. Their positions on the paper stay. Links
    /// and form fields are not comments of the old page and are not taken (as in [`Source::take`]).
    pub fn adopt_annotations(&mut self, from: &Source, pages: &[Option<usize>]) {
        let doc = &from.doc;
        let ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
        // Numbered after what the set has.
        let mut copy = Copy {
            next: self.size + 1,
            ..Copy::default()
        };
        for (page, old) in self.pages.iter_mut().zip(pages) {
            let Some(dict) = old
                .and_then(|old| ids.get(old))
                .and_then(|&id| doc.get_dictionary(id).ok())
            else {
                continue;
            };
            let carried = carried_annotations(doc, dict, &mut copy, None);
            if carried.is_empty() {
                continue;
            }
            let mut annots = page
                .dict
                .get(b"Annots")
                .ok()
                .and_then(|o| o.as_array().ok())
                .cloned()
                .unwrap_or_default();
            annots.extend(
                carried
                    .into_iter()
                    .map(|annot| copy.rewrite(doc, annot))
                    .collect::<Vec<_>>(),
            );
            page.dict.set("Annots", annots);
        }
        copy.finish(doc);
        self.size = copy.next.max(self.size + 1) - 1;
        self.objects.append(&mut copy.objects);
    }

    /// Gives the comments that have a name (`/NM`) a new one made of `prefix`: a copy made inside
    /// the document (Duplicate Pages, #103) must not share it with its original, XFDF tells comments
    /// and their replies apart by it. Replies name their comment by object, so they stay with it.
    pub fn rename_annotations(&mut self, prefix: &str) {
        let mut next = 0;
        let mut rename = |dict: &mut Dictionary| {
            if dict.has(b"NM") {
                next += 1;
                dict.set("NM", Object::string_literal(format!("{prefix}-{next}")));
            }
        };
        for page in &mut self.pages {
            let Ok(annots) = page.dict.get_mut(b"Annots").and_then(Object::as_array_mut) else {
                continue;
            };
            for annot in annots {
                match annot {
                    Object::Reference(id) => {
                        if let Some(Object::Dictionary(dict)) = self.objects.get_mut(id) {
                            rename(dict);
                        }
                    }
                    Object::Dictionary(dict) => rename(dict),
                    _ => {}
                }
            }
        }
    }

    /// How many pages the set has.
    pub fn len(&self) -> usize {
        self.pages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }
}

/// A file pages are taken from.
pub struct Source {
    pub(super) doc: lopdf::Document,
    /// The password given is the owner password of the file: its permissions do not bind.
    owner: bool,
}

impl Source {
    pub fn open(bytes: &[u8], password: Option<&str>) -> Result<Self, EditError> {
        let (doc, _) = read_document(bytes, password)?;
        let mut owner = false;
        // lopdf opens a file that has only restrictions with the empty password and ignores the
        // one given, so the owner password is checked here (#166).
        if !super::split::may_assemble(&doc)
            && let Some(password) = password.filter(|p| !p.is_empty())
            && let Some(guard) = super::security::password_guard(&doc)?
        {
            owner = guard.authenticate_owner_password(password).is_ok();
            // Not the owner's, and the file needs no password: the one given is wrong.
            if !owner && guard.authenticate_password("").is_ok() {
                return Err(EditError::WrongPassword);
            }
        }
        Ok(Self { doc, owner })
    }

    /// Whether the permissions of a protected file allow putting its pages elsewhere, or the
    /// owner password was given.
    pub fn may_assemble(&self) -> bool {
        self.owner || super::split::may_assemble(&self.doc)
    }

    pub fn count(&self) -> usize {
        self.doc.get_pages().len()
    }

    /// The pages `pages` (0-based, in this order).
    pub fn take(&self, pages: &[usize]) -> Result<ImportSet, EditError> {
        self.take_inner(pages, None)
    }

    /// [`Source::take`] for Merge Files (#145): links to the pages in `all`, web links, form fields
    /// and what they need come along too (see `merge_form.rs`).
    pub(super) fn take_linked(
        &self,
        pages: &[usize],
        all: &HashSet<usize>,
    ) -> Result<LinkedSet, EditError> {
        let mut linker = Linker::new(&self.doc, all);
        let set = self.take_inner(pages, Some(&mut linker))?;
        let (links, form) = linker.into_parts();
        Ok(LinkedSet { set, links, form })
    }

    fn take_inner(
        &self,
        pages: &[usize],
        mut linker: Option<&mut Linker<'_>>,
    ) -> Result<ImportSet, EditError> {
        let doc = &self.doc;
        let ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
        let mut copy = Copy::default();
        let mut out = Vec::new();
        for &page in pages {
            let id = *ids.get(page).ok_or(EditError::NoSuchTarget)?;
            let mut dict = doc
                .get_dictionary(id)
                .map_err(|e| EditError::Unreadable(e.to_string()))?
                .clone();
            // The page tree gives these; the page takes them along.
            for key in [&b"Resources"[..], b"MediaBox", b"CropBox", b"Rotate"] {
                if !dict.has(key)
                    && let Some(value) = inherited_raw(doc, &dict, key)
                {
                    dict.set(key, value);
                }
            }
            let geometry = parse::page_geometry(doc, &dict);
            // Every key a page can inherit is its own: the root it goes below may hold others.
            if !dict.has(b"MediaBox") {
                let media = [0, 0, 612, 792].map(Object::from).to_vec();
                dict.set("MediaBox", media);
            }
            if !dict.has(b"CropBox") {
                let media = dict.get(b"MediaBox").cloned().unwrap_or(Object::Null);
                dict.set("CropBox", media);
            }
            if !dict.has(b"Rotate") {
                dict.set("Rotate", 0);
            }
            if !dict.has(b"Resources") {
                dict.set("Resources", Dictionary::new());
            }
            for key in PAGE_ONLY_HERE {
                dict.remove(key);
            }
            let annots = carried_annotations(doc, &dict, &mut copy, linker.as_deref_mut());
            dict.remove(b"Annots");
            if !annots.is_empty() {
                dict.set("Annots", annots);
            }
            let new = copy.fresh();
            if let Some(linker) = linker.as_deref_mut() {
                linker.page_done(new);
            }
            let dict = copy.rewrite_dict(doc, dict);
            out.push(ImportedPage {
                id: new,
                dict,
                geometry,
            });
        }
        if let Some(linker) = linker {
            linker.finish(&mut copy);
        }
        copy.finish(doc);
        Ok(ImportSet {
            size: copy.next - 1,
            objects: copy.objects,
            pages: out,
        })
    }
}

/// The annotations of a page that go along (not yet numbered). One that is an object of its own
/// stays one, so a reply can name it (`/IRT`, #72) and the session can write it again; one written
/// directly into `/Annots` is cut off from its file here.
fn carried_annotations(
    doc: &lopdf::Document,
    page: &Dictionary,
    copy: &mut Copy,
    mut linker: Option<&mut Linker<'_>>,
) -> Vec<Object> {
    let list = page
        .get(b"Annots")
        .ok()
        .and_then(|o| parse::resolve(doc, o))
        .and_then(|o| o.as_array().ok())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for object in &list {
        let Some(dict) = parse::resolve(doc, object).and_then(|o| o.as_dict().ok()) else {
            continue;
        };
        let Some(kind) = dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) else {
            continue;
        };
        if let Some(linker) = linker.as_deref_mut() {
            let carried = match kind {
                b"Link" => Some(linker.link(copy, dict)),
                b"Widget" => Some(linker.widget(copy, object, dict)),
                _ => None,
            };
            if let Some(carried) = carried {
                out.extend(carried);
                continue;
            }
        }
        if NOT_CARRIED.contains(&kind) {
            continue;
        }
        if let Ok(id) = object.as_reference() {
            copy.carried.insert(id);
            out.push(Object::Reference(id));
            continue;
        }
        let mut dict = dict.clone();
        for key in ANNOTATION_ONLY_HERE.into_iter().chain([&b"IRT"[..]]) {
            dict.remove(key);
        }
        out.push(Object::Dictionary(dict));
    }
    out
}

/// Copies objects of the other file under new numbers, as many as the pages need.
#[derive(Default)]
pub(super) struct Copy {
    /// The next number to give (starts at 1).
    next: u32,
    pub(super) map: HashMap<ObjectId, ObjectId>,
    /// Objects of the other file that are numbered but not copied yet.
    queue: Vec<ObjectId>,
    pub(super) objects: BTreeMap<ObjectId, Object>,
    /// The annotations that go along as objects of their own.
    carried: HashSet<ObjectId>,
}

impl Copy {
    pub(super) fn fresh(&mut self) -> ObjectId {
        self.next = self.next.max(1);
        let id = (self.next, 0);
        self.next += 1;
        id
    }

    /// The new number of an object of the other file.
    fn number(&mut self, doc: &lopdf::Document, old: ObjectId) -> Object {
        if let Some(&new) = self.map.get(&old) {
            return Object::Reference(new);
        }
        // What leads back into the page tree would carry the whole file along.
        let leads_to_pages = doc
            .get_dictionary(old)
            .ok()
            .and_then(|d| d.get(b"Type").ok()?.as_name().ok())
            .is_some_and(|t| matches!(t, b"Page" | b"Pages" | b"Catalog"));
        if leads_to_pages {
            return Object::Null;
        }
        let new = self.fresh();
        self.map.insert(old, new);
        self.queue.push(old);
        Object::Reference(new)
    }

    pub(super) fn rewrite(&mut self, doc: &lopdf::Document, object: Object) -> Object {
        match object {
            Object::Reference(old) => self.number(doc, old),
            Object::Array(items) => {
                Object::Array(items.into_iter().map(|o| self.rewrite(doc, o)).collect())
            }
            Object::Dictionary(dict) => Object::Dictionary(self.rewrite_dict(doc, dict)),
            Object::Stream(mut stream) => {
                stream.dict = self.rewrite_dict(doc, stream.dict);
                Object::Stream(stream)
            }
            other => other,
        }
    }

    pub(super) fn rewrite_dict(&mut self, doc: &lopdf::Document, dict: Dictionary) -> Dictionary {
        let mut out = Dictionary::new();
        for (key, value) in dict {
            out.set(key, self.rewrite(doc, value));
        }
        out
    }

    /// Copies everything that was numbered (which numbers more, until nothing is left).
    fn finish(&mut self, doc: &lopdf::Document) {
        while let Some(old) = self.queue.pop() {
            let new = self.map[&old];
            let mut object = doc.get_object(old).cloned().unwrap_or(Object::Null);
            if self.carried.contains(&old)
                && let Object::Dictionary(dict) = &mut object
            {
                for key in ANNOTATION_ONLY_HERE {
                    dict.remove(key);
                }
                // A reply to an annotation that stays behind would pull it in.
                let parent_goes = dict
                    .get(b"IRT")
                    .and_then(|o| o.as_reference())
                    .is_ok_and(|p| self.carried.contains(&p));
                if !parent_goes {
                    dict.remove(b"IRT");
                }
            }
            let object = self.rewrite(doc, object);
            self.objects.insert(new, object);
        }
    }
}

/// `object` with every reference moved up by `offset`.
pub(super) fn shifted(object: Object, offset: u32) -> Object {
    match object {
        Object::Reference((number, generation)) => Object::Reference((number + offset, generation)),
        Object::Array(items) => {
            Object::Array(items.into_iter().map(|o| shifted(o, offset)).collect())
        }
        Object::Dictionary(dict) => Object::Dictionary(shifted_dict(dict, offset)),
        Object::Stream(mut stream) => {
            stream.dict = shifted_dict(stream.dict, offset);
            Object::Stream(stream)
        }
        other => other,
    }
}

pub(super) fn shifted_dict(dict: Dictionary, offset: u32) -> Dictionary {
    let mut out = Dictionary::new();
    for (key, value) in dict {
        out.set(key, shifted(value, offset));
    }
    out
}
