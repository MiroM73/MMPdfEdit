//! The cross-reference table PDFium makes of a file (#173), worked out from the bytes and held
//! against the one lopdf read. PDFium (chromium/8193, `CPDF_Parser::LoadAllCrossRefTablesAndStreams`)
//! goes over the sections in an order of its own, never frees an object of a classic table, and does
//! not take an entry with a lower generation or one that turns an object stream into something else.
//! Where a section is odd it throws everything away and collects the objects itself, so any oddity
//! ends here.

use std::collections::{HashMap, HashSet};
use std::io::Read;

use lopdf::Document;
use lopdf::xref::XrefEntry;

use super::strict::{Length, Lexer, MAX_NUMBER, Plain, RawCr, Value, contains, is_space};

const ODD: &str = "a cross-reference table is not plain";
pub(super) const DIFFERENT: &str = "programs read another cross-reference table";
/// How far from the end PDFium looks for `startxref`.
const START_WINDOW: usize = 4096;
/// The largest unpacked cross-reference or object stream (lopdf has the same bound).
pub(super) const MAX_CONTENT: usize = lopdf::DEFAULT_MAX_DECOMPRESSED_SIZE;

/// The entries of all sections together; sections that lie in one another could hold more than the
/// file has bytes.
const MAX_ENTRIES: usize = 4_000_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Entry {
    /// With its generation, from a cross-reference stream.
    Free(u16),
    Normal(usize, u16),
    Compressed(u32, u32),
}

pub(super) struct Section {
    /// Where it starts, after white space.
    pub at: usize,
    is_stream: bool,
    /// The first of two tables may be without one.
    pub root: Option<(u32, u16)>,
    /// `/XRefStm`: a second table for newer readers.
    pub hybrid: Option<usize>,
    /// The trailer has `/Encrypt`, `/Info`.
    encrypted: bool,
    /// ... and it is not `null`, which is the same as none.
    names_encryption: bool,
    pub information: bool,
    /// `/ID` is or holds a reference.
    identifier_refers: bool,
    prev: Option<usize>,
    size: u32,
    /// The numbers with their entries, by range.
    ranges: Vec<(u32, Vec<Option<Entry>>)>,
    /// Where it ends in the file.
    pub end: usize,
}

/// One object as PDFium notes it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Known {
    entry: Entry,
    generation: u16,
    is_container: bool,
}

const UNKNOWN: Known = Known {
    entry: Entry::Free(0),
    generation: 0,
    is_container: false,
};

#[derive(Default)]
pub struct Table {
    known: HashMap<u32, Known>,
    last: u32,
    /// The place `startxref` names. White space may come before the table.
    pub(super) start: usize,
    /// Where the sections are, the newest first.
    pub(super) chain: Vec<usize>,
    /// The entries of all sections together.
    pub(super) rows: usize,
    /// The newest trailer has `/Encrypt`.
    pub(super) encrypted: bool,
    /// PDFium reads an object for `/ID`, before it knows the encryption.
    pub(super) identifier_refers: bool,
    /// The oldest section has a second table (`/XRefStm`), which PDFium does not read.
    lacks_second: bool,
}

/// The place `startxref` names, for the last one of the file.
fn start(bytes: &[u8]) -> Plain<usize> {
    const NO_START: &str = "the end of the file does not name one cross-reference table";
    let from = bytes.len().saturating_sub(START_WINDOW);
    let word = b"startxref";
    let last = bytes[from..].windows(word.len()).rposition(|w| w == word);
    let at = from + last.ok_or(NO_START)?;
    if at == 0 || !is_space(bytes[at - 1]) {
        return Err(NO_START);
    }
    // PDFium does not see one whose last letter is among the last eight bytes, and goes on to the one before.
    if at + word.len() + 8 > bytes.len() {
        return Err(NO_START);
    }
    let mut lexer = Lexer::new(bytes, at + word.len(), RawCr::Anywhere);
    lexer.space().map_err(|_| NO_START)?;
    let start = lexer.digits().map_err(|_| NO_START)? as usize;
    if (9..bytes.len()).contains(&start) {
        Ok(start)
    } else {
        Err(NO_START)
    }
}

