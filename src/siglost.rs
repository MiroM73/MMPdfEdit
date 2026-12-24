//! Whether a file holds signatures its document does not list any more, asked when it was opened (#230).
//! Only that: nothing is verified, and a file without a signature is never read into memory
//! (`sigverify` does the whole check, for the Signatures window).

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

use crate::pdf::signature::{self, SigEntry};
use crate::pdf::signature_raw::{KEY, signed_gaps};

/// How much of the file is looked at in one go.
const PIECE: usize = 1024 * 1024;

/// What was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lost {
    /// This many signatures and time stamps the document does not list.
    Count(usize),
    /// The parser cannot read the file, which holds this many: nobody knows which are listed.
    Unknown(usize),
}

impl Lost {
    /// How many to warn about in a document in which PDFium found `listed` signatures.
    pub fn told(self, listed: usize) -> usize {
        match self {
            Self::Count(count) => count,
            Self::Unknown(held) if listed == 0 => held,
            Self::Unknown(_) => 0,
        }
    }
}

/// How many of the signed `gaps` of a file no signature of the document names.
pub fn count(gaps: &[(usize, usize)], entries: &[SigEntry]) -> usize {
    let listed: std::collections::HashSet<_> = entries.iter().filter_map(|e| e.gap).collect();
    gaps.iter().filter(|gap| !listed.contains(gap)).count()
}

/// Looks for lost signatures. Reads the whole file, so not for the UI thread; `None` when it cannot be
/// read.
pub fn in_file(path: &Path, password: Option<&str>) -> Option<Lost> {
    if !mentions(File::open(path).ok()?, KEY, PIECE)? {
        return Some(Lost::Count(0));
    }
    let bytes = std::fs::read(path).ok()?;
    let gaps = signed_gaps(&bytes);
    if gaps.is_empty() {
        return Some(Lost::Count(0));
    }
    Some(match signature::load(&bytes, password) {
        Ok(l) => {
            let scan = signature::scan_document(&l.doc, &bytes, l.damaged);
            Lost::Count(count(&gaps, &scan.entries))
        }
        Err(_) => Lost::Unknown(gaps.len()),
    })
}

/// Whether `word` is in the file, `piece` bytes in memory at a time.
fn mentions(mut file: impl Read, word: &[u8], piece: usize) -> Option<bool> {
    // The end of a piece stays: the word may go on in the next one.
    let mut held = vec![0; piece + word.len()];
    let mut kept = 0;
    loop {
        let read = match file.read(&mut held[kept..]) {
            Ok(0) => return Some(false),
            Ok(read) => read,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        let end = kept + read;
        if held[..end].windows(word.len()).any(|w| w == word) {
            return Some(true);
        }
        kept = end.min(word.len() - 1);
        held.copy_within(end - kept..end, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives a few bytes at a time, as a slow drive may.
    struct Slow<'a>(&'a [u8], usize);

    impl Read for Slow<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let length = self.0.len().min(self.1).min(buffer.len());
            buffer[..length].copy_from_slice(&self.0[..length]);
            self.0 = &self.0[length..];
            Ok(length)
        }
    }

    #[test]
    fn a_word_is_found_wherever_the_pieces_end() {
        for before in 0..40 {
            let mut data = vec![b'/'; before];
            data.extend(KEY);
            for (piece, step) in [(1, 1), (7, 3), (16, 16), (16, 100), (1000, 1000)] {
                let found = |data: &[u8]| mentions(Slow(data, step), KEY, piece);
                assert_eq!(found(&data), Some(true), "{before} {piece} {step}");
                assert_eq!(found(&data[..data.len() - 1]), Some(false));
            }
        }
    }

    #[test]
    fn a_file_nobody_can_parse_is_told_only_without_listed_signatures() {
        assert_eq!(Lost::Unknown(2).told(0), 2);
        assert_eq!(Lost::Unknown(2).told(1), 0);
        assert_eq!(Lost::Count(1).told(1), 1);
        assert_eq!(Lost::Count(0).told(0), 0);
    }

    #[test]
    fn a_file_that_is_not_there_says_nothing() {
        assert_eq!(in_file(Path::new("no such file.pdf"), None), None);
    }
}
