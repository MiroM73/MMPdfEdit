//! Reads a file with lopdf, but not when its object streams would take too much memory (#240).
//!
//! lopdf makes values of about 120 bytes out of two characters, and bounds only what one stream unpacks to. An
//! allocation that fails ends the whole program, so what the object streams hold is counted before lopdf
//! makes values of it: the file is read twice, the first time by a filter that sees each stream before it is
//! taken apart, counts and drops it.
//!
//! A `/Length` may be in an object stream too, and lopdf reads that stream before any filter sees it. So the
//! file is counted with such lengths out of sight, and refused when nobody can say that lopdf will then read
//! what was counted.
//!
//! Not covered: large cross-reference streams (#241).

use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;
use std::sync::LazyLock;

use lopdf::xref::{XrefEntry, XrefRecovery};
use lopdf::{DEFAULT_MAX_DECOMPRESSED_SIZE, Document, LoadOptions, Object, ObjectId, Stream};
use regex::bytes::Regex;

/// Values in all object streams together, and one more for each byte of the file: large files may hold more.
/// One takes 120 bytes, and up to three times as much while a long list grows.
const MAX_VALUES: usize = 4_000_000;
/// An opened list or dictionary has room for a few values at once.
const OPENED: usize = 5;
/// So many characters are worth a value (texts, and the time to read blanks again and again).
const CHARACTERS: usize = 64;

