//! What a page has and does not show (#184): the content of layers that are switched off, and text in
//! render mode 3 (the search layer of a scan). [`strip`] gives the document without it; Sanitize
//! Document (`sanitize.rs`) surveys and removes with this one function, and reads what it wrote again.
//!
//! The rule is *fail closed* as in redaction (`redact/`), whose lexer, fonts and structure code are used
//! here: what cannot be read for certain, or is not the same in all programs, is a [`Blocked`] with the
//! pages, never a guess. There is no picture of the page to fall back to.
//!
//! How it goes:
//! 1. `layers.rs` tells what is off on the screen.
//! 2. `walk.rs` follows everything that is drawn on the pages and by the annotations; `run.rs` (with
//!    `marks.rs`, `text.rs`, `needs.rs`) writes a stream again without what is hidden. A stream is
//!    changed **in its place**, for all who draw it, so it has to come out the same for each of them.
//! 3. The annotations of hidden layers go (`annots.rs`), and what repeats something removed
//!    (`losses.rs`): the texts in the structure tree (`redact/structure.rs`), the small pictures of the
//!    pages. A form that lost something counts as a loss where it is drawn. When a text stands there,
//!    everything is walked a second time, now with the forms known.
//! 4. `reach.rs` collects what is still used. A name in the resources that nothing visible draws does
//!    not count: resources are shared, and what was removed would stay in the file. All else goes.
//! 5. `groups.rs` takes the layers without content out of the list. A layer that stays keeps its state.

mod annots;
mod groups;
mod layers;
mod losses;
mod marks;
mod moves;
mod needs;
mod paths;
mod reach;
mod run;
mod text;
mod walk;

use std::collections::{BTreeSet, HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::clean::{dead_objects, scrub};
use super::redact::contents;
use super::redact::decode::decoded;
use super::redact::lexer::{is_regular, is_space};
use super::redact::prepare::prepare;
use super::redact::structure::{self, Losses, Lost};
use crate::pdf::edit_parse::{get, resolve};
use crate::pdf::protocol::CancelToken;
use layers::{Layers, Sight};
use reach::Reach;
use walk::Walker;

/// The most content looked through for the operator that makes text invisible.
const MAX_STREAM: usize = 256 << 20;
const MAX_CONTENT: usize = 1 << 30;
const MAX_DEPTH: usize = 64;
/// The most other versions of pictures.
const MAX_ALTERNATES: usize = 10_000_000;

/// Why something hidden cannot be removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reason {
    /// Content that cannot be read to its end.
    Unreadable,
    /// Content written in a way that programs read differently.
    Unusual,
    /// A layer whose state cannot be told for certain.
    Layer,
    /// Visible text goes on after hidden text whose length is not certain.
    Position,
    /// Hidden text or a hidden drawing that cuts what is drawn after it.
    Clip,
    /// A form that is drawn in two ways, and would have to be changed for one of them only.
    Differs,
    /// The document is too large to be looked through.
    Limit,
    /// The new file still had something of it.
    Left,
}

/// Something hidden cannot be removed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blocked {
    /// The pages (0-based) where it is known.
    pub pages: BTreeSet<usize>,
    pub reasons: BTreeSet<Reason>,
}

impl Blocked {
    pub fn because(reason: Reason) -> Self {
        Blocked {
            pages: BTreeSet::new(),
            reasons: BTreeSet::from([reason]),
        }
    }

    /// The numbers of the pages as they are written.
    pub fn page_list(&self) -> String {
        const SHOWN: usize = 12;
        let pages = self.pages.iter().take(SHOWN);
        let mut list: Vec<String> = pages.map(|page| (page + 1).to_string()).collect();
        if self.pages.len() > SHOWN {
            list.push("…".into());
        }
        list.join(", ")
    }
}

/// A document without what was hidden.
#[derive(Debug, Default)]
pub struct Stripped {
    /// `None`: nothing had to be changed.
    pub doc: Option<Document>,
    /// The layers that lost their content or are not listed any more.
    pub layers: usize,
    /// How many times hidden text was shown.
    pub runs: usize,
}

