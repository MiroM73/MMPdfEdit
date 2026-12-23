//! Whether lopdf, which compares the revisions, and PDFium, which draws the pages, read the same
//! file (#173). lopdf mends a cross-reference table that is a little wrong, PDFium throws it away and
//! collects the objects itself; where something is ambiguous each takes another way. A forger can use
//! that to show one file and have another one compared. So nothing is emulated here beyond the table
//! (`table.rs`): the file has to be written plainly (`strict.rs`), the part after the signature byte
//! by byte. Anything else means the comparison proves nothing.
//!
//! What was added:
//! * is a row of complete objects, tables, `startxref` with `%%EOF`, comments and white space;
//! * has every object at the place the table names, the last of its number, with one generation;
//! * has no `endstream` or `endobj` in the data of a stream, so that a program that collects the
//!   objects itself finds the same ones;
//! * has every table in the chain, in the order of the file, after the one that was signed.

use std::collections::{HashMap, HashSet};

use lopdf::{Document, Object, ObjectId};

use super::strict::{Body, Header, Length, Lexer, MAX_NUMBER, Plain, Value, contains, is_space};
use super::table::{self, Entry, Table};
use super::usage::numbered;
use super::{Side, is_structure};

const UNREAD: &str = "an object of the file could not be read";
const ODD_CONTAINER: &str = "an object stream does not hold what the table says";
const ODD_UPDATE: &str = "what follows the signed part is not written plainly";
const NOT_NAMED: &str = "an object after the signature is not the one the table names";

/// What the part after the signed revision holds.
#[derive(Default)]
pub struct Update {
    /// Where the last definition of every number is; for an object in an object stream the place of
    /// the stream.
    objects: HashMap<u32, usize>,
    /// The places of the cross-reference sections.
    sections: Vec<usize>,
    /// Where the revisions end.
    ends: Vec<usize>,
}

impl Update {
    /// The end of the revision that wrote the object as it is now.
    pub fn revision_of(&self, id: ObjectId) -> Option<usize> {
        let at = self.objects.get(&id.0)?;
        self.ends.iter().copied().find(|end| end > at)
    }
}

/// The table of one file, which lopdf and PDFium must agree about, and no object of it lost (lopdf
/// leaves out what it cannot parse, PDFium is less strict).
pub fn plain_table(bytes: &[u8], doc: &Document) -> Plain<Table> {
    if doc.xref_recovery.is_some() {
        return Err("the place of the cross-reference table was corrected");
    }
    let table = Table::read(bytes)?;
    if table.chain.first() != Some(&doc.xref_start) {
        return Err("the end of the file names two cross-reference tables");
    }
    table.agrees(doc)?;
    // lopdf takes this one out itself.
    let state = doc.encryption_state.as_ref();
    let encryption = state.and_then(|s| s.encrypt_object_id()).map(|id| id.0);
    let mut top = 0;
    for number in table.numbers() {
        let id = match table.get(number) {
            Some(Entry::Normal(_, generation)) => (number, generation),
            Some(_) => (number, 0),
            None => continue,
        };
        let deleted = matches!(
            doc.reference_table.get(number),
            None | Some(lopdf::xref::XrefEntry::Free | lopdf::xref::XrefEntry::UnusableFree)
        );
        if deleted {
            continue;
        }
        top = top.max(number);
        if !doc.objects.contains_key(&id) && encryption != Some(number) {
            return Err(UNREAD);
        }
    }
    // Some programs forget the objects from `/Size` on.
    let size = doc.trailer.get(b"Size").and_then(Object::as_i64);
    if size.is_ok_and(|size| size <= i64::from(top)) {
        return Err("the cross-reference table is larger than it says");
    }
    Ok(table)
}

/// [`plain_table`], and all objects of the file are written plainly.
pub fn plain_file(bytes: &[u8], doc: &Document) -> Plain<Table> {
    let table = plain_table(bytes, doc)?;
    let wanted: Vec<u32> = table.numbers().collect();
    plain_objects(bytes, doc, &table, &wanted)?;
    Ok(table)
}