thread_local! {
    /// What the streams of the file that is being counted may still hold; `None`: too much. (lopdf takes a
    /// plain function. It has to stay without its feature `rayon`, or it calls it on other threads.)
    static LEFT: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Reads a file as `Document::load_mem_with_options` does.
pub(super) fn load(bytes: &[u8], password: Option<&str>) -> lopdf::Result<Document> {
    let options = || LoadOptions {
        password: password.map(str::to_owned),
        ..LoadOptions::default()
    };
    if !may_have_object_streams(bytes) {
        return Document::load_mem_with_options(bytes, options());
    }
    check(bytes, options(), false).map_err(Refused::error)?;
    let doc = Document::load_mem_with_options(
        bytes,
        LoadOptions {
            filter: Some(keep),
            ..options()
        },
    )?;
    // With a filter lopdf does not look for objects the table misses. Then it may find other streams.
    let waits_for_password = doc.trailer.has(b"Encrypt");
    if waits_for_password
        || doc.xref_recovery == Some(XrefRecovery::Reconstructed)
        || has_page_tree(&doc)
    {
        return Ok(doc);
    }
    let rebuilt = LoadOptions {
        force_reconstruct: true,
        ..options()
    };
    match check(bytes, rebuilt, true) {
        Ok(()) => {
            drop(doc);
            Document::load_mem_with_options(bytes, options())
        }
        // lopdf cannot repair it either, and is content with what there is.
        Err(Refused::Unreadable(_)) => Ok(doc),
        Err(refused) => Err(refused.error()),
    }
}

/// Why a file is not read.
enum Refused {
    TooMuch,
    /// lopdf cannot read it.
    Unreadable(lopdf::Error),
}

impl Refused {
    fn error(self) -> lopdf::Error {
        match self {
            Self::TooMuch => lopdf::Error::InvalidObjectStream(
                "the object streams of the file hold too much".into(),
            ),
            Self::Unreadable(e) => e,
        }
    }
}

impl From<lopdf::Error> for Refused {
    fn from(e: lopdf::Error) -> Self {
        Self::Unreadable(e)
    }
}

/// Finds a name in all its spellings (`/F#69rst`).
fn name(name: &str) -> Regex {
    let letters = name
        .bytes()
        .map(|b| format!("(?:{}|(?i:#{b:x}))", b as char));
    Regex::new(&format!("(?-u)/{}", letters.collect::<String>())).expect("a fixed pattern")
}

/// An object stream with anything in it has a `/First`, also when the file is encrypted.
fn may_have_object_streams(bytes: &[u8]) -> bool {
    static FIRST: LazyLock<Regex> = LazyLock::new(|| name("First"));
    FIRST.is_match(bytes)
}

/// The lengths that are references: where the reference is, and the number of the object.
fn lengths_elsewhere(bytes: &[u8]) -> Result<Vec<(Range<usize>, u32)>, Refused> {
    static LENGTH: LazyLock<Regex> = LazyLock::new(|| name("Length"));
    let mut left = bytes.len().saturating_mul(8);
    let mut found = Vec::new();
    for name in LENGTH.find_iter(bytes) {
        let mut at = name.end();
        let mut blank = || {
            let from = at;
            while let Some(b) = bytes.get(at).filter(|_| left > 0) {
                match b {
                    b'%' => {
                        let rest = &bytes[at..];
                        let end = rest.iter().position(|b| b"\r\n".contains(b));
                        let end = end.unwrap_or(rest.len());
                        left = left.saturating_sub(end);
                        at += end;
                    }
                    0 | b'\t' | b'\n' | 12 | b'\r' | b' ' => {
                        left -= 1;
                        at += 1;
                    }
                    _ => break,
                }
            }
            let is_blank = at > from;
            let from = at;
            // (More digits are no number of an object, but zeros in front of it do not count.)
            while bytes.get(at).is_some_and(u8::is_ascii_digit) && left > 0 {
                left -= 1;
                at += 1;
            }
            let digits = std::str::from_utf8(&bytes[from..at]).ok();
            (
                is_blank,
                digits.and_then(|d| d.parse::<u32>().ok()),
                from..at,
            )
        };
        let (number, generation, end) = (blank(), blank(), blank());
        if let (true, Some(number), digits) = number
            && let (true, Some(_), _) = generation
            && end.2.is_empty()
            && bytes.get(end.2.end) == Some(&b'R')
        {
            found.push((digits.start..end.2.end + 1, number));
        }
        if left == 0 {
            return Err(Refused::TooMuch);
        }
    }
    Ok(found)
}

/// What stands for a length that is out of sight: a text, four characters or more. For the search lopdf makes in a
/// damaged file it has to begin with a digit and go on with something that is no end, as a reference does.
const HIDDEN: [[u8; 4]; 2] = [*b"(9\x01)", *b"<8 >"];

/// The file with a text instead of these references. Nothing moves.
fn without(bytes: &[u8], lengths: &[(Range<usize>, u32)], hidden: [u8; 4]) -> Vec<u8> {
    let [open, digit, fill, close] = hidden;
    let mut bytes = bytes.to_vec();
    for (at, _) in lengths {
        let place = &mut bytes[at.clone()];
        place.fill(fill);
        place[0] = open;
        place[1] = digit;
        // (Of the second kind a digit has to come after the blanks.)
        let last = place.len() - 1;
        if fill == b' ' {
            place[last - 1] = digit;
        }
        place[last] = close;
    }
    bytes
}

/// Whether the hidden text is in here.
fn has_hidden(bytes: &[u8]) -> bool {
    bytes
        .windows(4)
        .any(|w| w == b"(9\x01\x01" || w == b"(9\x01)")
}

/// The file as it can be counted: without the lengths that are in an object stream, because lopdf reads such a
/// stream before a filter sees it.
fn countable<'a>(bytes: &'a [u8], options: &LoadOptions) -> Result<Cow<'a, [u8]>, Refused> {
    let mut lengths = lengths_elsewhere(bytes)?;
    if lengths.is_empty() {
        return Ok(bytes.into());
    }
    // Without any of them no object stream is read for a length, and the table says which are in one.
    let read = |hidden| {
        let options = LoadOptions {
            filter: Some(|_, _| None),
            ..options.clone()
        };
        Document::load_mem_with_options(&without(bytes, &lengths, hidden), options)
    };
    let doc = read(HIDDEN[0])?;
    let is_packed = |doc: &Document, number: u32| {
        let entry = doc.reference_table.get(number);
        matches!(entry, Some(XrefEntry::Compressed { .. }))
    };
    // What looks like a length may be in the data of the table. Then each text gives another table.
    let is_same = read(HIDDEN[1]).is_ok_and(|other| rows(&other).eq(rows(&doc)));
    if !is_same {
        return Err(Refused::TooMuch);
    }
    lengths.retain(|l| is_packed(&doc, l.1));
    if lengths.is_empty() {
        return Ok(bytes.into());
    }
    // lopdf finds the streams of an encrypted file in two ways, and a filter sees only one of them. (The text
    // may also be in what makes the key.)
    if is_encrypted(&doc) {
        return Err(Refused::TooMuch);
    }
    Ok(without(bytes, &lengths, HIDDEN[0]).into())
}

