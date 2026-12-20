//! Walking a content stream and writing it again without what is under the areas (#108).
//!
//! One [`Run`] is one stream (a page or a form drawn on it) with its graphics state; the [`Walker`]
//! is what all runs of a page share. A run writes every operator that stays with its own bytes and
//! notes which resources it uses, so the new page names nothing it does not draw. What cannot be
//! rewritten is noted as a [`RasterReason`]: the page then becomes a picture and the output of the
//! walk is thrown away. An `Err` ends the walk at once (nothing after it can be trusted).

mod forms;
mod marks;
mod pictures;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::fonts::Font;
use super::geom::{Matrix, Rect, meets_any};
use super::images;
use super::lexer::{Lexer, Op, Value, write_name};
use super::paths::Path;
use super::text::{Sure, TextPlace, TextState};
use super::{RasterReason, Removed};
use crate::pdf::edit_parse::{get, number, numbers, resolve};
use forms::form_frame;
use marks::Mark;

/// The most operators walked for one page, forms included.
const MAX_OPS: usize = 20_000_000;
/// The most content decoded for one page, forms included.
const MAX_CONTENT: usize = 256 << 20;
/// The most pixels of the pictures looked into for one page.
const MAX_PIXELS: usize = 600_000_000;
const MAX_STATES: usize = 4096;
/// How many forms may be open in each other, and drawn on one page.
const MAX_OPEN_FORMS: usize = 24;
const MAX_FORMS: usize = 50_000;

pub type Walked<T = ()> = Result<T, RasterReason>;

/// The resources a stream uses, by kind (`Font`, `XObject` ...).
pub type Used = BTreeMap<&'static str, Dictionary>;

pub struct Walker<'a> {
    pub doc: &'a Document,
    pub areas: &'a [Rect],
    /// Checking a written file: a picture that is blank under the areas is what we left there.
    pub verify: bool,
    pub reasons: BTreeSet<RasterReason>,
    pub removed: Removed,
    /// The new forms and pictures.
    pub objects: Vec<(ObjectId, Object)>,
    next_id: u32,
    names: usize,
    /// The objects that hold what was removed: they may stay only where something else draws them.
    pub replaced: HashSet<ObjectId>,
    /// The marked content that lost something: the form it is in (`None`: the page) and its `/MCID`.
    pub lost: HashSet<(Option<ObjectId>, i64)>,
    ops_left: usize,
    content_left: usize,
    pixels_left: usize,
    forms_left: usize,
    fonts: HashMap<ObjectId, Rc<Font>>,
    page_resources: Rc<Dictionary>,
    /// What forms took from the resources of the page because their own do not have it.
    page_used: Used,
    open_forms: Vec<ObjectId>,
    /// The glyphs that stay: their code and origin.
    #[cfg(test)]
    pub placed: Vec<(Vec<u8>, super::geom::Point)>,
}

impl<'a> Walker<'a> {
    pub fn new(doc: &'a Document, areas: &'a [Rect], next_id: u32, resources: Dictionary) -> Self {
        Walker {
            doc,
            areas,
            verify: false,
            reasons: BTreeSet::new(),
            removed: Removed::default(),
            objects: Vec::new(),
            next_id,
            names: 0,
            replaced: HashSet::new(),
            lost: HashSet::new(),
            ops_left: MAX_OPS,
            content_left: MAX_CONTENT,
            pixels_left: MAX_PIXELS,
            forms_left: MAX_FORMS,
            fonts: HashMap::new(),
            page_resources: Rc::new(resources),
            page_used: Used::new(),
            open_forms: Vec::new(),
            #[cfg(test)]
            placed: Vec::new(),
        }
    }

    /// The first object number that is free after the walk.
    pub fn next_id(&self) -> u32 {
        self.next_id
    }

    fn add(&mut self, object: impl Into<Object>) -> ObjectId {
        let id = (self.next_id, 0);
        self.next_id += 1;
        self.objects.push((id, object.into()));
        id
    }

    /// The decoded content of a stream.
    pub fn decoded(&mut self, stream: &Stream) -> Walked<Vec<u8>> {
        let bytes =
            images::decoded(self.doc, stream, self.content_left).ok_or(RasterReason::Unreadable)?;
        self.content_left -= bytes.len().min(self.content_left);
        Ok(bytes)
    }