/// Checks that the part after `end`, where the signed revision ends, leaves no doubt about what
/// the file holds. `whole`: its table, of [`plain_file`]. The error says what is odd.
pub fn read_alike(
    bytes: &[u8],
    end: usize,
    signed: Side,
    full: Side,
    whole: &Table,
) -> Plain<Update> {
    let before = plain_table(&bytes[..end], signed.doc)?;
    // The rest of the signed objects is in the whole file as well.
    let replaced: Vec<u32> = before
        .numbers()
        .filter(|n| before.get(*n) != whole.get(*n))
        .collect();
    plain_objects(&bytes[..end], signed.doc, &before, &replaced)?;
    // An object the later part deletes is still there for PDFium. It must be the signed one.
    let lost = |number: u32| {
        full.usage.reaches((number, 0)) && numbered(full.doc, number).next().is_none()
    };
    let differs = |number: u32| {
        whole
            .get(number)
            .is_some_and(|e| before.get(number) != Some(e))
    };
    if whole.numbers().any(|n| differs(n) && lost(n)) {
        return Err("a deleted object is still used");
    }
    let update = read_update(bytes, end, signed, full, whole)?;
    // The chain is the sections of the update, the newest first, and then the signed ones.
    let added = whole.chain.len().checked_sub(before.chain.len());
    let chained = added.is_some_and(|added| {
        whole.chain[added..] == before.chain
            && whole.chain[..added].iter().rev().eq(&update.sections)
    });
    if !chained {
        return Err("a cross-reference table after the signature is not used");
    }
    for (number, at) in &update.objects {
        let named = match whole.get(*number) {
            Some(Entry::Normal(place, _)) => place == *at,
            Some(Entry::Compressed(container, _)) => update.objects.get(&container) == Some(at),
            Some(Entry::Free(_)) | None => !full.usage.reaches((*number, 0)),
        };
        // (Deleted later: the place is still noted.)
        if !named {
            return Err(NOT_NAMED);
        }
    }
    Ok(update)
}

fn length_in(doc: &Document) -> impl Fn(u32, u16) -> Option<usize> + '_ {
    |number, _| {
        let (_, length) = numbered(doc, number).next()?;
        usize::try_from(length.as_i64().ok()?).ok()
    }
}

/// Reads these objects of the table at their places.
fn plain_objects(bytes: &[u8], doc: &Document, table: &Table, wanted: &[u32]) -> Plain {
    let length = length_in(doc);
    let mut direct = HashSet::new();
    let mut members: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
    for number in wanted {
        match table.get(*number) {
            Some(Entry::Normal(at, generation)) => {
                direct.insert((*number, at, generation));
            }
            Some(Entry::Compressed(container, index)) => {
                members.entry(container).or_default().push((*number, index));
                if let Some(Entry::Normal(at, generation)) = table.get(container) {
                    direct.insert((container, at, generation));
                }
            }
            _ => {}
        }
    }
    let mut read = 0;
    for (number, at, generation) in direct {
        let mut lexer = Lexer::new(bytes, at, true);
        lexer.skip_space();
        let header = lexer.header()?;
        if (header.number, header.generation) != (number, generation) {
            return Err("the cross-reference table leads to another object");
        }
        let body = lexer.body(Length::Of(&length))?;
        read += lexer.at - at - body.data.as_ref().map_or(0, ExactSizeIterator::len);
        if read > 2 * bytes.len() {
            return Err("the objects of the file lie in one another");
        }
        let named = members.get(&number).map_or(&[][..], Vec::as_slice);
        if body.value.is_type(b"ObjStm") {
            let ids = container(doc, number, &body.value, true)?;
            let fits = |(id, index): &(u32, u32)| ids.get(*index as usize) == Some(id);
            if !named.iter().all(fits) {
                return Err(ODD_CONTAINER);
            }
        } else if !named.is_empty() {
            return Err(ODD_CONTAINER);
        }
    }
    Ok(())
}

