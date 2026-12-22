//! The file an edit session was read from (#64): a small one is kept in memory, a large one stays
//! on disk and is read again where it is needed.
//!
//! The handle of a file on disk is opened so that nobody can write into the file while it is held,
//! but it can be renamed, deleted and replaced (that is how Save and most programs write a file).
//! The handle then goes on reading the old file, so the bytes of a [`Base`] never change. Only
//! Windows gives that promise, and only for a drive that does not go away by itself: everywhere
//! else (other systems, network shares, removable drives, other file systems) the bytes are kept in
//! memory whatever the size.

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;

/// A file smaller than this is kept in memory: there is little to gain, and other programs can
/// write into it.
pub const MIN_ON_DISK: u64 = 16 << 20;

/// How much is copied at once.
const CHUNK: usize = 1 << 20;

/// The bytes of a file as they were read; they never change.
pub enum Base {
    Memory(Arc<Vec<u8>>),
    Disk {
        file: File,
        len: usize,
        last: Option<u8>,
    },
}

impl Default for Base {
    fn default() -> Self {
        Self::Memory(Arc::default())
    }
}

impl From<Vec<u8>> for Base {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Memory(Arc::new(bytes))
    }
}

/// Never the bytes: a snapshot may end up in a log.
impl fmt::Debug for Base {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let place = match self {
            Self::Memory(_) => "memory",
            Self::Disk { .. } => "disk",
        };
        write!(f, "Base({} bytes, {place})", self.len())
    }
}

impl Base {
    /// `bytes` are what was read from `file`, when there is one to go on reading from.
    pub(super) fn new(bytes: Vec<u8>, file: Option<File>) -> Self {
        match file {
            Some(file) => Self::Disk {
                file,
                len: bytes.len(),
                last: bytes.last().copied(),
            },
            None => bytes.into(),
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Memory(bytes) => bytes.len(),
            Self::Disk { len, .. } => *len,
        }
    }

    pub fn last(&self) -> Option<u8> {
        match self {
            Self::Memory(bytes) => bytes.last().copied(),
            Self::Disk { last, .. } => *last,
        }
    }

    /// Fills `buffer` with the bytes from `at` on; an error when there are not that many.
    pub fn read_exact_at(&self, at: usize, buffer: &mut [u8]) -> io::Result<()> {
        match self {
            Self::Memory(bytes) => {
                let part = at
                    .checked_add(buffer.len())
                    .and_then(|end| bytes.get(at..end))
                    .ok_or(io::ErrorKind::UnexpectedEof)?;
                buffer.copy_from_slice(part);
                Ok(())
            }
            Self::Disk { file, .. } => read_file_at(file, at as u64, buffer),
        }
    }

    /// Writes the bytes from `from` on to `out`.
    pub fn copy_to(&self, from: usize, out: &mut dyn Write) -> io::Result<()> {
        if let Self::Memory(bytes) = self {
            return out.write_all(bytes.get(from..).unwrap_or_default());
        }
        let mut at = from;
        let mut buffer = vec![0; CHUNK.min(self.len().saturating_sub(from))];
        while at < self.len() {
            let part = CHUNK.min(self.len() - at);
            self.read_exact_at(at, &mut buffer[..part])?;
            out.write_all(&buffer[..part])?;
            at += part;
        }
        Ok(())
    }

    /// All bytes, with room for `more`.
    pub fn read_all(&self, more: usize) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity(self.len() + more);
        self.copy_to(0, &mut bytes)?;
        Ok(bytes)
    }
}

/// Reads a whole file. A file of at least `on_disk` bytes comes with the handle to go on reading
/// from, when this system and its drive allow it; it was held while the bytes were read, so they
/// are the same.
pub(super) fn read(path: &Path, on_disk: u64) -> io::Result<(Vec<u8>, Option<File>)> {
    if std::fs::metadata(path)?.len() >= on_disk
        && let Some(mut file) = held(path)
    {
        let mut bytes = Vec::with_capacity(usize::try_from(file.metadata()?.len()).unwrap_or(0));
        file.read_to_end(&mut bytes)?;
        return Ok((bytes, Some(file)));
    }
    Ok((std::fs::read(path)?, None))
}

#[cfg(windows)]
fn read_file_at(file: &File, mut at: u64, mut buffer: &mut [u8]) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buffer.is_empty() {
        match file.seek_read(buffer, at) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buffer = &mut buffer[n..];
                at += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(unix)]
fn read_file_at(file: &File, at: u64, buffer: &mut [u8]) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buffer, at)
}

/// The file opened so that its bytes cannot change; `None` when that cannot be had (somebody has it
/// open for writing, or see [`stays`]).
#[cfg(windows)]
fn held(path: &Path) -> Option<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_DELETE: u32 = 4;
    if !stays(path) {
        return None;
    }
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .open(path)
        .ok()
}

/// Other systems let any program write into an open file.
#[cfg(not(windows))]
fn held(_path: &Path) -> Option<File> {
    None
}

/// Whether the file is on a fixed drive with NTFS: a share or a stick can go away while the
/// document is open, and FAT does not let an open file be replaced.
#[cfg(windows)]
fn stays(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;

    const DRIVE_FIXED: u32 = 3;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetVolumePathNameW(file: *const u16, volume: *mut u16, len: u32) -> i32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetVolumeInformationW(
            root: *const u16,
            name: *mut u16,
            name_len: u32,
            serial: *mut u32,
            component: *mut u32,
            flags: *mut u32,
            system: *mut u16,
            system_len: u32,
        ) -> i32;
    }

    // The place the file really is (a link, a `subst` drive).
    let Ok(real) = std::fs::canonicalize(path) else {
        return false;
    };
    let file: Vec<u16> = real.as_os_str().encode_wide().chain([0]).collect();
    // The path of the volume is never longer than the path of the file and a backslash.
    let mut root = vec![0u16; file.len() + 1];
    let mut system = [0u16; 32];
    // SAFETY: every name is a NUL-terminated UTF-16 buffer that lives through the calls, the
    // lengths are those of the buffers, and the values not asked for may be null.
    let fixed = unsafe {
        GetVolumePathNameW(file.as_ptr(), root.as_mut_ptr(), root.len() as u32) != 0
            && GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED
            && GetVolumeInformationW(
                root.as_ptr(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                system.as_mut_ptr(),
                system.len() as u32,
            ) != 0
    };
    fixed && system.starts_with(&[b'N', b'T', b'F', b'S', 0].map(u16::from))
}