/// Whether the document has layers at all.
pub fn may_have_layers(doc: &Document) -> bool {
    layers::properties(doc).is_some()
}

/// Whether any content may set render mode 3. Without the operator there is no invisible text, and
/// nothing has to be read strictly.
pub fn may_have_hidden_text(doc: &Document, cancel: &CancelToken) -> bool {
    let mut left = MAX_CONTENT;
    for object in doc.objects.values() {
        if cancel.is_cancelled() {
            return true;
        }
        let Object::Stream(stream) = object else {
            continue;
        };
        let is = |key: &[u8], names: &[&[u8]]| {
            let name = get(doc, &stream.dict, key).and_then(|o| o.as_name().ok());
            name.is_some_and(|name| names.contains(&name))
        };
        let other = is(b"Subtype", &[b"Image", b"XML"])
            || is(b"Type", &[b"XRef", b"ObjStm", b"EmbeddedFile", b"Metadata"])
            || stream.dict.has(b"Length1");
        if other {
            continue;
        }
        let Some(content) = decoded(doc, stream, MAX_STREAM.min(left)) else {
            return true;
        };
        left -= content.len();
        if sets_mode_3(&content) {
            return true;
        }
    }
    false
}

/// Whether there is a `Tr` in the content that is not certainly for another mode.
fn sets_mode_3(content: &[u8]) -> bool {
    // The two words before, each with its start; an empty one stands for anything else.
    let (mut operator, mut mode) = ((0, &content[..0]), (0, &content[..0]));
    let mut line = 0;
    let mut comment = None;
    let mut at = 0;
    while let Some(&byte) = content.get(at) {
        let start = at;
        at += 1;
        if !is_regular(byte) {
            match byte {
                b'\n' | b'\r' => line = at,
                b'%' => comment = Some(start),
                _ => {}
            }
            if !is_space(byte) {
                (operator, mode) = (mode, (start, &content[..0]));
            }
            continue;
        }
        let more = content[at..].iter().take_while(|b| is_regular(**b)).count();
        at += more;
        let word = &content[start..at];
        if word == b"Tr" {
            let certain = matches!(mode.1, [b'0' | b'1' | b'2' | b'4'..=b'7'])
                // Another number before it may be the one that counts, and a comment may hide it.
                && matches!(operator.1, [.., b'A'..=b'Z' | b'a'..=b'z' | b'*' | b'\'' | b'"'])
                && comment.is_none_or(|comment| comment < line.min(operator.0));
            if !certain {
                return true;
            }
        }
        (operator, mode) = (mode, (start, word));
    }
    false
}

/// One walk through all that is drawn.
struct Round<'a> {
    walker: Walker<'a>,
    gone: annots::Gone,
    /// The appearances that are empty afterwards.
    blank: HashSet<ObjectId>,
    skip: HashSet<ObjectId>,
}

impl<'a> Round<'a> {
    fn new(mut walker: Walker<'a>, order: &[ObjectId], outside: &HashSet<ObjectId>) -> Self {
        let doc = walker.doc;
        let gone = annots::find(&mut walker, order);
        let mut blank = HashSet::new();
        let mut read = HashSet::new();
        for &page in order.iter().filter(|page| read.insert(**page)) {
            walker.page(page);
            for (id, annot) in annots::of_page(doc, page) {
                if id.is_none_or(|id| !gone.ids.contains(&id)) {
                    walker.appearance(annot, page, &mut blank);
                }
            }
        }
        let mut skip: HashSet<ObjectId> = outside.union(&gone.ids).copied().collect();
        rest(&mut walker, &mut skip, &mut read);
        Round {
            walker,
            gone,
            blank,
            skip,
        }
    }

    fn is_blocked(&self) -> bool {
        !self.walker.results.blocked.reasons.is_empty()
    }
}

