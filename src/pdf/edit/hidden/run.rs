//! One content stream written again without what is hidden (#184).
//!
//! In a hidden span everything that paints goes, and what changes the graphics state stays, because
//! readers apply that even when the layer is off – as far as something visible is painted with it:
//! matrices and clip paths (`paths.rs`), the place and the settings of text (`moves.rs`). Fonts,
//! patterns and graphics states that only hidden content was painted with are not chosen any more, so
//! nothing names them.
//!
//! What stays keeps its bytes. A stream in which nothing is hidden is not changed at all.

use std::cell::Cell;
use std::collections::{BTreeSet, HashSet};
use std::ops::Range;
use std::rc::Rc;

use lopdf::{Object, ObjectId, Stream};

use super::Reason;
use super::layers::Sight;
use super::marks::{Loss, Mark};
use super::moves::{Line, Setting, TextObject};
use super::needs::Needs;
use super::paths::{Frame, Path};
use super::text::TextState;
use super::walk::{Drawn, Dropped, Visit, Walked, Walker, mask_group};
use crate::pdf::edit::redact::drawn::look_up;
use crate::pdf::edit::redact::images::is_stencil;
use crate::pdf::edit::redact::inline::{inline_dictionary, inline_length};
use crate::pdf::edit::redact::lexer::{Lexer, Op, Value};
use crate::pdf::edit_parse::{get, number, resolve};

const MAX_STATES: usize = 4096;

/// What a graphics state can set. Other entries do nothing, and there may be any number of them.
const STATE_KEYS: [&[u8]; 27] = [
    b"LW", b"LC", b"LJ", b"ML", b"D", b"RI", b"OP", b"op", b"OPM", b"Font", b"BG", b"BG2", b"UCR",
    b"UCR2", b"TR", b"TR2", b"HT", b"HTO", b"FL", b"SM", b"SA", b"BM", b"SMask", b"CA", b"ca",
    b"AIS", b"TK",
];

/// What a stream turned out to be.
#[derive(Default)]
pub struct Done {
    /// The new content; `None`: nothing changes.
    pub out: Option<Vec<u8>>,
    pub kept: Vec<ObjectId>,
    pub dropped: HashSet<Dropped>,
    pub visits: Vec<Visit>,
    /// Streams and fonts that something visible is painted with, and those of them that are in a
    /// mark that may tell what they show.
    pub draws: HashSet<ObjectId>,
    pub told: HashSet<ObjectId>,
    /// Something was taken out of the content itself.
    pub less: bool,
    /// The numbers of the marked content that lost something.
    pub lost: Vec<i64>,
    pub runs: usize,
    pub refusals: BTreeSet<Reason>,
}

/// Whether something was painted with a choice.
#[derive(Default)]
pub struct Use {
    hidden: Cell<bool>,
    visible: Cell<bool>,
}

impl Use {
    pub fn note(&self, hidden: bool) {
        if hidden {
            self.hidden.set(true);
        } else {
            self.visible.set(true);
        }
    }

    pub fn is(&self, hidden: bool) -> bool {
        if hidden {
            self.hidden.get()
        } else {
            self.visible.get()
        }
    }
}

/// A font, a pattern or a graphics state that was chosen.
pub struct Choice {
    kind: &'static str,
    values: Vec<Object>,
    /// Where the operator is in the output.
    at: Range<usize>,
    /// It was chosen in a hidden span.
    in_hidden: bool,
    pub used: Use,
    /// Of a graphics state: its soft mask and its font.
    mask: Option<Use>,
    pub font: Option<Use>,
    /// The streams it paints with: a pattern, the drawing of a soft mask.
    streams: Drawing,
    /// The font, when its glyphs are streams.
    pub glyphs: Drawing,
}

impl Choice {
    /// Something visible is painted with its soft mask.
    pub fn masks_visible(&self) -> bool {
        self.mask.as_ref().is_some_and(|mask| mask.is(false))
    }
}

/// Streams that are painted with once something visible is painted with a choice.
#[derive(Default)]
pub struct Drawing {
    ids: Vec<ObjectId>,
    /// One of them lost something.
    less: bool,
    drawn: Cell<bool>,
    told: Cell<bool>,
}