    /// Walks the content of the page: the new content and the resources it needs.
    pub fn page(&mut self, content: &[u8]) -> Walked<(Vec<u8>, Dictionary)> {
        let resources = Rc::clone(&self.page_resources);
        let state = State::default();
        let mut run = Run::new(self, content, resources, state, None);
        run.walk()?;
        let (text, marks, states) = (run.text.open, run.open_marks, run.states.len());
        let (mut out, used, keep_all) = (run.out, run.used, run.keep_all);
        // The page ends with nothing open: what we draw after it is not part of it.
        if text {
            out.extend_from_slice(b"ET\n");
        }
        out.extend_from_slice(&b"EMC\n".repeat(marks));
        out.extend_from_slice(&b"Q\n".repeat(states));
        let mut all = used;
        for (kind, entries) in std::mem::take(&mut self.page_used) {
            merge(&mut all, kind, &entries);
        }
        let resources = Rc::clone(&self.page_resources);
        let keep = keep_all.then_some(&self.replaced);
        Ok((out, written(self.doc, &resources, all, keep)))
    }
}

fn merge(used: &mut Used, kind: &'static str, entries: &Dictionary) {
    let own = used.entry(kind).or_default();
    for (name, value) in entries {
        if !own.has(name) {
            own.set(name.clone(), value.clone());
        }
    }
}

/// The resource dictionary of a rewritten stream: only what it uses (or all there was, when that
/// is not known, but `keep_all` then lists what was replaced), and the default colour spaces, which
/// are used without being named.
fn written(
    doc: &Document,
    old: &Dictionary,
    used: Used,
    keep_all: Option<&HashSet<ObjectId>>,
) -> Dictionary {
    const KINDS: [&str; 7] = [
        "Font",
        "XObject",
        "ExtGState",
        "ColorSpace",
        "Pattern",
        "Shading",
        "Properties",
    ];
    let mut out = Dictionary::new();
    for kind in KINDS {
        let before = get(doc, old, kind.as_bytes()).and_then(|o| o.as_dict().ok());
        let mut entries = used.get(kind).cloned().unwrap_or_default();
        for (name, value) in before.into_iter().flatten() {
            let default = kind == "ColorSpace" && name.starts_with(b"Default");
            let kept = keep_all
                .is_some_and(|gone| value.as_reference().map_or(true, |id| !gone.contains(&id)));
            if (kept || default) && !entries.has(name) {
                entries.set(name.clone(), value.clone());
            }
        }
        if !entries.is_empty() {
            out.set(kind, entries);
        }
    }
    out
}

/// The part of the graphics state that decides where something is painted.
#[derive(Clone)]
pub struct State {
    pub ctm: Matrix,
    /// The bounds of the clip path; `None`: none was set.
    pub clip: Option<Rect>,
    /// Painting uses a pattern.
    pub fill_pattern: bool,
    pub stroke_pattern: bool,
    pub line_width: f64,
    pub cap: f64,
    pub dash: Rc<(Vec<f64>, f64)>,
    pub text: TextState,
}

impl Default for State {
    fn default() -> Self {
        State {
            ctm: Matrix::IDENTITY,
            clip: None,
            fill_pattern: false,
            stroke_pattern: false,
            line_width: 1.0,
            cap: 0.0,
            dash: Rc::new((Vec::new(), 0.0)),
            text: TextState::default(),
        }
    }
}

/// A resource and where it was found.
struct Entry {
    kind: &'static str,
    name: Vec<u8>,
    value: Object,
    /// In the resources of the page, not in those of the form.
    outer: bool,
}

pub struct Run<'w, 'a> {
    pub w: &'w mut Walker<'a>,
    source: &'w [u8],
    pub out: Vec<u8>,
    resources: Rc<Dictionary>,
    used: Used,
    /// A form that cannot be read may use every resource.
    keep_all: bool,
    pub state: State,
    states: Vec<(State, TextPlace)>,
    pub text: TextPlace,
    pub path: Path,
    marks: Vec<Mark>,
    /// How many are open at the end.
    open_marks: usize,
    /// Changes of `out` made at the end: a mark is written before it is known to lose something.
    patches: Vec<(std::ops::Range<usize>, Vec<u8>)>,
    /// Something was removed or replaced: the stream has to be written as a new one.
    changed: bool,
    /// The form, `None` for the page.
    form: Option<ObjectId>,
}

