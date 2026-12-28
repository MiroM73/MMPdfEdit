//! Whether the texts of an encrypted file were decrypted. lopdf keeps a text it cannot decrypt (AES padding that
//! is not written as the standard says) as it is in the file and only logs it, and likewise the content of a
//! stream. PDFium looks at the last byte only and reads a text there. And lopdf leaves a dictionary with
//! `/Type/Metadata` alone when the metadata are not encrypted, PDFium only the object the catalog names.
//! So the texts are read from the file and decrypted once more, this time with the error. That uses the key and
//! the cipher lopdf found, so [`is_decrypted_alike`] asks whether PDFium takes the same ones.

use lopdf::encryption::decrypt_object;
use lopdf::xref::XrefEntry;
use lopdf::{Dictionary, Document, EncryptionState, Object, ObjectId};

use super::super::bounded_load::load_object;
use super::references;
use super::source::{Names, WAY};
use super::strict::{Lexer, Plain, RawCr};
use super::usage::numbered;

const NOT_DECRYPTED: &str = "a text or a stream of the file could not be decrypted";

/// The object without the data of a stream. `object`: from its header to the end of its value.
fn as_in_file(object: &[u8], id: ObjectId) -> Option<Object> {
    load_object(&[object, b"\nendobj"].concat(), id)
}

/// Whether the names in an object are what the file says. `object`: as for [`as_in_file`].
pub(super) fn are_names_decrypted(
    doc: &Document,
    id: ObjectId,
    object: &[u8],
    names: Names,
) -> bool {
    let Some(state) = &doc.encryption_state else {
        return true;
    };
    let Some(read) = doc.objects.get(&id) else {
        return false;
    };
    let read = names_of(read, names);
    if read.is_empty() {
        return true;
    }
    let Some(raw) = as_in_file(object, id) else {
        return false;
    };
    let raw = names_of(&raw, names);
    let is_same = |(raw, read): (&Object, &Object)| {
        let mut text = raw.clone();
        decrypt_object(state, id, &mut text).is_ok() && text == *read
    };
    raw.len() == read.len() && raw.into_iter().zip(read).all(is_same)
}

/// The texts that are names: the same ones `source::has_cr` looks at.
fn names_of(object: &Object, names: Names) -> Vec<&Object> {
    let mut found = Vec::new();
    if let Some(own) = entries(object) {
        let own = own.get(b"T").ok().filter(|_| names == Names::All);
        found.extend(own.filter(|t| matches!(t, Object::String(..))));
    }
    in_rules(object, entries(object).is_none(), &mut found);
    found
}

fn in_rules<'a>(object: &'a Object, is_name: bool, found: &mut Vec<&'a Object>) {
    match object {
        Object::String(..) if is_name => found.push(object),
        Object::Array(items) => {
            for item in items {
                in_rules(item, is_name, found);
            }
        }
        _ => {
            for (key, value) in entries(object).into_iter().flat_map(Dictionary::iter) {
                if key == b"Fields" {
                    in_rules(value, true, found);
                } else if WAY.contains(&key.as_slice()) {
                    in_rules(value, false, found);
                }
            }
        }
    }
}

fn entries(object: &Object) -> Option<&Dictionary> {
    match object {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    }
}

/// All texts of an object, in their order.
fn texts<'a>(object: &'a Object, found: &mut Vec<&'a [u8]>) {
    match object {
        Object::String(text, _) => found.push(text),
        Object::Array(items) => items.iter().for_each(|item| texts(item, found)),
        _ => {
            let values = entries(object).into_iter().flat_map(Dictionary::iter);
            values.for_each(|(_, value)| texts(value, found));
        }
    }
}

/// Whether an object stream was read as it is in the file, without decrypting it: its objects may be anything.
pub fn is_container_encrypted(doc: &Document) -> bool {
    doc.encryption_state.as_ref().is_some_and(|state| {
        let mut streams = state.undecrypted_streams().iter();
        streams.any(|id| {
            let object = doc.objects.get(id).and_then(entries);
            object.is_none_or(|d| d.has_type(b"ObjStm"))
        })
    })
}

/// Whether lopdf and PDFium decrypt the same objects of the file with the same cipher.
pub(super) fn is_decrypted_alike(doc: &Document, bytes: &[u8]) -> bool {
    let Some(state) = &doc.encryption_state else {
        return true;
    };
    is_cipher_certain(state)
        && is_written_out(doc, state, bytes)
        && (state.encrypt_metadata() || is_metadata_plain(doc))
}

