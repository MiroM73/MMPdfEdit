//! How much work one verification may be (#215). Every signature and every save after it is a revision
//! that is parsed and compared anew, so a small file can ask for hours: a packed table with a million
//! rows that a hundred saves share, an object stream that unpacks to a thousand times its size, a dictionary
//! that has twenty roles. What such a step costs is paid before it is done where the file tells, otherwise
//! while it is done, and nothing is free. Counted and not timed, so that the answer is the same on every
//! computer.
//!
//! One is about a value in an object (a number, a name, a list): 0.05 to 0.2 µs in a release build.

use std::collections::HashMap;

use lopdf::{Document, Object};

use super::strict::{Length, Lexer, Plain, RawCr, is_delimiter, is_space};
use super::table::{Entry, Table, unpacked};

/// All revisions of a file together: about ten seconds, on a thread of its own.
const MAX_WORK: usize = 60_000_000;
/// The row of a cross-reference table: lopdf sorts it in, and the check of the table reads it again.
const ROW: usize = 2;
/// This many bytes of the file count as one (the data of streams is only copied) ...
const BYTES: usize = 256;
/// ... and this many of an unpacked object stream, apart from the values in it.
const UNPACKED: usize = 64;

#[cfg(not(test))]
fn max_work() -> usize {
    MAX_WORK
}

#[cfg(test)]
use tests::max_work;

const TOO_MUCH: &str = "the file has too many or too large revisions to compare them all";

pub struct Work {
    left: usize,
    /// What the object at a place adds when it is an object stream. The places are the same ones in every
    /// revision, so each is looked at once.
    containers: HashMap<usize, usize>,
    /// How much was read for that, and the longest revision.
    read: usize,
    longest: usize,
}

impl Default for Work {
    fn default() -> Self {
        Self {
            left: max_work(),
            containers: HashMap::new(),
            read: 0,
            longest: 0,
        }
    }
}

impl Work {
    /// After the first refusal everything is refused.
    pub fn spend(&mut self, work: usize) -> Plain {
        match self.left.checked_sub(work) {
            Some(left) => {
                self.left = left;
                Ok(())
            }
            None => {
                self.left = 0;
                Err(TOO_MUCH)
            }
        }
    }

    /// Pays for reading a revision, as far as its table tells, before it is read. The answer is what was
    /// paid, for [`Self::was_read`].
    pub fn before_reading(&mut self, bytes: &[u8]) -> Plain<usize> {
        let before = self.left;
        self.spend(1 + bytes.len() / BYTES)?;
        // (One that is not plain is paid when it was read, and proves nothing later.)
        if let Ok(table) = Table::read(bytes) {
            self.table(bytes, &table, 0)?;
        }
        Ok(before - self.left)
    }

    /// Pays for looking at the table of the whole file and at everything that is after `end`.
    pub(super) fn before_the_update(&mut self, bytes: &[u8], end: usize, table: &Table) -> Plain {
        self.spend(bytes.len().saturating_sub(end) / UNPACKED)?;
        self.table(bytes, table, end)
    }

    /// The rows of the table, and the object streams from the place `from` on.
    fn table(&mut self, bytes: &[u8], table: &Table, from: usize) -> Plain {
        self.spend(table.rows.saturating_mul(ROW))?;
        for number in table.numbers() {
            let at = match table.get(number) {
                Some(Entry::Normal(at, _)) if at >= from => at,
                _ => continue,
            };
            let work = match self.containers.get(&at) {
                Some(work) => *work,
                None => {
                    let work = self.container(bytes, at)?;
                    self.containers.insert(at, work);
                    work
                }
            };
            self.spend(work)?;
        }
        Ok(())
    }

