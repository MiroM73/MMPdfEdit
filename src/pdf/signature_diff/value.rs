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

/// What a reference leads to; an object that is not there is null. `None`: the chain is too long.
fn follow<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Object> {
    let mut at = object;
    for _ in 0..MAX_DEPTH {
        let Object::Reference(id) = at else {
            return Some(at);
        };
        at = doc.objects.get(id).unwrap_or(&Object::Null);
    }
    None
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
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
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

    fn content<'o>(&mut self, stream: &'o Stream) -> Option<Cow<'o, [u8]>> {
        // (Paid before: how long it is shows only when it is unpacked.)
        if !self.take(MAX_TEXT / TEXT) {
            return None;
        }
        let content = stream.get_plain_content_with_limit(MAX_TEXT).ok()?;
        Some(Cow::Owned(content))
    }

    /// The bytes of a text; the outer `None`: they cannot be told.
    fn bytes<'o>(&mut self, object: &'o Object) -> Option<Option<Cow<'o, [u8]>>> {
        match object {
            Object::String(bytes, _) => {
                let enough = self.take(bytes.len() / TEXT);
                enough.then_some(Some(Cow::Borrowed(bytes)))
            }
            Object::Stream(stream) => self.content(stream).map(Some),
            _ => Some(None),
        }
    }

    /// Whether the value is certainly another one. What is too long, too deep or cannot be read is not.
    pub fn differ(&mut self, before: &Object, after: &Object) -> bool {
        self.differ_at(before, after, 0)
    }

    fn differ_at(&mut self, before: &Object, after: &Object, depth: usize) -> bool {
        if depth > MAX_DEPTH || !self.take(1) {
            return false;
        }
        let both = follow(self.before, before).zip(follow(self.after, after));
        let Some((before, after)) = both else {
            return false;
        };
        let texts = self.bytes(before).zip(self.bytes(after));
        let Some(texts) = texts else {
            return false;
        };
        match (before, after) {
            _ if let (Some(a), Some(b)) = &texts => text(a) != text(b),
            (Object::Array(a), Object::Array(b)) => {
                a.len() != b.len()
                    || a.iter()
                        .zip(b)
                        .any(|(a, b)| self.differ_at(a, b, depth + 1))
            }
            (Object::Dictionary(a), Object::Dictionary(b)) => {
                a.len() != b.len()
                    || a.iter().any(|(key, a)| match b.get(key) {
                        Ok(b) => self.differ_at(a, b, depth + 1),
                        Err(_) => true,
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