impl<'w, 'a> Run<'w, 'a> {
    fn new(
        w: &'w mut Walker<'a>,
        source: &'w [u8],
        resources: Rc<Dictionary>,
        state: State,
        form: Option<ObjectId>,
    ) -> Self {
        Run {
            w,
            source,
            out: Vec::with_capacity(source.len() + 64),
            resources,
            used: Used::new(),
            keep_all: false,
            state,
            states: Vec::new(),
            text: TextPlace::default(),
            path: Path::default(),
            marks: Vec::new(),
            open_marks: 0,
            patches: Vec::new(),
            changed: false,
            form,
        }
    }

    fn walk(&mut self) -> Walked {
        let mut lexer = Lexer::new(self.source);
        while let Some(op) = lexer.next_op().map_err(|_| RasterReason::Unreadable)? {
            self.w.ops_left = self.w.ops_left.checked_sub(1).ok_or(RasterReason::Limit)?;
            if op.name == b"BI" {
                self.inline_picture(&op, &mut lexer)?;
            } else {
                self.operator(&op)?;
            }
        }
        self.open_marks = self.marks.len();
        while let Some(mark) = self.marks.pop() {
            self.close(mark);
        }
        if !self.patches.is_empty() {
            self.patches.sort_by_key(|(at, _)| at.start);
            let old = std::mem::take(&mut self.out);
            let mut done = 0;
            for (at, with) in std::mem::take(&mut self.patches) {
                self.out.extend_from_slice(&old[done..at.start]);
                self.out.extend_from_slice(&with);
                done = at.end;
            }
            self.out.extend_from_slice(&old[done..]);
        }
        Ok(())
    }