/// The rows of the table: number, kind and what is in it.
fn rows(doc: &Document) -> impl Iterator<Item = (u32, u8, u32, u16)> + '_ {
    let entries = doc.reference_table.entries.iter();
    entries.map(|(number, entry)| match *entry {
        XrefEntry::Free => (*number, 0, 0, 0),
        XrefEntry::UnusableFree => (*number, 1, 0, 0),
        XrefEntry::Normal { offset, generation } => (*number, 2, offset, generation),
        XrefEntry::Compressed { container, index } => (*number, 3, container, index),
    })
}

/// Whether it is or was encrypted.
fn is_encrypted(doc: &Document) -> bool {
    doc.trailer.has(b"Encrypt") || doc.encryption_state.is_some()
}

/// Whether the object streams of the file hold a bearable number of values. `twice`: lopdf has another
/// document in memory meanwhile.
fn check(bytes: &[u8], options: LoadOptions, twice: bool) -> Result<(), Refused> {
    let countable = countable(bytes, &options)?;
    let all = MAX_VALUES.saturating_add(bytes.len());
    LEFT.set(Some(all));
    let read = Document::load_mem_with_options(
        &countable,
        LoadOptions {
            filter: Some(count),
            ..options
        },
    );
    let used = all - LEFT.take().ok_or(Refused::TooMuch)?;
    // lopdf keeps the streams it read for a length, and copies those of an encrypted file.
    let keeps = matches!(countable, Cow::Owned(_));
    let copies = 1 + usize::from(twice) + usize::from(keeps) + usize::from(is_encrypted(&read?));
    if used.saturating_mul(copies) > all {
        return Err(Refused::TooMuch);
    }
    Ok(())
}

fn count(_: ObjectId, object: &mut Object) -> Option<(ObjectId, Object)> {
    if let (Object::Stream(stream), Some(left)) = (object, LEFT.get())
        && stream.dict.has(b"First")
    {
        // The length of an object stream must not be in one, so nobody knows what is in this. And its data must
        // be what it is in the file.
        let is_hidden = matches!(stream.dict.get(b"Length"), Ok(Object::String(..)));
        let price = match is_hidden || has_hidden(&stream.content) {
            true => usize::MAX,
            false => price(stream, left),
        };
        LEFT.set(left.checked_sub(price));
    }
    None
}

/// Everything stays. (Only what comes out of an object stream is taken from the answer, never a stream.)
fn keep(id: ObjectId, object: &mut Object) -> Option<(ObjectId, Object)> {
    let same = match object {
        Object::Stream(_) => Object::Null,
        other => other.clone(),
    };
    Some((id, same))
}

/// As lopdf looks for it before it repairs a file.
fn has_page_tree(doc: &Document) -> bool {
    doc.catalog()
        .and_then(|catalog| catalog.get(b"Pages"))
        .and_then(Object::as_reference)
        .and_then(|root| doc.get_dictionary(root))
        .and_then(|root| root.get_deref(b"Kids", doc))
        .and_then(Object::as_array)
        .is_ok()
}

/// About how many values lopdf makes of an object stream; more than `limit` as soon as that is certain.
fn price(stream: &Stream, limit: usize) -> usize {
    // (Packed in a way lopdf does not know, or damaged: it takes nothing out of it.)
    let content = match stream.get_plain_content_with_limit(DEFAULT_MAX_DECOMPRESSED_SIZE) {
        Ok(content) => content,
        Err(lopdf::Error::Decompress(lopdf::DecompressError::MemoryLimitExceeded { .. })) => {
            return usize::MAX;
        }
        Err(_) => return 0,
    };
    let mut total = content.len() / CHARACTERS;
    let first = stream.dict.get(b"First").and_then(Object::as_i64);
    let first = first.ok().and_then(|first| usize::try_from(first).ok());
    let list = first.and_then(|first| content.get(..first));
    let (Some(first), Some(list)) = (first, list.and_then(|l| std::str::from_utf8(l).ok())) else {
        return total;
    };
    let mut words = list
        .split(['\r', '\n'])
        .flat_map(|line| {
            line.split('%')
                .next()
                .unwrap_or_default()
                .split_whitespace()
        })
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
            total += values(object, limit - total.min(limit));
        }
    }
    total
}

/// About how many values are in the object at the start of `bytes`, never less than lopdf makes; more than
/// `limit` as soon as that is certain.
fn values(bytes: &[u8], limit: usize) -> usize {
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
    count + at / CHARACTERS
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

#[cfg(test)]
#[path = "bounded_load_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "bounded_load_review_tests.rs"]
mod review_tests;