/// The section at this place.
pub(super) fn section(bytes: &[u8], at: usize, raw_cr: RawCr) -> Plain<Section> {
    let mut lexer = Lexer::new(bytes, at, raw_cr);
    lexer.skip_space();
    let at = lexer.at;
    let section = if lexer.peek() == Some(b'x') {
        classic(&mut lexer)
    } else {
        stream(&mut lexer)
    }?;
    Ok(Section { at, ..section })
}

fn classic(lexer: &mut Lexer) -> Plain<Section> {
    lexer.expect(b"xref")?;
    lexer.space()?;
    let mut ranges = Vec::new();
    let mut next = 0;
    while lexer.peek().is_some_and(|b| b.is_ascii_digit()) {
        let first = lexer.digits()?;
        lexer.space()?;
        let count = lexer.digits()?;
        lexer.space()?;
        // Every number once.
        let size = (lexer.bytes.len() / 20) as u64;
        let is_beyond = first > u64::from(MAX_NUMBER) || first + count > u64::from(MAX_NUMBER) + 1;
        if first < next || count > size || is_beyond {
            return Err(ODD);
        }
        next = first + count;
        let mut entries = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let entry = lexer.bytes.get(lexer.at..lexer.at + 20).ok_or(ODD)?;
            entries.push(Some(classic_entry(entry).ok_or(ODD)?));
            lexer.at += 20;
        }
        ranges.push((first as u32, entries));
        lexer.skip_space();
    }
    lexer.expect(b"trailer")?;
    // (The identifiers of a signed trailer may hold any byte.)
    let trailer = lexer.value()?;
    let mut section = of_trailer(&trailer)?;
    section.ranges = ranges;
    section.end = lexer.at;
    // With the word `stream` after it, also behind comments, it is no dictionary for PDFium.
    let mut rest = &lexer.bytes[lexer.at..];
    loop {
        rest = &rest[rest.iter().take_while(|b| is_space(**b)).count()..];
        if rest.first() != Some(&b'%') {
            break;
        }
        let comment = rest.iter().take_while(|b| !matches!(b, b'\r' | b'\n'));
        rest = &rest[comment.count()..];
    }
    let is_plain = rest.first().is_none_or(u8::is_ascii_digit)
        || rest.starts_with(b"startxref")
        || rest.starts_with(b"xref");
    if is_plain { Ok(section) } else { Err(ODD) }
}

/// `0000012345 00000 n` and two characters of white space.
fn classic_entry(entry: &[u8]) -> Option<Entry> {
    let number = |part: &[u8]| {
        let digits = part.iter().all(u8::is_ascii_digit);
        let text = std::str::from_utf8(part).ok().filter(|_| digits)?;
        text.parse::<usize>().ok()
    };
    let (offset, generation) = (number(&entry[..10])?, number(&entry[11..16])?);
    let spaces = [10, 16, 18, 19].iter().all(|at| is_space(entry[*at]));
    match entry[17] {
        b'f' if spaces => Some(Entry::Free(0)),
        b'n' if spaces => Some(Entry::Normal(offset, u16::try_from(generation).ok()?)),
        _ => None,
    }
}

