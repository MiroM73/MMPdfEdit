//! One content stream written again without what is hidden (#184).
//!
//! In a hidden span everything that paints goes, and what changes the graphics state stays, because
//! readers apply that even when the layer is off. A clip path keeps its path and is ended with `n`.
//! Fonts, patterns and graphics states that only hidden content was painted with are not chosen any
//! more, so nothing names them.
//!
//! What stays keeps its bytes. A stream in which nothing is hidden is not changed at all.

use std::cell::Cell;
use std::collections::{BTreeSet, HashSet};
use std::ops::Range;
use std::rc::Rc;

use lopdf::{Object, ObjectId, Stream};

use super::Reason;
use super::layers::Sight;
use super::marks::Mark;
use super::needs::Needs;
use super::text::TextState;
use super::walk::{Drawn, Dropped, Visit, Walked, Walker, mask_group};
use crate::pdf::edit::redact::drawn::look_up;
use crate::pdf::edit::redact::images::is_stencil;
use crate::pdf::edit::redact::inline::{inline_dictionary, inline_length};
use crate::pdf::edit::redact::lexer::{Lexer, Op, Value};
use crate::pdf::edit_parse::{get, number, resolve};

const MAX_STATES: usize = 4096;

/// What a stream turned out to be.
#[derive(Default)]
pub struct Done {
    /// The new content; `None`: nothing changes.
    pub out: Option<Vec<u8>>,
    pub kept: Vec<ObjectId>,
    pub dropped: HashSet<Dropped>,
    pub visits: Vec<Visit>,
    pub causes: BTreeSet<ObjectId>,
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
}

#[derive(Clone)]
pub struct State {
    fill: Option<Rc<Choice>>,
    stroke: Option<Rc<Choice>>,
    /// The graphics states in effect, by what each of them sets.
    set: Rc<Vec<(Vec<u8>, Rc<Choice>)>>,
    mask: Option<Rc<Choice>>,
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
    /// The operators of the path that is not painted yet.
    path: Vec<Range<usize>>,
    path_hidden: bool,
    clips: bool,
    pub marks: Vec<Mark>,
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
                text: TextState::start(&visit, form.is_some()),
            },
            states: Vec::new(),
            in_text: false,
            pending: Some(0.0),
            path: Vec::new(),
            path_hidden: false,
            clips: false,
            marks: Vec::new(),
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
        if self.path_hidden {
            self.drop_path();
        }
        self.settle();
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
        if let Some(mark) = self.marks.iter_mut().rev().find(|mark| mark.written) {
            mark.lost = true;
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
        }
    }

    pub fn chosen(&mut self, choice: Choice) -> Rc<Choice> {
        let choice = Rc::new(choice);
        self.choices.push(Rc::clone(&choice));
        choice
    }

    /// Something is painted with what is chosen now.
    pub fn paint(&self, hidden: bool, with: Needs) {
        let state = &self.state;
        for (_, choice) in state.set.iter() {
            choice.used.note(hidden);
        }
        if let Some(mask) = state.mask.as_ref().and_then(|choice| choice.mask.as_ref()) {
            mask.note(hidden);
        }
        let fill = state.fill.as_ref().filter(|_| with.fill);
        let stroke = state.stroke.as_ref().filter(|_| with.stroke);
        for choice in fill.into_iter().chain(stroke) {
            choice.used.note(hidden);
        }
        if with.font {
            state.text.note_font(hidden);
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
                        let choice = self.choose(op, "Pattern", look.values);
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
            b"cm" | b"w" | b"J" | b"j" | b"M" | b"d" | b"ri" | b"i" | b"BX" | b"EX" | b"d0"
            | b"d1" => self.keep(op),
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

    /// `true`: `op` was an operator for paths.
    fn path_operator(&mut self, op: &Op) -> bool {
        let (fill, stroke) = match &op.name[..] {
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" | b"W" | b"W*" => {
                let at = self.out.len();
                self.keep(op);
                self.path.push(at..self.out.len());
                self.path_hidden |= self.hidden();
                self.clips |= op.name[0] == b'W';
                return true;
            }
            b"n" => (false, false),
            b"f" | b"F" | b"f*" => (true, false),
            b"S" | b"s" => (false, true),
            b"B" | b"B*" | b"b" | b"b*" => (true, true),
            _ => return false,
        };
        let paints = fill || stroke;
        let hidden = self.hidden();
        if paints {
            let with = Needs {
                fill,
                stroke,
                font: false,
            };
            self.paint(hidden, with);
        }
        if !hidden {
            self.keep(op);
        } else if self.clips {
            // The path stays for what it cuts.
            self.trouble |= !op.operands.is_empty();
            self.write("n\n");
            if paints {
                self.lose();
            }
        } else {
            self.drop_path();
            self.lose();
        }
        self.path.clear();
        (self.path_hidden, self.clips) = (false, false);
        true
    }

    fn drop_path(&mut self) {
        self.changed = true;
        let path = std::mem::take(&mut self.path);
        self.patches
            .extend(path.into_iter().map(|at| (at, Vec::new())));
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
        let mut keys: Vec<Vec<u8>> = Vec::new();
        let mut mask = None;
        let mut font = None;
        for dict in dicts {
            keys.extend(dict.iter().map(|(key, _)| key.clone()));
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
        let choice = self.chosen(choice);
        let set = Rc::make_mut(&mut self.state.set);
        keys.retain(|key| key != b"Type");
        // Of several nobody knows which one a program takes, so none ends what was before.
        if look.own {
            set.retain(|(key, _)| !keys.contains(key));
        }
        if keys.is_empty() {
            keys.push(Vec::new());
        }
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
                    if let (Ok(value), Some(layers)) = (stream.dict.get(b"OC"), self.w.layers) {
                        layers.causes(doc, value, &mut self.done.causes);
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
                self.done.visits.push(visit);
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
