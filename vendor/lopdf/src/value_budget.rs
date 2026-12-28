//! MM PdfEdit patch (see `PATCHES.md`): how many values the object streams of a file may hold together.
//!
//! A value takes about 120 bytes, and two characters are enough for one. The decompression limit bounds
//! what a single stream unpacks to, not what is made of it: several numbers of its list may lead to the same
//! place, and there may be many streams. So the values are counted before they are made.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::{Error, Result, Stream};

/// An opened array or dictionary has room for a few values at once.
const OPENED: usize = 5;
/// So many characters are worth a value (texts, and the time to read blanks again and again).
const CHARACTERS: usize = 64;

/// What the object streams read by one [`Reader`](crate::Reader) may still hold.
#[derive(Debug)]
pub(crate) struct ValueBudget {
    limit: Option<usize>,
    left: AtomicUsize,
    exceeded: AtomicBool,
}

impl ValueBudget {
    pub(crate) fn new(limit: Option<usize>) -> Self {
        Self {
            limit,
            left: AtomicUsize::new(limit.unwrap_or(usize::MAX)),
            exceeded: AtomicBool::new(false),
        }
    }

    /// What is left for another reader of the same file; `None`: no limit.
    pub(crate) fn left(&self) -> Option<usize> {
        self.limit.map(|_| self.left.load(Ordering::Relaxed))
    }

    /// An error once there was too much, also when the reader went on without that stream.
    pub(crate) fn check(&self) -> Result<()> {
        if self.exceeded.load(Ordering::Relaxed) {
            return Err(Error::TooManyValues {
                limit: self.limit.unwrap_or(usize::MAX),
            });
        }
        Ok(())
    }

    /// Pays for the values in the unpacked content of an object stream, whose objects begin at `first`.
    /// After the first refusal everything is refused.
    pub(crate) fn pay(&self, content: &[u8], first: usize) -> Result<()> {
        self.check()?;
        let Some(left) = self.left() else {
            return Ok(());
        };
        let price = price(content, first, left);
        let paid = self
            .left
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| left.checked_sub(price));
        if paid.is_err() {
            self.exceeded.store(true, Ordering::Relaxed);
        }
        self.check()
    }
}

/// Most bytes of a row in a cross-reference stream: three fields of eight, and the predictor of the row.
const ROW: usize = 25;
/// Deflate makes at most about so many bytes out of one; LZW and the other simple filters fewer or as many.
const DEFLATE_RATIO: usize = 1400;

/// How many rows the cross-reference streams of a file may still have together. They are
/// counted before they are made.
#[derive(Debug)]
pub(crate) struct RowBudget {
    limit: Option<usize>,
    left: AtomicUsize,
    exceeded: AtomicBool,
}

impl RowBudget {
    pub(crate) fn new(limit: Option<usize>) -> Self {
        Self {
            limit,
            left: AtomicUsize::new(limit.unwrap_or(usize::MAX)),
            exceeded: AtomicBool::new(false),
        }
    }

    /// What is left for another reader of the same file; `None`: no limit.
    pub(crate) fn left(&self) -> Option<usize> {
        self.limit.map(|_| self.left.load(Ordering::Relaxed))
    }

    /// An error once there was too much, also when the reader went on without that stream.
    pub(crate) fn check(&self) -> Result<()> {
        if self.exceeded.load(Ordering::Relaxed) {
            return Err(self.refuse());
        }
        Ok(())
    }

    /// From now on everything is refused.
    pub(crate) fn refuse(&self) -> Error {
        self.exceeded.store(true, Ordering::Relaxed);
        Error::TooManyRows {
            limit: self.limit.unwrap_or(usize::MAX),
        }
    }

    /// To how many bytes a stream may unpack with the rows that are left; `None`: no limit.
    pub(crate) fn unpacked(&self) -> Option<usize> {
        self.left().map(|rows| rows.saturating_add(1).saturating_mul(ROW))
    }

    /// How many rows are at least needed for so many unpacked bytes.
    pub(crate) fn rows_in(bytes: usize) -> usize {
        bytes / ROW
    }

    /// Pays for so many rows, before any of them is made.
    pub(crate) fn pay(&self, rows: usize) -> Result<()> {
        self.check()?;
        if self.limit.is_none() {
            return Ok(());
        }
        self.left
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| left.checked_sub(rows))
            .map(|_| ())
            .map_err(|_| self.refuse())
    }

    /// Pays for a stream that could not be unpacked. Nobody knows how far that went, so it is the most its
    /// bytes can become, but no more than a quarter of the limit: a few damaged streams refuse no file.
    pub(crate) fn pay_failed(&self, stream: &Stream) -> Result<()> {
        // Several filters multiply, and Brotli has no bound worth the name.
        let bytes = match stream.filters().as_deref() {
            Ok([filter]) if *filter != b"BrotliDecode" => stream.content.len().saturating_mul(DEFLATE_RATIO),
            _ => usize::MAX,
        };
        self.pay(Self::rows_in(bytes).min(self.limit.unwrap_or(0) / 4))
    }
}

