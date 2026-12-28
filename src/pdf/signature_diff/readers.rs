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

use super::super::field_lock::Restriction;
use super::decrypted::{
    Texts, all_decrypted, is_container_encrypted, is_decrypted_alike, is_metadata_plain,
};
use super::held::held;
use super::roles::{Role, Roles};
use super::strict::{
    Body, Header, Length, Lexer, MAX_NUMBER, NOT_PLAIN, Plain, RawCr, Value, contains, is_space,
};
use super::table::{self, Entry, Table};
use super::usage::numbered;
use super::work::Work;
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
    if is_container_encrypted(doc) || !is_decrypted_alike(doc, bytes) {
        return Err(UNREAD);
    }
    let table = Table::read(bytes)?;
    // (lopdf may have "corrected" the place: over white space before `xref`, which PDFium goes over too.)
    let places = [Some(&table.start), table.chain.first()];
    if !places.contains(&Some(&doc.xref_start)) {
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

/// Whether PDFium opens the file by the same table as lopdf, and finds the same encryption or none: it makes the
/// table anew when one of the tables or the header of an object is odd, or when there are no pages
/// (chromium/8193, `CPDF_Parser::StartParseInternal`). Other objects may be written in any way.
pub fn opens_by_table(bytes: &[u8], doc: &Document) -> Plain {
    // (With `%PDF` at the start and `%PDF-` later the two count the places from different ones.)
    if !bytes.starts_with(b"%PDF-") {
        return Err(UNREAD);
    }
    let table = Table::read(bytes)?;
    if ![Some(&table.start), table.chain.first()].contains(&Some(&doc.xref_start)) {
        return Err("the end of the file names two cross-reference tables");
    }
    table.agrees_but_for_second(doc)?;
    // (`/Size` may be too small: PDFium takes the objects beyond it all the same.)
    for number in table.numbers() {
        if let Some(Entry::Normal(at, generation)) = table.get(number) {
            let header = object_at(bytes, at)?.1;
            if (header.number, header.generation) != (number, generation) {
                return Err("the cross-reference table leads to another object");
            }
        }
    }

    if let Some(state) = &doc.encryption_state {
        let (number, _) = state.encrypt_object_id().ok_or(UNREAD)?;
        let Some(Entry::Normal(at, _)) = table.get(number) else {
            return Err(UNREAD);
        };
        let (mut lexer, _) = object_at(bytes, at)?;
        // (lopdf does not follow a reference in there, PDFium does.)
        let handler = lexer.body(Length::Search)?;
        if handler.data.is_some() || handler.value.holds_reference() {
            return Err(NOT_PLAIN);
        }
        // Some objects PDFium does not decrypt: what it reads for `/ID`, and what the catalog names as the metadata
        // when these are not encrypted.
        let is_named = |value: &Value| matches!(value, Value::Simple);
        if !is_cipher_plain(&handler.value)
            || !handler.value.get(b"EncryptMetadata").is_none_or(is_named)
            || !(state.encrypt_metadata() || is_metadata_plain(doc))
            || table.identifier_refers
        {
            return Err("programs decrypt the objects of the file in different ways");
        }
    }
    let root = doc.trailer.get(b"Root").and_then(Object::as_reference);
    let root = root.map_err(|_| UNREAD)?;
    let catalog = doc.get_dictionary(root).map_err(|_| UNREAD)?;
    let pages = catalog.get(b"Pages").and_then(Object::as_reference);
    let pages = pages.map_err(|_| UNREAD)?;
    let node = doc.get_dictionary(pages).map_err(|_| UNREAD)?;
    // PDFium believes the number, up to a limit.
    let count = node.get(b"Count").and_then(Object::as_i64);
    if !count.is_ok_and(|count| (1..0xF_FFFF).contains(&count)) || !node.has(b"Kids") {
        return Err(NOT_PLAIN);
    }
    if ![root, pages].iter().all(|id| is_only_one(doc, &table, *id)) {
        return Err(UNREAD);
    }
    plain_objects(bytes, doc, &table, &[root.0, pages.0], RawCr::Anywhere)
}

fn object_at(bytes: &[u8], at: usize) -> Plain<(Lexer<'_>, Header)> {
    let mut lexer = Lexer::new(bytes, at, RawCr::Anywhere);
    lexer.skip_space();
    let header = lexer.header()?;
    Ok((lexer, header))
}

/// Whether both decrypt with the cipher the handler names. Both check the password with the key, so its length is the
/// same; but lopdf takes RC4 or nothing where it does not know the method, or where that is a text.
fn is_cipher_plain(handler: &Value) -> bool {
    let method: &[&[u8]] = match handler.get(b"V").and_then(Value::whole) {
        Some(1..=3) => return true,
        Some(4) => &[b"V2", b"AESV2"],
        Some(5) => &[b"AESV3"],
        _ => return false,
    };
    let (Some(Value::Name(streams)), Some(Value::Name(texts))) =
        (handler.get(b"StmF"), handler.get(b"StrF"))
    else {
        return false;
    };
    // (PDFium does not open a file with two different ones.)
    [streams, texts].into_iter().all(|name| {
        let filter = handler.get(b"CF").and_then(|all| all.get(name));
        let filter = filter.filter(|f| f.get(b"Type").is_none() || f.is_type(b"CryptFilter"));
        let used = filter.and_then(|filter| filter.get(b"CFM"));
        let is_known = used.is_some_and(|used| method.iter().any(|known| used.is_name(known)));
        name == b"Identity" || is_known
    })
}

/// What the table leads to under this number has the generation of the reference, and lopdf has nothing else there.
fn is_only_one(doc: &Document, table: &Table, id: ObjectId) -> bool {
    let is_same = match table.get(id.0) {
        Some(Entry::Normal(_, generation)) => generation == id.1,
        Some(Entry::Compressed(..)) => id.1 == 0,
        _ => false,
    };
    is_same && numbered(doc, id.0).count() == 1
}

/// [`plain_table`], and all objects of the file are written plainly.
pub fn plain_file(bytes: &[u8], doc: &Document) -> Plain<Table> {
    let table = plain_table(bytes, doc)?;
    let wanted: Vec<u32> = table.numbers().collect();
    plain_objects(bytes, doc, &table, &wanted, RawCr::Anywhere)?;
    Ok(table)
}

/// Checks that the part after `end`, where the signed revision ends, leaves no doubt about what
/// the file holds. `whole`: its table, of [`plain_file`]. The error says what is odd.
pub fn read_alike(
    bytes: &[u8],
    end: usize,
    signed: Side,
    full: Side,
    lock: &Restriction,
    whole: &Table,
    work: &mut Work,
) -> Plain<Update> {
    work.before_the_update(bytes, end, whole, full.doc)?;
    let before = plain_table(&bytes[..end], signed.doc)?;
    // The rest of the signed objects is in the whole file as well, byte for byte. What was compared
    // with something else must not have a CR lopdf takes for another character.
    let replaced = before.numbers().filter(|n| before.get(*n) != whole.get(*n));
    let replaced: HashSet<u32> = replaced.collect();
    let (held, named) = held(signed, full, lock, &replaced)?;
    let compared: Vec<u32> = before
        .numbers()
        .filter(|n| replaced.contains(n) || held.contains(n) || named.contains(n))
        .collect();
    let prefix = &bytes[..end];
    plain_objects(prefix, signed.doc, &before, &compared, RawCr::Nowhere)?;
    let of_names = compared.iter().copied().filter(|n| named.contains(n));
    all_decrypted(prefix, signed.doc, of_names, Texts::Names)?;
    // (Some programs do not encrypt the other texts of a signature.)
    let whole_ones = compared.iter().copied();
    let whole_ones = whole_ones.filter(|n| replaced.contains(n) || held.contains(n));
    all_decrypted(prefix, signed.doc, whole_ones, Texts::All)?;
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
    // (The same objects that must not have a CR.)
    let added = update.objects.keys().copied();
    all_decrypted(
        bytes,
        full.doc,
        added.filter(|n| !is_silent(signed, full, *n)),
        Texts::All,
    )?;
    Ok(update)
}

pub(super) fn length_in(doc: &Document) -> impl Fn(u32, u16) -> Option<usize> + '_ {
    |number, _| {
        let (_, length) = numbered(doc, number).next()?;
        usize::try_from(length.as_i64().ok()?).ok()
    }
}

