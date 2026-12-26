//! What a page, a form, a glyph that is a drawing or an annotation draws (#108): the names in its
//! content and the objects the resources have for them. Two questions are answered with it: which
//! objects have to stay (`live.rs`), and what a stream without resources of its own takes from
//! those of the page.

use std::collections::{BTreeSet, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::contents;
use super::decode::decoded;
use super::inline::{inline_dictionary, inline_length};
use super::lexer::{Lexer, Value, is_regular};
use super::walk::Used;
use crate::pdf::edit_parse::{get, resolve};

const MAX_CONTENT: usize = 256 << 20;
const KINDS: [&str; 6] = [
    "Font",
    "XObject",
    "ExtGState",
    "Pattern",
    "Shading",
    "Properties",
];

/// The resources of a page (its own or inherited), a form or a font.
pub fn resources_of(doc: &Document, holder: ObjectId) -> Option<&Dictionary> {
    let mut dict = match doc.get_object(holder).ok()? {
        Object::Stream(stream) => &stream.dict,
        other => other.as_dict().ok()?,
    };
    for _ in 0..256 {
        if dict.has(b"Resources") {
            return get(doc, dict, b"Resources")?.as_dict().ok();
        }
        let parent = dict.get(b"Parent").ok()?.as_reference().ok()?;
        dict = doc.get_dictionary(parent).ok()?;
    }
    None
}

pub fn look_up<'a>(
    doc: &'a Document,
    holder: ObjectId,
    kind: &str,
    name: &[u8],
) -> Option<&'a Object> {
    let entries = get(doc, resources_of(doc, holder)?, kind.as_bytes())?;
    entries.as_dict().ok()?.get(name).ok()
}

/// What the walk meets.
pub enum Found<'a> {
    Object(ObjectId),
    /// An entry of the resources.
    Entry(&'static str, &'a [u8], &'a Object),
}

/// Follows everything that is drawn. Every stream is read once for all pages, unless what it draws
/// depends on who draws it.
pub struct Scan<'a, M: FnMut(ObjectId) -> bool> {
    pub doc: &'a Document,
    /// Whether the resources of this page, form or font are of any interest.
    pub matters: M,
    pub seen: HashSet<(ObjectId, ObjectId, ObjectId)>,
}

/// A stream and whose resources it uses when it has none.
type Drawing = (ObjectId, ObjectId);

