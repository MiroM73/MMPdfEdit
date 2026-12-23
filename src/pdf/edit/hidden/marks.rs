//! Marked content (#184): `/OC /Name BDC … EMC` is the content of a layer; other marks may say again
//! what their content shows (`/ActualText`, `/Alt`, `/E`).

use std::ops::Range;

use lopdf::{Object, ObjectId};

use super::Reason;
use super::layers::Sight;
use super::run::Run;
use super::walk::Walked;
use crate::pdf::edit::redact::lexer::{Op, Value, write_name};
use crate::pdf::edit_parse::{get, resolve};

/// What the content of a mark lost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Loss {
    #[default]
    Nothing,
    /// A form, a pattern or a glyph that is drawn in it lost something.
    Inside,
    /// Something of the content itself went.
    Here,
}

/// An open `BMC` / `BDC`.
pub struct Mark {
    /// What is in it is not shown.
    hides: bool,
    /// It is in the output, and there.
    written: bool,
    at: Range<usize>,
    /// What stands there when its content loses something; `None`: it says nothing of it.
    without: Option<Vec<u8>>,
    mcid: Option<i64>,
    /// Its entries in the properties of the resources.
    named: Vec<ObjectId>,
    pub lost: Loss,
    /// Its properties have a text.
    tells: bool,
    /// The mark in the output around it.
    outer: Option<usize>,
}

impl Mark {
    /// Whether it matters that something in it was lost.
    fn is_told(&self) -> bool {
        self.written && (self.tells || self.mcid.is_some())
    }
}

/// Whether an entry of the properties may say something.
fn tells(value: &Object) -> bool {
    match value {
        Object::Array(list) => list.iter().any(tells),
        Object::Name(_) | Object::Integer(_) | Object::Real(_) => false,
        Object::Boolean(_) | Object::Null => false,
        _ => true,
    }
}

impl Run<'_, '_> {
    /// `true`: `op` was an operator for marked content.
    pub fn mark_operator(&mut self, op: &Op) -> Walked<bool> {
        match &op.name[..] {
            b"BMC" | b"BDC" => self.begin(op)?,
            b"EMC" => {
                self.odd_marks |= !op.operands.is_empty();
                match self.marks.pop() {
                    Some(mark) => {
                        let written = mark.written;
                        if mark.hides {
                            self.depth -= 1;
                            self.steps += 1;
                        }
                        self.close(mark);
                        if written {
                            self.keep(op);
                        }
                    }
                    // Of more ends than starts every program makes something else.
                    None => {
                        self.odd_marks = true;
                        self.keep(op);
                    }
                }
            }
            // Points that only a program reads; their properties may hold a text.
            b"MP" | b"DP" => {
                if self.hidden() {
                    self.lose();
                } else {
                    if let [_, Value::Name(name)] = &op.operands[..] {
                        let look = self.w.look_up(&self.visit, "Properties", name);
                        let ids = look.values.iter().filter_map(|o| o.as_reference().ok());
                        self.done.kept.extend(ids);
                    }
                    self.keep(op);
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn begin(&mut self, op: &Op) -> Walked {
        let (tag, properties) = match (&op.name[..], &op.operands[..]) {
            (b"BMC", [Value::Name(tag)]) => (tag, None),
            (b"BDC", [Value::Name(tag), of @ (Value::Name(_) | Value::Dict(_))]) => (tag, Some(of)),
            _ => return Err(Reason::Unusual),
        };
        let doc = self.w.doc;
        let layer = tag == b"OC" && self.w.layers.is_some();
        let mut mark = Mark {
            hides: false,
            written: false,
            at: 0..0,
            without: Some(Vec::new()),
            mcid: None,
            named: Vec::new(),
            lost: Loss::Nothing,
            tells: false,
            outer: self.around,
        };
        match properties {
            None => mark.without = None,
            Some(Value::Dict(items)) => {
                let value = items.iter().find(|(key, _)| key == b"MCID");
                mark.mcid = value.and_then(|(_, v)| v.number()).map(|v| v as i64);
                mark.tells = items.iter().any(|(_, v)| v.has_text());
                // A layer has to be named.
                self.odd_marks |= layer;
            }
            Some(Value::Name(name)) => {
                let look = self.w.look_up(&self.visit, "Properties", name);
                // For some programs a mark whose properties are not there does not begin.
                self.odd_marks |= !look.own;
                for value in &look.values {
                    mark.named.extend(value.as_reference().ok());
                    let Some(Object::Dictionary(dict)) = resolve(doc, value) else {
                        self.odd_marks = true;
                        continue;
                    };
                    mark.mcid = get(doc, dict, b"MCID").and_then(|o| o.as_i64().ok());
                    let kind = get(doc, dict, b"Type").and_then(|o| o.as_name().ok());
                    let texts = [&b"ActualText"[..], b"Alt", b"E"];
                    if matches!(kind, Some(b"OCG" | b"OCMD")) && !texts.iter().any(|k| dict.has(k))
                    {
                        mark.without = None;
                    } else {
                        mark.tells |= dict.iter().any(|(_, value)| tells(value));
                    }
                }
                if let Some(layers) = self.w.layers.filter(|_| layer) {
                    for value in &look.values {
                        match layers.sight(doc, value) {
                            Sight::Shown => {}
                            Sight::Hidden if look.own => {
                                mark.hides = true;
                                self.w.blame(value);
                            }
                            // In a hidden span it is hidden whatever it says.
                            _ if self.hidden() => {}
                            _ => {
                                self.done.refusals.insert(Reason::Layer);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        mark.written = !self.hidden() && !mark.hides;
        if mark.written {
            if let Some(text) = &mut mark.without {
                // Without its name in the resources it would be no layer.
                write_name(if tag == b"OC" { b"Span" } else { tag }, text);
                match mark.mcid {
                    Some(mcid) => {
                        text.extend_from_slice(format!(" <</MCID {mcid}>> BDC\n").as_bytes());
                    }
                    None => text.extend_from_slice(b" BMC\n"),
                }
            }
            let at = self.out.len();
            self.keep(op);
            mark.at = at..self.out.len();
            self.around = Some(self.marks.len());
            self.telling += usize::from(mark.is_told());
        } else {
            self.changed = true;
            self.by_layer = true;
            for id in std::mem::take(&mut mark.named) {
                self.dropped("Properties", id);
            }
            if let Some(mcid) = mark.mcid {
                self.done.lost.push(mcid);
            }
            if mark.mcid.is_some() || mark.tells {
                self.lose();
            }
        }
        self.depth += usize::from(mark.hides);
        self.marks.push(mark);
        Ok(())
    }

    pub fn close(&mut self, mark: Mark) {
        if !mark.written {
            return;
        }
        self.telling -= usize::from(mark.is_told());
        self.around = mark.outer;
        if mark.lost == Loss::Nothing {
            self.done.kept.extend(mark.named);
            return;
        }
        // Without a text it does not say what is in what is drawn there.
        let says = mark.lost == Loss::Here || mark.tells;
        match mark.without.filter(|_| says) {
            Some(without) => {
                self.changed = true;
                self.patches.push((mark.at, without));
                for id in mark.named {
                    self.dropped("Properties", id);
                }
            }
            None => self.done.kept.extend(mark.named),
        }
        self.done.lost.extend(mark.mcid);
        // The marks around it lost the same.
        if let Some(outer) = self.around {
            let lost = &mut self.marks[outer].lost;
            *lost = (*lost).max(mark.lost);
        }
    }
}