#[derive(Clone)]
pub struct State {
    fill: Option<Rc<Choice>>,
    stroke: Option<Rc<Choice>>,
    /// The graphics states in effect, by what each of them sets.
    set: Rc<Vec<(&'static [u8], Rc<Choice>)>>,
    mask: Option<Rc<Choice>>,
    /// The matrix or clip path that was set last.
    pub frame: Option<usize>,
    pub text: TextState,
}

pub struct Run<'w, 'a> {
    pub w: &'w mut Walker<'a>,
    source: &'w [u8],
    pub visit: Visit,
    pub out: Vec<u8>,
    pub state: State,
    states: Vec<(State, Option<f64>)>,
    /// Between `BT` and `ET`.
    pub in_text: bool,
    /// The advance of removed text that is not written yet; `None`: it is not known.
    pub pending: Option<f64>,
    pub path: Path,
    pub frames: Vec<Frame>,
    /// The graphics states with a soft mask, and the matrix or clip path each was chosen under.
    pub masks: Vec<(usize, Rc<Choice>)>,
    pub settings: Vec<Setting>,
    /// `TD` operators that go: their place, the setting and the leading.
    pub leadings: Vec<(Range<usize>, usize, f64)>,
    pub line: Line,
    pub object: TextObject,
    pub marks: Vec<Mark>,
    /// The innermost mark that is in the output.
    pub around: Option<usize>,
    /// How many marks in the output may tell what is in them.
    pub telling: usize,
    /// The fonts whose glyphs were followed, and how they were shown.
    pub shown: HashSet<(ObjectId, Option<u8>, bool)>,
    /// The forms that were drawn already, and how.
    visited: HashSet<Visit>,
    /// How many hidden spans are open.
    pub depth: usize,
    choices: Vec<Rc<Choice>>,
    pub patches: Vec<(Range<usize>, Vec<u8>)>,
    pub done: Done,
    pub changed: bool,
    /// A layer was removed: the marks have to be in order.
    pub by_layer: bool,
    /// Something programs read in different ways, which matters when anything is removed; the same
    /// for the marks, which matters when a layer is.
    pub trouble: bool,
    pub odd_marks: bool,
}

/// The operands an operator that changes the state has, `n` numbers for most of them. What stays
/// of a hidden span must not say anything else.
fn is_regular(op: &Op) -> bool {
    let numbers = |list: &[Value]| list.iter().all(|v| v.number().is_some());
    let count = match &op.name[..] {
        b"q" | b"Q" | b"BT" | b"ET" | b"T*" | b"BX" | b"EX" | b"h" | b"W" | b"W*" => 0,
        b"w" | b"J" | b"j" | b"M" | b"i" | b"g" | b"G" | b"Tc" | b"Tw" | b"Tz" | b"TL" | b"Ts"
        | b"Tr" => 1,
        b"Td" | b"TD" | b"m" | b"l" | b"d0" => 2,
        b"rg" | b"RG" => 3,
        b"k" | b"K" | b"v" | b"y" | b"re" => 4,
        b"cm" | b"Tm" | b"c" | b"d1" => 6,
        b"d" => {
            return matches!(&op.operands[..], [Value::List(list), Value::Number(_)] if numbers(list));
        }
        b"ri" => {
            return matches!(
                op.name_operand(),
                Some(
                    b"AbsoluteColorimetric"
                        | b"RelativeColorimetric"
                        | b"Saturation"
                        | b"Perceptual"
                )
            );
        }
        b"gs" | b"cs" | b"CS" => return op.name_operand().is_some(),
        b"sc" | b"SC" => return numbers(&op.operands),
        b"scn" | b"SCN" => {
            return match op.operands.split_last() {
                Some((Value::Name(_), rest)) => numbers(rest),
                _ => numbers(&op.operands),
            };
        }
        b"Tf" => return matches!(&op.operands[..], [Value::Name(_), Value::Number(_)]),
        _ => return false,
    };
    op.operands.len() == count && numbers(&op.operands)
}

impl<'w, 'a> Run<'w, 'a> {
    pub fn new(
        w: &'w mut Walker<'a>,
        source: &'w [u8],
        visit: Visit,
        form: Option<ObjectId>,
    ) -> Self {
        Run {
            w,
            source,
            visit,
            out: Vec::with_capacity(source.len() + 64),
            state: State {
                fill: None,
                stroke: None,
                set: Rc::default(),
                mask: None,
                frame: None,
                text: TextState::start(&visit, form.is_some()),
            },
            states: Vec::new(),
            in_text: false,
            pending: Some(0.0),
            path: Path::default(),
            frames: Vec::new(),
            masks: Vec::new(),
            settings: Vec::new(),
            leadings: Vec::new(),
            line: Line::default(),
            object: TextObject::default(),
            marks: Vec::new(),
            around: None,
            telling: 0,
            shown: HashSet::new(),
            visited: HashSet::new(),
            depth: 0,
            choices: Vec::new(),
            patches: Vec::new(),
            done: Done::default(),
            changed: false,
            by_layer: false,
            trouble: false,
            odd_marks: false,
        }
    }

