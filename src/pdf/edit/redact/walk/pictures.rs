//! Pictures, as objects and written into the content.

use lopdf::{Object, ObjectId, Stream};

use crate::pdf::edit::redact::geom::{Rect, inside_one, meets_any};
use crate::pdf::edit::redact::lexer::{Lexer, Op};
use crate::pdf::edit::redact::{RasterReason, images, inline};

use super::{Run, Walked};

impl<'w> Run<'w, '_> {
    /// A picture, an inline one (`id` is `None`) as a stream too. `true`: it stays as it is.
    pub(super) fn picture(
        &mut self,
        stream: &Stream,
        space: Option<&images::Space>,
        id: Option<ObjectId>,
    ) -> Walked<bool> {
        let (doc, areas, ctm) = (self.w.doc, self.w.areas, self.state.ctm);
        let quad = ctm.quad(Rect::UNIT);
        if !meets_any(&quad, areas) {
            self.state.uses_fill();
            return Ok(true);
        }
        let hit: Vec<Rect> = areas
            .iter()
            .filter(|area| meets_any(&quad, &[**area]))
            .copied()
            .collect();
        if self.w.gone {
            self.w.removed.pictures += 1;
            return Ok(false);
        }
        let pixels = images::size(doc, &stream.dict);
        let budget = self.w.pixels_left.checked_sub(pixels);
        if self.w.verify {
            self.w.pixels_left = budget.ok_or(RasterReason::Limit)?;
            match images::blank(doc, stream, space, ctm, &hit) {
                Ok(true) => {}
                Ok(false) => self.w.removed.pictures += 1,
                Err(reason) => self.raster(reason),
            }
            return Ok(true);
        }
        // Wholly inside, or without an extent: nothing of it is seen any more.
        if inside_one(&quad, areas) || ctm.inverse().is_none() {
            self.w.removed.pictures += 1;
            self.forget(id);
            self.lose();
            return Ok(false);
        }
        self.w.pixels_left = budget.ok_or(RasterReason::Limit)?;
        self.state.uses_fill();
        match images::redact(doc, stream, space, ctm, &hit) {
            Ok(mut new) => {
                for (key, mask) in new.masks {
                    let mask = self.w.add(mask);
                    new.stream.dict.set(key, Object::Reference(mask));
                }
                let (name, _) = self.add_drawn(new.stream);
                self.draw(&name);
                self.w.removed.pictures += 1;
                self.forget(id);
                self.lose();
                Ok(false)
            }
            Err(reason) => {
                self.raster(reason);
                Ok(true)
            }
        }
    }

    pub(super) fn inline_picture(&mut self, op: &Op, lexer: &mut Lexer<'w>) -> Walked {
        let bad = |_| RasterReason::Unreadable;
        if !op.operands.is_empty() {
            return Err(RasterReason::Unusual);
        }
        self.flush();
        let start = self.source.len() - lexer.rest().len() - 2;
        let items = lexer.inline_dict().map_err(bad)?;
        let doc = self.w.doc;
        // `find` notes what is used, so it is asked first.
        let name = items
            .iter()
            .find(|(key, _)| matches!(&key[..], b"CS" | b"ColorSpace"))
            .and_then(|(_, v)| v.name());
        let named = name.and_then(|name| self.find("ColorSpace", name));
        let dict =
            inline::inline_dictionary(&items, |_| named.clone()).ok_or(RasterReason::Unreadable)?;
        let length =
            inline::inline_length(doc, &dict, lexer.rest()).ok_or(RasterReason::Unreadable)?;
        let data = lexer.inline_data(length).map_err(bad)?;
        let end = self.source.len() - lexer.rest().len();
        let space = dict
            .get(b"ColorSpace")
            .ok()
            .and_then(|o| images::Space::read(doc, o));
        let stream = Stream::new(dict, data.to_vec());
        if self.picture(&stream, space.as_ref(), None)? {
            let source = self.source;
            self.out.extend_from_slice(&source[start..end]);
            self.out.push(b'\n');
        }
        Ok(())
    }
}
