//! The text operators of a content stream (#108). A glyph whose cell meets an area is taken out
//! of its string; its advance becomes an offset of `TJ`, so the rest stays where it was. An offset
//! that nothing follows is not written: it would only tell how long the removed text was.

use std::rc::Rc;

use super::RasterReason;
use super::fonts::{Font, Glyph};
use super::geom::{Matrix, Rect, meets_any};
use super::lexer::{Op, Value, number, write_hex};
use super::walk::{Choice, Run, Walked};

/// The largest offset that is written: readers keep numbers as 32 bit.
const MAX_OFFSET: f64 = 1e9;

/// The text part of the graphics state.
#[derive(Clone)]
pub struct TextState {
    font: Option<Rc<Font>>,
    /// The font was chosen by `Tf` in this stream.
    pub font_sure: bool,
    size: f64,
    spacing: f64,
    word_spacing: f64,
    /// `Tz` / 100.
    stretch: f64,
    leading: f64,
    rise: f64,
    mode: u8,
    /// The `Tf` that set the font, as long as nothing is known to use it.
    choice: Option<Rc<Choice>>,
    /// Set outside of this form: some programs start a form without them.
    outer_frame: Frame,
}

/// The parts of the text state that PDFium does not hand to a form.
#[derive(Clone, Copy, Default)]
struct Frame {
    stretch: bool,
    rise: bool,
    leading: bool,
}

impl Default for TextState {
    fn default() -> Self {
        TextState {
            font: None,
            font_sure: false,
            size: 0.0,
            spacing: 0.0,
            word_spacing: 0.0,
            stretch: 1.0,
            leading: 0.0,
            rise: 0.0,
            mode: 0,
            choice: None,
            outer_frame: Frame::default(),
        }
    }
}

impl TextState {
    /// What a form starts with.
    pub fn enter_form(&mut self) {
        // A font from outside of the form is not what every reader takes.
        self.font_sure = false;
        self.outer_frame = Frame {
            stretch: self.outer_frame.stretch || self.stretch != 1.0,
            rise: self.outer_frame.rise || self.rise != 0.0,
            leading: self.outer_frame.leading || self.leading != 0.0,
        };
    }

    /// Something that stays is written with the font.
    pub fn uses_font(&self) {
        if let Some(choice) = &self.choice {
            choice.used.set(true);
        }
    }

    pub fn set_font(&mut self, font: Rc<Font>, size: f64) {
        self.font = Some(font);
        self.choice = None;
        self.size = size;
        self.font_sure = true;
    }

    /// How far a glyph moves the text.
    fn advance(&self, glyph: &Glyph) -> f64 {
        let word = if glyph.space { self.word_spacing } else { 0.0 };
        (glyph.width * self.size + self.spacing + word) * self.stretch
    }

    /// A number of `TJ` as a movement.
    fn offset(&self, number: f64) -> f64 {
        -number / 1000.0 * self.size * self.stretch
    }
}

/// How well the place of the next glyph is known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sure {
    Yes,
    /// Text of unknown advances went before: at most this far from the place, on the line.
    Within(f64),
    No,
}

/// Where a text object is writing.
#[derive(Clone)]
pub struct TextPlace {
    /// Between `BT` and `ET`.
    pub open: bool,
    matrix: Matrix,
    line: Matrix,
    pub sure: Sure,
    /// The advance of removed glyphs that is still to be written.
    pending: f64,
}

impl Default for TextPlace {
    fn default() -> Self {
        TextPlace {
            open: false,
            matrix: Matrix::IDENTITY,
            line: Matrix::IDENTITY,
            sure: Sure::Yes,
            pending: 0.0,
        }
    }
}

impl TextPlace {
    pub fn same_place(&self, other: &TextPlace) -> bool {
        (self.matrix, self.line, self.sure) == (other.matrix, other.line, other.sure)
    }

    /// To a new place that does not depend on the text before.
    fn set(&mut self, line: Matrix) {
        // The start of the line may be what is not known.
        self.matrix = line;
        self.line = line;
        if self.sure != Sure::No {
            self.sure = Sure::Yes;
        }
        self.pending = 0.0;
    }

    fn next_line(&mut self, x: f64, y: f64) {
        self.set(Matrix::translate(x, y).then(self.line));
    }
}

enum Piece {
    Offset(f64),
    Codes(Vec<u8>),
}

impl Run<'_, '_> {
    /// Writes the advance of the glyphs removed so far, before something that changes its scale.
    pub fn flush(&mut self) {
        let pending = std::mem::take(&mut self.text.pending);
        let t = &self.state.text;
        let unit = t.size * t.stretch / 1000.0;
        if pending != 0.0 && unit != 0.0 {
            t.uses_font();
            let offset = self.offset(-pending / unit);
            self.write(&format!("[{offset}] TJ\n"));
        }
    }