impl<M: FnMut(ObjectId) -> bool> Scan<'_, M> {
    pub fn page(&mut self, page: ObjectId, found: &mut impl FnMut(Found)) {
        let doc = self.doc;
        let Ok(dict) = doc.get_dictionary(page) else {
            return;
        };
        let mut waiting = Vec::new();
        let streams = contents(doc, dict);
        streams.iter().for_each(|id| found(Found::Object(*id)));
        if (self.matters)(page) {
            let mut content = Some(Vec::new());
            for id in streams {
                if let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) {
                    // The limit is for all of them together.
                    let left = content
                        .as_ref()
                        .map_or(0, |all| MAX_CONTENT.saturating_sub(all.len()));
                    let part = decoded(doc, stream, left);
                    content = content.zip(part).map(|(mut all, part)| {
                        all.extend(part);
                        all.push(b'\n');
                        all
                    });
                }
            }
            self.entries(content.as_deref(), page, page, &mut waiting, found);
        }
        let annots = get(doc, dict, b"Annots").and_then(|o| o.as_array().ok());
        for annot in annots.into_iter().flatten() {
            if let Some(dict) = resolve(doc, annot).and_then(|o| o.as_dict().ok()) {
                let drawn = super::annots::drawn_by(doc, dict);
                waiting.extend(drawn.into_iter().map(|id| (id, page)));
            }
        }
        self.follow(page, waiting, found);
    }

    /// Goes through the streams and all they draw, on `page`.
    pub fn follow(
        &mut self,
        page: ObjectId,
        mut waiting: Vec<Drawing>,
        found: &mut impl FnMut(Found),
    ) {
        let doc = self.doc;
        let by_page = (self.matters)(page);
        while let Some((id, drawer)) = waiting.pop() {
            found(Found::Object(id));
            let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) else {
                continue;
            };
            let own = get(doc, &stream.dict, b"Resources").is_some();
            let holder = if own { id } else { drawer };
            let key = (id, holder, if by_page { page } else { (0, 0) });
            if !self.seen.insert(key) {
                continue;
            }
            for key in [&b"SMask"[..], b"Mask"] {
                let mask = stream.dict.get(key).ok();
                let mask = mask.and_then(|o| o.as_reference().ok());
                waiting.extend(mask.map(|mask| (mask, drawer)));
            }
            let kind = get(doc, &stream.dict, b"Subtype").and_then(|o| o.as_name().ok());
            if kind == Some(b"Image") || !(by_page || (self.matters)(holder)) {
                continue;
            }
            let content = decoded(doc, stream, MAX_CONTENT);
            self.entries(content.as_deref(), holder, page, &mut waiting, found);
        }
    }

    /// The glyphs of a font that are drawings.
    pub fn font(&self, font: &Object, holder: ObjectId, waiting: &mut Vec<Drawing>) {
        let doc = self.doc;
        let Some(dict) = resolve(doc, font).and_then(|o| o.as_dict().ok()) else {
            return;
        };
        let glyphs = get(doc, dict, b"CharProcs").and_then(|o| o.as_dict().ok());
        let own = font.as_reference().ok().filter(|_| dict.has(b"Resources"));
        let streams = glyphs.into_iter().flatten();
        let streams = streams.filter_map(|(_, o)| o.as_reference().ok());
        waiting.extend(streams.map(|id| (id, own.unwrap_or(holder))));
    }

    fn entries(
        &self,
        content: Option<&[u8]>,
        holder: ObjectId,
        page: ObjectId,
        waiting: &mut Vec<Drawing>,
        found: &mut impl FnMut(Found),
    ) {
        let doc = self.doc;
        let list = match content {
            Some(content) => names(doc, content, holder),
            // Nobody knows what a reader makes of it: it may use everything.
            None => all_names(doc, holder).chain(all_names(doc, page)).collect(),
        };
        for (kind, name) in &list {
            let own = look_up(doc, holder, kind, name);
            let Some(value) = own.or_else(|| look_up(doc, page, kind, name)) else {
                continue;
            };
            found(Found::Entry(kind, name, value));
            let id = value.as_reference().ok();
            if let Some(id) = id {
                found(Found::Object(id));
            }
            let Some(object) = resolve(doc, value) else {
                continue;
            };
            match (*kind, object) {
                ("XObject" | "Pattern", Object::Stream(_)) => {
                    waiting.extend(id.map(|id| (id, holder)));
                }
                ("Pattern", Object::Dictionary(dict)) => {
                    let shading = dict.get(b"Shading").and_then(Object::as_reference);
                    if let Ok(id) = shading {
                        found(Found::Object(id));
                    }
                }
                ("ExtGState", Object::Dictionary(dict)) => {
                    let mask = get(doc, dict, b"SMask").and_then(|o| o.as_dict().ok());
                    let group = mask.and_then(|m| m.get(b"G").ok()?.as_reference().ok());
                    waiting.extend(group.map(|id| (id, holder)));
                    let font = get(doc, dict, b"Font").and_then(|o| o.as_array().ok()?.first());
                    if let Some(font) = font {
                        if let Ok(id) = font.as_reference() {
                            found(Found::Object(id));
                        }
                        self.font(font, holder, waiting);
                    }
                }
                ("Font", _) => self.font(value, holder, waiting),
                _ => {}
            }
        }
    }
}

/// What the streams (with the one whose resources each falls back to) take from the resources of
/// the page that they draw on.
pub fn borrowed(doc: &Document, page: ObjectId, drawings: Vec<Drawing>, used: &mut Used) {
    let mut scan = Scan {
        doc,
        matters: |_| true,
        seen: HashSet::new(),
    };
    scan.follow(page, drawings, &mut |found| {
        if let Found::Entry(kind, name, value) = found {
            // Also what a stream finds nearer by is no harm: the page has it under that name.
            if look_up(doc, page, kind, name) == Some(value) {
                let entries = used.entry(kind).or_default();
                if !entries.has(name) {
                    entries.set(name.to_vec(), value.clone());
                }
            }
        }
    });
}

/// The glyph drawings of a font, for [`borrowed`].
pub fn glyphs(doc: &Document, font: &Object, holder: ObjectId) -> Vec<Drawing> {
    let scan = Scan {
        doc,
        matters: |_| true,
        seen: HashSet::new(),
    };
    let mut list = Vec::new();
    scan.font(font, holder, &mut list);
    list
}