/// The document without the content of layers that are off (`layers`) and without text in render
/// mode 3 (`text`). When `cancel` is set the result is worth nothing.
pub fn strip(
    doc: &Document,
    layers: bool,
    text: bool,
    cancel: &CancelToken,
) -> Result<Stripped, Blocked> {
    let layers = layers && may_have_layers(doc);
    let text = text && may_have_hidden_text(doc, cancel);
    if !layers && !text {
        return Ok(Stripped::default());
    }
    let unreadable = || Blocked::because(Reason::Unreadable);
    let (mut doc, order) = prepare(doc.clone()).map_err(|_| unreadable())?;
    let list = Layers::read(&doc).filter(|list| layers && matters(&doc, list));
    if list.is_none() && !text {
        return Ok(Stripped::default());
    }
    let mut causes = BTreeSet::new();
    if let Some(list) = &list {
        alternates(&mut doc, list, &mut causes)?;
    }

    let outside = dead_objects(&doc, &order);
    let walker = || Walker::new(&doc, &order, list.as_ref(), text, cancel);
    let mut round = Round::new(walker(), &order, &outside);
    let mut less = losses::spread(&round.walker.results);
    if !round.is_blocked() && !less.is_disjoint(&round.walker.results.told) {
        let mut again = walker();
        again.less = less;
        round = Round::new(again, &order, &outside);
        less = losses::spread(&round.walker.results);
    }
    for (stream, page) in std::mem::take(&mut round.walker.results.unread) {
        // What it says around the drawing that lost something cannot be found.
        if less.contains(&stream) {
            round.walker.refuse(Reason::Unreadable, Some(page));
        }
    }
    let Round {
        mut walker,
        gone,
        blank,
        mut skip,
    } = round;
    let is_less = |id: ObjectId| less.contains(&id) || blank.contains(&id);
    let mut described = losses::annotations(&mut walker, &order, &gone, is_less);
    let dropped = walker.all_dropped();
    let mut results = walker.results;
    if !results.blocked.reasons.is_empty() {
        return Err(results.blocked);
    }
    results.causes.extend(causes);
    let mut other_look: HashSet<ObjectId> = results
        .looks
        .iter()
        .copied()
        .filter(|(_, stream)| is_less(*stream))
        .map(|(page, _)| page)
        .collect();
    other_look.extend(order.iter().filter(|page| {
        less.contains(page)
            || annots::of_page(&doc, **page)
                .iter()
                .any(|(id, _)| id.is_some_and(|id| gone.ids.contains(&id)))
    }));

    let names = names_in_use(&doc, list.as_ref(), &results.kept, &dropped);
    let used = |_: &'static str, id: ObjectId| names.contains(&id);
    // What only hidden content drew goes, whoever else names it.
    let shown: Vec<Object> = (results.kept.iter())
        .chain(results.streams.keys().filter(|id| !dropped.contains(id)))
        .map(|&id| id.into())
        .collect();
    let drawn = Reach {
        doc: &doc,
        used: &used,
        skip: &skip,
        list: false,
    }
    .from(&shown);
    let shared = form_fonts(&doc);
    let whole: HashSet<ObjectId> = dropped
        .iter()
        .filter(|id| !drawn.contains(id) && !shared.contains(id) && !is_membership(&doc, **id))
        .copied()
        .collect();
    skip.extend(&whole);

    let everything = Reach {
        doc: &doc,
        used: &|_, _| true,
        skip: &outside,
        list: false,
    }
    .all();

    let mut counted = results.causes;
    let changed = !results.pages.is_empty() || results.streams.values().any(Option::is_some);
    let mut lost: HashMap<ObjectId, Lost> = HashMap::new();
    for (page, marks) in results.marks {
        let numbers = marks.iter().map(|(_, mcid)| *mcid).collect();
        lost.insert(
            page,
            Lost {
                all: false,
                marks,
                numbers,
            },
        );
    }
    write_contents(&mut doc, results.pages, results.streams, &blank);
    annots::remove(&mut doc, &order, &gone);
    losses::thumbnails(&mut doc, &order, |page| other_look.contains(&page));
    // An item of the structure may stand for a whole form or annotation.
    described.extend(gone.ids.iter().chain(&less));
    let losses = Losses {
        pages: &lost,
        annotations: &described,
        objects: &whole,
        rewritten: &HashMap::new(),
    };
    structure::strip(&mut doc, &losses);
    let used = |_: &'static str, id: ObjectId| names.contains(&id);
    let mut groups = HashSet::new();
    if let Some(list) = &list {
        groups = groups_gone(&doc, list, &used, &skip, &everything);
        counted.extend(list.hidden_groups().filter(|id| groups.contains(id)));
    }
    if !changed && counted.is_empty() && groups.is_empty() {
        return Ok(Stripped::default());
    }
    if !groups.is_empty() {
        if !groups::remove(&mut doc, &groups) {
            return Err(unreadable());
        }
        for object in doc.objects.values_mut() {
            groups::leave_actions(object, &groups, 0);
        }
    }
    for object in doc.objects.values_mut() {
        without_private_data(object, 0);
    }
    leave_only_used(&mut doc, &order, &used, &skip);
    Ok(Stripped {
        doc: Some(doc),
        layers: counted.len(),
        runs: results.runs,
    })
}

