//! How much work one verification may be (#215). Every signature and every save after it is a revision
//! that is parsed and compared anew, so a small file can ask for hours: a packed table with a million
//! rows that a hundred saves share, an object stream that unpacks to a thousand times its size, a dictionary
//! that has twenty roles. What such a step costs is paid before it is done where the file tells, otherwise
//! while it is done, and nothing is free. Counted and not timed, so that the answer is the same on every
//! computer.
//!
//! One is about a value in an object (a number, a name, a list): 0.05 to 0.2 µs in a release build.

use std::collections::HashMap;

use lopdf::xref::XrefEntry;
use lopdf::{Document, Object};

use super::super::signature::{self, Loaded, ScanError};
use super::strict::{Length, Lexer, Plain, RawCr, is_delimiter, is_space};
use super::table::{Entry, MAX_CONTENT, Table, unpacked};
use super::usage::numbered;

/// All revisions of a file together: about ten seconds, on a thread of its own.
const MAX_WORK: usize = 60_000_000;
/// The row of a cross-reference table: lopdf sorts it in, and the check of the table reads it again.
const ROW: usize = 2;
/// This many bytes of the file count as one (the data of streams is only copied) ...
const BYTES: usize = 256;
/// ... and this many of an unpacked object stream, apart from the values in it.
const UNPACKED: usize = 64;
/// A revision whose table does not say what it costs: a few of them are read all the same.
const ODD_TABLE: usize = 4_000_000;

