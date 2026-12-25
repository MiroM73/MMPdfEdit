//! Which object lopdf and PDFium take for a number, in a file with a signature (#236). lopdf stores an object by
//! the number in its header, whatever row of the table leads there, and forgets one a newer table marks as free.
//! PDFium goes by the row of the number and never frees an object of a classic table. So an update can give
//! lopdf a signed field without its lock, or none, while PDFium still has the signed one.
//!
//! An object lopdf has from another place is never ordinary. One it does not have counts only where a form or a
//! signature uses it: many programs free objects, and lopdf cannot read everything. Where the table is not plain
//! nobody knows what PDFium takes, and any sign of a lock in the file is enough.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use lopdf::xref::{XrefEntry, XrefRecovery};
use lopdf::{Document, Object, ObjectId, Stream};

use super::lost::{Reader, members_of};
use super::misread::{count_name, has_name};
use super::readers::length_in;
use super::roles::{Role, Roles, roles_of};
use super::strict::{Length, Lexer, RawCr, Value};
use super::table::{Entry, MAX_CONTENT, Table};
use super::usage::numbered;
use super::work::Work;

/// Where PDFium looks for an object.
enum Known {
    Nothing,
    /// The place of a row.
    At(usize),
    /// An object stream and the place in its list.
    In(u32, u32),
}

struct Taken<'a> {
    doc: &'a Document,
    bytes: &'a [u8],
    /// PDFium's table.
    table: Table,
    /// How many bytes may still be read: every row and object is looked at a few times. Rows and objects may lead into one another.
    left: usize,
    roles: OnceCell<Option<HashMap<u32, Roles>>>,
}

/// Whether lopdf has another object than PDFium, or none, where that may hide a lock.
pub(super) fn takes_another(doc: &Document, bytes: &[u8]) -> bool {
    // (A table made anew has no rows of the file. Nothing is signed in such a file.)
    if doc.xref_recovery == Some(XrefRecovery::Reconstructed) || doc.xref_start == 0 {
        return false;
    }
    let is_same =
        |table: &Table| [Some(&table.start), table.chain.first()].contains(&Some(&doc.xref_start));
    let Some(table) = Table::read(bytes).ok().filter(is_same) else {
        return has_lock(doc, bytes);
    };
    let mut taken = Taken {
        doc,
        bytes,
        table,
        left: bytes.len().saturating_mul(8),
        roles: OnceCell::new(),
    };
    taken.any_by_another_row() || taken.any_other() || taken.left == 0
}

/// Whether anything in the file, also in what lopdf left out, may be a lock or a certification.
fn has_lock(doc: &Document, bytes: &[u8]) -> bool {
    const RULES: [&[u8]; 3] = [b"Lock", b"FieldMDP", b"DocMDP"];
    let named = |bytes: &[u8]| RULES.iter().any(|rule| has_name(bytes, rule));
    // (An object stream may be packed. One lopdf does not have, or cannot unpack, may hold anything.)
    let mut unpacked = 0;
    for object in doc.objects.values().filter(|o| is_container(o)) {
        let Object::Stream(stream) = object else {
            continue;
        };
        match stream.get_plain_content_with_limit(MAX_CONTENT) {
            Ok(content) if !named(&content) => unpacked += 1,
            _ => return true,
        }
    }
    named(bytes) || count_name(bytes, b"ObjStm") > unpacked
}