fn all_names(
    doc: &Document,
    holder: ObjectId,
) -> impl Iterator<Item = (&'static str, Vec<u8>)> + use<'_> {
    let resources = resources_of(doc, holder);
    KINDS.into_iter().flat_map(move |kind| {
        let entries = resources.and_then(|r| get(doc, r, kind.as_bytes())?.as_dict().ok());
        let entries = entries.into_iter().flatten();
        entries.map(move |(name, _)| (kind, name.clone()))
    })
}

/// The resources a content names. Of one that cannot be read to its end every name counts.
fn names(doc: &Document, content: &[u8], holder: ObjectId) -> BTreeSet<(&'static str, Vec<u8>)> {
    let mut list = BTreeSet::new();
    let mut lexer = Lexer::new(content);
    loop {
        let op = match lexer.next_op() {
            Ok(Some(op)) => op,
            Ok(None) => return list,
            Err(_) => break,
        };
        let kind = match &op.name[..] {
            b"Do" => "XObject",
            b"gs" => "ExtGState",
            b"Tf" => "Font",
            b"sh" => "Shading",
            b"BDC" | b"DP" => "Properties",
            b"scn" | b"SCN" => "Pattern",
            b"BI" if skip_picture(doc, &mut lexer, holder).is_some() => continue,
            b"BI" => break,
            _ => continue,
        };
        // Which one counts when there are too many is not the same in all programs.
        for name in op.operands.iter().filter_map(Value::name) {
            list.insert((kind, name.to_vec()));
        }
    }
    let mut at = 0;
    while let Some(start) = content[at..].iter().position(|b| *b == b'/') {
        at += start + 1;
        let length = content[at..].iter().take_while(|b| is_regular(**b)).count();
        let name = unescaped(&content[at..at + length]);
        list.extend(KINDS.map(|kind| (kind, name.clone())));
        at += length;
    }
    list
}

fn unescaped(name: &[u8]) -> Vec<u8> {
    let digit = |b: Option<&u8>| char::from(*b?).to_digit(16);
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(&b) = name.get(at) {
        match (b, digit(name.get(at + 1)), digit(name.get(at + 2))) {
            (b'#', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            _ => {
                out.push(b);
                at += 1;
            }
        }
    }
    out
}

/// Over a picture written into the content.
fn skip_picture(doc: &Document, lexer: &mut Lexer, holder: ObjectId) -> Option<()> {
    let items = lexer.inline_dict().ok()?;
    let named = |name: &[u8]| look_up(doc, holder, "ColorSpace", name).cloned();
    let dict = inline_dictionary(&items, named)?;
    let length = inline_length(doc, &dict, lexer.rest())?;
    lexer.inline_data(length).ok().map(|_| ())
}

/// Notes an object that is drawn and all that it draws itself.
pub fn gather(doc: &Document, id: ObjectId, into: &mut HashSet<ObjectId>) {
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
        for key in [&b"SMask"[..], b"Mask", b"Alternates", b"Shading"] {
            match get(doc, dict, key) {
                Some(Object::Stream(_) | Object::Dictionary(_)) => {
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
        // The glyphs of a Type 3 font.
        let glyphs = get(doc, dict, b"CharProcs").and_then(|o| o.as_dict().ok());
        let glyphs = glyphs.into_iter().flatten();
        waiting.extend(glyphs.filter_map(|(_, o)| o.as_reference().ok()));
        if let Some(own) = get(doc, dict, b"Resources").and_then(|o| o.as_dict().ok()) {
            named(doc, own, &mut waiting);
        }
    }
}

/// The same for all that a dictionary of resources names.
pub fn gather_resources(doc: &Document, resources: &Dictionary, into: &mut HashSet<ObjectId>) {
    let mut list = Vec::new();
    named(doc, resources, &mut list);
    for id in list {
        gather(doc, id, into);
    }
}

/// What a dictionary of resources names. Colour spaces say nothing about a single page.
fn named(doc: &Document, resources: &Dictionary, list: &mut Vec<ObjectId>) {
    let entries = |kind: &[u8]| get(doc, resources, kind).and_then(|o| o.as_dict().ok());
    for kind in [
        &b"XObject"[..],
        b"Pattern",
        b"Properties",
        b"Font",
        b"Shading",
    ] {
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
