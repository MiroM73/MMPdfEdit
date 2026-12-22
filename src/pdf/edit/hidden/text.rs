//! Text (#184): what is shown in a hidden layer or in render mode 3 goes. It moved the text after it,
//! so its advance is written as an offset when something visible goes on from there, and only then:
//! alone it would tell how long the removed text was.

use std::rc::Rc;

use lopdf::Object;

use super::Reason;
use super::needs::Needs;
use super::run::{Choice, Run};
use super::walk::{Drawn, Visit, Walked};
use crate::pdf::edit::redact::fonts::Font;
use crate::pdf::edit::redact::lexer::{Op, Value, number};

/// The largest offset that is written: readers keep numbers as 32 bit.
const MAX_OFFSET: f64 = 1e9;

/// The text part of the graphics state. `None`: not known.
#[derive(Clone)]
pub struct TextState {
    font: Option<Rc<Font>>,
    drawn: Drawn,
    /// The font as the resources have it.
    values: Vec<Object>,
    choice: Option<Rc<Choice>>,
    /// The font was set by a graphics state (`gs`).
    by_state: bool,
    size: Option<f64>,
    spacing: Option<f64>,
    word_spacing: Option<f64>,
    /// `Tz` / 100.
    stretch: Option<f64>,
    pub mode: Option<u8>,
}

impl TextState {
    pub fn start(visit: &Visit, in_form: bool) -> Self {
        let usual = |value: f64| visit.plain.then_some(value);
        TextState {
            font: None,
            // A form may go on with a font from outside.
            drawn: if in_form { Drawn::Maybe } else { Drawn::No },
            values: Vec::new(),
            choice: None,
            by_state: false,
            size: None,
            spacing: usual(0.0),
            word_spacing: usual(0.0),
            stretch: usual(1.0),
            mode: visit.mode,
        }
    }

    /// Whether a form drawn here starts without spacing and stretching.
    pub fn is_plain(&self) -> bool {
        [self.spacing, self.word_spacing, self.stretch] == [Some(0.0), Some(0.0), Some(1.0)]
    }

    pub fn has_choice(&self) -> bool {
        self.choice.is_some()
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
            b"BT" => {
                self.in_text = true;
                self.pending = Some(0.0);
            }
            b"ET" => {
                self.in_text = false;
                self.pending = Some(0.0);
            }
            b"Tf" => {
                self.choose_font(op);
                return Ok(true);
            }
            b"Tc" | b"Tw" | b"Tz" | b"Tr" => {
                let value = op.numbers().map(|[value]| value);
                self.trouble |= value.is_none();
                let text = &mut self.state.text;
                match op.name[1] {
                    b'c' => text.spacing = value,
                    b'w' => text.word_spacing = value,
                    b'z' => text.stretch = value.map(|v| v / 100.0),
                    _ => {
                        let mode = value.filter(|v| (0.0..=7.0).contains(v) && v.fract() == 0.0);
                        text.mode = mode.map(|v| v as u8);
                        self.trouble |= mode.is_none();
                    }
                }
            }
            b"TL" | b"Ts" => {}
            // The new place depends on the start of the line, not on the text before.
            b"Td" | b"TD" => self.moved(op.numbers::<2>().is_some()),
            b"Tm" => self.moved(op.numbers::<6>().is_some()),
            b"T*" => self.pending = Some(0.0),
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                self.show(op);
                return Ok(true);
            }
            _ => return Ok(false),
        }
        self.keep(op);
        Ok(true)
    }

    fn moved(&mut self, certain: bool) {
        self.trouble |= !certain;
        self.pending = if certain { Some(0.0) } else { None };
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
        let choice = self.choose(op, "Font", look.values.clone());
        let choice = self.chosen(choice);
        let state = &mut self.state.text;
        state.font = font.map(|(font, _)| font);
        state.drawn = drawn;
        state.values = look.values;
        state.choice = Some(choice);
        state.by_state = false;
        state.size = Some(*size);
    }

    fn show(&mut self, op: &Op) {
        // What stays of an operator that does more than showing.
        let mut rest = String::new();
        let items: &[Value] = match (&op.name[..], &op.operands[..]) {
            (b"Tj", items @ [Value::Text(_)]) => items,
            (b"TJ", [Value::List(items)]) => items,
            (b"'", items @ [Value::Text(_)]) => {
                rest.push_str("T*\n");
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
                rest = format!("{} Tw\n{} Tc\nT*\n", plain(*word), plain(*spacing));
                self.state.text.word_spacing = Some(*word);
                self.state.text.spacing = Some(*spacing);
                std::slice::from_ref(text)
            }
            _ => return self.odd_show(op),
        };
        let fine = |item: &Value| matches!(item, Value::Text(_) | Value::Number(_));
        if !items.iter().all(fine) {
            return self.odd_show(op);
        }
        if !rest.is_empty() {
            self.pending = Some(0.0);
        }
        let has_text = items
            .iter()
            .any(|item| matches!(item, Value::Text(text) if !text.is_empty()));
        let state = &self.state.text;
        let invisible = match (state.drawn, state.mode) {
            (Drawn::Yes, _) => false,
            (Drawn::No, Some(3)) => true,
            (_, Some(mode)) if mode != 3 => false,
            _ => {
                if self.w.text && has_text && !self.hidden() {
                    self.done.refusals.insert(Reason::Unusual);
                }
                false
            }
        };
        if self.hidden() {
            // Text that cuts what comes after it: without it more would be seen.
            if has_text && state.mode.is_none_or(|mode| mode >= 4) {
                self.done.refusals.insert(Reason::ClipText);
            }
        } else if !(invisible && self.w.text) {
            self.show_visible(op, has_text);
            return;
        }

        let advance = self.state.text.advance(items);
        // Outside of a text object nobody says where the text is.
        let advance = advance.filter(|_| self.in_text);
        self.pending = self.pending.zip(advance).map(|(a, b)| a + b);
        let hidden = self.state.text.needs();
        self.paint(true, hidden);
        self.done.runs += usize::from(has_text && invisible && self.w.text);
        if has_text {
            self.lose();
        } else {
            self.changed = true;
        }
        self.write(&rest);
    }

    /// Text with operands that do not belong there.
    fn odd_show(&mut self, op: &Op) {
        self.trouble = true;
        self.pending = None;
        let hidden = self.hidden();
        let needs = Needs::ALL;
        self.paint(hidden, needs);
        if hidden {
            self.lose();
        } else {
            if self.w.text && self.state.text.mode != Some(0) {
                self.done.refusals.insert(Reason::Unusual);
            }
            self.keep(op);
        }
    }

    fn show_visible(&mut self, op: &Op, has_text: bool) {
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
            for font in state.values.clone() {
                self.glyphs(&font, like);
            }
        }
        let needs = self.state.text.needs();
        self.paint(false, needs);
        self.keep(op);
    }

    /// The glyphs of a font are drawings with a content of their own.
    fn glyphs(&mut self, font: &Object, like: Visit) {
        self.w.glyphs(font, like);
    }
}

/// A number as it was read.
fn plain(value: f64) -> String {
    let mut out = Vec::new();
    Value::Number(value).write(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}