    fn container(&mut self, bytes: &[u8], at: usize) -> Plain<usize> {
        self.longest = self.longest.max(bytes.len());
        if self.read > 2 * self.longest {
            return Err("the objects of the file lie in one another");
        }
        let mut lexer = Lexer::new(bytes, at, RawCr::Anywhere);
        let mut content = || {
            lexer.skip_space();
            lexer.header()?;
            let value = lexer.value()?;
            if !value.is_type(b"ObjStm") {
                return Ok(None);
            }
            lexer.skip_space();
            let data = lexer.stream(&value, Length::Search)?;
            unpacked(&value, &bytes[data], None).map(Some)
        };
        // (One that cannot be read here, because it is encrypted or odd, is paid afterwards.)
        let work = match content() {
            Ok(Some(content)) => content.len() / UNPACKED + words(&content),
            Ok(None) | Err(_) => 0,
        };
        self.read += lexer.at.saturating_sub(at);
        Ok(work)
    }

    /// Pays for what a revision held that nobody could tell before. The answer is its [`values`].
    pub fn was_read(&mut self, paid: usize, bytes: &[u8], doc: &Document) -> Plain<usize> {
        let values = values(doc);
        let rows = doc.reference_table.entries.len().saturating_mul(ROW);
        let all = values
            .saturating_add(rows)
            .saturating_add(bytes.len() / BYTES);
        self.spend(all.saturating_sub(paid))?;
        Ok(values)
    }
}

/// How many values are in the text of an object stream, about.
fn words(content: &[u8]) -> usize {
    let mut apart = true;
    let mut count = 0;
    for b in content {
        let ends = is_space(*b) || is_delimiter(*b);
        if (apart && !ends) || b"[(<".contains(b) {
            count += 1;
        }
        apart = ends;
    }
    count
}

/// How many values the objects hold, one inside another; 64 characters of a text count as one more.
pub(super) fn values(doc: &Document) -> usize {
    let mut open: Vec<&Object> = doc.objects.values().collect();
    let mut count = 0;
    while let Some(object) = open.pop() {
        count += 1;
        match object {
            Object::Array(items) => open.extend(items),
            Object::Dictionary(d) => open.extend(d.iter().map(|(_, value)| value)),
            Object::Stream(s) => open.extend(s.dict.iter().map(|(_, value)| value)),
            Object::String(text, _) | Object::Name(text) => count += text.len() / 64,
            _ => {}
        }
    }
    count
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::Cell;

    use super::*;

    thread_local! {
        static LIMIT: Cell<usize> = const { Cell::new(MAX_WORK) };
    }

    pub(super) fn max_work() -> usize {
        LIMIT.get()
    }

    /// Verifies on this thread with a smaller bound, so that a test meets it soon.
    pub(in crate::pdf::signature_diff) fn with_limit<T>(
        limit: usize,
        check: impl FnOnce() -> T,
    ) -> T {
        LIMIT.set(limit);
        let answer = check();
        LIMIT.set(MAX_WORK);
        answer
    }

    #[test]
    fn nothing_is_free_and_a_refusal_stays() {
        let mut work = Work::default();
        assert!(work.spend(MAX_WORK).is_ok());
        assert!(work.spend(0).is_ok());
        assert!(work.spend(1).is_err());
        let mut work = Work::default();
        assert!(work.spend(MAX_WORK + 1).is_err());
        assert!(work.spend(1).is_err());
    }

    #[test]
    fn values_are_counted_but_not_the_data_of_streams() {
        let mut doc = Document::new();
        assert_eq!(values(&doc), 0);
        let list = Object::Array(vec![1.into(), Object::string_literal("a".repeat(200))]);
        doc.add_object(list);
        assert_eq!(values(&doc), 3 + 3);
        let data = vec![0; 100_000];
        doc.add_object(lopdf::Stream::new(lopdf::dictionary! { "A" => 1 }, data));
        assert!(values(&doc) <= 6 + 3);
    }

    #[test]
    fn the_words_of_an_object_stream_are_about_its_values() {
        assert_eq!(words(b""), 0);
        assert_eq!(words(b"[0 0 0 0]"), 5);
        assert_eq!(words(b"  \n  "), 0);
        assert_eq!(words(b"<</A 1/B[2 3]/C(x)>>"), 2 + 3 + 1 + 1 + 2 + 2);
    }
}