/// Reads these objects of the table at their places. `raw_cr` is for them, not for others in the same
/// object stream.
fn plain_objects(
    bytes: &[u8],
    doc: &Document,
    table: &Table,
    wanted: &[u32],
    raw_cr: RawCr,
) -> Plain {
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
        let mut lexer = Lexer::new(bytes, at, raw_cr);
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
            let numbers: HashSet<u32> = named.iter().map(|m| m.0).collect();
            let ids = container(doc, number, &body.value, |n| {
                if numbers.contains(&n) {
                    raw_cr
                } else {
                    RawCr::Anywhere
                }
            })?;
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
/// list, lopdf by the number. Every object starts and ends where the list says. `raw_cr`: for the
/// object with a number.
fn container(
    doc: &Document,
    id: u32,
    dictionary: &Value,
    raw_cr: impl Fn(u32) -> RawCr,
) -> Plain<Vec<u32>> {
    // (From lopdf, because it may have been encrypted.)
    let Some((_, Object::Stream(stream))) = numbered(doc, id).next() else {
        return Err(ODD_CONTAINER);
    };
    let entry = |key: &[u8]| dictionary.get(key).and_then(Value::whole);
    let (Some(count), Some(first)) = (entry(b"N"), entry(b"First")) else {
        return Err(ODD_CONTAINER);
    };
    let content = table::unpacked(dictionary, &stream.content, None)?;
    let mut list = Lexer::new(
        content.get(..first).ok_or(ODD_CONTAINER)?,
        0,
        RawCr::Anywhere,
    );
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
    for (place, (number, start)) in members.iter().enumerate() {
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
        let mut lexer = Lexer::new(&content[..end], *start, raw_cr(*number));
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
    let table_before = table::section(bytes, signed.doc.xref_start, RawCr::InId)?;
    let mut update = Update::default();
    let mut generations: HashMap<u32, u16> = HashMap::new();
    let mut lexer = Lexer::new(bytes, end, RawCr::Nowhere);
    loop {
        lexer.raw_cr = RawCr::Nowhere;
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
                let between = |section: &usize| bytes.get(start as usize..*section);
                let named = update.sections.last().and_then(between);
                let named = named.is_some_and(|gap| gap.iter().all(|b| is_space(*b)));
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
                lexer.at = add_section(bytes, at, &table_before, full, &mut update)?;
            }
            Some(b'0'..=b'9') => {
                let header = lexer.header()?;
                let last = generations.insert(header.number, header.generation);
                if last.is_some_and(|last| last != header.generation) {
                    return Err("an object after the signature has two generations");
                }
                let number = header.number;
                let is_table = full.usage.roles((number, 0)) == Roles::default()
                    && numbered(signed.doc, number).next().is_none()
                    && whole.chain.contains(&header.offset);
                lexer.raw_cr = if is_table {
                    in_trailer(full)
                } else {
                    RawCr::anywhere_if(is_silent(signed, full, number))
                };
                let body = object(&mut lexer, header, full.doc, whole)?;
                let sides = (signed, full);
                add_object(
                    bytes,
                    header,
                    &body,
                    &table_before,
                    (sides, whole),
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

/// Whether a CR may be written as it is in a string of this object, though lopdf reads another
/// character: only when no text of the object is looked at or compared with anything. It is a new
/// dictionary or stream that is a comment, a look, a signature, validation data ... and nothing
/// else. A field has a name, which a lock may name, and the document information is compared with that
/// of another object.
fn is_silent(signed: Side, full: Side, number: u32) -> bool {
    const SILENT: Roles = Roles::of(&[
        Role::Annot,
        Role::Look,
        Role::Value,
        Role::Part,
        Role::Dss,
        Role::Metadata,
    ]);
    let mut now = numbered(full.doc, number);
    numbered(signed.doc, number).next().is_none()
        && full.usage.roles((number, 0)).within(SILENT)
        && matches!(
            now.next(),
            Some((_, Object::Dictionary(_) | Object::Stream(_)))
        )
        && now.next().is_none()
}

/// The identifiers in a trailer may hold any byte. Without encryption nothing depends on them; the rest
/// of the trailer (`/Info` may be written into it) is compared.
fn in_trailer(full: Side) -> RawCr {
    if full.doc.encryption_state.is_none() {
        RawCr::InId
    } else {
        RawCr::Nowhere
    }
}

/// (A classic table and a cross-reference stream may follow each other: `table.rs` goes over them as
/// PDFium does.)
fn add_section(
    bytes: &[u8],
    at: usize,
    before: &table::Section,
    full: Side,
    update: &mut Update,
) -> Plain<usize> {
    let section = table::section(bytes, at, in_trailer(full))?;
    if section.hybrid.is_some() || section.root != before.root {
        return Err("a cross-reference table after the signature is not plain");
    }
    // PDFium takes it from an older trailer when the newest one has none.
    if section.information && !full.doc.trailer.has(b"Info") {
        return Err("the last trailer forgets the document information");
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
    ((signed, full), whole): ((Side, Side), &Table),
    update: &mut Update,
) -> Plain {
    let at = header.offset;
    let is_stream = body.data.is_some();
    if is_stream && body.value.is_type(b"XRef") {
        add_section(bytes, at, before, full, update)?;
    }
    if is_stream && body.value.is_type(b"ObjStm") {
        // PDFium does not take a number for an object again that was an object stream once.
        let is_new = whole.get(header.number) == Some(Entry::Normal(at, 0))
            && !update.objects.contains_key(&header.number);
        if !is_new {
            return Err(NOT_NAMED);
        }
        for number in container(full.doc, header.number, &body.value, |n| {
            RawCr::anywhere_if(is_silent(signed, full, n))
        })? {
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
