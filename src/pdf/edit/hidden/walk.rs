//! From stream to stream (#184): every content stream that is drawn is read once for each way it is
//! drawn (whose resources it uses, which text state it starts with), and the new content has to be
//! the same for all of them, because a stream is written again in its place.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::layers::{Layers, Sight};
use super::needs::Needs;
use super::run::Run;
use super::{Blocked, Reason};
use crate::pdf::edit::redact::annots::drawn_by;
use crate::pdf::edit::redact::contents;
use crate::pdf::edit::redact::decode::decoded;
use crate::pdf::edit::redact::drawn::{self, Found, Scan, resources_of};
use crate::pdf::edit::redact::fonts::Font;
use crate::pdf::edit_parse::{get, resolve};

/// The most content of one stream, and of the whole document with every way a stream is drawn.
const MAX_STREAM: usize = 256 << 20;
const MAX_CONTENT: usize = 2 << 30;
const MAX_OPS: usize = 400_000_000;
const MAX_VISITS: usize = 1_000_000;
/// How many fonts are kept after they were read.
const MAX_FONTS: usize = 256;

/// The objects that resources have, by kind and name.
type Names = HashMap<(&'static str, Vec<u8>), Vec<ObjectId>>;

pub type Walked<T = ()> = Result<T, Reason>;

/// The kinds of resources that may be a part of what is removed.
pub const KINDS: [&str; 6] = [
    "Font",
    "XObject",
    "ExtGState",
    "Pattern",
    "Shading",
    "Properties",
];

/// One way a stream is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Visit {
    pub stream: ObjectId,
    /// The page, form or font whose resources it uses.
    pub holder: ObjectId,
    pub page: ObjectId,
    /// The render mode its text starts with; `None`: not known.
    pub mode: Option<u8>,
    /// Its text starts without spacing and stretching.
    pub plain: bool,
}

/// What is known of a font for telling whether its text is seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    /// Its glyphs are drawings (Type 3), which are painted in every render mode.
    Yes,
    No,
    Maybe,
}

/// The entries that stand for a name in the resources.
pub struct Look {
    /// They are those of the stream itself. Of others not every program takes any.
    pub own: bool,
    pub values: Vec<Object>,
}

/// Something that hidden content drew.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Dropped {
    pub kind: &'static str,
    pub id: ObjectId,
    pub holder: ObjectId,
    pub page: ObjectId,
}

/// The result of all the streams.
#[derive(Default)]
pub struct Results {
    /// The new contents of pages.
    pub pages: Vec<(ObjectId, Vec<u8>)>,
    /// The streams that were read; `None`: it stays as it is.
    pub streams: HashMap<ObjectId, Option<Vec<u8>>>,
    /// The resources that are named by what stays.
    pub kept: HashSet<ObjectId>,
    pub dropped: HashSet<Dropped>,
    /// The marked content that lost something, by page.
    pub marks: HashMap<ObjectId, HashSet<(Option<ObjectId>, i64)>>,
    /// The layers whose content was removed.
    pub causes: BTreeSet<ObjectId>,
    /// How many times hidden text was shown.
    pub runs: usize,
    pub blocked: Blocked,
}

pub struct Walker<'a> {
    pub doc: &'a Document,
    /// `None`: layers are left alone.
    pub layers: Option<&'a Layers>,
    /// Text in render mode 3 is removed.
    pub text: bool,
    pub results: Results,
    numbers: HashMap<ObjectId, Vec<usize>>,
    waiting: Vec<Visit>,
    seen: HashSet<(ObjectId, ObjectId, Option<u8>, bool, bool)>,
    /// Whether the resources of a page, form or font name something that is not shown.
    naming: HashMap<ObjectId, bool>,
    fonts: HashMap<ObjectId, (Rc<Font>, Drawn)>,
    pub needs: HashMap<(ObjectId, ObjectId), Needs>,
    /// All that the resources of pages have under a name.
    of_pages: Option<Names>,
    order: &'a [ObjectId],
    ops_left: usize,
    content_left: usize,
}

impl<'a> Walker<'a> {
    pub fn new(
        doc: &'a Document,
        order: &'a [ObjectId],
        layers: Option<&'a Layers>,
        text: bool,
    ) -> Self {
        let mut numbers: HashMap<ObjectId, Vec<usize>> = HashMap::new();
        for (number, &id) in order.iter().enumerate() {
            numbers.entry(id).or_default().push(number);
        }
        Walker {
            doc,
            layers,
            text,
            results: Results::default(),
            numbers,
            waiting: Vec::new(),
            seen: HashSet::new(),
            naming: HashMap::new(),
            fonts: HashMap::new(),
            needs: HashMap::new(),
            of_pages: None,
            order,
            ops_left: MAX_OPS,
            content_left: MAX_CONTENT,
        }
    }

