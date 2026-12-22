//! What a form paints with that was chosen outside of it (#184). A font or a pattern chosen for
//! hidden content leaves the file unless something visible is painted with it; without this a form
//! drawn after a hidden layer would keep the font of the layer.

use lopdf::{Object, ObjectId};

use super::walk::{Visit, Walker};
use crate::pdf::edit::redact::drawn::look_up;
use crate::pdf::edit::redact::images::is_stencil;
use crate::pdf::edit::redact::inline::{inline_dictionary, inline_length};
use crate::pdf::edit::redact::lexer::{Lexer, Value};
use crate::pdf::edit_parse::{get, resolve};

const MAX_DEPTH: usize = 24;
const MAX_STATES: usize = 4096;

/// The choices from outside that count in a form.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    pub font: bool,
    pub fill: bool,
    pub stroke: bool,
}

impl Needs {
    pub const ALL: Needs = Needs {
        font: true,
        fill: true,
        stroke: true,
    };
}

impl Walker<'_> {
    /// What the form of `visit` needs; what cannot be told counts as needed.
    pub fn needs(&mut self, visit: Visit, depth: usize) -> Needs {
        let doc = self.doc;
        let Ok(stream) = doc.get_object(visit.stream).and_then(Object::as_stream) else {
            return Needs::default();
        };
        let own = get(doc, &stream.dict, b"Resources").is_some_and(|o| o.as_dict().is_ok());
        let holder = if own { visit.stream } else { visit.holder };
        let key: (ObjectId, ObjectId) = (visit.stream, holder);
        if let Some(&known) = self.needs.get(&key) {
            return known;
        }
        // One that draws itself meets this.
        self.needs.insert(key, Needs::ALL);
        if depth >= MAX_DEPTH {
            return Needs::ALL;
        }
        let content = self.decoded(stream).ok();
        let visit = Visit { holder, ..visit };
        let found = content.and_then(|content| self.look_for_needs(&content, visit, depth));
        let found = found.unwrap_or(Needs::ALL);
        self.needs.insert(key, found);
        found
    }

    fn look_for_needs(&mut self, content: &[u8], visit: Visit, depth: usize) -> Option<Needs> {
        let doc = self.doc;
        let mut needs = Needs::default();
        // What was chosen in the form itself.
        let mut set = Needs::default();
        let mut states = Vec::new();
        let mut lexer = Lexer::new(content);
        while let Some(op) = lexer.next_op().ok()? {
            self.step().ok()?;
            let (mut fill, mut stroke, mut font) = (false, false, false);
            match &op.name[..] {
                b"q" if states.len() < MAX_STATES => states.push(set),
                b"q" => return None,
                b"Q" => set = states.pop().unwrap_or(set),
                b"g" | b"rg" | b"k" | b"cs" | b"sc" | b"scn" => set.fill = true,
                b"G" | b"RG" | b"K" | b"CS" | b"SC" | b"SCN" => set.stroke = true,
                b"Tf" => set.font = true,
                b"f" | b"F" | b"f*" => fill = true,
                b"S" | b"s" => stroke = true,
                b"B" | b"B*" | b"b" | b"b*" => (fill, stroke) = (true, true),
                b"Tj" | b"TJ" | b"'" | b"\"" => (fill, stroke, font) = (true, true, true),
                b"BI" => {
                    let items = lexer.inline_dict().ok()?;
                    let named =
                        |name: &[u8]| look_up(doc, visit.holder, "ColorSpace", name).cloned();
                    let dict = inline_dictionary(&items, named)?;
                    let length = inline_length(doc, &dict, lexer.rest())?;
                    lexer.inline_data(length).ok()?;
                    fill = is_stencil(doc, &dict);
                }
                b"Do" => {
                    let names = op.operands.iter().filter_map(Value::name);
                    for name in names {
                        for value in self.look_up(&visit, "XObject", name).values {
                            let stream = resolve(doc, &value).and_then(|o| o.as_stream().ok());
                            let kind = stream.and_then(|s| get(doc, &s.dict, b"Subtype"));
                            if kind.and_then(|o| o.as_name().ok()) == Some(b"Image") {
                                fill |= stream.is_some_and(|s| is_stencil(doc, &s.dict));
                            } else if let Ok(stream) = value.as_reference() {
                                let inner = self.needs(Visit { stream, ..visit }, depth + 1);
                                fill |= inner.fill;
                                stroke |= inner.stroke;
                                font |= inner.font;
                            }
                        }
                    }
                }
                _ => {}
            }
            needs.fill |= fill && !set.fill;
            needs.stroke |= stroke && !set.stroke;
            needs.font |= font && !set.font;
            if needs == Needs::ALL {
                break;
            }
        }
        Some(needs)
    }
}