    pub fn walk(mut self) -> Walked<Done> {
        let mut lexer = Lexer::new(self.source);
        while let Some(op) = lexer.next_op().map_err(|_| Reason::Unreadable)? {
            self.w.step()?;
            if op.name == b"BI" {
                self.inline_picture(&op, &mut lexer)?;
            } else {
                self.operator(&op)?;
            }
        }
        // A mark that is not closed: where the hidden part ends is not told.
        self.odd_marks |= !self.marks.is_empty();
        while let Some(mark) = self.marks.pop() {
            self.close(mark);
        }
        let path = std::mem::take(&mut self.path);
        if path.hidden {
            self.drop_path(path);
        }
        self.finish_line(false);
        self.settle();
        if self.changed {
            self.settle_frames();
            self.settle_settings();
        }
        let refused = self.by_layer && self.odd_marks || self.changed && self.trouble;
        if refused {
            self.done.refusals.insert(Reason::Unusual);
        }
        if self.changed {
            self.done.out = Some(self.patched());
        }
        Ok(self.done)
    }

    fn patched(&mut self) -> Vec<u8> {
        self.patches.sort_by_key(|(at, _)| (at.start, at.end));
        let mut out = Vec::with_capacity(self.out.len());
        let mut done = 0;
        for (at, with) in std::mem::take(&mut self.patches) {
            // Nothing is taken out twice: a path is dropped once, a mark closed once.
            out.extend_from_slice(self.out.get(done..at.start).unwrap_or_default());
            out.extend_from_slice(&with);
            done = done.max(at.end);
        }
        out.extend_from_slice(&self.out[done..]);
        out
    }

    /// The choices nothing visible is painted with go; what the others name stays.
    fn settle(&mut self) {
        for choice in std::mem::take(&mut self.choices) {
            for drawing in [&choice.streams, &choice.glyphs] {
                if drawing.drawn.get() {
                    self.done.draws.extend(&drawing.ids);
                }
                if drawing.told.get() {
                    self.done.told.extend(&drawing.ids);
                }
            }
            let hidden = choice.used.hidden.get() || choice.in_hidden;
            let ids = choice.values.iter().filter_map(|o| o.as_reference().ok());
            if self.changed && hidden && !choice.used.visible.get() {
                self.patches.push((choice.at.clone(), Vec::new()));
                for id in ids {
                    self.dropped(choice.kind, id);
                }
                continue;
            }
            let parts = [&choice.mask, &choice.font].into_iter().flatten();
            for part in parts {
                // The state stays for something else it sets, and with it a part that only the
                // hidden content had.
                if self.changed && part.hidden.get() && !part.visible.get() {
                    self.done.refusals.insert(Reason::Unusual);
                }
            }
            self.done.kept.extend(ids);
            for value in &choice.values {
                let state = Visit {
                    mode: Some(0),
                    plain: true,
                    ..self.visit
                };
                if choice.kind == "Pattern" {
                    if let Ok(stream) = value.as_reference() {
                        self.done.visits.push(Visit { stream, ..state });
                    }
                } else if choice.kind == "ExtGState"
                    && let Some(stream) = mask_group(self.w.doc, value)
                {
                    self.done.visits.push(Visit { stream, ..state });
                }
            }
        }
    }