/// What a trailer says, and the dictionary of a cross-reference stream.
fn of_trailer(trailer: &Value) -> Plain<Section> {
    let place = |key: &[u8]| match trailer.get(key) {
        None => Ok(None),
        // (Written by some programs for "none".)
        Some(Value::Integer(0)) => Ok(None),
        Some(value) => value.whole().map(Some).ok_or(ODD),
    };
    let size = trailer.get(b"Size").and_then(Value::whole).ok_or(ODD)?;
    let root = match trailer.get(b"Root") {
        Some(Value::Reference(number, generation)) => Some((*number, *generation)),
        Some(_) => return Err(ODD),
        None => None,
    };
    if size == 0 || size > MAX_NUMBER as usize + 1 {
        return Err(ODD);
    }
    Ok(Section {
        at: 0,
        is_stream: false,
        root,
        hybrid: place(b"XRefStm")?,
        encrypted: trailer.get(b"Encrypt").is_some(),
        names_encryption: trailer
            .get(b"Encrypt")
            .is_some_and(|value| !matches!(value, Value::Simple)),
        information: trailer.get(b"Info").is_some(),
        identifier_refers: trailer.get(b"ID").is_some_and(Value::holds_reference),
        prev: place(b"Prev")?,
        size: size as u32,
        ranges: Vec::new(),
        end: 0,
    })
}

fn stream(lexer: &mut Lexer) -> Plain<Section> {
    lexer.header()?;
    lexer.space().or_else(|e| match lexer.peek() {
        Some(b'<') => Ok(()),
        _ => Err(e),
    })?;
    // `/Length` has to be there itself: the table that would lead to it is this one.
    let body = lexer.body(Length::Of(&|_, _| None))?;
    let data = body.data.filter(|_| body.value.is_type(b"XRef"));
    let data = &lexer.bytes[data.ok_or(ODD)?];
    let dictionary = &body.value;
    let mut section = of_trailer(dictionary)?;
    if section.hybrid.is_some() {
        return Err(ODD);
    }
    let numbers = |value: &Value| match value {
        Value::Array(items) => items.iter().map(Value::whole).collect::<Option<Vec<_>>>(),
        _ => None,
    };
    let widths = dictionary.get(b"W").and_then(numbers).ok_or(ODD)?;
    let [kind, second, third] = widths[..] else {
        return Err(ODD);
    };
    if kind > 1 || !(1..=8).contains(&second) || third > 8 {
        return Err(ODD);
    }
    let width = kind + second + third;
    let index = match dictionary.get(b"Index") {
        None => vec![0, section.size as usize],
        Some(index) => numbers(index).filter(|i| i.len() % 2 == 0).ok_or(ODD)?,
    };
    let mut total = 0;
    let mut next = 0;
    for pair in index.chunks(2) {
        // Every number once, and no range PDFium would leave out.
        if pair[0] < next || pair[1] == 0 || pair[0] + pair[1] > MAX_NUMBER as usize + 1 {
            return Err(ODD);
        }
        next = pair[0] + pair[1];
        total += pair[1];
    }
    if total == 0 || total > MAX_ENTRIES {
        return Err(ODD);
    }
    let data = unpacked(dictionary, data, Some((width, total)))?;
    let mut rows = data.chunks_exact(width);
    let read = |part: &[u8]| part.iter().fold(0u64, |n, b| (n << 8) | u64::from(*b));
    for pair in index.chunks(2) {
        let mut entries = Vec::with_capacity(pair[1]);
        for _ in 0..pair[1] {
            let row = rows.next().ok_or(ODD)?;
            let (first, rest) = row.split_at(kind);
            let (a, b) = (read(&rest[..second]), read(&rest[second..]));
            let entry = match if kind == 0 { 1 } else { first[0] } {
                0 => u16::try_from(b).ok().map(Entry::Free),
                1 => {
                    let place = u32::try_from(a).map_err(|_| ODD)? as usize;
                    let generation = u16::try_from(b).map_err(|_| ODD)?;
                    Some(Entry::Normal(place, generation))
                }
                2 => {
                    let container = u32::try_from(a).ok().filter(|c| *c <= MAX_NUMBER);
                    let place = u16::try_from(b).map_err(|_| ODD)?;
                    Some(Entry::Compressed(container.ok_or(ODD)?, place.into()))
                }
                _ => return Err(ODD),
            };
            entries.push(entry);
        }
        section.ranges.push((pair[0] as u32, entries));
    }
    section.is_stream = true;
    section.end = lexer.at;
    Ok(section)
}