    pub fn source(&self) -> &'w [u8] {
        self.source
    }

    pub fn write(&mut self, text: &str) {
        self.out.extend_from_slice(text.as_bytes());
    }

    /// The operator stays as it is.
    pub fn keep(&mut self, op: &Op) {
        op.write(self.source, &mut self.out);
    }

    /// The page has to become a picture.
    pub fn raster(&mut self, reason: RasterReason) {
        self.w.reasons.insert(reason);
    }

    /// Something was removed here: the marked content around it must not tell what it was.
    pub fn lose(&mut self) {
        self.changed = true;
        if let Some(mark) = self.marks.last_mut() {
            mark.lost = true;
        }
    }

    /// A resource as the dictionary has it. Not yet noted as used: what is replaced must not be
    /// named by the new stream.
    fn look_up(&self, kind: &'static str, name: &[u8]) -> Option<Entry> {
        let doc = self.w.doc;
        let look = |resources: &Dictionary| {
            let entries = get(doc, resources, kind.as_bytes())?.as_dict().ok()?;
            entries.get(name).ok().cloned()
        };
        let own = look(&self.resources);
        let outer = own.is_none();
        // Not by the specification, but PDFium looks into those of the page too.
        let value = own.or_else(|| look(&self.w.page_resources))?;
        Some(Entry {
            kind,
            name: name.to_vec(),
            value,
            outer,
        })
    }

    fn note(&mut self, entry: &Entry) {
        let used = self.used.entry(entry.kind).or_default();
        used.set(entry.name.clone(), entry.value.clone());
        if entry.outer {
            let used = self.w.page_used.entry(entry.kind).or_default();
            used.set(entry.name.clone(), entry.value.clone());
        }
    }

    /// A resource that the stream goes on using.
    pub fn find(&mut self, kind: &'static str, name: &[u8]) -> Option<Object> {
        let entry = self.look_up(kind, name)?;
        self.note(&entry);
        Some(entry.value)
    }

    /// A new object under a name no resource has.
    fn add_drawn(&mut self, object: Stream) -> Vec<u8> {
        let name = loop {
            self.w.names += 1;
            let name = format!("MMRed{}", self.w.names).into_bytes();
            let taken = [&self.resources, &self.w.page_resources].iter().any(|r| {
                get(self.w.doc, r, b"XObject")
                    .and_then(|o| o.as_dict().ok())
                    .is_some_and(|d| d.has(&name))
            });
            if !taken {
                break name;
            }
        };
        let id = self.w.add(object);
        let entries = self.used.entry("XObject").or_default();
        entries.set(name.clone(), Object::Reference(id));
        name
    }

    fn draw(&mut self, name: &[u8]) {
        write_name(name, &mut self.out);
        self.write(" Do\n");
    }

    pub fn font(&mut self, object: &Object) -> Rc<Font> {
        let doc = self.w.doc;
        let read = |object: &Object| match resolve(doc, object).and_then(|o| o.as_dict().ok()) {
            Some(dict) => Font::read(doc, dict),
            None => Font::unknown(),
        };
        match object {
            Object::Reference(id) => {
                if let Some(font) = self.w.fonts.get(id) {
                    return Rc::clone(font);
                }
                let font = Rc::new(read(object));
                self.w.fonts.insert(*id, Rc::clone(&font));
                font
            }
            other => Rc::new(read(other)),
        }
    }

    fn operator(&mut self, op: &Op) -> Walked {
        let unusual = RasterReason::Unusual;
        let shows = matches!(&op.name[..], b"Tj" | b"TJ" | b"'" | b"\"");
        let marks = matches!(&op.name[..], b"BDC" | b"DP");
        if !shows && !marks && op.operands.iter().any(Value::has_text) {
            return Err(unusual);
        }
        if self.path_operator(op)? || self.text_operator(op)? {
            return Ok(());
        }
        match &op.name[..] {
            b"q" => {
                self.flush();
                if self.states.len() >= MAX_STATES {
                    return Err(RasterReason::Limit);
                }
                self.states.push((self.state.clone(), self.text.clone()));
                self.keep(op);
            }
            b"Q" => {
                self.flush();
                // One too many is ignored by every reader; kept it would end our own `q`.
                if let Some((state, text)) = self.states.pop() {
                    self.state = state;
                    // Whether the place in a text object comes back too is not the same in all
                    // readers.
                    if self.text.open && !self.text.same_place(&text) {
                        self.text.sure = Sure::No;
                    }
                    self.keep(op);
                }
            }
            b"cm" => {
                let m = Matrix(op.numbers().ok_or(unusual)?);
                self.state.ctm = m.then(self.state.ctm);
                if !self.state.ctm.is_finite() {
                    return Err(unusual);
                }
                self.keep(op);
            }
            b"w" => {
                let [w] = op.numbers().ok_or(unusual)?;
                self.state.line_width = w.abs();
                self.keep(op);
            }
            b"J" => {
                let [cap] = op.numbers().ok_or(unusual)?;
                self.state.cap = cap;
                self.keep(op);
            }
            b"d" => {
                let [Value::List(dashes), Value::Number(phase)] = &op.operands[..] else {
                    return Err(unusual);
                };
                let dashes: Option<Vec<f64>> = dashes.iter().map(Value::number).collect();
                self.state.dash = Rc::new((dashes.ok_or(unusual)?, *phase));
                self.keep(op);
            }
            b"gs" => self.graphics_state(op)?,
            b"j" | b"M" | b"ri" | b"i" | b"BX" | b"EX" => self.keep(op),
            b"g" | b"rg" | b"k" | b"sc" => {
                self.state.fill_pattern = false;
                self.keep(op);
            }
            b"G" | b"RG" | b"K" | b"SC" => {
                self.state.stroke_pattern = false;
                self.keep(op);
            }
            b"cs" | b"CS" => {
                let name = op.operands.first().and_then(Value::name).ok_or(unusual)?;
                // The device spaces are not found, which is fine.
                self.find("ColorSpace", name);
                match op.name[0] {
                    b'c' => self.state.fill_pattern = false,
                    _ => self.state.stroke_pattern = false,
                }
                self.keep(op);
            }
            b"scn" | b"SCN" => {
                let name = op.operands.last().and_then(Value::name);
                if let Some(name) = name {
                    self.find("Pattern", name);
                }
                match op.name[0] {
                    b's' => self.state.fill_pattern = name.is_some(),
                    _ => self.state.stroke_pattern = name.is_some(),
                }
                self.keep(op);
            }
            b"sh" => {
                let name = op.operands.first().and_then(Value::name).ok_or(unusual)?;
                self.find("Shading", name);
                // It fills the whole clip path.
                let hit = match self.state.clip {
                    Some(clip) => meets_any(&clip.corners(), self.w.areas),
                    None => true,
                };
                if hit {
                    self.raster(RasterReason::Shading);
                }
                self.keep(op);
            }
            b"Do" => self.drawn_object(op)?,
            b"BMC" => {
                let at = self.out.len();
                self.keep(op);
                self.marks.push(Mark {
                    at: at..self.out.len(),
                    without: None,
                    mcid: None,
                    named: None,
                    lost: false,
                });
            }
            b"BDC" => self.marked(op)?,
            b"EMC" => {
                if let Some(mark) = self.marks.pop() {
                    self.close(mark);
                    self.keep(op);
                }
            }
            // Points that only a program reads; their properties may hold a text.
            b"MP" | b"DP" => {}
            _ => return Err(unusual),
        }
        Ok(())
    }

    /// An object that was removed or replaced, with the pictures and forms below it.
    fn forget(&mut self, id: Option<ObjectId>) {
        if let Some(id) = id {
            super::gather(self.w.doc, id, &mut self.w.replaced);
        }
    }

    fn graphics_state(&mut self, op: &Op) -> Walked {
        let unusual = RasterReason::Unusual;
        let name = op.operands.first().and_then(Value::name).ok_or(unusual)?;
        let doc = self.w.doc;
        let Some(entry) = self.find("ExtGState", name) else {
            return Ok(());
        };
        let Some(dict) = resolve(doc, &entry).and_then(|o| o.as_dict().ok()) else {
            return Err(unusual);
        };
        if let Ok(width) = dict.get(b"LW") {
            self.state.line_width = number(doc, width).ok_or(unusual)?.abs().into();
        }
        if let Ok(cap) = dict.get(b"LC") {
            self.state.cap = number(doc, cap).ok_or(unusual)?.into();
        }
        if let Some(dash) = get(doc, dict, b"D") {
            let list = dash.as_array().map_err(|_| unusual)?;
            let dashes = list.first().and_then(|o| numbers(doc, o)).ok_or(unusual)?;
            let phase = list.get(1).and_then(|o| number(doc, o)).unwrap_or(0.0);
            let dashes = dashes.into_iter().map(f64::from).collect();
            self.state.dash = Rc::new((dashes, phase.into()));
        }
        if let Some(font) = get(doc, dict, b"Font") {
            self.flush();
            let list = font.as_array().map_err(|_| unusual)?;
            if let [font, size] = &list[..] {
                let size = number(doc, size).ok_or(unusual)?;
                let font = self.font(font);
                self.state.text.set_font(font, size.into());
            }
            // Readers do not agree on this way of choosing a font.
            self.state.text.font_sure = false;
        }
        match get(doc, dict, b"SMask") {
            None | Some(Object::Name(_)) => {}
            Some(Object::Dictionary(mask)) => {
                // The drawing of the mask stays in the file whatever is painted through it.
                let group = get(doc, mask, b"G").and_then(|o| o.as_stream().ok());
                let quad = group.and_then(|group| {
                    let (matrix, bounds) = form_frame(doc, &group.dict)?;
                    Some(matrix.then(self.state.ctm).quad(bounds?))
                });
                if quad.is_none_or(|quad| meets_any(&quad, self.w.areas)) {
                    self.raster(RasterReason::SoftMask);
                }
            }
            Some(_) => return Err(unusual),
        }
        self.keep(op);
        Ok(())
    }

    fn drawn_object(&mut self, op: &Op) -> Walked {
        let unusual = RasterReason::Unusual;
        let name = op.operands.first().and_then(Value::name).ok_or(unusual)?;
        self.flush();
        let doc = self.w.doc;
        // A name without an object draws nothing.
        let Some(entry) = self.look_up("XObject", name) else {
            return Ok(());
        };
        let id = entry.value.as_reference().map_err(|_| unusual)?;
        let Ok(Object::Stream(stream)) = doc.get_object(id) else {
            return Ok(());
        };
        let stays = match get(doc, &stream.dict, b"Subtype").and_then(|o| o.as_name().ok()) {
            Some(b"Image") => {
                let space = stream.dict.get(b"ColorSpace").ok();
                let space = space.and_then(|o| images::Space::read(doc, o));
                self.picture(stream, space.as_ref(), Some(id))?
            }
            Some(b"Form") => self.form(stream, id)?,
            _ => return Err(unusual),
        };
        if stays {
            self.note(&entry);
            self.keep(op);
        }
        Ok(())
    }
}