    pub fn refuse(&mut self, reason: Reason, page: Option<ObjectId>) {
        let blocked = &mut self.results.blocked;
        blocked.reasons.insert(reason);
        let numbers = page.and_then(|page| self.numbers.get(&page));
        blocked.pages.extend(numbers.into_iter().flatten());
    }

    /// One operator more was read.
    pub fn step(&mut self) -> Walked {
        self.ops_left = self.ops_left.checked_sub(1).ok_or(Reason::Limit)?;
        Ok(())
    }

    pub fn decoded(&mut self, stream: &Stream) -> Walked<Vec<u8>> {
        if self.content_left == 0 {
            return Err(Reason::Limit);
        }
        let limit = MAX_STREAM.min(self.content_left);
        let bytes = decoded(self.doc, stream, limit).ok_or(Reason::Unreadable)?;
        // Many empty streams are work too.
        self.content_left = self.content_left.saturating_sub(bytes.len() + 64);
        Ok(bytes)
    }

    /// Whether something with this `/OC` is seen.
    pub fn sight_of(&self, dict: &Dictionary) -> Sight {
        match (self.layers, dict.get(b"OC")) {
            (Some(layers), Ok(value)) => layers.sight(self.doc, value),
            _ => Sight::Shown,
        }
    }

    pub fn blame(&mut self, value: &Object) {
        if let Some(layers) = self.layers {
            layers.causes(self.doc, value, &mut self.results.causes);
        }
    }

