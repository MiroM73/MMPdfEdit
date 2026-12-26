//! Split Document (#105): which pages make each file, how the files are named, and writing one
//! part. Pure: the file is read once ([`Splitter::open`]) and every part is that document written
//! again with its pages only (`clean::write_document`), so links, comments, form fields, page
//! labels and encryption stay as *Extract Pages* keeps them.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, Permissions};

use super::clean::{count_signatures, write_document};
use super::outline::{OutlineNode, OutlineTarget};
use super::security::Security;
use super::{EditError, outline_io, read_document};
use crate::print::{RangeError, parse_range};

/// How the document is cut into files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SplitBy {
    /// Every `n` pages (the last file may hold fewer).
    Every(usize),
    /// One file per group of a list like `1-3; 4, 6; 7-`.
    Ranges(String),
    /// A file from every page a top-level bookmark leads to.
    Bookmarks,
    /// Files of about this many bytes at most (a single larger page makes its own file).
    Size(u64),
}

/// One file to make.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// Pages of the document, counted from 0, in the order of the file.
    pub pages: Vec<usize>,
    /// The bookmark it starts at (empty otherwise).
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlanError {
    Range(RangeError),
    /// Zero pages per file or a size of zero.
    Zero,
    /// No top-level bookmark leads to a page.
    NoBookmarks,
}

/// Every `n` pages.
pub fn every(count: usize, n: usize) -> Vec<Part> {
    (0..count)
        .step_by(n.max(1))
        .map(|from| plain((from..count.min(from.saturating_add(n))).collect()))
        .collect()
}

fn plain(pages: Vec<usize>) -> Part {
    Part {
        pages,
        title: String::new(),
    }
}

/// One part per `;`-separated group of page ranges.
pub fn ranges(text: &str, count: usize) -> Result<Vec<Part>, PlanError> {
    let parts: Vec<Part> = text
        .split(';')
        .filter(|group| !group.trim().is_empty())
        .map(|group| parse_range(group, count).map(plain))
        .collect::<Result<_, _>>()
        .map_err(PlanError::Range)?;
    if parts.is_empty() {
        return Err(PlanError::Range(RangeError::Empty));
    }
    Ok(parts)
}

/// Parts that begin at the pages of `starts` (page, bookmark title), in any order; the pages
/// before the first of them make a part of their own.
pub fn from_starts(mut starts: Vec<(usize, String)>, count: usize) -> Result<Vec<Part>, PlanError> {
    starts.retain(|(page, _)| *page < count);
    starts.sort_by_key(|(page, _)| *page);
    // The first bookmark of a page names it.
    starts.dedup_by_key(|(page, _)| *page);
    let Some(&(first, _)) = starts.first() else {
        return Err(PlanError::NoBookmarks);
    };
    if first > 0 {
        starts.insert(0, (0, String::new()));
    }
    let ends: Vec<usize> = starts
        .iter()
        .skip(1)
        .map(|(page, _)| *page)
        .chain([count])
        .collect();
    Ok(starts
        .into_iter()
        .zip(ends)
        .map(|((from, title), to)| Part {
            pages: (from..to).collect(),
            title,
        })
        .collect())
}

/// Parts of at most about `limit` bytes. `pages[k]` lists the objects page `k` needs with their
/// sizes; an object a part has already costs nothing more.
pub fn by_size(pages: &[Vec<(ObjectId, u64)>], limit: u64) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut current = Vec::new();
    let mut held = HashSet::new();
    let mut size = 0u64;
    for (page, objects) in pages.iter().enumerate() {
        let more: u64 = objects
            .iter()
            .filter(|(id, _)| !held.contains(id))
            .map(|(_, bytes)| bytes)
            .sum();
        if !current.is_empty() && size.saturating_add(more) > limit {
            parts.push(plain(std::mem::take(&mut current)));
            held.clear();
            size = 0;
        }
        for (id, bytes) in objects {
            if held.insert(*id) {
                size = size.saturating_add(*bytes);
            }
        }
        current.push(page);
    }
    if !current.is_empty() {
        parts.push(plain(current));
    }
    parts
}

/// The longest file name made (without `.pdf`), in characters.
const MAX_NAME: usize = 150;

