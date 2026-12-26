//! Merge Files (#203): the files attached to the documents (`/Names /EmbeddedFiles`).
//!
//! [`read`] takes the attachments of one source as clean file specifications with their data as
//! stored; [`FileMerge`] puts them of all sources into one name tree. Equal names are told apart
//! (`name (2).ext`), the same file twice is listed once.

use std::collections::{BTreeMap, HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::info::{decode_text, encode_text};
use crate::pdf::edit_parse as parse;
use crate::pdf::stream_filters;

/// How deep the name tree may be, how many nodes it may have and how many attachments one source
/// may bring.
const MAX_DEPTH: usize = 32;
const MAX_NODES: usize = 100_000;
const MAX_FILES: usize = 10_000;

/// One attachment: its name (as viewers list it), a clean file specification (without `/EF`) and the data.
pub(super) struct Attachment {
    name: String,
    spec: Dictionary,
    stream: Stream,
}

/// The attachments of the document, as many as can be read; a damaged part is left out.
pub(super) fn read(doc: &Document) -> Vec<Attachment> {
    let Some(tree) = doc
        .catalog()
        .ok()
        .and_then(|c| parse::get(doc, c, b"Names")?.as_dict().ok())
        .and_then(|n| n.get(b"EmbeddedFiles").ok())
    else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    let mut budget = MAX_NODES;
    walk(doc, tree, 0, &mut seen, &mut budget, &mut entries);
    entries
        .into_iter()
        .take(MAX_FILES)
        .filter_map(|(key, value)| attachment(doc, &key, &value))
        .collect()
}

/// The `(key, value)` pairs of a name tree node and of what is below it.
fn walk(
    doc: &Document,
    node: &Object,
    depth: usize,
    seen: &mut HashSet<ObjectId>,
    budget: &mut usize,
    out: &mut Vec<(Vec<u8>, Object)>,
) {
    if depth > MAX_DEPTH || *budget == 0 || out.len() >= MAX_FILES {
        return;
    }
    *budget -= 1;
    if let Object::Reference(id) = node
        && !seen.insert(*id)
    {
        return;
    }
    let Some(node) = parse::resolve(doc, node).and_then(|n| n.as_dict().ok()) else {
        return;
    };
    if let Some(Object::Array(pairs)) = parse::get(doc, node, b"Names") {
        for pair in pairs.as_chunks::<2>().0 {
            if let Some(Object::String(key, _)) = parse::resolve(doc, &pair[0]) {
                out.push((key.clone(), pair[1].clone()));
            }
            if out.len() >= MAX_FILES {
                return;
            }
        }
    }
    if let Some(Object::Array(kids)) = parse::get(doc, node, b"Kids") {
        for kid in kids {
            walk(doc, kid, depth + 1, seen, budget, out);
        }
    }
}

/// A value of the source without references (resolved, down to a depth); what cannot be read is
/// left out.
fn plain(doc: &Document, object: &Object, depth: usize) -> Option<Object> {
    if depth > 8 {
        return None;
    }
    Some(match parse::resolve(doc, object)? {
        Object::Array(items) => Object::Array(
            items
                .iter()
                .take(1000)
                .filter_map(|o| plain(doc, o, depth + 1))
                .collect(),
        ),
        Object::Dictionary(dict) => {
            let mut out = Dictionary::new();
            for (key, value) in dict.iter().take(1000) {
                if let Some(value) = plain(doc, value, depth + 1) {
                    out.set(key.clone(), value);
                }
            }
            Object::Dictionary(out)
        }
        Object::Null | Object::Stream(_) | Object::Reference(_) => return None,
        other => other.clone(),
    })
}

fn attachment(doc: &Document, key: &[u8], value: &Object) -> Option<Attachment> {
    let spec = parse::resolve(doc, value)?.as_dict().ok()?;
    let embedded = parse::get(doc, spec, b"EF")?.as_dict().ok()?;
    let Object::Stream(stream) =
        parse::get(doc, embedded, b"F").or_else(|| parse::get(doc, embedded, b"UF"))?
    else {
        return None;
    };
    // The data is in another file.
    if stream.dict.has(b"F") || stream.dict.has(b"FFilter") {
        return None;
    }
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"EmbeddedFile".to_vec()));
    if let Some(sub @ Object::Name(_)) = parse::get(doc, &stream.dict, b"Subtype") {
        dict.set("Subtype", sub.clone());
    }
    if let Some(params) = parse::get(doc, &stream.dict, b"Params").and_then(|p| p.as_dict().ok()) {
        let mut clean = Dictionary::new();
        for name in ["Size", "CreationDate", "ModDate", "CheckSum"] {
            if let Some(value @ (Object::Integer(_) | Object::String(..))) =
                parse::get(doc, params, name.as_bytes())
            {
                clean.set(name, value.clone());
            }
        }
        if !clean.is_empty() {
            dict.set("Params", clean);
        }
    }
    // How the source protects the data says nothing about the new file.
    let mut entries = stream.dict.clone();
    let lookup = |id| doc.objects.get(&id);
    stream_filters::detach_from(&mut entries, &stream.dict, &lookup);
    for name in ["Filter", "DecodeParms"] {
        if let Some(value) = entries
            .get(name.as_bytes())
            .ok()
            .and_then(|v| plain(doc, v, 0))
        {
            dict.set(name, value);
        }
    }
    let mut stream = Stream::new(dict, stream.content.clone());
    stream.allows_compression = false;
    let mut clean = Dictionary::new();
    clean.set("Type", Object::Name(b"Filespec".to_vec()));
    for name in ["F", "UF", "Desc"] {
        if let Some(text @ Object::String(..)) = parse::get(doc, spec, name.as_bytes()) {
            clean.set(name, text.clone());
        }
    }
    if let Some(rel @ Object::Name(_)) = parse::get(doc, spec, b"AFRelationship") {
        clean.set("AFRelationship", rel.clone());
    }
    // Many programs give keys that say nothing ("Untitled Object"): the name is that of the file.
    let name = ["UF", "F"]
        .iter()
        .filter_map(|k| clean.get(k.as_bytes()).ok()?.as_str().ok())
        .map(decode_text)
        .find(|n| !n.trim().is_empty())
        .unwrap_or_else(|| decode_text(key));
    Some(Attachment {
        name,
        spec: clean,
        stream,
    })
}