/// lopdf takes RC4 for a crypt filter it does not know, and no encryption for one without a method.
fn is_cipher_certain(state: &EncryptionState) -> bool {
    let name = state.default_stream_filter();
    let method = state.crypt_filters().get(name).map(|f| f.method());
    let is_known = match (state.version(), method) {
        (4, Some(method)) => method == b"V2" || method == b"AESV2",
        (5, Some(method)) => method == b"AESV3",
        _ => false,
    };
    state.version() < 4
        || (name == state.default_string_filter() && (name == b"Identity" || is_known))
}

/// Whether the dictionary of the encryption holds no references: lopdf does not follow them there.
fn is_written_out(doc: &Document, state: &EncryptionState, bytes: &[u8]) -> bool {
    const END: &[u8] = b"endobj";
    let Some(id) = state.encrypt_object_id() else {
        return false;
    };
    let Some(XrefEntry::Normal { offset, .. }) = doc.reference_table.get(id.0) else {
        return false;
    };
    let rest = bytes.get(*offset as usize..).unwrap_or_default();
    let end = rest.windows(END.len()).position(|w| w == END);
    let object = end.and_then(|end| load_object(&rest[..end + END.len()], id));
    object.is_some_and(|object| {
        let mut found = Vec::new();
        references(&object, &mut found);
        matches!(object, Object::Dictionary(_)) && found.is_empty()
    })
}

/// Without encrypted metadata PDFium leaves the object alone that `/Metadata` of the catalog names, whatever it is
/// and by its number only.
pub(super) fn is_metadata_plain(doc: &Document) -> bool {
    let Ok(catalog) = doc.catalog() else {
        return false;
    };
    let Ok(Object::Reference(id)) = catalog.get(b"Metadata") else {
        return true;
    };
    numbered(doc, id.0).all(|(_, o)| matches!(o, Object::Stream(s) if s.dict.has_type(b"Metadata")))
}

/// Whether a dictionary in the object, at any depth, is one lopdf does not decrypt.
fn has_metadata(object: &Object) -> bool {
    match object {
        Object::Array(items) => items.iter().any(has_metadata),
        Object::Dictionary(d) => {
            d.has_type(b"Metadata") || d.iter().any(|(_, value)| has_metadata(value))
        }
        Object::Stream(s) => s.dict.iter().any(|(_, value)| has_metadata(value)),
        _ => false,
    }
}

/// Which texts of an object have to be decrypted.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Texts {
    All,
    /// The names of fields, their own and those in locks.
    Names,
}

/// Whether the texts in the objects with these numbers were decrypted. (What is in an object stream is not
/// encrypted by itself.) The objects are known to be written plainly.
pub(super) fn all_decrypted(
    bytes: &[u8],
    doc: &Document,
    numbers: impl IntoIterator<Item = u32>,
    which: Texts,
) -> Plain {
    let Some(state) = &doc.encryption_state else {
        return Ok(());
    };
    for number in numbers {
        let Some(XrefEntry::Normal { offset, generation }) = doc.reference_table.get(number) else {
            continue;
        };
        let id = (number, *generation);
        let Some(read) = doc.objects.get(&id) else {
            continue;
        };
        // (A cross-reference stream is never encrypted.)
        if matches!(read, Object::Stream(s) if s.dict.has_type(b"XRef")) {
            continue;
        }
        let at = *offset as usize;
        let object = || -> Plain<&[u8]> {
            let mut lexer = Lexer::new(bytes, at, RawCr::Anywhere);
            lexer.skip_space();
            lexer.header()?;
            lexer.value()?;
            Ok(&bytes[at..lexer.at])
        };
        if which == Texts::Names {
            if !are_names_decrypted(doc, id, object()?, Names::All) {
                return Err(NOT_DECRYPTED);
            }
            continue;
        }
        if state.undecrypted_streams().contains(&id) {
            return Err(NOT_DECRYPTED);
        }
        let mut now = Vec::new();
        texts(read, &mut now);
        if now.is_empty() {
            continue;
        }
        let left_alone = !state.encrypt_metadata() && has_metadata(read);
        let same = as_in_file(object()?, id).is_some_and(|mut raw| {
            let whole = decrypt_object(state, id, &mut raw).is_ok();
            let mut again = Vec::new();
            texts(&raw, &mut again);
            whole && again == now
        });
        if left_alone || !same {
            return Err(NOT_DECRYPTED);
        }
    }
    Ok(())
}
