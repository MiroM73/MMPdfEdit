//! Text (#184): what is shown in a hidden layer or in render mode 3 goes. It moved the text after it,
//! so its advance is written as an offset when something visible goes on from there, and only then:
//! alone it would tell how long the removed text was.

use std::rc::Rc;

use lopdf::Object;

use super::Reason;
use super::moves::{How, KINDS, LEADING, MODE, RISE, SPACING, STRETCH, WORD};
use super::needs::Needs;
use super::run::{Choice, Drawing, Run};
use super::walk::{Drawn, Visit, Walked};
use crate::pdf::edit::redact::fonts::Font;
use crate::pdf::edit::redact::lexer::{Op, Value, number};
use crate::pdf::edit_parse::resolve;

/// The largest offset that is written: readers keep numbers as 32 bit.
const MAX_OFFSET: f64 = 1e9;

/// The text part of the graphics state. `None`: not known.
#[derive(Clone)]
pub struct TextState {
    font: Option<Rc<Font>>,
    drawn: Drawn,
    /// The font as the resources have it.
    values: Rc<[Object]>,
    choice: Option<Rc<Choice>>,
    /// The font was set by a graphics state (`gs`).
    by_state: bool,
    size: Option<f64>,
    spacing: Option<f64>,
    word_spacing: Option<f64>,
    /// `Tz` / 100.
    stretch: Option<f64>,
    pub mode: Option<u8>,
    /// `TL`; `None` also for the one from outside of a form.
    pub leading: Option<f64>,
    /// The operators that set the parts (`moves.rs`).
    pub sets: [Option<usize>; KINDS],
}

impl TextState {
    pub fn start(visit: &Visit, in_form: bool) -> Self {
        let usual = |value: f64| visit.plain.then_some(value);
        TextState {
            font: None,
            // A form may go on with a font from outside.
            drawn: if in_form { Drawn::Maybe } else { Drawn::No },
            values: Rc::default(),
            choice: None,
            by_state: false,
            size: None,
            spacing: usual(0.0),
            word_spacing: usual(0.0),
            stretch: usual(1.0),
            mode: visit.mode,
            leading: (!in_form).then_some(0.0),
            sets: [None; KINDS],
        }
    }

    /// Whether a form drawn here starts without spacing and stretching.
    pub fn is_plain(&self) -> bool {
        [self.spacing, self.word_spacing, self.stretch] == [Some(0.0), Some(0.0), Some(1.0)]
    }

    pub fn has_choice(&self) -> bool {
        self.choice.is_some()
    }

    pub fn choice(&self) -> Option<&Rc<Choice>> {
        self.choice.as_ref()
    }

    pub fn note_font(&self, hidden: bool) {
        let Some(choice) = &self.choice else {
            return;
        };
        let part = choice.font.as_ref().filter(|_| self.by_state);
        let used = part.unwrap_or(&choice.used);
        used.note(hidden);
    }

    /// A font from a graphics state. Readers do not agree on this way of choosing one, so nothing
    /// is known of its advances.
    pub fn set_by_state(&mut self, choice: Rc<Choice>, drawn: Drawn, value: Option<Object>) {
        self.font = None;
        self.drawn = drawn;
        self.values = value.into_iter().collect();
        self.choice = Some(choice);
        self.by_state = true;
        self.size = None;
    }

    /// The parts of the colour the text is painted with.
    fn needs(&self) -> Needs {
        let (fill, stroke) = match (self.drawn, self.mode) {
            (Drawn::No, Some(0 | 4)) => (true, false),
            (Drawn::No, Some(1 | 5)) => (false, true),
            (Drawn::No, Some(3 | 7)) => (false, false),
            _ => (true, true),
        };
        Needs {
            font: true,
            fill,
            stroke,
        }
    }

    /// How far the operands of a text operator move the text; `None`: not certain.
    fn advance(&self, items: &[Value]) -> Option<f64> {
        let font = self.font.as_ref()?;
        if font.vertical {
            return None;
        }
        let (size, stretch) = (self.size?, self.stretch?);
        let mut moved = 0.0;
        for item in items {
            match item {
                Value::Number(v) => moved -= v / 1000.0 * size * stretch,
                Value::Text(text) => {
                    for glyph in font.glyphs(text)? {
                        let word = if glyph.space { self.word_spacing? } else { 0.0 };
                        moved += (glyph.width * size + self.spacing? + word) * stretch;
                    }
                }
                _ => return None,
            }
        }
        Some(moved)
    }
}