/// `/FlateDecode` or `[/FlateDecode]`.
fn is_flate(filter: &Value) -> bool {
    match filter {
        Value::Array(items) => matches!(&items[..], [one] if one.is_name(b"FlateDecode")),
        one => one.is_name(b"FlateDecode"),
    }
}

/// Whether a trailer of the file has `/Encrypt`, also the one of a second table (`/XRefStm`): PDFium puts them
/// all together. The tables are not unpacked. `lopdf_start`: where lopdf found the newest one.
pub(super) fn any_encrypted(bytes: &[u8], lopdf_start: usize) -> Plain<bool> {
    if start(bytes)? != lopdf_start {
        return Err(DIFFERENT);
    }
    let mut seen = HashSet::new();
    let mut read = 0;
    let mut open = vec![(lopdf_start, false)];
    while let Some((at, is_second)) = open.pop() {
        // Sections do not lie in one another, unless somebody wants them to be read for ever.
        if !seen.insert(at) || at >= bytes.len() || read > 2 * bytes.len() {
            return Err(ODD);
        }
        let mut lexer = Lexer::new(bytes, at, RawCr::Anywhere);
        lexer.skip_space();
        let trailer = if lexer.peek() == Some(b'x') {
            classic(&mut lexer)?
        } else {
            lexer.header()?;
            let dictionary = lexer.value()?;
            if !dictionary.is_type(b"XRef") {
                return Err(ODD);
            }
            of_trailer(&dictionary)?
        };
        if trailer.names_encryption {
            return Ok(true);
        }
        read += lexer.at - at;
        // (The `/Prev` of a second table is that of the first one, and nobody goes on from there.)
        if !is_second {
            open.extend(trailer.prev.map(|at| (at, false)));
            open.extend(trailer.hybrid.map(|at| (at, true)));
        }
    }
    Ok(false)
}

/// The content of a cross-reference stream (`rows`: the width and the number of its entries) or of an
/// object stream: not packed, or by Flate, with the usual predictors.
pub(super) fn unpacked(
    dictionary: &Value,
    data: &[u8],
    rows: Option<(usize, usize)>,
) -> Plain<Vec<u8>> {
    const PACKED: &str = "a stream of the structure is packed in an unusual way";
    if dictionary.get(b"F").is_some() || dictionary.get(b"DP").is_some() {
        return Err(PACKED);
    }
    // Both as they are or both as a list of one. PDFium leaves the parameters out when one is a list
    // and the other is not, and follows a reference; lopdf does it the other way round.
    let parms = match (dictionary.get(b"Filter"), dictionary.get(b"DecodeParms")) {
        (None, None) => return Ok(data.to_vec()),
        (Some(filter), None) if is_flate(filter) => None,
        (Some(filter @ Value::Name(_)), Some(parms @ Value::Dictionary(_))) if is_flate(filter) => {
            Some(parms)
        }
        (Some(filter @ Value::Array(_)), Some(Value::Array(parms))) if is_flate(filter) => {
            match &parms[..] {
                [parms @ Value::Dictionary(_)] => Some(parms),
                _ => return Err(PACKED),
            }
        }
        _ => return Err(PACKED),
    };
    let parm = |key: &[u8], usual: usize| match parms.and_then(|p| p.get(key)) {
        None => Ok(usual),
        Some(value) => value.whole().ok_or(PACKED),
    };
    let predictor = parm(b"Predictor", 1)?;
    let columns = parm(b"Columns", 1)?;
    if parm(b"Colors", 1)? != 1 || parm(b"BitsPerComponent", 8)? != 8 {
        return Err(PACKED);
    }
    let predicted = match (predictor, rows) {
        (1, _) => false,
        (10..=15, Some((width, _))) if columns == width => true,
        _ => return Err(PACKED),
    };
    let limit = rows.map_or(MAX_CONTENT, |(width, count)| {
        MAX_CONTENT.min((width + 1) * count + 64)
    });
    let mut out = Vec::new();
    let mut from = flate2::read::ZlibDecoder::new(data).take(limit as u64 + 1);
    from.read_to_end(&mut out).map_err(|_| PACKED)?;
    if out.len() > limit {
        return Err(PACKED);
    }
    if predicted {
        out = without_predictor(&out, columns).ok_or(PACKED)?;
    }
    Ok(out)
}