impl Taken<'_> {
    fn row(&self, number: u32) -> Option<&XrefEntry> {
        self.doc.reference_table.get(number)
    }

    fn known(&self, number: u32) -> Known {
        let entry = self.table.get(number);
        match entry {
            Some(Entry::Normal(at, _)) => Known::At(at),
            Some(Entry::Compressed(container, index)) => Known::In(container, index),
            Some(Entry::Free(_)) | None => Known::Nothing,
        }
    }

    /// The end of the header at `at`, when PDFium finds the object `number` there.
    fn found(&mut self, number: u32, at: usize) -> Option<usize> {
        let mut reader = Reader::new(self.bytes, at, &mut self.left);
        if reader.header() != Some(number) {
            return None;
        }
        let end = reader.at;
        (!reader.at_end()).then_some(end)
    }

    /// Whether the row of one number leads lopdf to an object with another number that PDFium has from
    /// somewhere else.
    fn any_by_another_row(&mut self) -> bool {
        let doc = self.doc;
        doc.reference_table.entries.iter().any(|(&number, entry)| {
            let XrefEntry::Normal { offset, .. } = entry else {
                return false;
            };
            let header = Reader::new(self.bytes, *offset, &mut self.left).lopdf_header();
            let Some((found, end)) = header.filter(|(found, _)| *offset != 0 && *found != number)
            else {
                return false;
            };
            match self.known(found) {
                Known::Nothing => false,
                Known::At(at) => self.found(found, at).is_some_and(|other| other != end),
                Known::In(..) => true,
            }
        })
    }

    /// Whether an object PDFium has by its own row is another one for lopdf, or none.
    fn any_other(&mut self) -> bool {
        let doc = self.doc;
        let encrypt = doc.encryption_state.as_ref();
        let encrypt = encrypt
            .and_then(|state| state.encrypt_object_id())
            .map(|id| id.0);
        let numbers: Vec<u32> = self.table.numbers().collect();
        // (lopdf leaves out the dictionary of the encryption, which may be something else as well.)
        let mut missing: Vec<u32> = encrypt.into_iter().collect();
        missing.extend(self.of_another_generation());
        let mut inside: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
        for number in numbers
            .into_iter()
            .filter(|n| *n != 0 && encrypt != Some(*n))
        {
            let known = self.known(number);
            let place = match known {
                Known::Nothing => continue,
                Known::At(at) => match self.found(number, at) {
                    None => continue,
                    place => place,
                },
                _ => None,
            };
            match (self.row(number).cloned(), known) {
                (Some(XrefEntry::Normal { offset, generation }), Known::At(_)) if offset != 0 => {
                    if self.found(number, offset as usize) != place {
                        return true;
                    }
                    if !doc.has_object((number, generation)) {
                        missing.push(number);
                    }
                }
                (Some(XrefEntry::Compressed { container, index }), Known::In(c, i)) => {
                    if (container, u32::from(index)) != (c, i) {
                        return true;
                    }
                    inside.entry(c).or_default().push((number, i));
                }
                (Some(XrefEntry::Normal { offset, .. }), _) if offset != 0 => return true,
                (Some(XrefEntry::Compressed { .. }), _) => return true,
                // Freed, or without a row. (A copy by another row was found before.)
                _ => missing.push(number),
            }
        }
        for (container, wanted) in inside {
            if self.is_mixed_up(container, &wanted, &mut missing) {
                return true;
            }
        }
        if doc.encryption_state.is_none() {
            self.replaced_by_members(&mut missing);
        }
        missing.into_iter().any(|number| self.matters(number))
    }

    /// Whether lopdf takes another member of the object stream than the one at the place the table says.
    fn is_mixed_up(&self, id: u32, wanted: &[(u32, u32)], missing: &mut Vec<u32>) -> bool {
        let lost = |number: u32| !self.doc.has_object((number, 0));
        let stream = numbered(self.doc, id).next();
        let Some((_, Object::Stream(stream))) = stream.filter(|(_, s)| is_container(s)) else {
            missing.extend(wanted.iter().map(|w| w.0).filter(|n| lost(*n)));
            return false;
        };
        let Ok(content) = stream.get_plain_content_with_limit(MAX_CONTENT) else {
            missing.extend(wanted.iter().map(|w| w.0));
            return false;
        };
        let Some(here) = members_of(stream, &content) else {
            return true;
        };
        let mut for_lopdf: HashMap<u32, Vec<u32>> = HashMap::new();
        for (number, at) in list(stream, &content) {
            for_lopdf.entry(number).or_default().push(at);
        }
        for (number, index) in wanted {
            let Some((_, at)) = here.get(*index as usize).filter(|m| m.0 == *number) else {
                continue;
            };
            match for_lopdf.get(number).map(Vec::as_slice) {
                Some([one]) if one == at => {}
                Some(_) => return true,
                None => missing.push(*number),
            }
            if lost(*number) {
                missing.push(*number);
            }
        }
        false
    }

    /// The numbers that are named with a generation lopdf does not find. PDFium goes by the number.
    fn of_another_generation(&self) -> HashSet<u32> {
        let mut found = HashSet::new();
        let mut open: Vec<&Object> = self.doc.objects.values().collect();
        open.extend(self.doc.trailer.iter().map(|(_, value)| value));
        while let Some(object) = open.pop() {
            match object {
                Object::Reference(id) if !self.doc.has_object(*id) => {
                    if numbered(self.doc, id.0).next().is_some() {
                        found.insert(id.0);
                    }
                }
                Object::Array(items) => open.extend(items),
                Object::Dictionary(d) => open.extend(d.iter().map(|(_, value)| value)),
                Object::Stream(s) => open.extend(s.dict.iter().map(|(_, value)| value)),
                _ => {}
            }
        }
        found
    }

    /// Without encryption lopdf takes a member of any object stream for an object it could not read at its
    /// own place.
    fn replaced_by_members(&mut self, missing: &mut Vec<u32>) {
        let doc = self.doc;
        let mut seen = HashSet::new();
        for object in doc.objects.values().filter(|o| is_container(o)) {
            let Object::Stream(stream) = object else {
                continue;
            };
            let Ok(content) = stream.get_plain_content_with_limit(MAX_CONTENT) else {
                continue;
            };
            for (number, _) in list(stream, &content) {
                if let Some(XrefEntry::Normal { offset, generation }) = self.row(number).cloned()
                    && offset != 0
                    && doc.has_object((number, 0))
                    && seen.insert(number)
                    && self.found(number, offset as usize).is_some()
                    && (generation != 0 || !self.is_plain(offset as usize))
                {
                    missing.push(number);
                }
            }
        }
    }

    /// Whether every program can read the object at this place.
    fn is_plain(&mut self, at: usize) -> bool {
        let mut lexer = Lexer::new(self.bytes, at, RawCr::Anywhere);
        lexer.skip_space();
        let is_plain =
            lexer.header().is_ok() && lexer.body(Length::Of(&length_in(self.doc))).is_ok();
        self.left = self.left.saturating_sub(lexer.at.saturating_sub(at));
        is_plain && self.left > 0
    }

    /// Whether an object lopdf does not have is a part of a form or a signature. What names it is known:
    /// the first object that is missing on a way from the trailer is named by one both programs have.
    fn matters(&mut self, number: u32) -> bool {
        const FORM: [Role; 8] = [
            Role::Catalog,
            Role::PageTree,
            Role::Page,
            Role::AnnotList,
            Role::Form,
            Role::FieldList,
            Role::Field,
            Role::Value,
        ];
        let roles = self.roles.get_or_init(|| {
            let pages: HashSet<ObjectId> = self.doc.page_iter().collect();
            roles_of(self.doc, &pages, &mut Work::default()).ok()
        });
        let Some(roles) = roles else {
            return true;
        };
        // (With no bytes left the file is unclear anyway.)
        let roles = roles.get(&number).copied().unwrap_or_default();
        FORM.into_iter().any(|role| roles.has(role))
            || (roles.has(Role::Annot) && !self.is_comment(number))
            // (The name of a field, for example. A dictionary is none: the page a comment was on.)
            || (roles.has(Role::Part) && !matches!(self.value(number), Some(Value::Dictionary(_))))
    }

    /// The object PDFium has, when it is written plainly and in no object stream.
    fn value(&mut self, number: u32) -> Option<Value> {
        let Known::At(at) = self.known(number) else {
            return None;
        };
        if self.left == 0 {
            return None;
        }
        let mut lexer = Lexer::new(self.bytes, at, RawCr::Anywhere);
        lexer.skip_space();
        let object = lexer.header().and_then(|_| lexer.value());
        self.left = self.left.saturating_sub(lexer.at.saturating_sub(at));
        object.ok()
    }

    /// Whether the annotation is certainly no field.
    fn is_comment(&mut self, number: u32) -> bool {
        self.value(number).is_some_and(|object| {
            let kind = object.get(b"Subtype");
            kind.is_some_and(|kind| matches!(kind, Value::Name(_)) && !kind.is_name(b"Widget"))
                && object.get(b"FT").is_none()
        })
    }
}

fn is_container(object: &Object) -> bool {
    matches!(object, Object::Stream(stream) if stream.dict.has_type(b"ObjStm"))
}

/// The numbers and places lopdf reads in the list of an object stream. It goes by `/First` and not by `/N`.
fn list(stream: &Stream, content: &[u8]) -> Vec<(u32, u32)> {
    let first = stream.dict.get(b"First").and_then(Object::as_i64).ok();
    let first = first.and_then(|first| usize::try_from(first).ok());
    let index = first.and_then(|first| content.get(..first));
    let text = std::str::from_utf8(index.unwrap_or_default()).unwrap_or_default();
    let words = text.split(['\r', '\n']).flat_map(|line| {
        line.split('%')
            .next()
            .unwrap_or_default()
            .split_whitespace()
    });
    let numbers: Vec<Option<u32>> = words.map(|word| word.parse().ok()).collect();
    let pairs = numbers.as_chunks::<2>().0.iter();
    pairs
        .filter_map(|pair| Some((pair[0]?, pair[1]?)))
        .collect()
}