/// What the object at a place adds to the price of a revision.
#[derive(Clone, Copy)]
enum Price {
    /// Of an object stream; nothing for any other object.
    Known(usize),
    /// It is encrypted or written in an odd way: seen when a revision with it was read.
    Unknown,
    /// An object stream that proves nothing, and nobody knows what lopdf makes of it.
    Refused(&'static str),
}

/// What was paid before a revision was read.
pub(super) struct Paid {
    work: usize,
    /// The table said what is in it.
    plain: bool,
    /// It has objects with a price nobody knows.
    unknown: bool,
}

#[cfg(not(test))]
fn max_work() -> usize {
    MAX_WORK
}

#[cfg(test)]
use tests::max_work;

/// A reason that is a warning: what is not allowed may be in the part that was not compared.
pub const TOO_MUCH: &str = "the file has too many or too large revisions to compare them all";

pub struct Work {
    left: usize,
    /// The places are the same ones in every revision, so each is looked at once.
    containers: HashMap<usize, Price>,
    /// How much was read for that, and the longest revision.
    read: usize,
    longest: usize,
    /// A revision could not be read, and nobody knows how much was unpacked for that.
    unread: bool,
}

impl Default for Work {
    fn default() -> Self {
        Self {
            left: max_work(),
            containers: HashMap::new(),
            read: 0,
            longest: 0,
            unread: false,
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

    #[cfg(test)]
    pub(super) fn left(&self) -> usize {
        self.left
    }

    /// Reads a revision and pays for it. The outer error: it is too much, or proves nothing. With the
    /// document comes the number of its [`values`].
    ///
    /// Object streams with a price nobody knows are unpacked before it is paid, and nothing bounds them all
    /// together (#233). A lower `max_decompressed_size` would not help the time: it holds for each stream,
    /// and twenty of 4 MB take as long as one of 80 MB in a file of the same size. It would bound the
    /// memory each of them takes (about 12 GB for a list of 40 million entries while it grows).
    pub fn load(
        &mut self,
        bytes: &[u8],
        password: Option<&str>,
    ) -> Plain<Result<(Loaded, usize), ScanError>> {
        let paid = self.before_reading(bytes)?;
        let loaded = signature::load(bytes, password);
        match loaded {
            Ok(loaded) if !loaded.doc.is_encrypted() => {
                let values = self.was_read(&paid, bytes, &loaded.doc)?;
                Ok(Ok((loaded, values)))
            }
            // The next signature may ask for the same again, or for as much of something else. (The answer
            // to this one is certain. Without the password nothing was unpacked.)
            other => {
                if paid.unknown {
                    let _ = self.spend(ODD_TABLE);
                }
                if matches!(other, Err(ScanError::Unreadable(_))) {
                    self.unread |= paid.unknown || !paid.plain;
                }
                Ok(other.map(|loaded| (loaded, 0)))
            }
        }
    }

    /// Pays for reading a revision, as far as its table tells, before it is read. The answer is for
    /// [`Self::was_read`].
    pub(super) fn before_reading(&mut self, bytes: &[u8]) -> Plain<Paid> {
        let before = self.left;
        self.spend(1 + bytes.len() / BYTES)?;
        let table = Table::read(bytes);
        match &table {
            Ok(table) => self.table(bytes, table, 0, None)?,
            Err(_) if self.unread => return Err(TOO_MUCH),
            // (It proves nothing later.)
            Err(_) => self.spend(ODD_TABLE)?,
        }
        let unknown = |at: usize| matches!(self.containers.get(&at), Some(Price::Unknown));
        let unknown = table.as_ref().is_ok_and(|table| {
            table.numbers().any(|number| match table.get(number) {
                Some(Entry::Normal(at, _)) => unknown(at),
                _ => false,
            })
        });
        Ok(Paid {
            work: before - self.left,
            plain: table.is_ok(),
            unknown,
        })
    }

    /// Pays for looking at the table of the whole file and at everything that is after `end`.
    pub(super) fn before_the_update(
        &mut self,
        bytes: &[u8],
        end: usize,
        table: &Table,
        doc: &Document,
    ) -> Plain {
        self.spend(bytes.len().saturating_sub(end) / UNPACKED)?;
        self.table(bytes, table, end, Some(doc))
    }

    /// The rows of the table, and the object streams from the place `from` on. `doc`: the file, when it
    /// was read already.
    fn table(&mut self, bytes: &[u8], table: &Table, from: usize, doc: Option<&Document>) -> Plain {
        self.spend(table.rows.saturating_mul(ROW))?;
        for number in table.numbers() {
            let at = match table.get(number) {
                Some(Entry::Normal(at, _)) if at >= from => at,
                _ => continue,
            };
            let mut price = match self.containers.get(&at) {
                Some(price) => *price,
                None => self.price(bytes, at, table.encrypted)?,
            };
            if let (Price::Unknown, Some(doc)) = (price, doc) {
                price = Price::Known(unpacked_by_lopdf(doc, number));
            }
            self.containers.insert(at, price);
            match price {
                Price::Known(work) => self.spend(work)?,
                Price::Unknown if self.unread => return Err(TOO_MUCH),
                Price::Unknown => {}
                Price::Refused(why) => return Err(why),
            }
        }
        Ok(())
    }

    fn price(&mut self, bytes: &[u8], at: usize, encrypted: bool) -> Plain<Price> {
        self.longest = self.longest.max(bytes.len());
        if self.read > 2 * self.longest {
            return Err("the objects of the file lie in one another");
        }
        let mut lexer = Lexer::new(bytes, at, RawCr::Anywhere);
        let mut container = || {
            lexer.skip_space();
            lexer.header()?;
            let value = lexer.value()?;
            if !value.is_type(b"ObjStm") {
                return Ok(None);
            }
            lexer.skip_space();
            let data = lexer.stream(&value, Length::Search)?;
            Ok(Some(unpacked(&value, &bytes[data], None)))
        };
        let price = match container() {
            Ok(None) => Price::Known(0),
            Ok(Some(Ok(content))) => Price::Known(price_of(&content)),
            Ok(Some(Err(why))) if !encrypted => Price::Refused(why),
            Ok(Some(Err(_))) => Price::Unknown,
            Err::<_, &str>(_) => Price::Unknown,
        };
        self.read += lexer.at.saturating_sub(at);
        Ok(price)
    }

    /// Pays for what a revision held that nobody could tell before. The answer is its [`values`].
    pub(super) fn was_read(&mut self, paid: &Paid, bytes: &[u8], doc: &Document) -> Plain<usize> {
        let mut containers = 0;
        for (number, entry) in &doc.reference_table.entries {
            let XrefEntry::Normal { offset, .. } = entry else {
                continue;
            };
            let at = *offset as usize;
            containers += match self.containers.get(&at) {
                Some(Price::Known(_)) if paid.plain => 0,
                Some(Price::Known(work)) => *work,
                _ => {
                    let work = unpacked_by_lopdf(doc, *number);
                    self.containers.insert(at, Price::Known(work));
                    work
                }
            };
        }
        let values = values(doc);
        let rows = doc.reference_table.entries.len().saturating_mul(ROW);
        let all = values
            .saturating_add(rows)
            .saturating_add(bytes.len() / BYTES);
        self.spend(all.saturating_sub(paid.work).saturating_add(containers))?;
        Ok(values)
    }
}

/// The price of an object stream as lopdf unpacked it; nothing for any other object.
fn unpacked_by_lopdf(doc: &Document, number: u32) -> usize {
    let streams = numbered(doc, number).filter_map(|(_, object)| object.as_stream().ok());
    let containers = streams.filter(|s| s.dict.has_type(b"ObjStm"));
    containers
        .map(
            |stream| match stream.decompressed_content_with_limit(MAX_CONTENT) {
                Ok(content) => price_of(&content),
                Err(_) => ODD_TABLE,
            },
        )
        .sum()
}

fn price_of(content: &[u8]) -> usize {
    content.len() / UNPACKED + words(content)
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
