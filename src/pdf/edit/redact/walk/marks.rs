//! Marked content: `BDC` may say again what its content shows (`/ActualText`, `/Alt`, `/E`).

use std::ops::Range;

use crate::pdf::edit::redact::RasterReason;
use crate::pdf::edit::redact::lexer::{Op, Value, write_name};
use crate::pdf::edit_parse::{get, resolve};

use super::{Entry, Run, Walked};

/// An open `BMC` / `BDC`.
pub(super) struct Mark {
    /// Where it is in the output, and what stands there when its content loses something.
    pub at: Range<usize>,
    pub without: Option<Vec<u8>>,
    pub mcid: Option<i64>,
    /// Its entry in the properties of the resources.
    pub named: Option<Entry>,
    pub lost: bool,
}

impl Run<'_, '_> {
    /// `BDC`: what it says of its content is dropped when that loses something.
    pub(super) fn marked(&mut self, op: &Op) -> Walked {
        let [Value::Name(tag), properties] = &op.operands[..] else {
            return Err(RasterReason::Unusual);
        };
        let mut without = Some(Vec::new());
        let (mut mcid, mut named) = (None, None);
        match properties {
            Value::Dict(items) => {
                let value = items.iter().find(|(key, _)| key == b"MCID");
                mcid = value.and_then(|(_, v)| v.number()).map(|v| v as i64);
            }
            Value::Name(name) => {
                named = self.look_up("Properties", name);
                let doc = self.w.doc;
                let dict = named
                    .as_ref()
                    .and_then(|entry| resolve(doc, &entry.value)?.as_dict().ok());
                if let Some(dict) = dict {
                    mcid = get(doc, dict, b"MCID").and_then(|o| o.as_i64().ok());
                    let kind = get(doc, dict, b"Type").and_then(|o| o.as_name().ok());
                    let tells = [&b"ActualText"[..], b"Alt", b"E"]
                        .iter()
                        .any(|k| dict.has(k));
                    // A layer: it decides whether the content is shown.
                    if matches!(kind, Some(b"OCG" | b"OCMD")) && !tells {
                        without = None;
                    }
                }
            }
            _ => return Err(RasterReason::Unusual),
        }
        if let Some(text) = &mut without {
            write_name(tag, text);
            match mcid {
                Some(mcid) => text.extend_from_slice(format!(" <</MCID {mcid}>> BDC\n").as_bytes()),
                None => text.extend_from_slice(b" BMC\n"),
            }
        }
        let at = self.out.len();
        self.keep(op);
        self.marks.push(Mark {
            at: at..self.out.len(),
            without,
            mcid,
            named,
            lost: false,
        });
        Ok(())
    }

    pub(super) fn close(&mut self, mut mark: Mark) {
        mark.lost |= self.w.gone;
        if let Some(entry) = &mark.named
            && !(mark.lost && mark.without.is_some())
        {
            self.note(entry);
        }
        if !mark.lost {
            return;
        }
        if let Some(without) = mark.without {
            self.patches.push((mark.at, without));
            let named = mark.named.and_then(|entry| entry.value.as_reference().ok());
            self.w.replaced.extend(named);
        }
        if let Some(mcid) = mark.mcid {
            self.w.lost.insert((self.form, mcid));
        }
        // The marks around it lost the same.
        if let Some(outer) = self.marks.last_mut() {
            outer.lost = true;
        }
    }
}