    pub fn dropped(&mut self, kind: &'static str, id: ObjectId) {
        self.done.dropped.insert(Dropped {
            kind,
            id,
            holder: self.visit.holder,
            page: self.visit.page,
        });
    }

    pub fn hidden(&self) -> bool {
        self.depth > 0
    }

    pub fn write(&mut self, text: &str) {
        self.out.extend_from_slice(text.as_bytes());
    }

    /// The operator stays as it is.
    pub fn keep(&mut self, op: &Op) {
        if self.hidden() && !is_regular(op) {
            self.trouble = true;
        }
        op.write(self.source, &mut self.out);
    }

    /// Something was removed here: the marked content around it must not tell what it was.
    pub fn lose(&mut self) {
        self.changed = true;
        self.done.less = true;
        if let Some(mark) = self.around {
            self.marks[mark].lost = Loss::Here;
        }
    }

    /// Something visible is drawn with a stream or a font, maybe with one that lost something.
    fn draws(&mut self, id: ObjectId) {
        self.done.draws.insert(id);
        if self.telling > 0 {
            self.done.told.insert(id);
        }
        if self.w.less.contains(&id) {
            self.lose_inside();
        }
    }

    fn lose_inside(&mut self) {
        if let Some(mark) = self.around {
            let lost = &mut self.marks[mark].lost;
            *lost = (*lost).max(Loss::Inside);
        }
    }

    pub fn drawing(&self, ids: Vec<ObjectId>) -> Drawing {
        Drawing {
            less: ids.iter().any(|id| self.w.less.contains(id)),
            ids,
            ..Drawing::default()
        }
    }

    /// Writes an operator that chooses something.
    pub fn choose(&mut self, op: &Op, kind: &'static str, values: Vec<Object>) -> Choice {
        let at = self.out.len();
        self.keep(op);
        Choice {
            kind,
            values,
            at: at..self.out.len(),
            in_hidden: self.hidden(),
            used: Use::default(),
            mask: None,
            font: None,
            streams: Drawing::default(),
            glyphs: Drawing::default(),
        }
    }

    pub fn chosen(&mut self, choice: Choice) -> Rc<Choice> {
        let choice = Rc::new(choice);
        self.choices.push(Rc::clone(&choice));
        choice
    }

    /// Something is painted with what is chosen now.
    pub fn paint(&mut self, hidden: bool, with: Needs) {
        self.note_frames(hidden);
        self.paint_nothing(hidden, with);
    }

    /// An operator that stays and paints with what is chosen now, but shows nothing (an empty text): no
    /// matrix and no clip path counts for it.
    pub fn paint_nothing(&mut self, hidden: bool, with: Needs) {
        self.w.work(self.state.set.len());
        let state = &self.state;
        for (_, choice) in state.set.iter() {
            choice.used.note(hidden);
        }
        let mask = state.mask.as_ref();
        if let Some(mask) = mask.and_then(|choice| choice.mask.as_ref()) {
            mask.note(hidden);
        }
        let fill = state.fill.as_ref().filter(|_| with.fill);
        let stroke = state.stroke.as_ref().filter(|_| with.stroke);
        let colours = fill.into_iter().chain(stroke);
        for choice in colours.clone() {
            choice.used.note(hidden);
        }
        let mut less = false;
        if with.font {
            state.text.note_font(hidden);
        }
        if !hidden {
            let font = state.text.choice().filter(|_| with.font);
            let streams = colours.chain(mask).map(|choice| &choice.streams);
            for drawing in streams.chain(font.map(|choice| &choice.glyphs)) {
                if !drawing.ids.is_empty() {
                    drawing.drawn.set(true);
                    drawing.told.set(drawing.told.get() || self.telling > 0);
                    less |= drawing.less;
                }
            }
        }
        if less {
            self.lose_inside();
        }
    }