/// The attachments of the new file: grows with every source.
#[derive(Default)]
pub(super) struct FileMerge {
    entries: Vec<Attachment>,
    /// The names so far (lower case) → the entries that have them.
    names: HashMap<String, Vec<usize>>,
}

impl FileMerge {
    pub(super) fn add(&mut self, files: Vec<Attachment>) {
        for mut file in files {
            let mut at = 1;
            let mut base = file.name.clone();
            let found = loop {
                let key = base.to_lowercase();
                let same = self
                    .names
                    .get(&key)
                    .map(|list| list.iter().any(|&i| same_data(&self.entries[i], &file)));
                match same {
                    Some(true) => break false,
                    None => break true,
                    Some(false) => {}
                }
                at += 1;
                base = numbered(&file.name, at);
            };
            if !found {
                continue;
            }
            if base != file.name {
                let text = encode_text(&base);
                file.spec.set("F", text.clone());
                file.spec.set("UF", text);
                file.name = base;
            }
            self.names
                .entry(file.name.to_lowercase())
                .or_default()
                .push(self.entries.len());
            self.entries.push(file);
        }
    }

    /// Writes the attachments as objects (numbered after `taken`) and gives the `/Names` entry
    /// of the catalog; `None` without attachments.
    pub(super) fn write(
        self,
        taken: &mut u32,
        objects: &mut BTreeMap<ObjectId, Object>,
    ) -> Option<Dictionary> {
        if self.entries.is_empty() {
            return None;
        }
        let mut pairs: Vec<(Vec<u8>, ObjectId)> = Vec::new();
        for file in self.entries {
            *taken += 1;
            let data = (*taken, 0);
            *taken += 1;
            let spec_id = (*taken, 0);
            let mut spec = file.spec;
            let mut embedded = Dictionary::new();
            embedded.set("F", data);
            spec.set("EF", embedded);
            if !spec.has(b"F") {
                spec.set("F", encode_text(&file.name));
            }
            objects.insert(data, Object::Stream(file.stream));
            objects.insert(spec_id, Object::Dictionary(spec));
            let key = match encode_text(&file.name) {
                Object::String(bytes, _) => bytes,
                _ => Vec::new(),
            };
            pairs.push((key, spec_id));
        }
        pairs.sort();
        let mut names = Vec::new();
        for (key, id) in pairs {
            names.push(Object::String(key, lopdf::StringFormat::Literal));
            names.push(Object::Reference(id));
        }
        let mut leaf = Dictionary::new();
        leaf.set("Names", names);
        let mut out = Dictionary::new();
        out.set("EmbeddedFiles", leaf);
        Some(out)
    }
}

/// `name (n).ext`
fn numbered(name: &str, n: usize) -> String {
    match name.rfind('.').filter(|&dot| dot > 0) {
        Some(dot) => format!("{} ({n}){}", &name[..dot], &name[dot..]),
        None => format!("{name} ({n})"),
    }
}

fn same_data(a: &Attachment, b: &Attachment) -> bool {
    a.stream.content == b.stream.content
        && ["Filter", "DecodeParms"].iter().all(|key| {
            a.stream.dict.get(key.as_bytes()).ok() == b.stream.dict.get(key.as_bytes()).ok()
        })
}