/// Whether anything in the document may be hidden by a layer.
fn matters(doc: &Document, list: &Layers) -> bool {
    fn look(
        doc: &Document,
        list: &Layers,
        seen: &mut HashSet<ObjectId>,
        object: &Object,
        depth: usize,
    ) -> bool {
        let dict = match object {
            Object::Array(items) => {
                return items.iter().any(|o| look(doc, list, seen, o, depth + 1));
            }
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            _ => return false,
        };
        let hides = |value: &Object| list.sight(doc, value) != Sight::Shown;
        // Many resources may share one list of names.
        let shared = dict.get(b"Properties").and_then(Object::as_reference);
        let new = shared.map_or(true, |id| seen.insert(id));
        let names = get(doc, dict, b"Properties").filter(|_| new);
        depth > MAX_DEPTH
            || dict.get(b"OC").is_ok_and(hides)
            || names
                .and_then(|o| o.as_dict().ok())
                .is_some_and(|names| names.iter().any(|(_, value)| hides(value)))
            || dict
                .iter()
                .any(|(_, o)| look(doc, list, seen, o, depth + 1))
    }
    let mut seen = HashSet::new();
    list.hidden_groups().next().is_some()
        || (doc.objects.values()).any(|o| look(doc, list, &mut seen, o, 0))
}

/// Other versions of a picture (`/Alternates`) may belong to a layer each.
fn alternates(
    doc: &mut Document,
    list: &Layers,
    causes: &mut BTreeSet<ObjectId>,
) -> Result<(), Blocked> {
    let mut changes = Vec::new();
    let mut left = MAX_ALTERNATES;
    for (&id, object) in &doc.objects {
        let Object::Stream(stream) = object else {
            continue;
        };
        let Some(Object::Array(all)) = get(doc, &stream.dict, b"Alternates") else {
            continue;
        };
        let mut kept = Vec::new();
        left = (left.checked_sub(all.len())).ok_or_else(|| Blocked::because(Reason::Limit))?;
        for item in all {
            let layer = resolve(doc, item).and_then(|o| o.as_dict().ok()?.get(b"OC").ok());
            match layer.map_or(Sight::Shown, |layer| list.sight(doc, layer)) {
                Sight::Shown => kept.push(item.clone()),
                Sight::Hidden => list.causes(doc, layer.unwrap_or(&Object::Null), causes),
                Sight::Unsure => return Err(Blocked::because(Reason::Layer)),
            }
        }
        if kept.len() != all.len() {
            changes.push((id, kept));
        }
    }
    for (id, kept) in changes {
        if let Ok(Object::Stream(stream)) = doc.get_object_mut(id) {
            stream.dict.set("Alternates", kept);
        }
    }
    Ok(())
}

