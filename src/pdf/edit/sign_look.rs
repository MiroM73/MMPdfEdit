//! The look of a visible signature (#110): a form XObject with lines of text (who signed, when,
//! why, where) and optionally a picture on the left, drawn upright on a turned page. The text uses
//! an embedded font, so names with diacritics are kept.

use std::fmt::Write as _;
use std::sync::Arc;

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use super::sign::SignError;
use crate::pdf::annot::Rotation;
use crate::pdf::appearance::{Font, FontUse, compressed, number};
use crate::pdf::picture::EncodedImage;

/// The space around the content (points).
const MARGIN: f32 = 2.0;
/// The sizes the text is tried in, from the largest one that fits.
const LARGEST: f32 = 12.0;
const SMALLEST: f32 = 3.0;
/// The most of the width a picture beside text takes.
const PICTURE_PART: f32 = 0.4;

#[derive(Clone, Debug)]
pub struct Look {
    pub font: Font,
    /// The lines from the top; a long one is broken.
    pub lines: Vec<String>,
    pub picture: Option<Arc<EncodedImage>>,
}

/// The size of the text so that it fits `width` x `height`, the smallest one when none does.
fn fitting(font: &Font, text: &str, width: f32, height: f32) -> f32 {
    let mut size = LARGEST;
    while size > SMALLEST {
        let lines = font.layout(text, size, width).len() as f32;
        if lines * font.line_height(size) <= height {
            return size;
        }
        size -= 0.25;
    }
    SMALLEST
}

/// Adds the form XObject of `look` to `doc`. `size` is the box as it is shown; `rotate` is the
/// rotation of the page.
pub(super) fn form(
    doc: &mut Document,
    look: &Look,
    size: (f32, f32),
    rotate: Rotation,
) -> Result<ObjectId, SignError> {
    let (width, height) = size;
    let mut resources = Dictionary::new();
    // Nothing is drawn outside of the box.
    let mut content = format!("q\n0 0 {} {} re W n\n", number(width), number(height));
    let text = look.lines.join("\n");
    let mut left = MARGIN;
    if let Some(picture) = &look.picture {
        let (pw, ph) = picture.shown_size();
        let aspect = pw as f32 / ph.max(1) as f32;
        let room = if text.is_empty() {
            width - 2.0 * MARGIN
        } else {
            width * PICTURE_PART
        };
        let high = (height - 2.0 * MARGIN).max(0.0);
        let w = room.min(high * aspect).max(0.0);
        let h = if aspect > 0.0 { w / aspect } else { 0.0 };
        let x = if text.is_empty() {
            (width - w) / 2.0
        } else {
            MARGIN
        };
        let id = picture.add_to(doc);
        resources.set("XObject", dictionary! { "Im" => id });
        let [a, b, c, d, e, f] = picture.matrix();
        let _ = writeln!(
            content,
            "q {} 0 0 {} {} {} cm {a} {b} {c} {d} {e} {f} cm /Im Do Q",
            number(w),
            number(h),
            number(x),
            number((height - h) / 2.0)
        );
        left = x + w + MARGIN;
    }
    if !text.is_empty() {
        let mut used = FontUse::new(&look.font);
        used.add(&text);
        let embedded = used
            .embed(doc)
            .map_err(|e| SignError::Write(format!("{e:?}")))?;
        resources.set("Font", dictionary! { "F1" => embedded.id });
        let room = (width - left - MARGIN).max(1.0);
        let text_size = fitting(&look.font, &text, room, height - 2.0 * MARGIN);
        let face = look.font.face();
        let ascent = f32::from(face.ascender()) / f32::from(face.units_per_em()) * text_size;
        let step = look.font.line_height(text_size);
        content.push_str("0 0 0 rg\nBT\n");
        for (i, line) in look.font.layout(&text, text_size, room).iter().enumerate() {
            let hex = embedded.encode(&face, &text[line.start..line.end]);
            if hex.is_empty() {
                continue;
            }
            let _ = writeln!(
                content,
                "/F1 {} Tf 1 0 0 1 {} {} Tm <{hex}> Tj",
                number(text_size),
                number(left),
                number(height - MARGIN - ascent - step * i as f32)
            );
        }
        content.push_str("ET\n");
    }
    content.push_str("Q\n");
    let matrix: Vec<Object> = rotate.matrix().map(Object::Integer).to_vec();
    Ok(doc.add_object(compressed(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), width.into(), height.into()],
            "Matrix" => matrix,
            "Resources" => resources,
        },
        content.into_bytes(),
    )))
}