/// What the objects of the file itself may still take. In an ordinary
/// file they do not overlap.
#[derive(Debug)]
pub(crate) struct ByteBudget {
    limit: Option<usize>,
    /// What each place has paid, and what is left. An object may be read again (for a length, or by several
    /// numbers with one place), but no more than two copies of it are kept.
    state: Mutex<(HashMap<(usize, Part), usize>, usize)>,
    exceeded: AtomicBool,
    /// Held while a value without an end is parsed, which nobody can price: one at a time.
    unpriced: Mutex<()>,
}

/// What of an object is paid. Both parts for themselves: a reading may fail between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Part {
    Value,
    Content,
}

impl ByteBudget {
    pub(crate) fn new(limit: Option<usize>) -> Self {
        Self {
            limit,
            state: Mutex::new((HashMap::new(), limit.unwrap_or(usize::MAX))),
            exceeded: AtomicBool::new(false),
            unpriced: Mutex::new(()),
        }
    }

    /// What is left for another reader of the same file; `None`: no limit.
    pub(crate) fn left(&self) -> Option<usize> {
        self.limit.map(|_| self.state.lock().unwrap().1)
    }

    /// An error once there was too much, also when the reader went on without that object.
    pub(crate) fn check(&self) -> Result<()> {
        if self.exceeded.load(Ordering::Relaxed) {
            return Err(Error::ObjectsOverlap {
                limit: self.limit.unwrap_or(usize::MAX),
            });
        }
        Ok(())
    }

    /// Pays for a part of the object at `place`, less what this place has paid for it before.
    /// After the first refusal everything is refused.
    pub(crate) fn pay(&self, place: usize, part: Part, price: usize) -> Result<()> {
        self.check()?;
        if self.limit.is_none() {
            return Ok(());
        }
        let more = {
            let mut state = self.state.lock().unwrap();
            let paid = state.0.entry((place, part)).or_default();
            let more = price.saturating_sub(*paid);
            *paid += more;
            more
        };
        self.pay_again(more)
    }

    /// Pays the whole price, whatever was paid before.
    pub(crate) fn pay_again(&self, price: usize) -> Result<()> {
        self.check()?;
        if self.limit.is_some() {
            let left = &mut self.state.lock().unwrap().1;
            match left.checked_sub(price) {
                Some(rest) => *left = rest,
                None => self.exceeded.store(true, Ordering::Relaxed),
            }
        }
        self.check()
    }

    /// Pays for the value at the start of `value`, which belongs to the object at `place` and comes `header`
    /// bytes after it, before anything is made of it. `parse` reads the value, drops it and says how many
    /// bytes it took; it is asked only when the value has no end that can be found without parsing.
    /// `Ok(false)`: such a value, and it cannot be read.
    pub(crate) fn pay_value(
        &self, place: usize, header: usize, value: &[u8], parse: impl FnOnce() -> Option<usize>,
    ) -> Result<bool> {
        self.check()?;
        if self.limit.is_none() {
            return Ok(true);
        }
        let (count, length, ended) = measure(value, usize::MAX);
        // A bracket that is missing in a damaged object may be found in a later one, after many bytes.
        let ended = ended && !value[..length].windows(6).any(|word| word == b"endobj");
        let (count, length) = if ended {
            (count, length)
        } else {
            let _one = self.unpriced.lock().unwrap();
            match parse() {
                Some(length) => (measure(&value[..length], usize::MAX).0, length),
                None => return Ok(false),
            }
        };
        // Two characters are enough for a value.
        let price = header.saturating_add(length).max(count.saturating_mul(2));
        self.pay(place, Part::Value, price).map(|()| true)
    }
}

/// About how many values are made of an object stream; more than `limit` as soon as that is certain.
fn price(content: &[u8], first: usize, limit: usize) -> usize {
    let mut total = content.len() / CHARACTERS;
    let Some(list) = content.get(..first) else {
        return total;
    };
    if total > limit {
        return total;
    }
    let Ok(list) = std::str::from_utf8(list) else {
        return total;
    };
    // As `ObjectStream` reads it.
    let mut words = list
        .split(['\r', '\n'])
        .flat_map(|line| line.split('%').next().unwrap_or_default().split_whitespace())
        .map(|word| word.parse::<u32>().ok());
    // Each number is read by itself, also when several lead to the same place.
    while let (Some(number), Some(place)) = (words.next(), words.next()) {
        if total > limit {
            break;
        }
        total += 1;
        if let (Some(_), Some(place)) = (number, place)
            && let Some(object) = content.get(first.saturating_add(place as usize)..)
        {
            total += values(object, limit - total.min(limit)).0;
        }
    }
    total
}

