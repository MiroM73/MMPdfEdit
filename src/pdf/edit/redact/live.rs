//! Which of the objects that were removed or replaced have to stay (#108), because another page, a
//! form that was not touched or an annotation still draws them. All others leave the file, also
//! where something still names them: resource dictionaries are shared by pages that use only a part
//! of them, and a name that nobody draws keeps the whole object in the file.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::images::decoded;
use super::lexer::{Lexer, Value};
use super::{annots, contents};
use crate::pdf::edit::pages::inherited_raw;
use crate::pdf::edit_parse::{get, resolve};

const MAX_CONTENT: usize = 256 << 20;

/// The keys that lead up or sideways, not to what an object is made of.
const ASIDE: [&[u8]; 8] = [
    b"Parent",
    b"P",
    b"Dest",
    b"IRT",
    b"Prev",
    b"Next",
    b"Pg",
    b"StructTreeRoot",
];

fn references(object: &Object, add: &mut impl FnMut(ObjectId)) {
    match object {
        Object::Reference(id) => add(*id),
        Object::Array(list) => list.iter().for_each(|o| references(o, add)),
        Object::Dictionary(dict) => in_dictionary(dict, add),
        Object::Stream(stream) => in_dictionary(&stream.dict, add),
        _ => {}
    }
}

fn in_dictionary(dict: &Dictionary, add: &mut impl FnMut(ObjectId)) {
    for (key, value) in dict {
        if !ASIDE.contains(&&key[..]) {
            references(value, add);
        }
    }
}

struct Live<'a> {
    doc: &'a Document,
    targets: &'a HashSet<ObjectId>,
    /// The objects that lead to a target, directly or not.
    leading: HashSet<ObjectId>,
    live: HashSet<ObjectId>,
    seen: HashSet<ObjectId>,
    /// Streams to look into, with the resources they fall back to.
    waiting: Vec<(ObjectId, Rc<Dictionary>)>,
}

/// The objects of `targets` that are still drawn.
pub fn live(doc: &Document, pages: &[ObjectId], targets: &HashSet<ObjectId>) -> HashSet<ObjectId> {
    if targets.is_empty() {
        return HashSet::new();
    }
    let mut back: HashMap<ObjectId, Vec<ObjectId>> = HashMap::new();
    for (&id, object) in &doc.objects {
        references(object, &mut |to| back.entry(to).or_default().push(id));
    }
    let mut leading = HashSet::new();
    let mut waiting: Vec<ObjectId> = targets.iter().copied().collect();
    while let Some(id) = waiting.pop() {
        if leading.insert(id) {
            waiting.extend(back.get(&id).into_iter().flatten());
        }
    }
    let mut walk = Live {
        doc,
        targets,
        leading,
        live: HashSet::new(),
        seen: HashSet::new(),
        waiting: Vec::new(),
    };
    for &page in pages {
        walk.page(page);
    }
    walk.live
}

