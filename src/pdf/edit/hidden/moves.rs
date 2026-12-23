//! Where text is, and how it is set (#184). Many programs write every letter with a move of its own, so
//! the moves between hidden letters tell how wide each of them was, which is as good as the text. The
//! moves since the last text that stays become a single one, written only when text that stays goes on
//! from there. The same goes for the spacing, the stretching, the leading and the render mode: a value
//! that no text that stays is set with is not written.

use std::ops::Range;

use super::Reason;
use super::run::{Run, Use};
use crate::pdf::edit::redact::lexer::Op;

/// The parts of the text state that are a number, by their place in `TextState::sets`.
pub const SPACING: usize = 0;
pub const WORD: usize = 1;
pub const STRETCH: usize = 2;
pub const RISE: usize = 3;
pub const MODE: usize = 4;
pub const LEADING: usize = 5;
pub const KINDS: usize = 6;

/// An operator that sets such a part.
pub struct Setting {
    /// Where it is in the output; empty for the leading that `TD` sets with its move.
    at: Range<usize>,
    in_hidden: bool,
    pub used: Use,
}

struct Move {
    at: Range<usize>,
    /// `T*`: the leading it moves by, when it was set in this content.
    leading: Option<usize>,
    /// `TD`: the leading it sets.
    sets: Option<(usize, f64)>,
}

/// How a move changes the start of the line.
pub enum How {
    By(f64, f64),
    To([f64; 6]),
    /// By the leading from outside of a form, which is not known.
    Star,
    /// The operands are not what they should be.
    Unknown,
}

/// The moves since the last text that stays.
#[derive(Default)]
pub struct Line {
    moves: Vec<Move>,
    base: Option<[f64; 6]>,
    by: (f64, f64),
    stars: usize,
    /// Whether the place comes back at a `Q` is not the same in all programs.
    odd: bool,
    /// Text was taken out.
    removed: bool,
    /// Text was taken out after the first move.
    between: bool,
    /// The moves have to become one.
    joined: bool,
}

/// The text object that is open.
#[derive(Default)]
pub struct TextObject {
    begin: Option<(Range<usize>, bool)>,
    /// Something of it stays: text or a move.
    kept: bool,
    removed: bool,
    /// Hidden text in it cuts what comes after the object.
    pub cuts: bool,
}

/// A number for the output, as exact as readers keep it.
pub fn exact(value: f64) -> String {
    let digits = match value.abs() {
        0.0 => 0,
        size => (9.0 - size.log10().floor()).clamp(0.0, 30.0) as usize,
    };
    let text = format!("{value:.digits$}");
    let text = match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.'),
        false => &text,
    };
    match text {
        "" | "-" | "-0" => "0".into(),
        _ => text.into(),
    }
}

impl Run<'_, '_> {
    /// `op` sets a part of the text state.
    pub fn set_text(&mut self, op: &Op, kind: usize) {
        let at = self.out.len();
        self.keep(op);
        self.setting(at..self.out.len(), kind, self.hidden());
    }

    pub fn setting(&mut self, at: Range<usize>, kind: usize, in_hidden: bool) -> usize {
        self.settings.push(Setting {
            at,
            in_hidden,
            used: Use::default(),
        });
        let number = self.settings.len() - 1;
        self.state.text.sets[kind] = Some(number);
        number
    }

    /// Text is shown with the state as it is; `leading`: that counts too.
    pub fn note_settings(&self, hidden: bool, leading: bool) {
        let kinds = if leading { KINDS } else { LEADING };
        for number in self.state.text.sets[..kinds].iter().flatten() {
            self.settings[*number].used.note(hidden);
        }
    }

    pub fn settle_settings(&mut self) {
        for (at, number, leading) in std::mem::take(&mut self.leadings) {
            let used = self.settings[number].used.is(false);
            let with = if used {
                format!("{} TL\n", exact(leading))
            } else {
                String::new()
            };
            self.patches.push((at, with.into_bytes()));
        }
        for setting in std::mem::take(&mut self.settings) {
            let hidden = setting.in_hidden || setting.used.is(true);
            if hidden && !setting.used.is(false) {
                self.patches.push((setting.at, Vec::new()));
            }
        }
    }

    /// An operator that starts a new line was written to `at`.
    pub fn moved(&mut self, at: Range<usize>, (how, by_leading): (How, bool), hidden: bool) {
        self.moved_and_set(at, how, by_leading, None, hidden);
    }

