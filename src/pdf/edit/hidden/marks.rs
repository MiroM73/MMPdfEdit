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

/// An open `BMC` / `BDC`.
pub struct Mark {
    /// What is in it is not shown.
    hides: bool,
    /// It is in the output, and there.
    pub written: bool,
    at: Range<usize>,
    /// What stands there when its content loses something; `None`: it says nothing of it.
    without: Option<Vec<u8>>,
    mcid: Option<i64>,
    /// Its entries in the properties of the resources.
    named: Vec<ObjectId>,
    pub lost: bool,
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
            lost: false,
        };
        match properties {
            None => mark.without = None,
            Some(Value::Dict(items)) => {
                let value = items.iter().find(|(key, _)| key == b"MCID");
                mark.mcid = value.and_then(|(_, v)| v.number()).map(|v| v as i64);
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
                    let tells = [&b"ActualText"[..], b"Alt", b"E"];
                    if matches!(kind, Some(b"OCG" | b"OCMD")) && !tells.iter().any(|k| dict.has(k))
                    {
                        mark.without = None;
                    }
                }
                if let Some(layers) = self.w.layers.filter(|_| layer) {
                    for value in &look.values {
                        match layers.sight(doc, value) {
                            Sight::Shown => {}
                            Sight::Hidden if look.own => {
                                mark.hides = true;
                                layers.causes(doc, value, &mut self.done.causes);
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
        } else {
            self.changed = true;
            self.by_layer = true;
            for id in std::mem::take(&mut mark.named) {
                self.dropped("Properties", id);
            }
            if let Some(mcid) = mark.mcid {
                self.done.lost.push(mcid);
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
        if !mark.lost {
            self.done.kept.extend(mark.named);
            return;
        }
        match mark.without {
            Some(without) => {
                self.patches.push((mark.at, without));
                for id in mark.named {
                    self.dropped("Properties", id);
                }
            }
            None => self.done.kept.extend(mark.named),
        }
        self.done.lost.extend(mark.mcid);
        // The marks around it lost the same.
        if let Some(outer) = self.marks.iter_mut().rev().find(|mark| mark.written) {
            outer.lost = true;
        }
    }
}