/// The numbers an object stream holds, in the order of its list: PDFium goes by the place in the
/// list, lopdf by the number. Every object starts and ends where the list says. `signed`: it is in
/// the part that was signed.
fn container(doc: &Document, id: u32, dictionary: &Value, signed: bool) -> Plain<Vec<u32>> {
    // (From lopdf, because it may have been encrypted.)
    let Some((_, Object::Stream(stream))) = numbered(doc, id).next() else {
        return Err(ODD_CONTAINER);
    };
    let entry = |key: &[u8]| dictionary.get(key).and_then(Value::whole);
    let (Some(count), Some(first)) = (entry(b"N"), entry(b"First")) else {
        return Err(ODD_CONTAINER);
    };
    let content = table::unpacked(dictionary, &stream.content, None)?;
    let mut list = Lexer::new(content.get(..first).ok_or(ODD_CONTAINER)?, 0, signed);
    let mut members: Vec<(u32, usize)> = Vec::new();
    list.skip_space();
    while list.peek().is_some() {
        let id = list.digits().map_err(|_| ODD_CONTAINER)?;
        list.space().map_err(|_| ODD_CONTAINER)?;
        let at = list.digits().map_err(|_| ODD_CONTAINER)?;
        list.skip_space();
        if !(1..=u64::from(MAX_NUMBER)).contains(&id) {
            return Err(ODD_CONTAINER);
        }
        members.push((id as u32, first + at as usize));
    }
    let once: HashSet<u32> = members.iter().map(|m| m.0).collect();
    if members.len() != count || once.len() != count {
        return Err(ODD_CONTAINER);
    }
    let mut before = first;
    for (place, (_, start)) in members.iter().enumerate() {
        let end = members.get(place + 1).map_or(content.len(), |next| next.1);
        let gap = content.get(before..*start).ok_or(ODD_CONTAINER)?;
        // (Only before the first one.)
        if end <= *start || end > content.len() || !gap.iter().all(|b| is_space(*b)) {
            return Err(ODD_CONTAINER);
        }
        // The last character of one object and the first of the next must not make one word.
        let apart = |at: usize| {
            content
                .get(at)
                .is_none_or(|b| is_space(*b) || b"()<>[]/".contains(b))
        };
        if !apart(end) && !apart(end - 1) {
            return Err(ODD_CONTAINER);
        }
        let mut lexer = Lexer::new(&content[..end], *start, signed);
        let value = lexer.value()?;
        lexer.skip_space();
        if lexer.at != end || matches!(value, Value::Reference(..)) {
            return Err(ODD_CONTAINER);
        }
        before = end;
    }
    Ok(members.into_iter().map(|m| m.0).collect())
}

/// Reads everything after `end`, byte by byte.
fn read_update(bytes: &[u8], end: usize, signed: Side, full: Side, whole: &Table) -> Plain<Update> {
    let line_end = |b: Option<&u8>| matches!(b, Some(b'\r' | b'\n'));
    if !line_end(bytes.get(end)) && !line_end(bytes[..end].last()) {
        return Err(ODD_UPDATE);
    }
    let table_before = table::section(bytes, signed.doc.xref_start, true)?;
    let mut update = Update::default();
    let mut generations: HashMap<u32, u16> = HashMap::new();
    let mut lexer = Lexer::new(bytes, end, false);
    loop {
        lexer.skip_space();
        let at = lexer.at;
        match lexer.peek() {
            None => break,
            Some(b'%') => {
                let line = bytes[at..]
                    .iter()
                    .take_while(|b| !line_end(Some(b)))
                    .count();
                if contains(&bytes[at..at + line], b"startxref") {
                    return Err(ODD_UPDATE);
                }
                lexer.at += line;
            }
            Some(b's') => {
                lexer.expect(b"startxref")?;
                lexer.space()?;
                let start = lexer.digits()?;
                lexer.space()?;
                let named = update.sections.last().is_some_and(|s| *s as u64 == start);
                if !named || !bytes[lexer.at..].starts_with(b"%%EOF") {
                    return Err(ODD_UPDATE);
                }
                lexer.at += 5;
                if lexer.peek().is_some_and(|b| !is_space(b)) {
                    return Err(ODD_UPDATE);
                }
                update.ends.push(lexer.at);
            }
            Some(b'x') => {
                lexer.at = add_section(bytes, at, &table_before, &mut update)?;
            }
            Some(b'0'..=b'9') => {
                let header = lexer.header()?;
                let last = generations.insert(header.number, header.generation);
                if last.is_some_and(|last| last != header.generation) {
                    return Err("an object after the signature has two generations");
                }
                let body = object(&mut lexer, header, full.doc, whole)?;
                add_object(
                    bytes,
                    header,
                    &body,
                    &table_before,
                    (full, whole),
                    &mut update,
                )?;
            }
            Some(_) => return Err(ODD_UPDATE),
        }
    }
    // The last thing is `startxref`, for every section one.
    let last = update.ends.last().copied().unwrap_or_default();
    let open = update
        .objects
        .values()
        .chain(&update.sections)
        .any(|at| *at > last);
    if open || update.ends.len() != update.sections.len() {
        return Err(ODD_UPDATE);
    }
    Ok(update)
}

