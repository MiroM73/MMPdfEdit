//! Objects of an encrypted file that lopdf does not have although the table leads to them (#234). It ends such
//! an object at the first `endobj`, also inside a text, and cannot read what is left; without an error.
//! PDFium reads the whole object. Without encryption lopdf does not cut.

use std::collections::{HashMap, HashSet};

use lopdf::xref::XrefEntry;
use lopdf::{Document, Object, Stream};

use super::decrypted::is_container_encrypted;
use super::strict::{is_delimiter, is_space};
use super::table::MAX_CONTENT;
use super::usage::numbered;

/// Whether an object is missing. A row of the table that leads to nothing, or to another object, is only a bad
/// row. The objects of a stream that was not decrypted are missing too, whatever lopdf took for them.
pub(super) fn is_any_lost(doc: &Document, bytes: &[u8]) -> bool {
    if is_container_encrypted(doc) {
        return true;
    }
    // (lopdf leaves out the dictionary of the encryption on purpose.)
    let state = doc.encryption_state.as_ref();
    let encrypt = state
        .and_then(|state| state.encrypt_object_id())
        .map(|id| id.0);
    // Rows that all lead to one long comment would have it read again and again.
    let mut left = 2 * bytes.len();
    let mut containers: HashMap<u32, Vec<u32>> = HashMap::new();
    for (&number, entry) in &doc.reference_table.entries {
        // (With another generation in its header nothing of the document finds the object. PDFium does.)
        let id = match entry {
            XrefEntry::Normal { generation, .. } => (number, *generation),
            _ => (number, 0),
        };
        if encrypt == Some(number) || doc.has_object(id) {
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
            // (Of any generation. lopdf wants the first one.)
            let Some((_, Object::Stream(stream))) = numbered(doc, *container).next() else {
                return false;
            };
            stream.dict.has_type(b"ObjStm")
                && members(stream).is_none_or(|members| missing.iter().any(|n| members.contains(n)))
        })
}

/// The numbers an object stream says it holds; `None` when that cannot be read: it may have been cut too.
fn members(stream: &Stream) -> Option<HashSet<u32>> {
    let content = stream.get_plain_content_with_limit(MAX_CONTENT).ok()?;
    Some(
        members_of(stream, &content)?
            .into_iter()
            .map(|m| m.0)
            .collect(),
    )
}

/// The same with their places, in the order of the list, for a stream with this content.
pub(super) fn members_of(stream: &Stream, content: &[u8]) -> Option<Vec<(u32, u32)>> {
    let count = stream.dict.get(b"N").and_then(Object::as_i64).ok()?;
    let count = usize::try_from(count).ok()?;
    let mut left = 2 * content.len();
    let mut reader = Reader::new(content, 0, &mut left);
    let mut found = Vec::new();
    for _ in 0..count {
        found.push((reader.number()?, reader.number()?));
    }
    Some(found)
}

/// Reads words and numbers as PDFium does (chromium/8193, `CPDF_SyntaxParser::GetNextWord`, `FXSYS_atoui`):
/// `%a` and `7.5 -0 obj` in the next line is the header of the object 7. (The reader of `strict.rs` would take
/// that for a bad row.) Only its limit of 255 characters is left out.
pub(super) struct Reader<'a> {
    bytes: &'a [u8],
    pub(super) at: usize,
    /// How many bytes may still be read.
    left: &'a mut usize,
}

impl<'a> Reader<'a> {
    pub(super) fn new(bytes: &'a [u8], at: impl TryInto<usize>, left: &'a mut usize) -> Self {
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

    /// Digits, signs and points in any order are a number. It counts up to the first character that is no digit.
    fn number(&mut self) -> Option<u32> {
        let word = self.word()?;
        if !word
            .iter()
            .all(|b| b.is_ascii_digit() || b"+-.".contains(b))
        {
            return None;
        }
        let (negative, digits) = match word {
            [b'-', digits @ ..] => (true, digits),
            [b'+', digits @ ..] | digits => (false, digits),
        };
        let digits = digits.iter().take_while(|b| b.is_ascii_digit());
        let value = digits.fold(0u32, |n, b| {
            n.saturating_mul(10).saturating_add(u32::from(b - b'0'))
        });
        Some(if negative {
            value.wrapping_neg()
        } else {
            value
        })
    }

    /// The number in `N G obj`. Nobody asks PDFium for a generation.
    pub(super) fn header(&mut self) -> Option<u32> {
        let number = self.number()?;
        self.number()?;
        (self.word()? == b"obj").then_some(number)
    }

    /// Whether the object ends here.
    pub(super) fn at_end(&mut self) -> bool {
        self.word() == Some(b"endobj")
    }

    /// The number and the end of a header as lopdf reads it: digits only, `7 0obj` too, and anything may follow.
    /// (In an encrypted file it knows no comment here.)
    pub(super) fn lopdf_header(&mut self) -> Option<(u32, usize)> {
        self.lopdf_space();
        let number = self.digits()?;
        self.lopdf_space();
        let generation = self.digits()?;
        self.lopdf_space();
        let is_header = b"obj".iter().all(|letter| self.next_if(|b| b == *letter));
        let number = u32::try_from(number).ok()?;
        (is_header && u16::try_from(generation).is_ok()).then_some((number, self.at))
    }

    fn lopdf_space(&mut self) {
        loop {
            while self.next_if(is_space) {}
            if !self.next_if(|b| b == b'%') {
                break;
            }
            while self.next_if(|b| !matches!(b, b'\r' | b'\n')) {}
        }
    }

    fn digits(&mut self) -> Option<u64> {
        let from = self.at;
        while self.next_if(|b| b.is_ascii_digit()) {}
        std::str::from_utf8(self.bytes.get(from..self.at)?)
            .ok()?
            .parse()
            .ok()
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
            "7. 0 obj",
            "7.5 0. obj",
            "7-1 -0 obj",
            "7 99999999999 obj",
            "7 .-+ obj",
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
            "7x 0 obj",
            "7 x obj",
        ] {
            assert_eq!(header(text), None, "{text:?}");
        }
        for text in ["-7 0 obj", ".7 0 obj", "4294967303 0 obj", "+-7 0 obj"] {
            assert!(header(text).is_some_and(|n| n != 7), "{text:?}");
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
