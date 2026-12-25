//! Reads a file with lopdf, but not when its object streams would take too much memory (#240).
//!
//! lopdf makes values of about 120 bytes out of two characters, and bounds only what one stream unpacks to. An
//! allocation that fails ends the whole program, so what the object streams hold is counted before lopdf
//! makes values of it: the file is read twice, the first time by a filter that sees each stream before it is
//! taken apart, counts and drops it.
//!
//! A `/Length` may be in an object stream too, and lopdf reads that stream before any filter sees it. So the
//! file is counted with such lengths out of sight.
//!
//! Not covered: large cross-reference streams (#241).

use std::cell::Cell;
use std::sync::LazyLock;

use lopdf::xref::{XrefEntry, XrefRecovery};
use lopdf::{DEFAULT_MAX_DECOMPRESSED_SIZE, Document, LoadOptions, Object, ObjectId, Stream};
use regex::bytes::Regex;

/// Values in all object streams together, about 1 GB, and one more for each byte of the file: large files
/// may hold more.
const MAX_VALUES: usize = 8_000_000;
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
    check(bytes, options())?;
    let doc = Document::load_mem_with_options(
        bytes,
        LoadOptions {
            filter: Some(keep),
            ..options()
        },
    )?;
    // With a filter lopdf does not look for objects the table misses. Then it may find other streams.
    let waits_for_password = doc.is_encrypted();
    if waits_for_password
        || doc.xref_recovery == Some(XrefRecovery::Reconstructed)
        || has_page_tree(&doc)
    {
        return Ok(doc);
    }
    drop(doc);
    check(
        bytes,
        LoadOptions {
            force_reconstruct: true,
            ..options()
        },
    )?;
    Document::load_mem_with_options(bytes, options())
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

fn too_much() -> lopdf::Error {
    lopdf::Error::InvalidObjectStream("the object streams of the file hold too much".into())
}

/// The lengths that are references: where the name ends, and the number of the object.
fn lengths_elsewhere(bytes: &[u8]) -> lopdf::Result<Vec<(usize, u32)>> {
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
            (is_blank, digits.and_then(|d| d.parse::<u32>().ok()), at)
        };
        let (number, generation, end) = (blank(), blank(), blank());
        if let (true, Some(number), _) = number
            && let (true, Some(_), _) = generation
            && bytes.get(end.2) == Some(&b'R')
        {
            found.push((name.end(), number));
        }
        if left == 0 {
            return Err(too_much());
        }
    }
    Ok(found)
}

/// The file with some of these lengths under another name ([`HIDDEN`]). Nothing moves.
fn without(bytes: &[u8], lengths: impl Iterator<Item = usize>) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    for end in lengths {
        // `h` or `#68`: the next letter.
        bytes[end - 1] += 1;
    }
    bytes
}

/// What `/Length` is called in [`without`].
const HIDDEN: &[u8] = b"Lengti";

/// Whether the object streams of the file hold a bearable number of values.
fn check(bytes: &[u8], options: LoadOptions) -> lopdf::Result<()> {
    let mut lengths = lengths_elsewhere(bytes)?;
    if !lengths.is_empty() {
        // Without any of them lopdf reads no object stream for a length, and its table says which are in one.
        let bytes = without(bytes, lengths.iter().map(|l| l.0));
        let options = LoadOptions {
            filter: Some(|_, _| None),
            ..options.clone()
        };
        let table = Document::load_mem_with_options(&bytes, options)?.reference_table;
        lengths.retain(|l| matches!(table.get(l.1), Some(XrefEntry::Compressed { .. })));
    }
    if lengths.is_empty() {
        return check_streams(bytes, options);
    }
    check_streams(&without(bytes, lengths.iter().map(|l| l.0)), options)
}

fn check_streams(bytes: &[u8], options: LoadOptions) -> lopdf::Result<()> {
    LEFT.set(Some(MAX_VALUES.saturating_add(bytes.len())));
    let read = Document::load_mem_with_options(
        bytes,
        LoadOptions {
            filter: Some(count),
            ..options
        },
    );
    let left = LEFT.take();
    if left.is_none() {
        return Err(too_much());
    }
    read.map(|_| ())
}

fn count(_: ObjectId, object: &mut Object) -> Option<(ObjectId, Object)> {
    if let (Object::Stream(stream), Some(left)) = (object, LEFT.get())
        && stream.dict.has(b"First")
    {
        // (The length of an object stream must not be in one, so nobody knows what is in this.)
        let price = match stream.dict.has(HIDDEN) {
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
                // lopdf reads `0+0.0true` as several values.
                let more = |b: &&u8| b"+-.tfn".contains(b);
                count += 1;
                if *b != b'/' {
                    count += word[1..].iter().filter(more).count();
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
