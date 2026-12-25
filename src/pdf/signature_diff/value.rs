//! Whether two values of a field are different ones for a person (#230). The same text in another
//! encoding or in another object is still the same value, and a new look for it could show something the
//! field does not hold.

use std::borrow::Cow;

use lopdf::{Document, Object, Stream};

use super::super::edit::label_text;

/// How far lists are followed, and references one after the other.
const MAX_DEPTH: usize = 8;
/// The longest text in a stream.
const MAX_TEXT: usize = 1 << 20;
/// This many bytes of a text count as one step.
const TEXT: usize = 16;

/// The two revisions, and how many steps are left for them.
pub(super) struct Values<'a> {
    pub before: &'a Document,
    pub after: &'a Document,
    pub left: usize,
}

/// A text as readers decode it. They also know the byte order mark of UTF-16LE, and leave out the language
/// between two escape characters.
fn text(bytes: &[u8]) -> String {
    const ESCAPE: char = '\u{1b}';
    let text = match bytes.strip_prefix(&[0xFF, 0xFE]) {
        Some(rest) => {
            let units = rest.as_chunks::<2>().0.iter();
            let units: Vec<u16> = units.map(|c| u16::from_le_bytes(*c)).collect();
            String::from_utf16_lossy(&units)
        }
        None => label_text(bytes),
    };
    const MARKS: [&[u8]; 3] = [&[0xFF, 0xFE], &[0xFE, 0xFF], &[0xEF, 0xBB, 0xBF]];
    if MARKS.iter().any(|mark| bytes.starts_with(mark)) {
        text.split(ESCAPE).step_by(2).collect()
    } else {
        text
    }
}

impl Values<'_> {
    fn take(&mut self, steps: usize) -> bool {
        let enough = self.left >= steps;
        self.left = self.left.saturating_sub(steps);
        enough
    }

    /// What a reference leads to; an object that is not there is null. `None`: the chain is too long, or
    /// there are no steps left for it.
    fn follow<'o>(&mut self, doc: &'o Document, object: &'o Object) -> Option<&'o Object> {
        let mut at = object;
        for _ in 0..MAX_DEPTH {
            let Object::Reference(id) = at else {
                return Some(at);
            };
            if !self.take(1) {
                return None;
            }
            at = doc.objects.get(id).unwrap_or(&Object::Null);
        }
        None
    }

    /// What is in a stream. The packed data and what comes out of it are paid; when nobody can tell how much
    /// was unpacked, as much as it may be at most.
    fn content(&mut self, stream: &Stream) -> Option<Vec<u8>> {
        const MOST: usize = MAX_TEXT / TEXT;
        const FIRST: usize = 16;
        // (Between two filters it may be long as well, and before a predictor, which may leave out rows.)
        let filters = stream.filters().map_or(0, |f| f.len().saturating_sub(1));
        let between = filters + usize::from(stream.dict.has(b"DecodeParms"));
        let before = FIRST + stream.content.len() / TEXT + between.saturating_mul(MOST);
        if !self.take(before) {
            return None;
        }
        let content = stream.get_plain_content_with_limit(MAX_TEXT).ok();
        let steps = content.as_ref().map_or(MOST, |c| c.len() / TEXT);
        let enough = self.take(steps);
        content.filter(|_| enough)
    }

    /// The bytes of a text; the outer `None`: they cannot be told.
    fn bytes<'o>(&mut self, object: &'o Object) -> Option<Option<Cow<'o, [u8]>>> {
        match object {
            Object::String(bytes, _) => {
                let enough = self.take(bytes.len() / TEXT);
                enough.then_some(Some(Cow::Borrowed(bytes)))
            }
            Object::Name(name) => self.take(name.len() / TEXT).then_some(None),
            Object::Stream(stream) => self.content(stream).map(|c| Some(Cow::Owned(c))),
            _ => Some(None),
        }
    }

    /// Whether the value is certainly another one. What is too long, too deep or cannot be read is not.
    pub fn differ(&mut self, before: &Object, after: &Object) -> bool {
        self.differ_at(before, after, 0)
    }

    /// The value without the lists of one entry around it, and for a list how many entries it has without
    /// the null ones at its end. Every list costs a step, as every reference. `None`: that is too far.
    fn inner<'o>(&mut self, doc: &'o Document, object: &'o Object) -> Option<(&'o Object, usize)> {
        let mut at = self.follow(doc, object)?;
        for _ in 0..MAX_DEPTH {
            let Object::Array(items) = at else {
                return Some((at, 0));
            };
            if !self.take(1) {
                return None;
            }
            let mut length = items.len();
            while length > 0 && self.follow(doc, &items[length - 1])?.is_null() {
                if !self.take(1) {
                    return None;
                }
                length -= 1;
            }
            if length != 1 {
                return Some((at, length));
            }
            at = self.follow(doc, &items[0])?;
        }
        None
    }

    fn differ_at(&mut self, before: &Object, after: &Object, depth: usize) -> bool {
        if depth > MAX_DEPTH || !self.take(1) {
            return false;
        }
        let (before_doc, after_doc) = (self.before, self.after);
        let both = self
            .inner(before_doc, before)
            .zip(self.inner(after_doc, after));
        let Some(((before, before_length), (after, after_length))) = both else {
            return false;
        };
        let texts = self.bytes(before).zip(self.bytes(after));
        let Some(texts) = texts else {
            return false;
        };
        match (before, after) {
            _ if let (Some(a), Some(b)) = &texts => text(a) != text(b),
            (Object::Array(a), Object::Array(b)) => {
                before_length != after_length
                    || a.iter()
                        .zip(b)
                        .take(before_length)
                        .any(|(a, b)| self.differ_at(a, b, depth + 1))
            }
            // An entry that is null is none.
            (Object::Dictionary(a), Object::Dictionary(b)) => {
                a.iter().any(|(key, value)| {
                    let other = b.get(key).unwrap_or(&Object::Null);
                    self.differ_at(value, other, depth + 1)
                }) || b.iter().any(|(key, value)| {
                    !a.has(key) && self.differ_at(&Object::Null, value, depth + 1)
                })
            }
            // (`1` and `1.0`)
            _ => match (before.as_float_f64(), after.as_float_f64()) {
                (Ok(a), Ok(b)) => a != b,
                _ => before != after,
            },
        }
    }
}