/// Undoes the PNG predictors for rows of single bytes.
fn without_predictor(data: &[u8], columns: usize) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::with_capacity(data.len());
    let mut above = vec![0; columns];
    for row in data.chunks(columns + 1) {
        let mut line = row[1..].to_vec();
        if line.len() != columns {
            return None;
        }
        for at in 0..columns {
            let left = if at > 0 { line[at - 1] } else { 0 };
            let add = match row[0] {
                0 => 0,
                1 => left,
                2 => above[at],
                _ => return None,
            };
            line[at] = line[at].wrapping_add(add);
        }
        out.extend_from_slice(&line);
        above = line;
    }
    Some(out)
}

impl Table {
    /// The table of a file, as PDFium has it after opening it.
    pub(super) fn read(bytes: &[u8]) -> Plain<Self> {
        if !bytes.starts_with(b"%PDF-") {
            return Err("the file does not start as a PDF does");
        }
        let mut table = Self::default();
        // The newest first.
        let mut sections: Vec<Section> = Vec::new();
        let mut seen = HashSet::new();
        let mut entries = 0;
        table.start = start(bytes)?;
        let mut next = Some(table.start);
        while let Some(at) = next {
            if !seen.insert(at) || at >= bytes.len() {
                return Err(ODD);
            }
            let section = section(bytes, at, RawCr::Anywhere)?;
            next = section.prev;
            entries += section.ranges.iter().map(|r| r.1.len()).sum::<usize>();
            // (Two sections with one second table would be read again and again.)
            if entries > MAX_ENTRIES || section.hybrid.is_some_and(|at| !seen.insert(at)) {
                return Err(ODD);
            }
            table.chain.push(section.at);
            sections.push(section);
        }
        if sections[0].root.is_none() {
            return Err(ODD);
        }
        // PDFium adds the entries the newest trailer lacks from the older ones, lopdf does not: one of
        // them would decrypt the file and the other would not.
        if !sections[0].encrypted && sections.iter().any(|s| s.encrypted) {
            return Err(DIFFERENT);
        }
        table.resize(sections[0].size);
        for section in sections.iter().filter(|s| s.is_stream) {
            table.add(section);
        }
        let mut oldest_first = sections.iter().rev();
        if let Some(oldest) = oldest_first.next().filter(|s| !s.is_stream) {
            table.add(oldest);
            table.starts_right(bytes)?;
        }
        for section in oldest_first {
            if let Some(at) = section.hybrid {
                let second = self::section(bytes, at, RawCr::Anywhere)?;
                entries += second.ranges.iter().map(|r| r.1.len()).sum::<usize>();
                if !second.is_stream || entries > MAX_ENTRIES {
                    return Err(ODD);
                }
                table.identifier_refers |= second.identifier_refers;
                table.add(&second);
            }
            table.add(section);
        }
        table.rows = entries;
        table.identifier_refers |= sections.iter().any(|s| s.identifier_refers);
        table.lacks_second = sections.last().is_some_and(|s| s.hybrid.is_some());
        table.encrypted = sections[0].encrypted;
        Ok(table)
    }

    fn resize(&mut self, size: u32) {
        if size > 0 {
            self.known.entry(size - 1).or_insert(UNKNOWN);
            self.last = self.last.max(size - 1);
        }
    }