    fn operator(&mut self, op: &Op) -> Walked {
        if self.path_operator(op) || self.text_operator(op)? || self.mark_operator(op)? {
            return Ok(());
        }
        match &op.name[..] {
            b"q" => {
                if self.states.len() >= MAX_STATES {
                    return Err(Reason::Limit);
                }
                self.states.push((self.state.clone(), self.pending));
                self.state_in_text();
                self.keep(op);
            }
            b"Q" => {
                if let Some((state, pending)) = self.states.pop() {
                    self.state = state;
                    // Whether the place in a text object comes back too is not the same in all
                    // readers.
                    if self.pending != pending {
                        self.pending = None;
                    }
                }
                self.state_in_text();
                self.keep(op);
            }
            b"g" | b"rg" | b"k" | b"sc" | b"cs" => {
                self.state.fill = None;
                self.keep(op);
            }
            b"G" | b"RG" | b"K" | b"SC" | b"CS" => {
                self.state.stroke = None;
                self.keep(op);
            }
            b"scn" | b"SCN" => {
                let choice = match op.operands.last() {
                    Some(Value::Name(name)) => {
                        let look = self.w.look_up(&self.visit, "Pattern", name);
                        let ids = look.values.iter().filter_map(|o| o.as_reference().ok());
                        let streams = self.drawing(ids.collect());
                        let mut choice = self.choose(op, "Pattern", look.values);
                        choice.streams = streams;
                        Some(self.chosen(choice))
                    }
                    _ => {
                        self.keep(op);
                        None
                    }
                };
                if op.name == b"scn" {
                    self.state.fill = choice;
                } else {
                    self.state.stroke = choice;
                }
            }
            b"gs" => self.graphics_state(op)?,
            b"cm" => self.matrix(op),
            b"w" | b"J" | b"j" | b"M" | b"d" | b"ri" | b"i" | b"BX" | b"EX" | b"d0" | b"d1" => {
                self.keep(op)
            }
            b"sh" => {
                let name = op.name_operand().ok_or(Reason::Unusual)?;
                let hidden = self.hidden();
                self.paint(hidden, Needs::default());
                for value in self.w.look_up(&self.visit, "Shading", name).values {
                    let Ok(id) = value.as_reference() else {
                        continue;
                    };
                    if hidden {
                        self.dropped("Shading", id);
                    } else {
                        self.done.kept.push(id);
                    }
                }
                if hidden {
                    self.lose();
                } else {
                    self.keep(op);
                }
            }
            b"Do" => self.drawn_object(op)?,
            _ => {
                self.trouble = true;
                self.keep(op);
            }
        }
        Ok(())
    }

    fn graphics_state(&mut self, op: &Op) -> Walked {
        let doc = self.w.doc;
        let name = op.name_operand().ok_or(Reason::Unusual)?;
        let look = self.w.look_up(&self.visit, "ExtGState", name);
        let values = look.values;
        let dicts: Vec<_> = values
            .iter()
            .filter_map(|o| resolve(doc, o)?.as_dict().ok())
            .collect();
        let mut choice = self.choose(op, "ExtGState", values.clone());
        let mut keys: Vec<&'static [u8]> = Vec::new();
        let mut mask = None;
        let mut font = None;
        for dict in dicts {
            keys.extend(STATE_KEYS.iter().filter(|key| dict.has(key)));
            if let Some(value) = get(doc, dict, b"SMask") {
                mask = Some(mask.unwrap_or(false) || value.as_dict().is_ok());
            }
            if let Some(value) = get(doc, dict, b"Font") {
                font = Some(value.as_array().ok().and_then(|list| {
                    let [font, size] = &list[..] else {
                        return None;
                    };
                    Some((font.clone(), number(doc, size)?))
                }));
            }
        }
        choice.mask = (mask == Some(true)).then(Use::default);
        choice.font = font.is_some().then(Use::default);
        let groups = values.iter().filter_map(|value| mask_group(doc, value));
        choice.streams = self.drawing(groups.collect());
        if let Some(Some((font, _))) = &font {
            choice.glyphs = self.glyph_drawing(std::slice::from_ref(font));
        }
        let choice = self.chosen(choice);
        if let Some(frame) = self.state.frame.filter(|_| mask == Some(true)) {
            self.masks.push((frame, Rc::clone(&choice)));
        }
        let set = Rc::make_mut(&mut self.state.set);
        // Of several nobody knows which one a program takes, so none ends what was before.
        if look.own {
            set.retain(|(key, _)| !keys.contains(key));
        }
        // One without a key that does something is not chosen, or every such operator would stay in
        // the set to be looked at for all that is painted.
        self.w.work(set.len() + keys.len());
        set.extend(keys.into_iter().map(|key| (key, Rc::clone(&choice))));
        match mask {
            Some(true) => self.state.mask = Some(Rc::clone(&choice)),
            Some(false) if look.own => self.state.mask = None,
            _ => {}
        }
        if let Some(font) = font {
            let (drawn, id) = match &font {
                Some((font, _)) => (self.w.font(font).1, Some(font.clone())),
                None => (Drawn::Maybe, None),
            };
            self.state.text.set_by_state(choice, drawn, id);
        }
        Ok(())
    }

