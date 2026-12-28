//! Reads a file with lopdf, within limits for its object streams (#240), its objects and the rows of its
//! cross-reference streams.
//!
//! lopdf makes values of about 120 bytes out of two characters, and an allocation that fails ends the whole
//! program. **The count is in our copy of lopdf** (`vendor/lopdf/PATCHES.md`): it has to be brought over to every new
//! version. Without it this file does not compile.

use lopdf::{Document, LoadOptions, Object, ObjectId};

/// Values in all object streams together, and one more for each byte of the file: large files may hold more.
/// One takes 120 bytes, and up to three times as much while a long list grows.
const MAX_VALUES: usize = 4_000_000;

/// The objects of a file may take this many times its size, and a little more for small files. In an ordinary
/// file they do not overlap: once its size, up to twice with many short values, and again when it is repaired.
const MAX_OVERLAP: usize = 4;
const SMALL_FILE: usize = 1024 * 1024;

/// Rows in all cross-reference streams together, and one more for every four bytes of the file: an object
/// takes more than that. Ordinary files have far fewer.
const MAX_ROWS: usize = 4_000_000;

/// Reads a file as `Document::load_mem_with_options` does. `Error::TooManyValues`, `Error::ObjectsOverlap`,
/// `Error::TooManyRows`: it holds too much.
pub(super) fn load(bytes: &[u8], password: Option<&str>) -> lopdf::Result<Document> {
    let options = LoadOptions {
        password: password.map(str::to_owned),
        max_object_stream_values: Some(MAX_VALUES.saturating_add(bytes.len())),
        max_object_bytes: Some(
            bytes
                .len()
                .saturating_mul(MAX_OVERLAP)
                .saturating_add(SMALL_FILE),
        ),
        max_xref_rows: Some(MAX_ROWS.saturating_add(bytes.len() / 4)),
        ..LoadOptions::default()
    };
    Document::load_mem_with_options(bytes, options)
}

/// One object, from its header to `endobj`, with its texts as they are in the file. (lopdf has no parser for a
/// single object, so it gets a file that holds nothing else and names no encryption.)
pub(super) fn load_object(object: &[u8], id: ObjectId) -> Option<Object> {
    let mut file = b"%PDF-1.7\n".to_vec();
    let at = file.len();
    file.extend_from_slice(object);
    let xref = file.len() + 1;
    let (number, generation) = id;
    let size = number.checked_add(1)?;
    file.extend(
        format!(
            "\nxref\n{number} 1\n{at:010} {generation:05} n \n\
             trailer\n<</Size {size}/Root {number} {generation} R>>\nstartxref\n{xref}\n%%EOF\n"
        )
        .bytes(),
    );
    load(&file, None).ok()?.objects.remove(&id)
}

#[cfg(test)]
#[path = "bounded_load_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "load_lengths_tests.rs"]
mod length_tests;

#[cfg(test)]
#[path = "bounded_load_review_tests.rs"]
mod review_tests;
