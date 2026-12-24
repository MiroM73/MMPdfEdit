//! How the names of fields and the names in locks are written in an encrypted file (#230). A CR written
//! as it is into the encrypted bytes of a text is an LF for lopdf, so another letter is decrypted, and
//! nothing of the document tells it any more. The editor and the signer go by these names, so they ask
//! here for the bytes. (The check of the signatures reads the same objects in `readers.rs`. Without
//! encryption the name itself tells it: `field_lock::certain_text`.)

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};

use lopdf::Document;
use lopdf::xref::{XrefEntry, XrefRecovery};

use super::strict::{Lexer, NOT_PLAIN, Plain, RawCr, Value};
use super::usage::numbered;

/// Which names of an object are asked for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Names {
    /// Those in the rules of locks.
    OfLocks,
    /// These and the name of the field itself.
    All,
}

/// A document and the bytes it was read from.
pub struct Source<'a> {
    pub doc: &'a Document,
    bytes: &'a [u8],
    /// Whether every object is at its place, once it was asked.
    in_place: OnceCell<bool>,
    judged: RefCell<HashMap<(u32, Names), bool>>,
    /// How many bytes were read.
    read: Cell<usize>,
}

impl<'a> Source<'a> {
    /// `bytes`: exactly those `doc` was made of.
    pub fn new(doc: &'a Document, bytes: &'a [u8]) -> Self {
        Self {
            doc,
            bytes,
            in_place: OnceCell::new(),
            judged: RefCell::default(),
            read: Cell::new(0),
        }
    }

    /// Whether the names in the objects with these numbers are what every program reads. Always so
    /// without encryption.
    pub fn is_certain(&self, numbers: &HashSet<u32>, names: Names) -> bool {
        self.doc.encryption_state.is_none()
            || (*self.in_place.get_or_init(|| self.all_in_place())
                && numbers.iter().all(|number| self.judge(*number, names)))
    }

    /// Whether the table names every object by its own number. lopdf goes by the number at the place, so
    /// an entry for something else could bring the object that is asked for, from another place.
    fn all_in_place(&self) -> bool {
        let rebuilt = self.doc.xref_recovery == Some(XrefRecovery::Reconstructed);
        let mut entries = self.doc.reference_table.entries.iter();
        !rebuilt
            && self.doc.xref_start != 0
            && entries.all(|(number, entry)| match *entry {
                XrefEntry::Normal { offset, generation } if offset != 0 => {
                    self.open(offset, *number, generation).is_ok()
                }
                _ => true,
            })
    }

    /// The reader after the header of the object.
    fn open(&self, offset: u32, number: u32, generation: u16) -> Plain<Lexer<'a>> {
        let mut lexer = Lexer::new(self.bytes, offset as usize, RawCr::Anywhere);
        lexer.skip_space();
        let header = lexer.header()?;
        if (header.number, header.generation) == (number, generation) {
            Ok(lexer)
        } else {
            Err(NOT_PLAIN)
        }
    }

    fn judge(&self, number: u32, names: Names) -> bool {
        if let Some(known) = self.judged.borrow().get(&(number, names)) {
            return *known;
        }
        let certain = match self.doc.reference_table.get(number) {
            Some(XrefEntry::Normal { offset, generation }) if *offset != 0 => {
                let value = self.value(*offset, number, *generation);
                value.is_ok_and(|value| !has_cr(&value, names))
            }
            // The texts in an object stream are not encrypted by themselves.
            Some(XrefEntry::Compressed { .. }) => true,
            // Nothing was read from there.
            _ => numbered(self.doc, number).next().is_none(),
        };
        self.judged.borrow_mut().insert((number, names), certain);
        certain
    }

    fn value(&self, offset: u32, number: u32, generation: u16) -> Plain<Value> {
        // Objects that lie in the texts of one another would be read again and again.
        if self.read.get() > 2 * self.bytes.len() {
            return Err(NOT_PLAIN);
        }
        let mut lexer = self.open(offset, number, generation)?;
        let value = lexer.value();
        let read = lexer.at.saturating_sub(offset as usize);
        self.read.set(self.read.get() + read);
        value
    }
}

/// Whether one of the names in an object is written with a CR as it is. Other texts next to them (a value,
/// a tool tip, the reason of a signature) are not looked at.
fn has_cr(object: &Value, names: Names) -> bool {
    match object {
        Value::Dictionary(_) => {
            let own = object.get(b"T").filter(|_| names == Names::All);
            matches!(own, Some(Value::Text { raw_cr: true })) || in_rules(object, false)
        }
        // A name or a list of them as an object of its own, or a list of rules.
        other => in_rules(other, true),
    }
}

/// `is_name`: a text here is a name. The way to the names is that of `field_lock::names_read_from`.
fn in_rules(value: &Value, is_name: bool) -> bool {
    const WAY: [&[u8]; 6] = [
        b"Lock",
        b"V",
        b"Reference",
        b"TransformParams",
        b"Perms",
        b"DocMDP",
    ];
    match value {
        Value::Text { raw_cr } => is_name && *raw_cr,
        Value::Array(items) => items.iter().any(|item| in_rules(item, is_name)),
        Value::Dictionary(entries) => entries.iter().any(|(key, value)| match key.as_slice() {
            b"Fields" => in_rules(value, true),
            key => WAY.contains(&key) && in_rules(value, false),
        }),
        _ => false,
    }
}