    /// The content of a page and of the appearances on it.
    pub fn page(&mut self, page: ObjectId) {
        let doc = self.doc;
        let Ok(dict) = doc.get_dictionary(page) else {
            return;
        };
        // The streams are one: an operator may go over the border, a word may not.
        let mut content = Ok(Vec::new());
        for id in contents(doc, dict) {
            if let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) {
                content = content.and_then(|mut all: Vec<u8>| {
                    all.extend(self.decoded(stream)?);
                    all.push(b'\n');
                    if all.len() > MAX_STREAM {
                        return Err(Reason::Limit);
                    }
                    Ok(all)
                });
            }
        }
        let visit = Visit {
            stream: page,
            holder: page,
            page,
            mode: Some(0),
            plain: true,
        };
        if let Some(Some(new)) = self.read(visit, None, content) {
            self.results.pages.push((page, new));
        }
        self.finish();
    }

    /// The streams that draw an annotation that stays on a page.
    pub fn appearance(
        &mut self,
        annot: &Dictionary,
        page: ObjectId,
        blank: &mut HashSet<ObjectId>,
    ) {
        for stream in drawn_by(self.doc, annot) {
            let Ok(dict) = self.doc.get_object(stream).and_then(Object::as_stream) else {
                continue;
            };
            match self.sight_of(&dict.dict) {
                Sight::Shown => {
                    self.results.kept.insert(stream);
                    self.start(stream, page);
                }
                Sight::Unsure => self.refuse(Reason::Layer, Some(page)),
                Sight::Hidden => {
                    // Without its entry some programs would draw it new.
                    if let Ok(value) = dict.dict.get(b"OC") {
                        self.blame(value);
                    }
                    self.results.kept.insert(stream);
                    blank.insert(stream);
                }
            }
        }
        self.finish();
    }

    /// A stream that is drawn for itself, on `page`.
    pub fn start(&mut self, stream: ObjectId, page: ObjectId) {
        self.visit(Visit {
            stream,
            holder: page,
            page,
            mode: Some(0),
            plain: true,
        });
        self.finish();
    }

    /// Notes that a stream is drawn; `visit.holder` is who draws it.
    pub fn visit(&mut self, mut visit: Visit) {
        let Ok(stream) = self
            .doc
            .get_object(visit.stream)
            .and_then(Object::as_stream)
        else {
            return;
        };
        let own = get(self.doc, &stream.dict, b"Resources").is_some_and(|o| o.as_dict().is_ok());
        if own {
            visit.holder = visit.stream;
        }
        let hot = self.names_hidden(visit.page);
        if self
            .seen
            .insert((visit.stream, visit.holder, visit.mode, visit.plain, hot))
        {
            self.waiting.push(visit);
        }
    }

    fn finish(&mut self) {
        while let Some(visit) = self.waiting.pop() {
            if self.seen.len() > MAX_VISITS {
                self.waiting.clear();
                self.refuse(Reason::Limit, None);
                return;
            }
            let Ok(stream) = self
                .doc
                .get_object(visit.stream)
                .and_then(Object::as_stream)
            else {
                continue;
            };
            let kind = get(self.doc, &stream.dict, b"Subtype").and_then(|o| o.as_name().ok());
            if kind == Some(b"Image") {
                continue;
            }
            let content = self.decoded(stream);
            let Some(new) = self.read(visit, Some(visit.stream), content) else {
                continue;
            };
            match self.results.streams.get(&visit.stream) {
                None => {
                    self.results.streams.insert(visit.stream, new);
                }
                Some(before) if *before == new => {}
                Some(_) => self.refuse(Reason::Differs, Some(visit.page)),
            }
        }
    }

    /// Reads one stream. `None`: it cannot be read for certain; the inner `None`: nothing changes.
    fn read(
        &mut self,
        visit: Visit,
        form: Option<ObjectId>,
        content: Walked<Vec<u8>>,
    ) -> Option<Option<Vec<u8>>> {
        let first = form.is_none_or(|id| !self.results.streams.contains_key(&id));
        let done = content.and_then(|content| Run::new(self, &content, visit, form).walk());
        let done = match done {
            Ok(done) => done,
            Err(reason) => {
                if let Some(form) = form {
                    self.results.streams.entry(form).or_insert(None);
                }
                // It cannot show anything hidden when no name leads to such a thing.
                let harmless = reason != Reason::Limit
                    && !self.text
                    && !self.names_hidden(visit.holder)
                    && !self.names_hidden(visit.page);
                if harmless {
                    self.uses_everything(visit);
                } else {
                    self.refuse(reason, Some(visit.page));
                }
                return None;
            }
        };
        let results = &mut self.results;
        results.kept.extend(done.kept);
        results.dropped.extend(done.dropped);
        results.causes.extend(done.causes);
        if first {
            results.runs += done.runs;
        }
        if !done.lost.is_empty() {
            let lost = done.lost.into_iter().map(|mcid| (form, mcid));
            results.marks.entry(visit.page).or_default().extend(lost);
        }
        for reason in done.refusals {
            self.refuse(reason, Some(visit.page));
        }
        for next in done.visits {
            self.visit(next);
        }
        Some(done.out)
    }

    /// Nobody knows what a stream that cannot be read draws: it may be all there is.
    fn uses_everything(&mut self, visit: Visit) {
        for holder in [visit.holder, visit.page] {
            for kind in KINDS {
                for value in entries(self.doc, holder, kind) {
                    let Ok(id) = value.as_reference() else {
                        continue;
                    };
                    self.results.kept.insert(id);
                    let next = Visit {
                        stream: id,
                        holder,
                        mode: None,
                        plain: false,
                        ..visit
                    };
                    match kind {
                        "XObject" | "Pattern" => self.visit(next),
                        "ExtGState" => {
                            let group = mask_group(self.doc, value);
                            if let Some(stream) = group {
                                self.visit(Visit { stream, ..next });
                            }
                        }
                        "Font" => self.glyphs(value, next),
                        _ => {}
                    }
                }
            }
        }
    }

    /// The glyphs of a font that are drawings, drawn as `like` says.
    pub fn glyphs(&mut self, font: &Object, like: Visit) {
        for (stream, holder) in drawn::glyphs(self.doc, font, like.holder) {
            self.visit(Visit {
                stream,
                holder,
                ..like
            });
        }
    }

    /// Whether the resources name a layer that is not shown, or something in one.
    fn names_hidden(&mut self, holder: ObjectId) -> bool {
        if let Some(&known) = self.naming.get(&holder) {
            return known;
        }
        let doc = self.doc;
        let found = self.layers.is_some_and(|layers| {
            let properties = entries(doc, holder, "Properties");
            let objects = entries(doc, holder, "XObject");
            properties
                .into_iter()
                .any(|o| layers.sight(doc, o) != Sight::Shown)
                || objects.into_iter().any(|o| {
                    let stream = resolve(doc, o).and_then(|o| o.as_stream().ok());
                    stream.is_some_and(|s| self.sight_of(&s.dict) != Sight::Shown)
                })
        });
        self.naming.insert(holder, found);
        found
    }

    /// What a name stands for in a stream that uses the resources of `holder`.
    pub fn look_up(&mut self, visit: &Visit, kind: &'static str, name: &[u8]) -> Look {
        let doc = self.doc;
        let own = drawn::look_up(doc, visit.holder, kind, name);
        if let Some(value) = own.filter(|o| !matches!(resolve(doc, o), None | Some(Object::Null))) {
            return Look {
                own: true,
                values: vec![value.clone()],
            };
        }
        if visit.holder == visit.page {
            return Look {
                own: false,
                values: Vec::new(),
            };
        }
        let order = self.order;
        let all = self.of_pages.get_or_insert_with(|| {
            let mut all = Names::new();
            let mut seen = HashSet::new();
            for &page in order {
                let Some(resources) = resources_of(doc, page) else {
                    continue;
                };
                if !seen.insert(std::ptr::from_ref(resources)) {
                    continue;
                }
                for kind in KINDS {
                    let names = get(doc, resources, kind.as_bytes());
                    let names = names.and_then(|o| o.as_dict().ok());
                    for (name, value) in names.into_iter().flatten() {
                        if let Ok(id) = value.as_reference() {
                            let list = all.entry((kind, name.clone())).or_default();
                            if !list.contains(&id) {
                                list.push(id);
                            }
                        }
                    }
                }
            }
            all
        });
        let list = all.get(&(kind, name.to_vec()));
        Look {
            own: false,
            values: list.into_iter().flatten().map(|&id| id.into()).collect(),
        }
    }

    pub fn font(&mut self, value: &Object) -> (Rc<Font>, Drawn) {
        let doc = self.doc;
        let id = value.as_reference().ok();
        if let Some((font, drawn)) = id.and_then(|id| self.fonts.get(&id)) {
            return (Rc::clone(font), *drawn);
        }
        let dict = resolve(doc, value).and_then(|o| o.as_dict().ok());
        let font = Rc::new(dict.map_or_else(Font::unknown, |d| Font::read(doc, d)));
        self.ops_left = self.ops_left.saturating_sub(font.cost());
        let drawn = match dict.and_then(|d| get(doc, d, b"Subtype")?.as_name().ok()) {
            Some(b"Type3") => Drawn::Yes,
            Some(b"Type1" | b"MMType1" | b"TrueType" | b"Type0") => Drawn::No,
            _ => Drawn::Maybe,
        };
        if let Some(id) = id {
            if self.fonts.len() >= MAX_FONTS {
                self.fonts.clear();
            }
            self.fonts.insert(id, (Rc::clone(&font), drawn));
        }
        (font, drawn)
    }

    /// Everything that hidden content drew, with all that is drawn by it in turn.
    pub fn all_dropped(&self) -> HashSet<ObjectId> {
        let doc = self.doc;
        let mut all = HashSet::new();
        let mut scan = Scan {
            doc,
            matters: |_| true,
            seen: HashSet::new(),
        };
        let mut by_page: BTreeMap<ObjectId, Vec<(ObjectId, ObjectId)>> = BTreeMap::new();
        for dropped in &self.results.dropped {
            all.insert(dropped.id);
            let streams = by_page.entry(dropped.page).or_default();
            let value = Object::Reference(dropped.id);
            match dropped.kind {
                "XObject" | "Pattern" => streams.push((dropped.id, dropped.holder)),
                "Font" => streams.extend(drawn::glyphs(doc, &value, dropped.holder)),
                "ExtGState" => {
                    streams.extend(mask_group(doc, &value).map(|id| (id, dropped.holder)));
                }
                _ => continue,
            }
            drawn::gather(doc, dropped.id, &mut all);
        }
        for (page, streams) in by_page {
            scan.follow(page, streams, &mut |found| {
                if let Found::Object(id) = found {
                    all.insert(id);
                }
            });
        }
        all
    }
}

/// The entries of one kind in the resources that `holder` uses.
fn entries<'a>(doc: &'a Document, holder: ObjectId, kind: &str) -> Vec<&'a Object> {
    let entries = resources_of(doc, holder).and_then(|r| get(doc, r, kind.as_bytes()));
    let entries = entries.and_then(|o| o.as_dict().ok());
    entries.into_iter().flatten().map(|(_, o)| o).collect()
}

/// The drawing of the soft mask that a graphics state sets.
pub fn mask_group(doc: &Document, state: &Object) -> Option<ObjectId> {
    let state = resolve(doc, state)?.as_dict().ok()?;
    let mask = get(doc, state, b"SMask")?.as_dict().ok()?;
    mask.get(b"G").ok()?.as_reference().ok()
}