    fn add(&mut self, section: &Section) {
        for (first, entries) in &section.ranges {
            if section.is_stream {
                self.resize((first + entries.len() as u32).max(self.last + 1));
            }
            for (number, entry) in (*first..).zip(entries) {
                if let Some(entry) = entry {
                    self.add_entry(number, *entry, section.is_stream);
                }
            }
        }
    }

    fn add_entry(&mut self, number: u32, entry: Entry, in_stream: bool) {
        match entry {
            // Without a generation nothing is noted.
            Entry::Free(_) if !in_stream => return,
            Entry::Compressed(container, _) if container > self.last => return,
            _ => {}
        }
        self.last = self.last.max(number);
        let known = self.known.entry(number).or_insert(UNKNOWN);
        match entry {
            Entry::Free(generation) => {
                known.generation = generation;
                known.entry = entry;
            }
            Entry::Normal(_, generation) => {
                if known.generation <= generation {
                    known.generation = generation;
                    known.entry = entry;
                }
            }
            Entry::Compressed(container, _) => {
                if known.generation == 0 && !known.is_container {
                    known.entry = entry;
                    self.known.entry(container).or_insert(UNKNOWN).is_container = true;
                }
            }
        }
    }

    /// The object with the lowest number is where the oldest table says: PDFium checks this one.
    fn starts_right(&self, bytes: &[u8]) -> Plain {
        let places = self.known.iter().filter_map(|(number, k)| match k.entry {
            Entry::Normal(0, _) | Entry::Free(_) => None,
            Entry::Normal(at, _) => Some((*number, at)),
            // (It would take the number of the container for a place.)
            Entry::Compressed(..) => Some((*number, usize::MAX)),
        });
        let Some((number, at)) = places.min() else {
            return Ok(());
        };
        let mut lexer = Lexer::new(bytes, at, RawCr::Anywhere);
        lexer.skip_space();
        match lexer.digits() {
            Ok(found) if found == u64::from(number) => Ok(()),
            _ => Err(DIFFERENT),
        }
    }

    /// What PDFium finds for the number: nothing, or a place.
    pub(super) fn get(&self, number: u32) -> Option<Entry> {
        let entry = self.known.get(&number)?.entry;
        (!matches!(entry, Entry::Free(_) | Entry::Normal(0, _))).then_some(entry)
    }

    pub(super) fn numbers(&self) -> impl Iterator<Item = u32> + '_ {
        self.known.keys().copied()
    }

    /// Whether lopdf goes by the same table. What it takes for deleted and PDFium does not is for
    /// the caller ([`Self::get`]).
    pub(super) fn agrees(&self, doc: &Document) -> Plain {
        self.agrees_except(doc, false)
    }

    /// The same, but PDFium need not know the objects of a second table it does not read.
    pub(super) fn agrees_but_for_second(&self, doc: &Document) -> Plain {
        self.agrees_except(doc, self.lacks_second)
    }

    fn agrees_except(&self, doc: &Document, may_lack: bool) -> Plain {
        for (&number, entry) in &doc.reference_table.entries {
            if may_lack && self.get(number).is_none() {
                continue;
            }
            let same = match *entry {
                XrefEntry::Normal { offset, generation } => match self.get(number) {
                    Some(entry) => entry == Entry::Normal(offset as usize, generation),
                    None => offset == 0,
                },
                XrefEntry::Compressed { container, index } => {
                    self.get(number) == Some(Entry::Compressed(container, index.into()))
                        && matches!(self.get(container), Some(Entry::Normal(..)))
                }
                XrefEntry::Free | XrefEntry::UnusableFree => true,
            };
            if !same {
                return Err(DIFFERENT);
            }
        }
        Ok(())
    }
}

/// Whether data that is not packed could end its stream early for a program that looks for the end
/// itself.
pub(super) fn has_end(data: &[u8]) -> bool {
    contains(data, b"endstream") || contains(data, b"endobj")
}