    /// The same for one that also sets the leading.
    pub fn moved_and_set(
        &mut self,
        at: Range<usize>,
        how: How,
        by_leading: bool,
        sets: Option<f64>,
        hidden: bool,
    ) {
        self.pending = Some(0.0);
        self.trouble |= matches!(how, How::Unknown);
        let leading = self.state.text.sets[LEADING].filter(|_| by_leading);
        let sets = sets.map(|value| {
            self.state.text.leading = Some(value);
            (self.setting(at.end..at.end, LEADING, hidden), value)
        });
        if !self.in_text {
            // Nobody says what that does.
            self.trouble |= hidden;
            leading.inspect(|number| self.settings[*number].used.note(false));
            return;
        }
        let line = &mut self.line;
        line.joined |= hidden || line.between;
        match how {
            How::To(matrix) => (line.base, line.by, line.stars) = (Some(matrix), (0.0, 0.0), 0),
            How::By(x, y) => match &mut line.base {
                Some([a, b, c, d, e, f]) => {
                    *e += x * *a + y * *c;
                    *f += x * *b + y * *d;
                }
                None => line.by = (line.by.0 + x, line.by.1 + y),
            },
            How::Star => line.stars += 1,
            How::Unknown => {}
        }
        line.moves.push(Move { at, leading, sets });
    }

    /// The move of `T*`.
    pub fn next_line(&self) -> (How, bool) {
        let how = match self.state.text.leading {
            Some(leading) => How::By(0.0, -leading),
            None => How::Star,
        };
        (how, true)
    }

    /// Text was taken out here.
    pub fn note_removed(&mut self) {
        self.object.removed = true;
        self.line.removed = true;
        self.line.between |= !self.line.moves.is_empty();
    }

    /// `q` or `Q` in a text object.
    pub fn state_in_text(&mut self) {
        self.line.odd |= self.in_text && !self.line.moves.is_empty();
    }

    /// Text that stays comes now (`kept`), or the text object is over.
    pub fn finish_line(&mut self, kept: bool) {
        let line = std::mem::take(&mut self.line);
        self.object.kept |= kept;
        if line.moves.is_empty() {
            return;
        }
        let goes = line.joined || (line.removed && !kept);
        for number in line.moves.iter().filter_map(|m| m.leading) {
            self.settings[number].used.note(goes);
        }
        if !goes {
            self.object.kept = true;
            return;
        }
        for old in line.moves {
            match old.sets {
                Some((number, value)) => self.leadings.push((old.at, number, value)),
                None => self.patches.push((old.at, Vec::new())),
            }
        }
        if !kept {
            return;
        }
        let (x, y) = line.by;
        let numbers = line.base.map_or(vec![x, y], |matrix| matrix.to_vec());
        let unknown = line.stars > 0 && self.state.text.leading.is_some();
        if line.odd || unknown || numbers.iter().any(|v| !v.is_finite()) {
            self.done.refusals.insert(Reason::Position);
            return;
        }
        let numbers: Vec<String> = numbers.into_iter().map(exact).collect();
        let name = if line.base.is_some() { "Tm" } else { "Td" };
        self.write(&format!("{} {name}\n", numbers.join(" ")));
        self.write(&"T*\n".repeat(line.stars));
    }

    pub fn begin_text(&mut self, op: &Op) {
        self.finish_line(false);
        let at = self.out.len();
        self.keep(op);
        self.object = TextObject {
            begin: Some((at..self.out.len(), self.hidden())),
            ..TextObject::default()
        };
        self.in_text = true;
        self.pending = Some(0.0);
    }

    pub fn end_text(&mut self, op: &Op) {
        self.finish_line(false);
        let at = self.out.len();
        self.keep(op);
        let object = std::mem::take(&mut self.object);
        if let Some((begin, hidden)) = object.begin
            && !object.kept
            && (object.removed || hidden && self.hidden())
        {
            self.changed = true;
            self.patches.push((begin, Vec::new()));
            self.patches.push((at..self.out.len(), Vec::new()));
        }
        if object.cuts {
            self.cut(Vec::new(), false);
        }
        self.in_text = false;
        self.pending = Some(0.0);
    }

    /// Hidden text cuts what comes after it: at the end of the text object, for some programs also
    /// after a state that was opened in it.
    pub fn cut_by_text(&mut self) {
        if !std::mem::replace(&mut self.object.cuts, true) || !self.in_text {
            self.cut(Vec::new(), false);
        }
    }
}