    /// `Do`: a picture or a form.
    fn drawn_object(&mut self, op: &Op) -> Walked {
        let doc = self.w.doc;
        let name = op.name_operand().ok_or(Reason::Unusual)?;
        let look = self.w.look_up(&self.visit, "XObject", name);
        if self.hidden() {
            self.paint(true, Needs::ALL);
            self.note_settings(true, true);
            let ids = look.values.iter().filter_map(|o| o.as_reference().ok());
            for id in ids {
                self.dropped("XObject", id);
            }
            self.lose();
            return Ok(());
        }
        for value in &look.values {
            let id = value.as_reference().map_err(|_| Reason::Unusual)?;
            let Ok(Object::Stream(stream)) = doc.get_object(id) else {
                continue;
            };
            match self.w.sight_of(&stream.dict) {
                Sight::Shown => {}
                Sight::Hidden if look.own => {
                    if let Ok(value) = stream.dict.get(b"OC") {
                        self.w.blame(value);
                    }
                    self.paint(true, Needs::ALL);
                    self.dropped("XObject", id);
                    self.by_layer = true;
                    self.lose();
                    return Ok(());
                }
                _ => {
                    self.done.refusals.insert(Reason::Layer);
                }
            }
            self.done.kept.push(id);
            let kind = get(doc, &stream.dict, b"Subtype").and_then(|o| o.as_name().ok());
            let needs = if kind == Some(b"Image") {
                Needs {
                    fill: is_stencil(doc, &stream.dict),
                    ..Needs::default()
                }
            } else {
                let visit = Visit {
                    stream: id,
                    mode: self.state.text.mode,
                    plain: self.state.text.is_plain(),
                    ..self.visit
                };
                // A drawing may be drawn very often, and be looked for on every page.
                if self.visited.insert(visit) {
                    self.done.visits.push(visit);
                }
                self.draws(id);
                // It may show text with the settings from here.
                self.note_settings(false, true);
                let state = &self.state;
                let chosen = state.fill.is_some() || state.stroke.is_some();
                if chosen || state.text.has_choice() {
                    self.w.needs(visit, 0)
                } else {
                    Needs::default()
                }
            };
            self.paint(false, needs);
        }
        self.keep(op);
        Ok(())
    }

    fn inline_picture(&mut self, op: &Op, lexer: &mut Lexer<'w>) -> Walked {
        let bad = |_| Reason::Unreadable;
        if !op.operands.is_empty() {
            return Err(Reason::Unusual);
        }
        let start = self.source.len() - lexer.rest().len() - 2;
        let items = lexer.inline_dict().map_err(bad)?;
        let (doc, visit) = (self.w.doc, self.visit);
        let named = |name: &[u8]| {
            let own = look_up(doc, visit.holder, "ColorSpace", name);
            own.or_else(|| look_up(doc, visit.page, "ColorSpace", name))
                .cloned()
        };
        let dict = inline_dictionary(&items, named).ok_or(Reason::Unreadable)?;
        let length = inline_length(doc, &dict, lexer.rest()).ok_or(Reason::Unreadable)?;
        lexer.inline_data(length).map_err(bad)?;
        let end = self.source.len() - lexer.rest().len();
        let hidden = self.hidden();
        let needs = Needs {
            fill: is_stencil(doc, &Stream::new(dict, Vec::new()).dict),
            ..Needs::default()
        };
        self.paint(hidden, needs);
        if hidden {
            self.lose();
        } else {
            let source = self.source;
            self.out.extend_from_slice(&source[start..end]);
            self.out.push(b'\n');
        }
        Ok(())
    }
}