/// Content that no page and no annotation draws, but something else of the document leads to (a form
/// in a name tree, a template of a page, a font that is chosen and not used).
fn rest(walker: &mut Walker, skip: &mut HashSet<ObjectId>, read: &mut HashSet<ObjectId>) {
    let doc = walker.doc;
    loop {
        let kept = walker.results.kept.clone();
        let used = |kind: &'static str, id: ObjectId| kind == "Properties" || kept.contains(&id);
        let reach = Reach {
            doc,
            used: &used,
            skip,
            list: true,
        };
        let mut found = false;
        let all = reach.all();
        walker.work(all.len());
        let masks = losses::masks(doc, all.iter());
        for id in all {
            match doc.objects.get(&id) {
                Some(Object::Stream(stream)) if !walker.results.streams.contains_key(&id) => {
                    let dict = &stream.dict;
                    let name = get(doc, dict, b"Subtype").and_then(|o| o.as_name().ok());
                    let object = matches!(name, Some(b"Form" | b"Image"));
                    // One that is drawn is known already, and programs do not ask the layer of a mask.
                    let known = kept.contains(&id) || masks.contains(&id);
                    if object && !known && walker.sight_of(dict) == Sight::Hidden {
                        if let Ok(value) = dict.get(b"OC") {
                            walker.blame(value);
                        }
                        found |= skip.insert(id);
                        continue;
                    }
                    let draws = name == Some(b"Form")
                        || dict.has(b"PatternType")
                        || (dict.has(b"BBox") && !dict.has(b"ShadingType"));
                    if draws && name != Some(b"Image") {
                        walker.start(id, id);
                        found = true;
                    }
                }
                Some(Object::Dictionary(dict)) => {
                    let glyphs = get(doc, dict, b"CharProcs").and_then(|o| o.as_dict().ok());
                    for (_, glyph) in glyphs.into_iter().flatten() {
                        if let Ok(glyph) = glyph.as_reference()
                            && !walker.results.streams.contains_key(&glyph)
                            && doc.get_object(glyph).is_ok_and(|o| o.as_stream().is_ok())
                        {
                            walker.results.draws.insert((id, glyph));
                            walker.start(glyph, id);
                            found = true;
                        }
                    }
                    if !contents(doc, dict).is_empty() && read.insert(id) {
                        walker.page(id);
                        found = true;
                    }
                }
                _ => {}
            }
        }
        if !found || !walker.results.blocked.reasons.is_empty() {
            return;
        }
    }
}

/// The entries of resources that stay: what is drawn, and the layers that no hidden content named.
fn names_in_use(
    doc: &Document,
    list: Option<&Layers>,
    kept: &HashSet<ObjectId>,
    dropped: &HashSet<ObjectId>,
) -> HashSet<ObjectId> {
    let mut names = kept.clone();
    for (&id, object) in &doc.objects {
        if object.as_dict().is_ok() && !dropped.contains(&id) {
            let shown = |list: &Layers| list.sight(doc, &Object::Reference(id)) == Sight::Shown;
            let listed = list.is_some_and(|list| list.is_group(id));
            // A rule that nothing uses would keep the name of a layer that is off.
            let names_hidden = |list: &Layers| {
                let mut hidden = BTreeSet::new();
                list.causes(doc, &Object::Reference(id), &mut hidden);
                hidden.into_iter().any(|group| group != id)
            };
            let empty = !listed && list.is_some_and(names_hidden);
            if (listed || is_membership(doc, id)) && !empty && list.is_none_or(shown) {
                names.insert(id);
            }
        }
    }
    names
}

fn is_membership(doc: &Document, id: ObjectId) -> bool {
    let dict = doc.get_dictionary(id).ok();
    let kind = dict.and_then(|dict| get(doc, dict, b"Type")?.as_name().ok());
    matches!(kind, Some(b"OCG" | b"OCMD"))
}