/// The file names of the parts: `{name}` = the name of the document, `{n}` = the number of the
/// part (zero-padded so the files sort), `{title}` = the bookmark it starts at. Characters a file
/// name cannot hold are replaced, and two parts never get the same name.
pub fn part_names(template: &str, stem: &str, parts: &[Part]) -> Vec<String> {
    let width = parts.len().to_string().len();
    unique_pdf_names(parts.iter().enumerate().map(|(i, part)| {
        file_stem(&fill(
            template,
            stem,
            &format!("{:0width$}", i + 1),
            &part.title,
        ))
    }))
}

/// `stems` (as [`file_stem`] or [`clean_stem`] makes them) as names of PDF files, none the same as
/// another: Windows does not tell names apart by case, so a clash gets ` (2)`, ` (3)` ...
pub fn unique_pdf_names(stems: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut taken = HashSet::new();
    stems
        .into_iter()
        .map(|name| {
            let mut unique = name.clone();
            let mut copy = 2;
            while !taken.insert(unique.to_lowercase()) {
                unique = format!("{name} ({copy})");
                copy += 1;
            }
            format!("{unique}.pdf")
        })
        .collect()
}

/// The template with its placeholders filled in, in one pass: a bookmark called `{n}` stays text.
fn fill(template: &str, stem: &str, number: &str, title: &str) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let known = [("{name}", stem), ("{n}", number), ("{title}", title)];
        match known.iter().find(|(key, _)| rest.starts_with(key)) {
            Some((key, value)) => {
                out.push_str(value);
                rest = &rest[key.len()..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `name` as a file name Windows accepts.
fn file_stem(name: &str) -> String {
    let clean = clean_stem(name);
    if clean.is_empty() {
        "part".into()
    } else {
        clean
    }
}

/// `name` as the name of a file in a folder: no characters Windows refuses, no path, no dots and
/// blanks at the end, no device name. Empty when nothing is left (the caller picks a name then).
pub fn clean_stem(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => ' ',
            c => c,
        })
        .take(MAX_NAME)
        .collect();
    // Windows drops dots and blanks at the end; `..` must not be a name.
    let clean = clean.trim().trim_end_matches(['.', ' ']);
    if clean.is_empty() {
        return String::new();
    }
    let device = clean.split('.').next().unwrap_or_default().trim_end();
    let upper = device.to_ascii_uppercase();
    let numbered = upper.len() == 4
        && (upper.starts_with("COM") || upper.starts_with("LPT"))
        && upper.ends_with(|c: char| c.is_ascii_digit() && c != '0');
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered {
        format!("_{clean}")
    } else {
        clean.to_owned()
    }
}

/// A document read for splitting.
pub struct Splitter {
    doc: Document,
    pages: Vec<ObjectId>,
}

impl Splitter {
    pub fn open(bytes: &[u8], password: Option<&str>) -> Result<Self, EditError> {
        let (doc, damaged) = read_document(bytes, password)?;
        if damaged {
            return Err(EditError::Damaged);
        }
        super::clean::refuse_wrongly_read(&doc)?;
        let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
        Ok(Self { doc, pages })
    }

    pub fn count(&self) -> usize {
        self.pages.len()
    }

    /// Whether the permissions of an encrypted file allow taking it apart.
    pub fn may_assemble(&self) -> bool {
        may_assemble(&self.doc)
    }

    pub fn signatures(&self) -> usize {
        count_signatures(&self.doc)
    }

    /// The files `by` makes of this document.
    pub fn plan(&self, by: &SplitBy) -> Result<Vec<Part>, PlanError> {
        let count = self.count();
        match by {
            SplitBy::Every(0) | SplitBy::Size(0) => Err(PlanError::Zero),
            SplitBy::Every(n) => Ok(every(count, *n)),
            SplitBy::Ranges(text) => ranges(text, count),
            SplitBy::Bookmarks => {
                let starts = self
                    .outline()
                    .0
                    .into_iter()
                    .filter_map(|node| match node.target {
                        OutlineTarget::Page { slot, .. } => Some((slot, node.title)),
                        _ => None,
                    })
                    .collect();
                from_starts(starts, count)
            }
            SplitBy::Size(limit) => {
                let pages: Vec<_> = self.pages.iter().map(|&p| self.weigh(p)).collect();
                Ok(by_size(&pages, *limit))
            }
        }
    }

    /// The bytes of the file that holds `pages`.
    pub fn part(&self, pages: &[usize]) -> Result<Vec<u8>, EditError> {
        let mut doc = self.doc.clone();
        self.trim_outline(&mut doc, pages)?;
        write_document(doc, Some(pages), &Security::Keep, false)
    }

    /// The outline with pages named by their index in the document.
    fn outline(&self) -> (Vec<OutlineNode>, HashMap<ObjectId, outline_io::BaseItem>) {
        let slot_of: HashMap<ObjectId, usize> = self
            .pages
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i))
            .collect();
        outline_io::read_with_base(&self.doc, &slot_of, self.pages.len())
    }

    /// Bookmarks that lead to pages of other parts would be dead entries: they leave this one.
    fn trim_outline(&self, doc: &mut Document, pages: &[usize]) -> Result<(), EditError> {
        let (tree, base) = self.outline();
        if tree.is_empty() {
            return Ok(());
        }
        let kept: HashSet<usize> = pages.iter().copied().collect();
        let tree = prune(tree, &|target| match target {
            OutlineTarget::Page { slot, .. } if kept.contains(slot) => Some(target.clone()),
            OutlineTarget::Kept => Some(OutlineTarget::Kept),
            _ => None,
        });
        let mut catalog: Dictionary = doc
            .catalog()
            .map_err(|e| EditError::Unreadable(e.to_string()))?
            .clone();
        let ids = &self.pages;
        outline_io::write(
            doc,
            &self.doc,
            &tree,
            &base,
            &outline_io::Pages {
                page_ref: &|slot| ids.get(slot).copied(),
                unchanged: &|_| true,
                // A destination naming its page by number must name it by object now.
                same_place: &|_| false,
            },
            &mut catalog,
        );
        let root = doc
            .trailer
            .get(b"Root")
            .and_then(Object::as_reference)
            .map_err(|e| EditError::Unreadable(e.to_string()))?;
        doc.set_object(root, catalog);
        Ok(())
    }

    /// The objects a page needs and what they take in the file, roughly (stream bytes as stored).
    fn weigh(&self, page: ObjectId) -> Vec<(ObjectId, u64)> {
        let mut out = vec![(page, 200)];
        let mut seen = HashSet::from([page]);
        let mut queue = Vec::new();
        if let Ok(dict) = self.doc.get_dictionary(page) {
            for (key, value) in dict {
                if key != b"Parent" {
                    references(value, &mut queue);
                }
            }
        }
        while let Some(id) = queue.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Ok(object) = self.doc.get_object(id) else {
                continue;
            };
            // Another page (a link's target) or the tree is not part of this one.
            let tree = object
                .as_dict()
                .ok()
                .and_then(|d| d.get(b"Type").ok()?.as_name().ok())
                .is_some_and(|t| matches!(t, b"Page" | b"Pages" | b"Catalog"));
            if tree {
                continue;
            }
            let bytes = match object {
                Object::Stream(stream) => stream.content.len() as u64 + 100,
                _ => 60,
            };
            out.push((id, bytes));
            references(object, &mut queue);
        }
        out
    }
}

/// Whether the permissions of a protected file allow putting its pages elsewhere (Split, Merge).
pub(super) fn may_assemble(doc: &Document) -> bool {
    doc.encryption_state.as_ref().is_none_or(|state| {
        state
            .permissions()
            .intersects(Permissions::ASSEMBLABLE | Permissions::MODIFIABLE)
    })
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

/// The tree with the targets `keep` gives (`None`: the target is not there); a bookmark that has
/// neither a target nor a bookmark below is left out. Merge Files uses it too.
pub(super) fn prune(
    tree: Vec<OutlineNode>,
    keep: &dyn Fn(&OutlineTarget) -> Option<OutlineTarget>,
) -> Vec<OutlineNode> {
    tree.into_iter()
        .filter_map(|mut node| {
            node.children = prune(node.children, keep);
            match keep(&node.target) {
                Some(target) => node.target = target,
                None if node.children.is_empty() => return None,
                None => node.target = OutlineTarget::None,
            }
            Some(node)
        })
        .collect()
}