    /// A number for `TJ`.
    fn offset(&mut self, value: f64) -> String {
        if value.is_nan() || value.abs() > MAX_OFFSET {
            self.raster(RasterReason::Unusual);
        }
        number(value)
    }

    /// `true`: `op` was an operator for text.
    pub fn text_operator(&mut self, op: &Op) -> Walked<bool> {
        let unusual = RasterReason::Unusual;
        match &op.name[..] {
            b"BT" => {
                self.text = TextPlace {
                    open: true,
                    ..TextPlace::default()
                };
            }
            b"ET" => {
                self.text.pending = 0.0;
                if !std::mem::take(&mut self.text.open) {
                    return Ok(true);
                }
            }
            b"Tf" => {
                let [Value::Name(name), Value::Number(size)] = &op.operands[..] else {
                    return Err(unusual);
                };
                // What is pending is a distance: it is written with the next text, and the font of
                // the removed one is not needed for it.
                if *size == 0.0 {
                    self.flush();
                }
                let (font, choice) = match self.look_up("Font", name) {
                    Some(entry) => {
                        let font = self.font(&entry.value);
                        (font, Some(self.choose(op, entry)))
                    }
                    None => (Rc::new(Font::unknown()), None),
                };
                self.state.text.set_font(font, *size);
                self.state.text.choice = choice;
                if self.state.text.choice.is_some() {
                    return Ok(true);
                }
            }
            b"Tc" | b"Tw" | b"Tz" | b"TL" | b"Ts" | b"Tr" => {
                let [value] = op.numbers().ok_or(unusual)?;
                if op.name == b"Tz" {
                    self.flush();
                }
                let t = &mut self.state.text;
                match op.name[1] {
                    b'c' => t.spacing = value,
                    b'w' => t.word_spacing = value,
                    b'z' => {
                        t.stretch = value / 100.0;
                        t.outer_frame.stretch = false;
                    }
                    b'L' => {
                        t.leading = value;
                        t.outer_frame.leading = false;
                    }
                    b's' => {
                        t.rise = value;
                        t.outer_frame.rise = false;
                    }
                    _ if (0.0..=7.0).contains(&value) && value.fract() == 0.0 => {
                        t.mode = value as u8;
                    }
                    _ => return Err(unusual),
                }
            }
            b"Td" | b"TD" => {
                let [x, y] = op.numbers().ok_or(unusual)?;
                if op.name == b"TD" {
                    self.state.text.leading = -y;
                    self.state.text.outer_frame.leading = false;
                }
                self.text.next_line(x, y);
            }
            b"Tm" => {
                let m = Matrix(op.numbers().ok_or(unusual)?);
                self.text.sure = Sure::Yes;
                self.text.set(m);
            }
            b"T*" => self.next_line(),
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                self.show(op)?;
                return Ok(true);
            }
            _ => return Ok(false),
        }
        self.keep(op);
        Ok(true)
    }

    fn next_line(&mut self) {
        self.text.next_line(0.0, -self.state.text.leading);
        if self.state.text.outer_frame.leading {
            self.text.sure = Sure::No;
        }
    }

    fn show(&mut self, op: &Op) -> Walked {
        let unusual = RasterReason::Unusual;
        // What a rewritten operator has before its text.
        let mut prefix = Vec::new();
        let items: &[Value] = match (&op.name[..], &op.operands[..]) {
            (b"Tj", items @ [Value::Text(_)]) => items,
            (b"TJ", [Value::List(items)]) => items,
            (b"'", items @ [Value::Text(_)]) => {
                prefix.extend_from_slice(b"T*\n");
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
                for (value, name) in [(word, " Tw\n"), (spacing, " Tc\n")] {
                    Value::Number(*value).write(&mut prefix);
                    prefix.extend_from_slice(name.as_bytes());
                }
                prefix.extend_from_slice(b"T*\n");
                self.state.text.word_spacing = *word;
                self.state.text.spacing = *spacing;
                std::slice::from_ref(text)
            }
            _ => return Err(unusual),
        };
        if items
            .iter()
            .any(|item| !matches!(item, Value::Text(_) | Value::Number(_)))
        {
            return Err(unusual);
        }
        if !prefix.is_empty() {
            self.next_line();
        }
        if !self.text.open {
            // Readers show it somewhere; where, the specification does not say.
            self.raster(unusual);
            self.keep_text(op);
            return Ok(());
        }

        let t = self.state.text.clone();
        let frame = t.outer_frame;
        let font = t.font.clone();
        let font = font.filter(|_| t.font_sure && !frame.stretch && !frame.rise);
        let mut strings = Vec::new();
        for item in items {
            if let Value::Text(text) = item {
                match font.as_ref().and_then(|f| f.glyphs(text)) {
                    Some(glyphs) if self.text.sure == Sure::Yes => strings.push(glyphs),
                    _ => {
                        self.flush();
                        self.show_somewhere(items);
                        self.keep_text(op);
                        return Ok(());
                    }
                }
            }
        }
        // Without a string there is only a movement, which needs no font.
        let font = font.unwrap_or_else(|| Rc::new(Font::unknown()));

        let start = self.text.matrix;
        let scale = Matrix([t.size * t.stretch, 0.0, 0.0, t.size, 0.0, t.rise]);
        let (areas, ctm) = (self.w.areas, self.state.ctm);
        let mut pieces = Vec::new();
        let mut moved = 0.0;
        let mut carry = self.text.pending;
        let mut removed = 0usize;
        let mut strings = strings.into_iter();
        for item in items {
            let text = match item {
                Value::Number(v) => {
                    moved += t.offset(*v);
                    carry += t.offset(*v);
                    continue;
                }
                Value::Text(text) => text,
                _ => continue,
            };
            let mut at = 0;
            for glyph in strings.next().unwrap_or_default() {
                let codes = &text[at..at + glyph.bytes];
                at += glyph.bytes;
                let place = Matrix::translate(moved, 0.0).then(start).then(ctm);
                let quad = scale.then(place).quad(font.cell(glyph.width));
                let advance = t.advance(&glyph);
                moved += advance;
                if meets_any(&quad, areas) {
                    removed += 1;
                    carry += advance;
                    continue;
                }
                #[cfg(test)]
                self.w
                    .placed
                    .push((codes.to_vec(), place.apply((0.0, t.rise))));
                if carry != 0.0 {
                    pieces.push(Piece::Offset(std::mem::take(&mut carry)));
                }
                match pieces.last_mut() {
                    Some(Piece::Codes(list)) => list.extend_from_slice(codes),
                    _ => pieces.push(Piece::Codes(codes.to_vec())),
                }
            }
        }
        self.text.matrix = Matrix::translate(moved, 0.0).then(start);

        let unit = t.size * t.stretch / 1000.0;
        // Text that cuts what comes after it, drawn glyphs, and text without a size to count in.
        let reason = if font.is_drawn() {
            Some(RasterReason::DrawnFont)
        } else if t.mode >= 4 {
            Some(RasterReason::ClipText)
        } else {
            (unit == 0.0).then_some(unusual)
        };
        if removed == 0 {
            self.flush();
            self.keep_text(op);
            return Ok(());
        }
        self.w.removed.characters += removed;
        if let Some(reason) = reason {
            self.flush();
            self.raster(reason);
            self.keep_text(op);
            return Ok(());
        }
        self.lose();
        self.out.extend_from_slice(&prefix);
        if !pieces.is_empty() {
            self.uses_text_state();
            self.out.push(b'[');
            for piece in &pieces {
                match piece {
                    Piece::Offset(v) => {
                        let offset = self.offset(-v / unit);
                        self.write(&offset);
                    }
                    Piece::Codes(codes) => write_hex(codes, &mut self.out),
                }
            }
            self.write("] TJ\n");
        }
        self.text.pending = carry;
        Ok(())
    }

    /// The operator and what it paints with stay.
    fn keep_text(&mut self, op: &Op) {
        self.uses_text_state();
        self.keep(op);
    }

    fn uses_text_state(&mut self) {
        self.state.text.uses_font();
        self.state.uses_fill();
        self.state.uses_stroke();
    }

    /// Text whose advances are not known: it is on its line, at most so far from the place where
    /// it starts. If that meets an area, the page has to become a picture.
    fn show_somewhere(&mut self, items: &[Value]) {
        let t = &self.state.text;
        let em = t.size.abs();
        // Where a form starts without them the text is not stretched and not raised.
        let stretch = if t.outer_frame.stretch {
            t.stretch.abs().max(1.0)
        } else {
            t.stretch.abs()
        };
        let font = t.font.as_ref().filter(|_| t.font_sure);
        let widest = font.map_or(1.0, |f| f.widest);
        let step = widest * em + t.spacing.abs() + t.word_spacing.abs();
        let length: f64 = items
            .iter()
            .map(|item| match item {
                Value::Text(text) => text.len() as f64 * step,
                Value::Number(v) => t.offset(*v).abs() / t.stretch.abs().max(1e-9),
                _ => 0.0,
            })
            .sum::<f64>()
            * stretch;
        let length = match self.text.sure {
            Sure::Yes => Some(length),
            Sure::Within(before) => Some(before + length),
            Sure::No => None,
        };
        let limits = length.filter(|_| font.is_some_and(|f| !f.wild));
        self.text.sure = match length {
            Some(length) => Sure::Within(length),
            None => Sure::No,
        };
        let hit = limits.is_none_or(|length| {
            let wide = length + widest * em;
            let mut high = 1.5 * em + t.rise.abs();
            if font.is_some_and(|f| f.vertical) {
                high += wide;
            }
            let region = Rect::new(-wide, -high, wide, high);
            let quad = self.text.matrix.then(self.state.ctm).quad(region);
            meets_any(&quad, self.w.areas)
        });
        if hit {
            self.raster(RasterReason::Font);
        }
    }
}