fn add_section(
    bytes: &[u8],
    at: usize,
    before: &table::Section,
    update: &mut Update,
) -> Plain<usize> {
    let section = table::section(bytes, at, false)?;
    if section.is_stream != before.is_stream {
        return Err("tables and streams of cross-references are mixed");
    }
    if section.hybrid.is_some() || section.root != before.root {
        return Err("a cross-reference table after the signature is not plain");
    }
    update.sections.push(at);
    Ok(section.end)
}

/// What follows the header.
fn object(lexer: &mut Lexer, header: Header, doc: &Document, whole: &Table) -> Plain<Body> {
    let length = length_in(doc);
    let is_last = whole.get(header.number) == Some(Entry::Normal(header.offset, header.generation));
    let body = lexer.body(if is_last {
        Length::Of(&length)
    } else {
        Length::Search
    })?;
    let data = body.data.clone().unwrap_or_default();
    if table::has_end(&lexer.bytes[data]) {
        return Err("the data of a stream looks like the end of an object");
    }
    Ok(body)
}

fn add_object(
    bytes: &[u8],
    header: Header,
    body: &Body,
    before: &table::Section,
    (full, whole): (Side, &Table),
    update: &mut Update,
) -> Plain {
    let at = header.offset;
    let is_stream = body.data.is_some();
    if is_stream && body.value.is_type(b"XRef") {
        add_section(bytes, at, before, update)?;
    }
    if is_stream && body.value.is_type(b"ObjStm") {
        // PDFium does not take a number for an object again that was an object stream once.
        let is_new = whole.get(header.number) == Some(Entry::Normal(at, 0))
            && !update.objects.contains_key(&header.number);
        if !is_new {
            return Err(NOT_NAMED);
        }
        for number in container(full.doc, header.number, &body.value, false)? {
            update.objects.insert(number, at);
        }
    }
    update.objects.insert(header.number, at);
    Ok(())
}

/// The new objects the trailer does not lead to (#212), without the tables and object streams the
/// file is read with. (`null` is the same as no object; a number is the
/// `/Length` of a stream, which was checked.)
pub fn orphans(signed: Side, full: Side, whole: &Table) -> Vec<ObjectId> {
    let containers: HashSet<u32> = whole
        .numbers()
        .filter_map(|n| match whole.get(n) {
            Some(Entry::Compressed(container, _)) => Some(container),
            _ => None,
        })
        .collect();
    let chain: HashSet<usize> = whole.chain.iter().copied().collect();
    let used = |id: ObjectId| {
        containers.contains(&id.0)
            || matches!(whole.get(id.0), Some(Entry::Normal(at, _)) if chain.contains(&at))
    };
    let new = full.doc.objects.iter().filter(|(id, object)| {
        !matches!(object, Object::Null | Object::Integer(_))
            && numbered(signed.doc, id.0).next().is_none()
            && !full.usage.reaches(**id)
            && !(is_structure(object) && used(**id))
    });
    new.map(|(id, _)| *id).collect()
}