/// The fonts of the form that are no drawings: the values of its fields are written with them.
fn form_fonts(doc: &Document) -> HashSet<ObjectId> {
    let form = doc.catalog().ok().and_then(|c| get(doc, c, b"AcroForm"));
    let shared = form.and_then(|f| get(doc, f.as_dict().ok()?, b"DR")?.as_dict().ok());
    let fonts = shared.and_then(|r| get(doc, r, b"Font")?.as_dict().ok());
    let fonts = fonts.into_iter().flatten();
    fonts
        .filter_map(|(_, o)| o.as_reference().ok())
        .filter(|id| !doc.get_dictionary(*id).is_ok_and(|d| d.has(b"CharProcs")))
        .collect()
}

/// The layers that nothing refers to any more: those that are off, and those that only hidden
/// content named. `before` is what the document led to at the start.
fn groups_gone(
    doc: &Document,
    list: &Layers,
    used: &dyn Fn(&'static str, ObjectId) -> bool,
    skip: &HashSet<ObjectId>,
    before: &HashSet<ObjectId>,
) -> HashSet<ObjectId> {
    let after = Reach {
        doc,
        used,
        skip,
        list: false,
    }
    .all();
    let hidden: HashSet<ObjectId> = list.hidden_groups().collect();
    let gone = before.union(&hidden).filter(|id| list.is_group(**id));
    gone.filter(|id| !after.contains(id)).copied().collect()
}

fn write_contents(
    doc: &mut Document,
    pages: Vec<(ObjectId, Vec<u8>)>,
    streams: HashMap<ObjectId, Option<Vec<u8>>>,
    blank: &HashSet<ObjectId>,
) {
    for (page, content) in pages {
        let mut stream = Stream::new(Dictionary::new(), content);
        // Not smaller is no error.
        let _ = stream.compress();
        let id = doc.add_object(stream);
        if let Ok(page) = doc.get_dictionary_mut(page) {
            page.set("Contents", id);
        }
    }
    let changed = streams.into_iter().filter_map(|(id, new)| Some((id, new?)));
    let empty = blank.iter().map(|&id| (id, Vec::new()));
    for (id, content) in changed.chain(empty) {
        let Ok(Object::Stream(stream)) = doc.get_object_mut(id) else {
            continue;
        };
        for key in [&b"Filter"[..], b"DecodeParms", b"DL"] {
            stream.dict.remove(key);
        }
        if blank.contains(&id) {
            stream.dict.remove(b"OC");
            stream.dict.remove(b"Resources");
        }
        stream.set_content(content);
        let _ = stream.compress();
    }
}

/// Programs keep all of a page once more for themselves, also its hidden layers.
fn without_private_data(object: &mut Object, depth: usize) {
    let dict = match object {
        _ if depth > MAX_DEPTH => return,
        Object::Array(items) => {
            for item in items {
                without_private_data(item, depth + 1);
            }
            return;
        }
        Object::Dictionary(dict) => dict,
        Object::Stream(stream) => &mut stream.dict,
        _ => return,
    };
    dict.remove(b"PieceInfo");
    for (_, value) in dict.iter_mut() {
        without_private_data(value, depth + 1);
    }
}

/// Takes everything out of the document that nothing in use leads to, whoever still names it.
fn leave_only_used(
    doc: &mut Document,
    order: &[ObjectId],
    used: &dyn Fn(&'static str, ObjectId) -> bool,
    gone: &HashSet<ObjectId>,
) {
    // Pages and annotations that are not shown are left to the writer (`clean.rs`), which has to
    // see them to find what belongs to them.
    let outside = dead_objects(doc, order);
    let skip: HashSet<ObjectId> = outside.union(gone).copied().collect();
    let alive = Reach {
        doc,
        used,
        skip: &skip,
        list: true,
    }
    .all();
    let ids = doc.objects.keys().copied();
    let dead: HashSet<ObjectId> = ids
        .filter(|id| !alive.contains(id) && !outside.contains(id))
        .collect();
    for object in doc.objects.values_mut() {
        scrub(object, &dead, b"");
    }
    doc.objects.retain(|id, _| !dead.contains(id));
}