impl Live<'_> {
    fn leads(&self, object: &Object) -> bool {
        let mut found = false;
        references(object, &mut |id| found |= self.leading.contains(&id));
        found
    }

    fn page(&mut self, id: ObjectId) {
        let doc = self.doc;
        let Ok(page) = doc.get_dictionary(id) else {
            return;
        };
        let streams = contents(doc, page);
        self.live
            .extend(streams.iter().filter(|id| self.targets.contains(id)));
        let raw = inherited_raw(doc, page, b"Resources").unwrap_or(Object::Null);
        let resources = resolve(doc, &raw)
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default();
        let resources = Rc::new(resources);
        if self.leads(&raw) {
            let mut content = Vec::new();
            for id in streams {
                if let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) {
                    content.extend(decoded(doc, stream, MAX_CONTENT).unwrap_or_default());
                    content.push(b'\n');
                }
            }
            self.content(&content, &resources, &resources);
        }
        let annots = get(doc, page, b"Annots").and_then(|o| o.as_array().ok());
        for annot in annots.into_iter().flatten() {
            if let Some(dict) = resolve(doc, annot).and_then(|o| o.as_dict().ok()) {
                for id in annots::drawn_by(doc, dict) {
                    self.waiting.push((id, Rc::clone(&resources)));
                }
            }
        }
        while let Some((id, resources)) = self.waiting.pop() {
            self.stream(id, &resources);
        }
    }

    /// A form or a pattern that is drawn.
    fn stream(&mut self, id: ObjectId, outer: &Rc<Dictionary>) {
        if self.targets.contains(&id) {
            self.live.insert(id);
        }
        if !self.seen.insert(id) {
            return;
        }
        let doc = self.doc;
        let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) else {
            return;
        };
        for key in [&b"SMask"[..], b"Mask"] {
            if let Some(mask) = stream
                .dict
                .get(key)
                .ok()
                .and_then(|o| o.as_reference().ok())
            {
                self.waiting.push((mask, Rc::clone(outer)));
            }
        }
        if get(doc, &stream.dict, b"Subtype").and_then(|o| o.as_name().ok()) == Some(b"Image") {
            return;
        }
        let own = get(doc, &stream.dict, b"Resources").and_then(|o| o.as_dict().ok());
        let resources = own.map_or_else(|| Rc::clone(outer), |own| Rc::new(own.clone()));
        // Without resources of its own it draws with those of whoever draws it.
        if own.is_some() && !self.leading.contains(&id) && !self.leads_in(outer) {
            return;
        }
        let content = decoded(doc, stream, MAX_CONTENT).unwrap_or_default();
        self.content(&content, &resources, outer);
    }

    fn leads_in(&self, dict: &Dictionary) -> bool {
        let mut found = false;
        in_dictionary(dict, &mut |id| found |= self.leading.contains(&id));
        found
    }

    fn content(&mut self, content: &[u8], resources: &Rc<Dictionary>, outer: &Rc<Dictionary>) {
        let doc = self.doc;
        for (kind, name) in names(doc, content, resources) {
            let look = |dict: &Dictionary| {
                let entries = get(doc, dict, kind.as_bytes())?.as_dict().ok()?;
                entries.get(&name).ok().cloned()
            };
            let Some(entry) = look(resources).or_else(|| look(outer)) else {
                continue;
            };
            if let Ok(id) = entry.as_reference()
                && self.targets.contains(&id)
            {
                self.live.insert(id);
            }
            let dict = resolve(doc, &entry).and_then(|o| match o {
                Object::Dictionary(dict) => Some(dict),
                Object::Stream(stream) => Some(&stream.dict),
                _ => None,
            });
            match (kind, dict) {
                ("XObject" | "Pattern", _) => {
                    if let Ok(id) = entry.as_reference() {
                        self.waiting.push((id, Rc::clone(resources)));
                    }
                }
                ("ExtGState", Some(dict)) => {
                    let mask = get(doc, dict, b"SMask").and_then(|o| o.as_dict().ok());
                    let group = mask.and_then(|m| m.get(b"G").ok()?.as_reference().ok());
                    if let Some(group) = group {
                        self.waiting.push((group, Rc::clone(resources)));
                    }
                }
                // The glyphs of a Type 3 font are drawings.
                ("Font", Some(dict)) => {
                    let Some(glyphs) = get(doc, dict, b"CharProcs").and_then(|o| o.as_dict().ok())
                    else {
                        continue;
                    };
                    let own = get(doc, dict, b"Resources").and_then(|o| o.as_dict().ok());
                    let own = own.map_or_else(|| Rc::clone(resources), |d| Rc::new(d.clone()));
                    if self.leads_in(&own) {
                        for id in glyphs.iter().filter_map(|(_, o)| o.as_reference().ok()) {
                            self.waiting.push((id, Rc::clone(&own)));
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// The resources a content names. One that cannot be read to its end uses those whose name is
/// somewhere in it.
fn names(
    doc: &Document,
    content: &[u8],
    resources: &Dictionary,
) -> HashSet<(&'static str, Vec<u8>)> {
    let mut list = HashSet::new();
    let mut lexer = Lexer::new(content);
    let mut whole = false;
    loop {
        match lexer.next_op() {
            Ok(Some(op)) => {
                let (kind, at) = match &op.name[..] {
                    b"Do" => ("XObject", 0),
                    b"gs" => ("ExtGState", 0),
                    b"Tf" => ("Font", 0),
                    b"BDC" | b"DP" => ("Properties", 1),
                    b"scn" | b"SCN" => ("Pattern", op.operands.len().saturating_sub(1)),
                    // What follows is read again from the bytes below.
                    b"BI" => break,
                    _ => continue,
                };
                if let Some(name) = op.operands.get(at).and_then(Value::name) {
                    list.insert((kind, name.to_vec()));
                }
            }
            Ok(None) => {
                whole = true;
                break;
            }
            Err(_) => break,
        }
    }
    if !whole {
        for kind in ["XObject", "ExtGState", "Font", "Properties", "Pattern"] {
            let entries = get(doc, resources, kind.as_bytes()).and_then(|o| o.as_dict().ok());
            for (name, _) in entries.into_iter().flatten() {
                let mut text = vec![b'/'];
                text.extend_from_slice(name);
                if content.windows(text.len()).any(|w| w == text) {
                    list.insert((kind, name.clone()));
                }
            }
        }
    }
    list
}
