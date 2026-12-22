//! Two parts read as one file, without copying them together: the file an edit session was read from
//! followed by its update (#12).

use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use super::edit::Base;

pub(super) struct Composite {
    base: Arc<Base>,
    tail: Arc<Vec<u8>>,
    position: u64,
}

impl Composite {
    pub(super) fn new(base: Arc<Base>, tail: Arc<Vec<u8>>) -> Self {
        Self {
            base,
            tail,
            position: 0,
        }
    }
}

/// A read fills the whole buffer, also across the end of the base: `pdfium-render` asks once for
/// the block PDFium wants and does not read the rest.
impl Read for Composite {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let at = usize::try_from(self.position).unwrap_or(usize::MAX / 2);
        let length = self.base.len();
        let mut filled = length.saturating_sub(at).min(buffer.len());
        if filled > 0 {
            self.base.read_exact_at(at, &mut buffer[..filled])?;
        }
        if let Some(rest) = (at + filled)
            .checked_sub(length)
            .and_then(|from| self.tail.get(from..))
        {
            let more = rest.len().min(buffer.len() - filled);
            buffer[filled..filled + more].copy_from_slice(&rest[..more]);
            filled += more;
        }
        self.position += filled as u64;
        Ok(filled)
    }
}

impl Seek for Composite {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let end = (self.base.len() + self.tail.len()) as u64;
        let position = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(offset) => end.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        self.position = position.ok_or(std::io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}
