//! Merge Files (#105): the pages of several files put into a new one, with their bookmarks. The
//! pages are taken as Insert Pages takes them (`Source::take`: comments come along; links, form
//! fields and structure do not), one source at a time. Pure.

use std::collections::{BTreeMap, HashMap};

use lopdf::{Dictionary, Document, Object, ObjectId, SaveOptions};

use super::import::{shifted, shifted_dict};
use super::outline::{DestView, OutlineNode, OutlineTarget};
use super::split::prune;
use super::{EditError, Source, outline_io};

/// The page tree root of the new file; the catalog is the object after it.
const ROOT: ObjectId = (1, 0);
const CATALOG: ObjectId = (2, 0);

/// The new file being put together.
pub struct Merger {
    keep_bookmarks: bool,
    file_bookmarks: bool,
    objects: BTreeMap<ObjectId, Object>,
    pages: Vec<ObjectId>,
    /// The highest object number taken.
    taken: u32,
    /// The outline: a target's slot is the index of the page in the new file.
    outline: Vec<OutlineNode>,
}

impl Merger {
    /// `keep_bookmarks`: the bookmarks of the sources come along. `file_bookmarks`: each source
    /// gets a bookmark of its own, with its bookmarks below.
    pub fn new(keep_bookmarks: bool, file_bookmarks: bool) -> Self {
        Self {
            keep_bookmarks,
            file_bookmarks,
            objects: BTreeMap::new(),
            pages: Vec::new(),
            taken: CATALOG.0,
            outline: Vec::new(),
        }
    }

    /// Appends the pages `pages` (from 0, in this order) of `source`; `name` titles its bookmark.
    pub fn add(&mut self, source: &Source, pages: &[usize], name: &str) -> Result<(), EditError> {
        let set = source.take(pages)?;
        let first = self.pages.len();
        let offset = self.taken;
        for (id, object) in set.objects {
            self.objects
                .insert((id.0 + offset, id.1), shifted(object, offset));
        }
        for page in set.pages {
            let id = (page.id.0 + offset, page.id.1);
            let mut dict = shifted_dict(page.dict, offset);
            dict.set("Parent", ROOT);
            self.objects.insert(id, Object::Dictionary(dict));
            self.pages.push(id);
        }
        self.taken = offset + set.size;

        let own = if self.keep_bookmarks {
            bookmarks(source, pages, first)
        } else {
            Vec::new()
        };
        if self.file_bookmarks && !pages.is_empty() {
            let mut node = OutlineNode::new(name, page_target(first));
            node.children = own;
            self.outline.push(node);
        } else {
            self.outline.extend(own);
        }
        Ok(())
    }

    /// The bytes of the new file.
    pub fn finish(self) -> Result<Vec<u8>, EditError> {
        if self.pages.is_empty() {
            return Err(EditError::NoSuchTarget);
        }
        let mut doc = Document::with_version("1.7");
        doc.objects = self.objects;
        doc.max_id = self.taken;
        let mut root = Dictionary::new();
        root.set("Type", Object::Name(b"Pages".to_vec()));
        root.set(
            "Kids",
            self.pages
                .iter()
                .map(|&id| Object::Reference(id))
                .collect::<Vec<_>>(),
        );
        root.set("Count", self.pages.len() as i64);
        doc.objects.insert(ROOT, Object::Dictionary(root));
        let mut catalog = Dictionary::new();
        catalog.set("Type", Object::Name(b"Catalog".to_vec()));
        catalog.set("Pages", ROOT);
        let pages = &self.pages;
        outline_io::write(
            &mut doc,
            &Document::new(),
            &self.outline,
            &HashMap::new(),
            &outline_io::Pages {
                page_ref: &|slot| pages.get(slot).copied(),
                unchanged: &|_| false,
                same_place: &|_| false,
            },
            &mut catalog,
        );
        doc.objects.insert(CATALOG, Object::Dictionary(catalog));
        doc.trailer.set("Root", CATALOG);
        let options = SaveOptions::builder()
            .use_object_streams(true)
            .use_xref_streams(true)
            .build();
        let mut out = Vec::new();
        doc.save_with_options(&mut out, options)
            .map_err(|e| EditError::Write(e.to_string()))?;
        Ok(out)
    }
}

fn page_target(page: usize) -> OutlineTarget {
    OutlineTarget::Page {
        slot: page,
        view: DestView::Xyz {
            left: None,
            top: None,
            zoom: None,
        },
    }
}

/// The bookmarks of `source` that lead to the pages taken, pointing at where they are now (the
/// first of them is page `first`). Web links and other actions are not carried.
fn bookmarks(source: &Source, pages: &[usize], first: usize) -> Vec<OutlineNode> {
    let ids: Vec<ObjectId> = source.doc.get_pages().into_values().collect();
    let slot_of: HashMap<ObjectId, usize> =
        ids.iter().enumerate().map(|(i, &id)| (id, i)).collect();
    let mut moved = HashMap::new();
    for (i, &page) in pages.iter().enumerate() {
        moved.entry(page).or_insert(first + i);
    }
    let tree = outline_io::read_with_base(&source.doc, &slot_of, ids.len()).0;
    let mut tree = prune(tree, &|target| match target {
        OutlineTarget::Page { slot, view } => moved
            .get(slot)
            .map(|&slot| OutlineTarget::Page { slot, view: *view }),
        _ => None,
    });
    forget_origin(&mut tree);
    tree
}

/// The items are new objects of the new file.
fn forget_origin(tree: &mut [OutlineNode]) {
    for node in tree {
        node.origin = None;
        forget_origin(&mut node.children);
    }
}