impl Run<'_, '_> {
    /// `true`: `op` was an operator for text.
    pub fn text_operator(&mut self, op: &Op) -> Walked<bool> {
        match &op.name[..] {
            b"BT" => self.begin_text(op),
            b"ET" => self.end_text(op),
            b"Tf" => self.choose_font(op),
            b"Tc" | b"Tw" | b"Tz" | b"Tr" | b"TL" | b"Ts" => {
                let value = op.numbers().map(|[value]| value);
                self.trouble |= value.is_none();
                let text = &mut self.state.text;
                let kind = match op.name[1] {
                    b'c' => {
                        text.spacing = value;
                        SPACING
                    }
                    b'w' => {
                        text.word_spacing = value;
                        WORD
                    }
                    b'z' => {
                        text.stretch = value.map(|v| v / 100.0);
                        STRETCH
                    }
                    b'L' => {
                        text.leading = value;
                        LEADING
                    }
                    b's' => RISE,
                    _ => {
                        let mode = value.filter(|v| (0.0..=7.0).contains(v) && v.fract() == 0.0);
                        text.mode = mode.map(|v| v as u8);
                        self.trouble |= mode.is_none();
                        MODE
                    }
                };
                self.set_text(op, kind);
            }
            b"Td" | b"TD" | b"Tm" | b"T*" => self.other_line(op),
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                self.show(op);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The new place depends on the start of the line, not on the text before.
    fn other_line(&mut self, op: &Op) {
        let by = op.numbers::<2>().map(|[x, y]| How::By(x, y));
        let (how, by_leading) = match &op.name[..] {
            b"Tm" => (op.numbers::<6>().map_or(How::Unknown, How::To), false),
            b"T*" => self.next_line(),
            _ => (by.unwrap_or(How::Unknown), false),
        };
        let sets = op.numbers::<2>().filter(|_| op.name == b"TD");
        let sets = sets.map(|[_, y]| -y);
        let at = self.out.len();
        self.keep(op);
        let hidden = self.hidden();
        self.moved_and_set(at..self.out.len(), how, by_leading, sets, hidden);
    }

    fn choose_font(&mut self, op: &Op) {
        let [Value::Name(name), Value::Number(size)] = &op.operands[..] else {
            self.trouble = true;
            let state = &mut self.state.text;
            (state.font, state.size, state.drawn) = (None, None, Drawn::Maybe);
            self.keep(op);
            return;
        };
        let look = self.w.look_up(&self.visit, "Font", name);
        let fonts: Vec<_> = look.values.iter().map(|o| self.w.font(o)).collect();
        let drawn = match &fonts[..] {
            // Text in a font that is not there is shown in another one.
            [] => Drawn::No,
            [(_, drawn)] if look.own => *drawn,
            all if all.iter().all(|(_, drawn)| *drawn == Drawn::No) => Drawn::No,
            _ => Drawn::Maybe,
        };
        let font = fonts.into_iter().next().filter(|_| look.own);
        let glyphs = match drawn {
            Drawn::No => Drawing::default(),
            _ => self.glyph_drawing(&look.values),
        };
        let mut choice = self.choose(op, "Font", look.values.clone());
        choice.glyphs = glyphs;
        let choice = self.chosen(choice);
        let state = &mut self.state.text;
        state.font = font.map(|(font, _)| font);
        state.drawn = drawn;
        state.values = look.values.into();
        state.choice = Some(choice);
        state.by_state = false;
        state.size = Some(*size);
    }

    fn show(&mut self, op: &Op) {
        // What an operator does besides showing.
        let (mut starts_line, mut sets) = (false, None);
        let items: &[Value] = match (&op.name[..], &op.operands[..]) {
            (b"Tj", items @ [Value::Text(_)]) => items,
            (b"TJ", [Value::List(items)]) => items,
            (b"'", items @ [Value::Text(_)]) => {
                starts_line = true;
                items
            }
            (
                b"\"",
                [
                    Value::Number(word),
                    Value::Number(spacing),
                    text @ Value::Text(_),
                ],
            ) => {
                (starts_line, sets) = (true, Some((*word, *spacing)));
                std::slice::from_ref(text)
            }
            _ => return self.odd_show(op),
        };
        let fine = |item: &Value| matches!(item, Value::Text(_) | Value::Number(_));
        if !items.iter().all(fine) {
            return self.odd_show(op);
        }
        let has_text = items
            .iter()
            .any(|item| matches!(item, Value::Text(text) if !text.is_empty()));
        let state = &self.state.text;
        let invisible = match (state.drawn, state.mode) {
            (Drawn::No, Some(3)) => true,
            (_, Some(mode)) if mode != 3 => false,
            // Glyphs that are drawings (Type 3) are painted in every mode by the specification,
            // and PDFium and others paint nothing in this one.
            _ => {
                if self.w.text && has_text && !self.hidden() {
                    self.done.refusals.insert(Reason::Unusual);
                }
                false
            }
        };
        let cuts = has_text && state.mode.is_none_or(|mode| mode >= 4);
        if !self.hidden() && !(invisible && self.w.text) {
            self.show_visible(op, has_text, starts_line, sets);
            return;
        }
        self.set_and_start(starts_line, sets);
        if self.hidden() && cuts {
            // Without it more would be seen of what comes after it.
            self.cut_by_text();
        }

        let advance = self.state.text.advance(items);
        // Outside of a text object nobody says where the text is.
        let advance = advance.filter(|_| self.in_text);
        self.pending = self.pending.zip(advance).map(|(a, b)| a + b);
        let hidden = self.state.text.needs();
        self.paint(true, hidden);
        self.note_settings(true, false);
        self.note_removed();
        self.done.runs += usize::from(has_text && invisible && self.w.text);
        if has_text {
            self.lose();
        } else {
            self.changed = true;
        }
    }

    /// What `'` and `"` do before they show a text that goes: written like operators of their own,
    /// so that they stay only when something needs them.
    fn set_and_start(&mut self, starts_line: bool, sets: Option<(f64, f64)>) {
        if let Some((word, spacing)) = sets {
            let text = &mut self.state.text;
            (text.word_spacing, text.spacing) = (Some(word), Some(spacing));
            for (kind, value, name) in [(WORD, word, "Tw"), (SPACING, spacing, "Tc")] {
                let at = self.out.len();
                self.write(&format!("{} {name}\n", plain(value)));
                self.setting(at..self.out.len(), kind, true);
            }
        }
        if starts_line {
            let how = self.next_line();
            let at = self.out.len();
            self.write("T*\n");
            self.moved(at..self.out.len(), how, true);
        }
    }

    /// Text with operands that do not belong there.
    fn odd_show(&mut self, op: &Op) {
        self.trouble = true;
        self.pending = None;
        let hidden = self.hidden();
        let needs = Needs::ALL;
        if !hidden {
            self.finish_line(true);
        }
        self.paint(hidden, needs);
        self.note_settings(hidden, true);
        if hidden {
            self.note_removed();
            self.lose();
        } else {
            if self.w.text && self.state.text.mode != Some(0) {
                self.done.refusals.insert(Reason::Unusual);
            }
            self.keep(op);
        }
    }

    fn show_visible(
        &mut self,
        op: &Op,
        has_text: bool,
        starts_line: bool,
        sets: Option<(f64, f64)>,
    ) {
        self.finish_line(true);
        if starts_line {
            self.pending = Some(0.0);
        }
        if let Some((word, spacing)) = sets {
            // They are in the operator itself.
            let text = &mut self.state.text;
            (text.word_spacing, text.spacing) = (Some(word), Some(spacing));
            for kind in [WORD, SPACING] {
                let at = self.out.len();
                self.setting(at..at, kind, false);
            }
        }
        // A glyph that is a drawing goes on with all of the state.
        let all = starts_line || self.state.text.drawn != Drawn::No;
        self.note_settings(false, all);
        let state = &self.state.text;
        match self.pending {
            Some(moved) if moved.abs() < 1e-9 => {}
            Some(moved) => {
                let straight = state.font.as_ref().is_some_and(|font| !font.vertical);
                let unit = state.size.zip(state.stretch).filter(|_| straight);
                let offset = unit.map(|(size, stretch)| -moved / (size * stretch / 1000.0));
                match offset.filter(|v| v.is_finite() && v.abs() <= MAX_OFFSET) {
                    Some(offset) => {
                        let line = format!("[{}] TJ\n", number(offset));
                        // `'` and `"` start a new line, so nothing is left for them.
                        self.write(&line);
                    }
                    None => {
                        self.done.refusals.insert(Reason::Position);
                    }
                }
                self.pending = Some(0.0);
            }
            None => {
                self.done.refusals.insert(Reason::Position);
                self.pending = Some(0.0);
            }
        }
        let state = &self.state.text;
        if has_text && state.drawn != Drawn::No {
            let like = Visit {
                mode: state.mode,
                plain: state.is_plain(),
                ..self.visit
            };
            let fonts = state.values.clone();
            self.w.work(fonts.len());
            for font in fonts.iter() {
                self.glyphs(font, like);
            }
        }
        let needs = self.state.text.needs();
        if has_text {
            self.paint(false, needs);
        } else {
            self.paint_nothing(false, needs);
        }
        self.keep(op);
    }

    /// The glyphs of a font are drawings with a content of their own.
    fn glyphs(&mut self, font: &Object, like: Visit) {
        // A font may have many of them, and there may be many texts.
        let new = |id| self.shown.insert((id, like.mode, like.plain));
        if font.as_reference().map_or(true, new) {
            self.w.glyphs(font, like);
        }
    }

    pub fn glyph_drawing(&mut self, fonts: &[Object]) -> Drawing {
        let doc = self.w.doc;
        let drawn = |font: &&Object| {
            let dict = resolve(doc, font).and_then(|o| o.as_dict().ok());
            dict.is_some_and(|dict| dict.has(b"CharProcs"))
        };
        let ids = fonts.iter().filter(drawn);
        self.drawing(ids.filter_map(|o| o.as_reference().ok()).collect())
    }
}

/// A number as it was read.
fn plain(value: f64) -> String {
    let mut out = Vec::new();
    Value::Number(value).write(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}
