//! Reads a file with lopdf, but not when its object streams would take too much memory (#240).
//!
//! lopdf makes values of about 120 bytes out of two characters, and an allocation that fails ends the whole
//! program. **The count is in our copy of lopdf** (`vendor/lopdf/PATCHES.md`): it has to be brought over to every new
//! version. Without it this file does not compile.

use lopdf::{Document, LoadOptions};

/// Values in all object streams together, and one more for each byte of the file: large files may hold more.
/// One takes 120 bytes, and up to three times as much while a long list grows.
const MAX_VALUES: usize = 4_000_000;

/// Reads a file as `Document::load_mem_with_options` does. `Error::TooManyValues`: it holds too much.
pub(super) fn load(bytes: &[u8], password: Option<&str>) -> lopdf::Result<Document> {
    let options = LoadOptions {
        password: password.map(str::to_owned),
        max_object_stream_values: Some(MAX_VALUES.saturating_add(bytes.len())),
        ..LoadOptions::default()
    };
    Document::load_mem_with_options(bytes, options)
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
