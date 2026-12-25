//! Objects of an encrypted file that lopdf does not have although the table leads to them (#234). It ends such
//! an object at the first `endobj`, also inside a text, and cannot read what is left; without an error.
//! PDFium reads the whole object. Without encryption lopdf does not cut.

use std::collections::{HashMap, HashSet};

use lopdf::xref::XrefEntry;
use lopdf::{Document, Object, Stream};

use super::strict::{is_delimiter, is_space};
use super::table::MAX_CONTENT;
use super::usage::numbered;

/// Whether an object is missing. `bytes`: from the place the table counts from. A row of the table that leads
/// to nothing, or to another object, is only a bad row.
pub(super) fn is_any_lost(doc: &Document, bytes: &[u8]) -> bool {
    // (lopdf leaves out the dictionary of the encryption on purpose.)
    let state = doc.encryption_state.as_ref();
    let encrypt = state
        .and_then(|state| state.encrypt_object_id())
        .map(|id| id.0);
    // Rows that all lead to one long comment would have it read again and again.
    let mut left = 2 * bytes.len();
    let mut containers: HashMap<u32, Vec<u32>> = HashMap::new();
    for (&number, entry) in &doc.reference_table.entries {
        if encrypt == Some(number) || numbered(doc, number).next().is_some() {
            continue;
        }
        match entry {
            XrefEntry::Normal { offset, .. } if *offset != 0 => {
                let mut reader = Reader::new(bytes, *offset, &mut left);
                // (An object with nothing in it is none for PDFium either.)
                if reader.header() == Some(number) && !reader.at_end() {
                    return true;
                }
            }
            XrefEntry::Compressed { container, .. } => {
                containers.entry(*container).or_default().push(number);
            }
            _ => {}
        }
    }
    // (Not all was read. A container that is missing itself was found above.)
    left == 0
        || containers.iter().any(|(container, missing)| {
            let Some(Object::Stream(stream)) = doc.objects.get(&(*container, 0)) else {
                return false;
            };
            stream.dict.has_type(b"ObjStm")
                && members(stream).is_none_or(|members| missing.iter().any(|n| members.contains(n)))
        })
}

/// The numbers an object stream says it holds; `None` when that cannot be read: it may have been cut too.
fn members(stream: &Stream) -> Option<HashSet<u32>> {
    let count = stream.dict.get(b"N").and_then(Object::as_i64).ok()?;
    let count = usize::try_from(count).ok()?;
    let content = stream.get_plain_content_with_limit(MAX_CONTENT).ok()?;
    let mut left = 2 * content.len();
    let mut reader = Reader::new(&content, 0, &mut left);
    let mut found = HashSet::new();
    for _ in 0..count {
        found.insert(reader.number()?);
        reader.number()?;
    }
    Some(found)
}

/// Reads as loosely as PDFium does: with comments, needless zeros and a sign. (The reader of `strict.rs` would
/// take an object with an odd header for a bad row.)
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    /// How many bytes may still be read.
    left: &'a mut usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8], at: impl TryInto<usize>, left: &'a mut usize) -> Self {
        let at = at.try_into().unwrap_or(usize::MAX);
        Self { bytes, at, left }
    }

    fn next_if(&mut self, wanted: impl Fn(u8) -> bool) -> bool {
        let is = self.bytes.get(self.at).is_some_and(|b| wanted(*b)) && *self.left > 0;
        if is {
            self.at += 1;
            *self.left -= 1;
        }
        is
    }

    /// The next characters that are no white space, delimiter or comment.
    fn word(&mut self) -> Option<&'a [u8]> {
        let blank = |b: u8| is_space(b) || matches!(b, 0x80 | 0xFF);
        loop {
            while self.next_if(blank) {}
            if !self.next_if(|b| b == b'%') {
                break;
            }
            while self.next_if(|b| !matches!(b, b'\r' | b'\n')) {}
        }
        let from = self.at;
        while self.next_if(|b| !blank(b) && !is_delimiter(b)) {}
        self.bytes.get(from..self.at).filter(|w| !w.is_empty())
    }

    fn number(&mut self) -> Option<u32> {
        let word = self.word()?;
        let digits = word.strip_prefix(b"+").unwrap_or(word);
        std::str::from_utf8(digits).ok()?.parse().ok()
    }

    /// The number in `N G obj`.
    fn header(&mut self) -> Option<u32> {
        let number = self.number()?;
        self.number()?;
        (self.word()? == b"obj").then_some(number)
    }

    /// Whether the object ends here.
    fn at_end(&mut self) -> bool {
        self.word() == Some(b"endobj")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_is_read_as_loosely_as_pdfium_does() {
        let header = |text: &str| {
            let mut left = 1000;
            Reader::new(text.as_bytes(), 0, &mut left).header()
        };
        for text in [
            "7 0 obj",
            "\n 7 0 obj<<",
            "007 00 obj(",
            "+7 0 obj",
            "%a\n7%b\r0 %c\n obj ",
            "\0\x0c7\t0\nobj",
        ] {
            assert_eq!(header(text), Some(7), "{text:?}");
        }
        for text in [
            "",
            "7",
            "7 0",
            "7 0 R",
            "7 0 object",
            "a 0 obj",
            "<<7 0 obj",
            "%7 0 obj",
        ] {
            assert_eq!(header(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_long_comment_is_not_read_for_every_row() {
        let text = format!("%{}", " ".repeat(1000));
        let mut left = 1500;
        assert_eq!(Reader::new(text.as_bytes(), 0, &mut left).header(), None);
        assert_eq!(Reader::new(text.as_bytes(), 0, &mut left).header(), None);
        assert_eq!(left, 0);
        assert_eq!(Reader::new(b"7 0 obj", 0, &mut left).header(), None);
        assert_eq!(
            Reader::new(text.as_bytes(), u32::MAX, &mut left).header(),
            None
        );
    }
}
