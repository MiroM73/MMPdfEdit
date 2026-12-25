//! Files whose locks lopdf cannot know, because PDFium reads something else in them. The editor and the
//! signer go by what lopdf read, so they ask here first, whether it saw a signature or not.
//!
//! * An update of an encrypted file whose trailer has no `/Encrypt` (#235): PDFium puts the trailers
//!   together and decrypts the file, lopdf goes by the newest one and takes the encrypted texts for plain ones.

use super::source::Source;
use super::strict::{is_delimiter, is_space};
use super::table::{DIFFERENT, any_encrypted};
use crate::pdf::edit::has_signature;
use crate::pdf::signature_raw::signed_gaps;

impl Source<'_> {
    /// Whether the document may hide a lock from the one who asks it. Worked out once.
    pub fn is_misread(&self) -> bool {
        *self
            .misread
            .get_or_init(|| self.doc.encryption_state.is_none() && self.is_ciphertext())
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
        // PDFium puts together the trailers of the whole file when it rebuilds the table. An ordinary damaged
        // file is not locked for that: it has no such name, or no signature.
        chain.unwrap_or_else(|_| names_encryption(self.bytes) && self.is_signed())
    }

    /// Whether the document has a signature, or only the bytes of the file have one.
    fn is_signed(&self) -> bool {
        has_signature(self.doc) || !signed_gaps(self.bytes).is_empty()
    }
}

/// Whether the name `/Encrypt` is anywhere in the file, some of its letters maybe as `#xx`.
fn names_encryption(bytes: &[u8]) -> bool {
    let is_name = |at: usize| {
        let mut rest = &bytes[at + 1..];
        for letter in b"Encrypt" {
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
    let mut slashes = bytes.iter().enumerate().filter(|(_, b)| **b == b'/');
    slashes.any(|(at, _)| is_name(at))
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
            assert!(names_encryption(text.as_bytes()), "{text}");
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
            assert!(!names_encryption(text.as_bytes()), "{text}");
        }
    }
}