/// About how many values are in the object at the start of `bytes`, never less than lopdf makes; more than
/// `limit` as soon as that is certain. And how many bytes it takes.
fn values(bytes: &[u8], limit: usize) -> (usize, usize) {
    let (count, length, _) = measure(bytes, limit);
    (count, length)
}

/// [`values`], and whether the object ends before `bytes` do.
fn measure(bytes: &[u8], limit: usize) -> (usize, usize, bool) {
    let (mut at, mut count, mut depth) = (0, 0, 0usize);
    let mut ended = false;
    while let Some(b) = bytes.get(at) {
        if count + at / CHARACTERS > limit {
            break;
        }
        let rest = &bytes[at..];
        at += match b {
            0 | b'\t' | b'\n' | 12 | b'\r' | b' ' => {
                at += 1;
                continue;
            }
            b'%' => {
                at += rest
                    .iter()
                    .position(|b| b"\r\n".contains(b))
                    .unwrap_or(rest.len());
                continue;
            }
            b'[' => {
                (count, depth) = (count + OPENED, depth + 1);
                1
            }
            b'<' if rest.starts_with(b"<<") => {
                (count, depth) = (count + OPENED, depth + 1);
                2
            }
            b']' => {
                depth = depth.saturating_sub(1);
                1
            }
            b'>' => {
                depth = depth.saturating_sub(1);
                rest.iter().take(2).take_while(|b| **b == b'>').count()
            }
            b'<' => {
                count += 1;
                rest.iter()
                    .position(|b| *b == b'>')
                    .map_or(rest.len(), |end| end + 1)
            }
            b'(' => {
                count += 1;
                text(rest)
            }
            _ => {
                let end = rest[1..]
                    .iter()
                    .position(|b| b"\0\t\n\x0c\r ()<>[]{}/%".contains(b));
                let word = &rest[..end.map_or(rest.len(), |end| end + 1)];
                // lopdf reads `0+0.0true1` as several values.
                let more = |pair: &&[u8]| {
                    b"+-.tfn".contains(&pair[1])
                        || (pair[1].is_ascii_digit() && pair[0].is_ascii_alphabetic())
                };
                count += 1;
                if *b != b'/' {
                    count += word.windows(2).filter(more).count();
                }
                word.len()
            }
        };
        if depth == 0 {
            // A reference is three words, and the first is a value too.
            ended = at < bytes.len();
            break;
        }
    }
    (count + at / CHARACTERS, at.min(bytes.len()), ended)
}

/// Whether the operands at the start of `bytes`, up to the next operator of a content stream, make at
/// most about `limit` values. (Of an inline image: the entries of its dictionary.)
pub(crate) fn operands_fit(mut bytes: &[u8], limit: usize) -> bool {
    let (mut total, mut image) = (0, false);
    while let Some(&b) = bytes.first() {
        let length = match b {
            0 | b'\t' | b'\n' | 12 | b'\r' | b' ' => 1,
            b'%' => bytes.iter().position(|b| b"\r\n".contains(b)).unwrap_or(bytes.len()),
            b'[' | b'<' | b'(' | b'/' => {
                let (count, length) = values(bytes, limit - total);
                total += count;
                length
            }
            // A number ends where the letters of an operator may follow without a blank.
            b'0'..=b'9' | b'+' | b'-' | b'.' => {
                let length = bytes
                    .iter()
                    .position(|b| !(b.is_ascii_digit() || b"+-.".contains(b)))
                    .unwrap_or(bytes.len());
                total += 1 + bytes[1..length].iter().filter(|b| b"+-.".contains(b)).count();
                length
            }
            _ => {
                let word: Option<&[u8]> = [&b"true"[..], b"false", b"null"]
                    .into_iter()
                    .find(|word| bytes.starts_with(word));
                match word {
                    Some(word) => {
                        total += 1;
                        word.len()
                    }
                    None if total == 0 && !image && bytes.starts_with(b"BI") => {
                        image = true;
                        2
                    }
                    // The dictionary of an inline image may hold references.
                    None if image && b == b'R' => 1,
                    None => break,
                }
            }
        };
        if total > limit {
            return false;
        }
        bytes = bytes.get(length..).unwrap_or_default();
    }
    true
}

/// The length of a text in parentheses.
fn text(bytes: &[u8]) -> usize {
    let (mut at, mut depth) = (0, 0usize);
    while let Some(b) = bytes.get(at) {
        at += if *b == b'\\' { 2 } else { 1 };
        match b {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            break;
        }
    }
    at.min(bytes.len())
}
