//! Merge Files (#105): the pages of several files put into a new one, with their bookmarks. The
//! pages are taken as Insert Pages takes them (`Source::take_linked`: comments come along, and for
//! Merge, so do links, form fields, page labels and web bookmarks, #145, and layers, attachments
//! and the structure tree, #203; scripts, calculations and XFA do not), one source at a time. Pure.

use std::collections::{BTreeMap, HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, SaveOptions};

use super::import::{shifted, shifted_dict};
use super::labels::{self, Range, Style};
use super::merge_files::{self, FileMerge};
use super::merge_form::{FormMerge, uri_action};
use super::merge_layers::{self, LayerMerge};
use super::merge_tags_join::TagMerge;
use super::outline::{DestView, OutlineNode, OutlineTarget};
use super::outline_io::{self, BaseItem};
use super::split::prune;
use super::{EditError, Source};
use crate::pdf::edit_parse as parse;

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
    form: FormMerge,
    /// Layers, attachments and the structure tree (#203).
    layers: LayerMerge,
    files: FileMerge,
    tags: TagMerge,
    /// The page labels so far, for the pages so far; `labelled`: a source had some.
    labels: Vec<Range>,
    labelled: bool,
    /// The own entries of the bookmarks that come from the sources (colour, style, web address),
    /// numbered as the new file, and what the writer needs to know about them.
    items: Document,
    base: HashMap<ObjectId, BaseItem>,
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
            form: FormMerge::default(),
            layers: LayerMerge::default(),
            files: FileMerge::default(),
            tags: TagMerge::default(),
            labels: Vec::new(),
            labelled: false,
            items: Document::new(),
            base: HashMap::new(),
        }
    }

    /// Appends the pages `pages` (from 0, in this order) of `source`; `name` titles its bookmark.
    ///
    /// A page taken twice is two copies that must not share their annotations: `pages` is cut into
    /// runs without a repeated page, and every run is taken like a file of its own.
    pub fn add(&mut self, source: &Source, pages: &[usize], name: &str) -> Result<(), EditError> {
        let all: HashSet<usize> = pages.iter().copied().collect();
        let mut taken = Vec::new();
        for run in runs(pages) {
            let linked = source.take_linked(&run, &all)?;
            taken.push((run, linked));
        }
        let first = self.pages.len();
        // Where the pages of the source are now: in each run, and the first copy of each.
        let mut placed: Vec<HashMap<usize, ObjectId>> = Vec::new();
        let mut first_copy: HashMap<usize, ObjectId> = HashMap::new();
        let mut links = Vec::new();
        // The layers of the earlier runs of this source: a page taken twice shares them.
        let (mut seen_layers, mut listed) = (HashMap::new(), false);
        for (run, linked) in taken {
            let offset = self.taken;
            let set = linked.set;
            let replace =
                self.layers
                    .add(linked.layers, offset, &mut seen_layers, &mut listed, name);
            for (id, object) in set.objects {
                let mut object = shifted(object, offset);
                merge_layers::replaced(&mut object, &replace);
                self.objects.insert((id.0 + offset, id.1), object);
            }
            let mut here = HashMap::new();
            for (page, &from) in set.pages.into_iter().zip(&run) {
                let id = (page.id.0 + offset, page.id.1);
                let mut dict = shifted_dict(page.dict, offset);
                merge_layers::replaced_dict(&mut dict, &replace);
                dict.set("Parent", ROOT);
                self.objects.insert(id, Object::Dictionary(dict));
                self.pages.push(id);
                here.insert(from, id);
                first_copy.entry(from).or_insert(id);
            }
            self.taken = offset + set.size;
            for link in linked.links {
                let annot = (link.annot.0 + offset, link.annot.1);
                links.push((annot, link.page, link.view, placed.len()));
            }
            self.form.add(&mut self.objects, linked.form, offset);
            self.tags.add(linked.tags, offset);
            placed.push(here);
        }
        if !pages.is_empty() {
            self.files.add(merge_files::read(&source.doc));
        }
        for (annot, page, view, run) in links {
            let target = placed[run].get(&page).or_else(|| first_copy.get(&page));
            if let (Some(&target), Some(Object::Dictionary(dict))) =
                (target, self.objects.get_mut(&annot))
            {
                let mut dest = vec![Object::Reference(target)];
                dest.extend(outline_io::view_objects(&view));
                dict.set("Dest", dest);
            }
        }
        if !pages.is_empty() {
            self.relabel(source, pages, first);
        }

        let own = if self.keep_bookmarks {
            self.bookmarks(source, pages, first)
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

    /// The labels of the pages of `source` just added (the first is page `first`): those of the
    /// source, or the numbers a viewer showed without labels (the place in the new file).
    fn relabel(&mut self, source: &Source, pages: &[usize], first: usize) {
        let own = match labels::read(&source.doc) {
            Ok(Some(old)) if !old.is_empty() => {
                self.labelled = true;
                let order: Vec<Option<usize>> = pages.iter().map(|&p| Some(p)).collect();
                labels::relabel(&old, &order)
                    .into_iter()
                    .map(|range| Range {
                        start: range.start + first,
                        ..range
                    })
                    .collect()
            }
            _ => vec![Range {
                start: first,
                style: Some(Style::Decimal),
                prefix: Vec::new(),
                first: first as i64 + 1,
            }],
        };
        self.labels.extend(own);
    }

    /// The bookmarks of `source` that lead to the pages taken, pointing at where they are now (the
    /// first of them is page `first`). Web bookmarks come along; other actions are not carried.
    fn bookmarks(&mut self, source: &Source, pages: &[usize], first: usize) -> Vec<OutlineNode> {
        let ids: Vec<ObjectId> = source.doc.get_pages().into_values().collect();
        let slot_of: HashMap<ObjectId, usize> =
            ids.iter().enumerate().map(|(i, &id)| (id, i)).collect();
        let mut moved = HashMap::new();
        for (i, &page) in pages.iter().enumerate() {
            moved.entry(page).or_insert(first + i);
        }
        let mut tree = outline_io::read_with_base(&source.doc, &slot_of, ids.len()).0;
        only_web_actions(&mut tree, &source.doc);
        let mut tree = prune(tree, &|target| match target {
            OutlineTarget::Page { slot, view } => moved
                .get(slot)
                .map(|&slot| OutlineTarget::Page { slot, view: *view }),
            OutlineTarget::Kept => Some(OutlineTarget::Kept),
            _ => None,
        });
        self.own_items(&mut tree, &source.doc);
        tree
    }

    /// Every bookmark that comes from the source gets an entry of its own in the new file, with
    /// what it needs of the original (title as written, colour, style, web address) and nothing
    /// that ties it to the other file.
    fn own_items(&mut self, tree: &mut [OutlineNode], doc: &Document) {
        for node in tree {
            if let Some(old) = node.origin.take() {
                let item = doc.get_dictionary(old).ok();
                self.taken += 1;
                let id = (self.taken, 0);
                self.items
                    .objects
                    .insert(id, Object::Dictionary(clean_item(doc, item)));
                self.base.insert(
                    id,
                    BaseItem {
                        target: OutlineTarget::None,
                        title: node.title.clone(),
                        numbered: false,
                    },
                );
                node.origin = Some(id);
            }
            self.own_items(&mut node.children, doc);
        }
    }

    /// The bytes of the new file.
    pub fn finish(mut self) -> Result<Vec<u8>, EditError> {
        if self.pages.is_empty() {
            return Err(EditError::NoSuchTarget);
        }
        let mut doc = Document::with_version("1.7");
        let mut objects = std::mem::take(&mut self.objects);
        let mut taken = self.taken;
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
        objects.insert(ROOT, Object::Dictionary(root));
        let mut catalog = Dictionary::new();
        catalog.set("Type", Object::Name(b"Catalog".to_vec()));
        catalog.set("Pages", ROOT);
        let pages = &self.pages;
        // The outline is written into a document of its own, then its objects join the others.
        doc.objects = objects;
        doc.max_id = taken;
        outline_io::write(
            &mut doc,
            &self.items,
            &self.outline,
            &self.base,
            &outline_io::Pages {
                page_ref: &|slot| pages.get(slot).copied(),
                unchanged: &|_| false,
                same_place: &|_| false,
            },
            &mut catalog,
        );
        if let Some(acro) = self.form.acro_form() {
            catalog.set("AcroForm", acro);
        }
        if self.labelled {
            let ranges = joined(self.labels);
            if !labels::is_plain(&ranges) {
                catalog.set("PageLabels", labels::write(&ranges));
            }
        }
        let mut objects = std::mem::take(&mut doc.objects);
        taken = taken.max(doc.max_id);
        if let Some(properties) = self.layers.properties() {
            catalog.set("OCProperties", properties);
        }
        if let Some(embedded) = self.files.write(&mut taken, &mut objects) {
            catalog.set("Names", embedded);
        }
        self.tags.finish(&mut objects, &mut taken, &mut catalog);
        doc.objects = objects;
        doc.max_id = taken;
        doc.objects.insert(CATALOG, Object::Dictionary(catalog));
        doc.trailer.set("Root", CATALOG);
        // What a resource shared by two sources leaves behind.
        keep_reachable(&mut doc);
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

/// `pages` cut into runs in which no page is repeated.
fn runs(pages: &[usize]) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    for &page in pages {
        match out.last_mut() {
            Some(run) if !run.contains(&page) => run.push(page),
            _ => out.push(vec![page]),
        }
    }
    out
}

/// A bookmark that has an action other than going to a page or a web address has no target here.
fn only_web_actions(tree: &mut [OutlineNode], doc: &Document) {
    for node in tree {
        if node.target == OutlineTarget::Kept && !node.origin.is_some_and(|id| web_action(doc, id))
        {
            node.target = OutlineTarget::None;
        }
        only_web_actions(&mut node.children, doc);
    }
}

fn web_action(doc: &Document, item: ObjectId) -> bool {
    doc.get_dictionary(item)
        .ok()
        .and_then(|d| parse::get(doc, d, b"A")?.as_dict().ok())
        .is_some_and(|action| uri_action(doc, action).is_some())
}

/// The entries of a bookmark of the source that stay: its title as written, colour, style and
/// the action when it opens a web address.
fn clean_item(doc: &Document, item: Option<&Dictionary>) -> Dictionary {
    let mut clean = Dictionary::new();
    let Some(item) = item else {
        return clean;
    };
    if let Some(title @ Object::String(..)) = parse::get(doc, item, b"Title") {
        clean.set("Title", title.clone());
    }
    if let Some(colour) = parse::get(doc, item, b"C").and_then(|o| o.as_array().ok()) {
        let numbers: Option<Vec<Object>> = colour
            .iter()
            .map(|c| match parse::resolve(doc, c)? {
                n @ (Object::Integer(_) | Object::Real(_)) => Some(n.clone()),
                _ => None,
            })
            .collect();
        if let Some(numbers) = numbers.filter(|n| n.len() == 3) {
            clean.set("C", numbers);
        }
    }
    if let Some(flags @ Object::Integer(_)) = parse::get(doc, item, b"F") {
        clean.set("F", flags.clone());
    }
    if let Some(action) = parse::get(doc, item, b"A")
        .and_then(|o| o.as_dict().ok())
        .and_then(|a| uri_action(doc, a))
    {
        clean.set("A", action);
    }
    clean
}

/// The ranges of all sources as one list: a range that goes on as the one before it is not written.
fn joined(ranges: Vec<Range>) -> Vec<Range> {
    let mut out: Vec<Range> = Vec::new();
    for range in ranges {
        if let Some(prev) = out.last() {
            let step = (range.start - prev.start) as i64;
            if prev.style == range.style
                && prev.prefix == range.prefix
                && (range.style.is_none() || range.first == prev.first.saturating_add(step))
            {
                continue;
            }
        }
        out.push(range);
    }
    out
}

/// Drops the objects nothing leads to.
fn keep_reachable(doc: &mut Document) {
    let mut seen = HashSet::new();
    let mut stack = vec![CATALOG];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        if let Some(object) = doc.objects.get(&id) {
            references(object, &mut stack);
        }
    }
    doc.objects.retain(|id, _| seen.contains(id));
}

fn references(object: &Object, out: &mut Vec<ObjectId>) {
    match object {
        Object::Reference(id) => out.push(*id),
        Object::Array(items) => items.iter().for_each(|o| references(o, out)),
        Object::Dictionary(dict) => dict.iter().for_each(|(_, o)| references(o, out)),
        Object::Stream(stream) => stream.dict.iter().for_each(|(_, o)| references(o, out)),
        _ => {}
    }
}
