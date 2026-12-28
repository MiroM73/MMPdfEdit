//! Files whose locks lopdf cannot know, because PDFium reads something else in them. The editor and the
//! signer go by what lopdf read, so they ask here first, whether it saw a signature or not.
//!
//! * An update of an encrypted file whose trailer has no `/Encrypt` (#235): PDFium puts the trailers
//!   together and decrypts the file, lopdf goes by the newest one and takes the encrypted texts for plain ones.
//! * An object of an encrypted file that lopdf loses (#234, `lost.rs`): it may be the signed field with the lock.
//! * A signed file that PDFium decrypts with another cipher, or not all of it (#237, `decrypted.rs`).
//! * A signed file, encrypted or not, where lopdf takes another object than PDFium for a number (#236, `taken.rs`).

use lopdf::xref::XrefRecovery;
use lopdf::{Document, Object};

use super::lost::is_any_lost;
use super::readers::{opens_by_table, plain_file};
use super::source::Source;
use super::strict::{is_delimiter, is_space};
use super::table::{DIFFERENT, any_encrypted};
use super::taken::takes_another;
use crate::pdf::edit::has_signature;
use crate::pdf::signature::scan_document;
use crate::pdf::signature_raw::signed_gaps;
use crate::siglost;

impl Source<'_> {
    /// Whether the document may hide a lock from the one who asks it. Worked out once.
    pub fn is_misread(&self) -> bool {
        *self.misread.get_or_init(|| {
            // `%PDF` at the start and `%PDF-` later: PDFium counts all places from the first one, lopdf from the
            // second. Both may find a whole file there, and not the same one.
            !self.bytes.starts_with(b"%PDF-")
                || match self.doc.encryption_state {
                    None => self.is_ciphertext(),
                    Some(_) => {
                        is_decrypted_otherwise(self.doc, self.bytes) || self.loses_a_signature()
                    }
                }
                || (self.is_signed() && !self.is_decrypted_alike())
                || (self.is_signed() && takes_another(self.doc, self.bytes))
        })
    }

    /// Whether a signature may be among what lopdf lost. That the document lists every signed gap does not
    /// help: another field with the same signature may be the one it has.
    fn loses_a_signature(&self) -> bool {
        if is_any_lost(self.doc, self.bytes) && self.is_signed() {
            return true;
        }
        // A table that was made anew says nothing about what is missing in it.
        let rebuilt = self.doc.xref_recovery == Some(XrefRecovery::Reconstructed);
        (rebuilt || self.doc.xref_start == 0) && {
            let gaps = signed_gaps(self.bytes);
            !gaps.is_empty()
                && siglost::count(&gaps, &scan_document(self.doc, self.bytes, rebuilt).entries) > 0
        }
    }

    /// Whether nothing was decrypted in a file that is encrypted for PDFium.
    fn is_ciphertext(&self) -> bool {
        // (lopdf leaves the file alone when that is no object of its own.)
        if self.doc.trailer.has(b"Encrypt") {
            return true;
        }
        // lopdf may have found another table than the one the file names.
        let chain = match self.doc.xref_start {
            0 => Err(DIFFERENT),
            start => any_encrypted(self.bytes, start),
        };
        // PDFium puts together the trailers of the whole file when it rebuilds the table, also those no other one
        // names. An ordinary file is not locked for that: it has no such name, or no signature, or it is sound.
        chain == Ok(true)
            || (has_name(self.bytes, b"Encrypt")
                && self.is_signed()
                && (chain.is_err() || !self.is_sound()))
    }

    /// Whether PDFium opens the file by the table lopdf went by: that is plain, every object is where it says,
    /// and there are pages.
    fn is_sound(&self) -> bool {
        plain_file(self.bytes, self.doc).is_ok() && self.doc.page_iter().next().is_some()
    }

    /// Whether the document has a signature, or only the bytes of the file have one.
    fn is_signed(&self) -> bool {
        has_signature(self.doc) || !signed_gaps(self.bytes).is_empty()
    }
}

/// Whether PDFium may decrypt the file and lopdf took it for a plain one (#238), signed or not. What is written into
/// such a file is not encrypted, and other programs show it garbled.
///
/// PDFium puts the trailers of the whole file together when it makes the table anew, with rules of its own for
/// everything that is broken. **Do not imitate that** to spare a file with an odd table that mentions the word: it was
/// tried three times, and files made for it got past every time.
pub fn is_left_encrypted(doc: &Document, bytes: &[u8]) -> bool {
    if doc.encryption_state.is_some() {
        return false;
    }
    let named = doc.trailer.get(b"Encrypt");
    if named.is_ok_and(|value| !matches!(value, Object::Null)) {
        return true;
    }
    // Trailers are never packed, so a file without the name is done here.
    has_name(bytes, b"Encrypt")
        && (doc.xref_start == 0
            || any_encrypted(bytes, doc.xref_start) != Ok(false)
            || opens_by_table(bytes, doc).is_err())
}

/// Whether PDFium may decrypt the file with another key than lopdf did, or not at all, signed or not: it makes the
/// table anew and takes the last encryption it finds. (Do not look for another one instead, see above.)
pub fn is_decrypted_otherwise(doc: &Document, bytes: &[u8]) -> bool {
    doc.encryption_state.is_some() && opens_by_table(bytes, doc).is_err()
}

/// Whether the name is anywhere in the file, some of its letters maybe as `#xx`.
pub(super) fn has_name(bytes: &[u8], name: &[u8]) -> bool {
    places_of(bytes, name).next().is_some()
}

pub(super) fn count_name(bytes: &[u8], name: &[u8]) -> usize {
    places_of(bytes, name).count()
}

fn places_of<'a>(bytes: &'a [u8], name: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    let is_name = move |at: usize| {
        let mut rest = &bytes[at + 1..];
        for letter in name {
            let (read, length) = match rest {
                [b'#', high, low, ..] => {
                    let digit = |b: &u8| (*b as char).to_digit(16);
                    match (digit(high), digit(low)) {
                        (Some(high), Some(low)) => ((high * 16 + low) as u8, 3),
                        _ => return false,
                    }
                }
                [b, ..] => (*b, 1),
                [] => return false,
            };
            if read != *letter {
                return false;
            }
            rest = &rest[length..];
        }
        // (0x80 and 0xFF are white space for PDFium.)
        let ends = |b: &u8| is_space(*b) || is_delimiter(*b) || matches!(b, 0x80 | 0xFF);
        rest.first().is_none_or(ends)
    };
    let slashes = bytes.iter().enumerate().filter(|(_, b)| **b == b'/');
    slashes.map(|(at, _)| at).filter(move |at| is_name(*at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_is_found_in_any_spelling() {
        for text in [
            "<</Encrypt 12 0 R>>",
            "/#45ncrypt<<>>",
            "//Encryp#74/A",
            "/Encrypt",
        ] {
            assert!(has_name(text.as_bytes(), b"Encrypt"), "{text}");
        }
        for text in [
            "",
            "/",
            "Encrypt",
            "/EncryptMetadata true",
            "/Encryp",
            "/#4",
            "/#4gncrypt",
            "/encrypt ",
        ] {
            assert!(!has_name(text.as_bytes(), b"Encrypt"), "{text}");
        }
    }
}
