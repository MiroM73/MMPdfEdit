//! Forms drawn on a page: walked like the page, and written as a copy when they lose something.

use std::rc::Rc;

use lopdf::{Dictionary, Document, ObjectId, Stream};

use crate::pdf::edit::redact::RasterReason;
use crate::pdf::edit::redact::geom::{Matrix, Rect, inside_one, meets_any};
use crate::pdf::edit_parse::{get, numbers};

use super::{MAX_OPEN_FORMS, Run, Walked, merge, written};

impl<'a> Run<'_, 'a> {
    /// A form; `true`: it stays as it is.
    pub(super) fn form(&mut self, stream: &'a Stream, id: ObjectId) -> Walked<bool> {
        let doc = self.w.doc;
        let (matrix, bounds) = form_frame(doc, &stream.dict).ok_or(RasterReason::Unusual)?;
        let ctm = matrix.then(self.state.ctm);
        let quad = bounds.map(|b| ctm.quad(b));
        // Wholly inside: whatever it draws, it draws there.
        if !self.w.verify && quad.is_some_and(|q| inside_one(&q, self.w.areas)) {
            self.w.removed.drawings += 1;
            self.forget(Some(id));
            self.lose();
            return Ok(false);
        }
        let left = self.w.forms_left.checked_sub(1);
        self.w.forms_left = left.ok_or(RasterReason::Limit)?;
        let near = quad.is_none_or(|q| meets_any(&q, self.w.areas));
        if self.w.open_forms.contains(&id) || self.w.open_forms.len() >= MAX_OPEN_FORMS {
            if near {
                self.raster(RasterReason::FormLoop);
            }
            self.keep_all |= !stream.dict.has(b"Resources");
            return Ok(true);
        }
        let own = get(doc, &stream.dict, b"Resources").and_then(|o| o.as_dict().ok());
        let resources = match own {
            Some(own) => Rc::new(own.clone()),
            None => Rc::clone(&self.resources),
        };
        let mut state = self.state.clone();
        state.ctm = ctm;
        if let Some(bounds) = quad.as_ref().and_then(|q| Rect::of(q)) {
            state.clip = Some(state.clip.map_or(bounds, |clip| clip.cut(bounds)));
        }
        // A font from outside of the form is not what every reader takes.
        state.text.font_sure = false;

        let content = match self.w.decoded(stream) {
            Ok(content) => content,
            Err(reason) => return self.unread(reason, near, own.is_some()),
        };
        self.w.open_forms.push(id);
        let mut run = Run::new(self.w, &content, resources, state, Some(id));
        let result = run.walk();
        let (out, used, all, changed) = (run.out, run.used, run.keep_all, run.changed);
        let resources = run.resources;
        self.w.open_forms.pop();
        match result {
            Err(reason) => self.unread(reason, near, own.is_some()),
            Ok(()) if !changed => {
                if own.is_none() {
                    self.keep_all |= all;
                    for (kind, entries) in &used {
                        merge(&mut self.used, kind, entries);
                    }
                }
                Ok(true)
            }
            Ok(()) => {
                let keep = all.then_some(&self.w.replaced);
                let mut dict = Dictionary::new();
                for key in [
                    &b"Type"[..],
                    b"Subtype",
                    b"FormType",
                    b"BBox",
                    b"Matrix",
                    b"Group",
                    b"OC",
                    b"StructParent",
                    b"StructParents",
                ] {
                    if let Ok(value) = stream.dict.get(key) {
                        dict.set(key, value.clone());
                    }
                }
                dict.set("Resources", written(doc, &resources, used, keep));
                let mut stream = Stream::new(dict, out);
                let _ = stream.compress();
                let name = self.add_drawn(stream);
                self.draw(&name);
                self.w.replaced.insert(id);
                self.lose();
                Ok(false)
            }
        }
    }

    /// A form that cannot be read: it only matters when it can draw under an area.
    pub(super) fn unread(&mut self, reason: RasterReason, near: bool, own: bool) -> Walked<bool> {
        if reason == RasterReason::Limit {
            return Err(reason);
        }
        if near {
            self.raster(reason);
        }
        // Without resources of its own it may use any of those here.
        self.keep_all |= !own;
        Ok(true)
    }
}

/// The matrix and the box of a form; `None`: they are there but cannot be read.
pub(super) fn form_frame(doc: &Document, dict: &Dictionary) -> Option<(Matrix, Option<Rect>)> {
    let matrix = match dict.get(b"Matrix") {
        Ok(o) => {
            let m: [f32; 6] = numbers(doc, o)?.try_into().ok()?;
            Matrix(m.map(f64::from))
        }
        Err(_) => Matrix::IDENTITY,
    };
    let bounds = match dict.get(b"BBox") {
        Ok(o) => {
            let b: [f32; 4] = numbers(doc, o)?.try_into().ok()?;
            let [a, b, c, d] = b.map(f64::from);
            Some(Rect::new(a, b, c, d))
        }
        Err(_) => None,
    };
    matrix.is_finite().then_some((matrix, bounds))
}
