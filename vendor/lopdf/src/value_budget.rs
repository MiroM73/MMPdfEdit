//! MM PdfEdit patch (see `PATCHES.md`): how many values the object streams of a file may hold together.
//!
//! A value takes about 120 bytes, and two characters are enough for one. The decompression limit bounds
//! what a single stream unpacks to, not what is made of it: several numbers of its list may lead to the same
//! place, and there may be many streams. So the values are counted before they are made.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::{Error, Result};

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
    let (mut at, mut count, mut depth) = (0, 0, 0usize);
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
            break;
        }
    }
    (count + at / CHARACTERS, at.min(bytes.len()))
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
