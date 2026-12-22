//! Recovery copies of unsaved changes (#62). An edited document is its `base` (the file as it was
//! read) followed by one update, the `tail`. The tail is the only part that is not on disk, so it
//! is what is kept, together with what ties it to its file: the path, the stamp of the file and
//! `prefix_len`, the number of bytes at the start of the file that are a prefix of the base. After
//! a save the file is `base + tail`, so the base is still its prefix (a saved file is not a prefix
//! of the next one: the session never rebases, see *Saving* in `docs/architecture.md`).
//!
//! A document that was recovered and not saved has a base that is longer than its file (the file
//! and the old tail), so a record keeps `base[prefix_len..] + tail` (`appended`): it can be
//! recovered again.
//!
//! A record is one file: `MMPDFREC1\n`, the length of the header (4 bytes, little endian), the
//! header (JSON), the appended bytes. It holds **content of the document**; the folder is the one
//! of the settings. Everything here takes the folder as a parameter and needs neither the engine
//! nor the UI, so it is tested without touching `%APPDATA%`.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::pdf::edit::{Base, Stamp};

const MAGIC: &[u8] = b"MMPDFREC1\n";
const VERSION: u32 = 1;
/// A header larger than this is not one (a damaged file must not allocate gigabytes).
const MAX_HEADER: usize = 1 << 20;
/// Records older than this are removed at start: nobody comes back for them.
pub const MAX_AGE: Duration = Duration::from_secs(60 * 60 * 24 * 30);

/// What a record says about its document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Header {
    pub version: u32,
    /// The document's file (the tab's path).
    pub path: String,
    /// Size and modification time of that file when the changes were made: the base is only
    /// known to be there while the file is as it was.
    pub len: u64,
    pub secs: u64,
    pub nanos: u32,
    /// The first `prefix_len` bytes of the file are the first bytes of the base.
    pub prefix_len: u64,
    /// The process that wrote it: a record of a living process is not offered.
    pub pid: u32,
    /// Seconds since 1970 when it was written.
    pub written: u64,
    /// Pages of the document as shown (for the list).
    pub pages: u32,
}

impl Header {
    pub fn new(path: &Path, stamp: Stamp, prefix_len: usize, pages: usize) -> Option<Self> {
        let (len, time) = stamp?;
        let since = time.duration_since(UNIX_EPOCH).ok()?;
        let written = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        Some(Self {
            version: VERSION,
            path: path.to_string_lossy().into_owned(),
            len,
            secs: since.as_secs(),
            nanos: since.subsec_nanos(),
            prefix_len: prefix_len as u64,
            pid: std::process::id(),
            written,
            pages: u32::try_from(pages).unwrap_or(u32::MAX),
        })
    }

    /// The stamp of the file the changes were made to, as `file_stamp` gives it.
    pub fn stamp(&self) -> Stamp {
        Some((self.len, UNIX_EPOCH + Duration::new(self.secs, self.nanos)))
    }

    pub fn path(&self) -> PathBuf {
        PathBuf::from(&self.path)
    }
}

/// Why a document cannot be recovered.
#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    /// The file was removed or cannot be read.
    Gone,
    /// The file is not the one the changes were made to (another program saved it).
    Changed,
    /// The record is damaged.
    Damaged,
}

/// A record found in the folder.
#[derive(Debug)]
pub struct Found {
    pub file: PathBuf,
    pub header: Header,
}

/// The name of the record of a document: from a key that is the same for every spelling of the
/// path (`lexical_key`).
pub fn file_name(key: &str) -> String {
    // FNV-1a: stable between runs and versions, which `DefaultHasher` does not promise.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}.mmrec")
}

/// Writes the record of a document: temporary file, then rename, so a crash while writing leaves
/// the older record. `base[header.prefix_len..]` and the tail are the appended bytes.
pub fn write(dir: &Path, file: &str, header: &Header, base: &Base, tail: &[u8]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let json = serde_json::to_vec(header).map_err(io::Error::other)?;
    let target = dir.join(file);
    let temporary = dir.join(format!("{file}.tmp"));
    let result = (|| {
        let mut out = File::create(&temporary)?;
        out.write_all(MAGIC)?;
        out.write_all(&(json.len() as u32).to_le_bytes())?;
        out.write_all(&json)?;
        base.copy_to(header.prefix_len as usize, &mut out)?;
        out.write_all(tail)?;
        out.sync_all()?;
        drop(out);
        fs::rename(&temporary, &target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// The header of a record, without its bytes.
pub fn read_header(file: &Path) -> Result<Header, Problem> {
    let mut input = File::open(file).map_err(|_| Problem::Damaged)?;
    header_of(&mut input).map(|(header, _)| header)
}

fn header_of(input: &mut File) -> Result<(Header, u64), Problem> {
    let mut magic = [0u8; MAGIC.len()];
    let mut size = [0u8; 4];
    input
        .read_exact(&mut magic)
        .and_then(|()| input.read_exact(&mut size))
        .map_err(|_| Problem::Damaged)?;
    let size = u32::from_le_bytes(size) as usize;
    if magic != MAGIC || size > MAX_HEADER {
        return Err(Problem::Damaged);
    }
    let mut json = vec![0u8; size];
    input.read_exact(&mut json).map_err(|_| Problem::Damaged)?;
    let header: Header = serde_json::from_slice(&json).map_err(|_| Problem::Damaged)?;
    if header.version != VERSION {
        return Err(Problem::Damaged);
    }
    let offset = (MAGIC.len() + 4 + size) as u64;
    Ok((header, offset))
}

/// The records of a folder (those that are not damaged), oldest first.
pub fn list(dir: &Path) -> Vec<Found> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<Found> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "mmrec"))
        .filter_map(|file| {
            let header = read_header(&file).ok()?;
            Some(Found { file, header })
        })
        .collect();
    found.sort_by_key(|f| f.header.written);
    found
}

/// Removes a record (not an error when it is not there).
pub fn remove(dir: &Path, file: &str) {
    let _ = fs::remove_file(dir.join(file));
}

/// Removes the records and the files made from them (everything of the folder).
pub fn remove_all(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
}

/// Whether the file of a record is still the one the changes were made to.
pub fn check(header: &Header) -> Result<(), Problem> {
    let path = header.path();
    match crate::pdf::edit::file_stamp(&path) {
        None if !path.exists() => Err(Problem::Gone),
        stamp if stamp == header.stamp() => Ok(()),
        _ => Err(Problem::Changed),
    }
}

/// The bytes of the document as they were: the start of the file and what the record appends.
/// The file is checked before and after it is read.
pub fn bytes_of(record: &Path) -> Result<(Header, Vec<u8>), Problem> {
    let mut input = File::open(record).map_err(|_| Problem::Damaged)?;
    let (header, _) = header_of(&mut input)?;
    check(&header)?;
    let prefix = usize::try_from(header.prefix_len).map_err(|_| Problem::Damaged)?;
    let mut bytes = Vec::new();
    File::open(header.path())
        .and_then(|f| f.take(header.prefix_len).read_to_end(&mut bytes))
        .map_err(|_| Problem::Gone)?;
    if bytes.len() != prefix {
        return Err(Problem::Changed);
    }
    input
        .read_to_end(&mut bytes)
        .map_err(|_| Problem::Damaged)?;
    check(&header)?;
    Ok((header, bytes))
}

/// Whether a process is running (a record of a living process belongs to its program).
pub fn pid_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        const QUERY_LIMITED: u32 = 0x1000;
        const STILL_ACTIVE: u32 = 259;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut core::ffi::c_void;
            fn GetExitCodeProcess(process: *mut core::ffi::c_void, code: *mut u32) -> i32;
            fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
        }
        // SAFETY: plain calls with a handle that is closed again; `code` is a valid pointer.
        unsafe {
            let handle = OpenProcess(QUERY_LIMITED, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code = 0;
            let ok = GetExitCodeProcess(handle, &mut code) != 0;
            CloseHandle(handle);
            ok && code == STILL_ACTIVE
        }
    }
    #[cfg(not(windows))]
    {
        Path::new("/proc").join(pid.to_string()).exists()
    }
}

/// Removes what is no use any more: records that are damaged or older than [`MAX_AGE`], and the
/// files of `opened` that belong to processes that are gone. Returns the records that are left.
pub fn tidy(dir: &Path, opened: &Path) -> Vec<Found> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if let Ok(entries) = fs::read_dir(dir) {
        for path in entries.filter_map(Result::ok).map(|e| e.path()) {
            let record = path.extension().is_some_and(|e| e == "mmrec");
            let leftover = path.extension().is_some_and(|e| e == "tmp");
            if leftover || (record && read_header(&path).is_err()) {
                let _ = fs::remove_file(&path);
            }
        }
    }
    if let Ok(entries) = fs::read_dir(opened) {
        for path in entries.filter_map(Result::ok).map(|e| e.path()) {
            let pid = opened_pid(&path);
            if pid.is_none_or(|p| p != std::process::id() && !pid_alive(p)) {
                let _ = fs::remove_file(&path);
            }
        }
    }
    let mut left = list(dir);
    left.retain(|f| {
        let old = now.saturating_sub(f.header.written) > MAX_AGE.as_secs();
        if old {
            let _ = fs::remove_file(&f.file);
        }
        !old
    });
    left
}

/// A file for a recovered document: it is opened like any other, while its tab has the path of
/// the original.
pub fn opened_file(opened: &Path, number: u32) -> PathBuf {
    opened.join(format!("open-{}-{number}.pdf", std::process::id()))
}

/// The process a file of [`opened_file`] was made by.
fn opened_pid(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_str()?;
    let rest = name.strip_prefix("open-")?;
    rest.split('-').next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::edit::file_stamp;

    fn base(bytes: &[u8]) -> Base {
        bytes.to_vec().into()
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mmpdfedit-rec-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn header_for(path: &Path, prefix: usize) -> Header {
        Header::new(path, file_stamp(path), prefix, 3).unwrap()
    }

    #[test]
    fn stamp_survives_the_header_exactly() {
        let dir = folder("stamp");
        let file = dir.join("a.pdf");
        fs::write(&file, b"%PDF-1.4 text").unwrap();
        let stamp = file_stamp(&file);
        let header = header_for(&file, 13);
        let json = serde_json::to_string(&header).unwrap();
        let back: Header = serde_json::from_str(&json).unwrap();
        assert_eq!(back.stamp(), stamp);
        assert_eq!(back, header);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn name_is_stable_and_differs_by_path() {
        assert_eq!(file_name("c:\\a.pdf"), file_name("c:\\a.pdf"));
        assert_ne!(file_name("c:\\a.pdf"), file_name("c:\\b.pdf"));
        // A value that must not change between versions: old records would be orphaned.
        assert_eq!(file_name("a"), "af63dc4c8601ec8c.mmrec");
    }

    #[test]
    fn write_and_restore_the_bytes() {
        let dir = folder("roundtrip");
        let file = dir.join("doc.pdf");
        fs::write(&file, b"BASE-BYTES").unwrap();
        let records = dir.join("recovery");
        // The file is the base: the tail follows.
        let header = header_for(&file, 10);
        write(&records, "r.mmrec", &header, &base(b"BASE-BYTES"), b"-TAIL").unwrap();
        let (found, bytes) = bytes_of(&records.join("r.mmrec")).unwrap();
        assert_eq!(bytes, b"BASE-BYTES-TAIL");
        assert_eq!(found.pages, 3);
        // A recovered document that was not saved: its base is the file and the old tail, the
        // file is still the old one.
        let header = header_for(&file, 10);
        write(
            &records,
            "r.mmrec",
            &header,
            &base(b"BASE-BYTES-OLD"),
            b"-NEW",
        )
        .unwrap();
        assert_eq!(
            bytes_of(&records.join("r.mmrec")).unwrap().1,
            b"BASE-BYTES-OLD-NEW"
        );
        // The file after a save is the base and the tail, and only a prefix of it is the base.
        fs::write(&file, b"BASE-BYTES-OLD-NEW").unwrap();
        let header = header_for(&file, 14);
        write(
            &records,
            "r.mmrec",
            &header,
            &base(b"BASE-BYTES-OLD"),
            b"+LATER",
        )
        .unwrap();
        assert_eq!(
            bytes_of(&records.join("r.mmrec")).unwrap().1,
            b"BASE-BYTES-OLD+LATER"
        );
        assert_eq!(list(&records).len(), 1);
        remove(&records, "r.mmrec");
        assert!(list(&records).is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_changed_or_removed_file_cannot_be_recovered() {
        let dir = folder("changed");
        let file = dir.join("doc.pdf");
        fs::write(&file, b"BASE").unwrap();
        let records = dir.join("recovery");
        let header = header_for(&file, 4);
        write(&records, "r.mmrec", &header, &base(b"BASE"), b"TAIL").unwrap();
        assert!(check(&header).is_ok());
        fs::write(&file, b"BASE and more").unwrap();
        assert_eq!(
            bytes_of(&records.join("r.mmrec")).unwrap_err(),
            Problem::Changed
        );
        fs::remove_file(&file).unwrap();
        assert_eq!(
            bytes_of(&records.join("r.mmrec")).unwrap_err(),
            Problem::Gone
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn damaged_records_are_not_listed_and_are_tidied() {
        let dir = folder("damaged");
        let file = dir.join("doc.pdf");
        fs::write(&file, b"BASE").unwrap();
        let records = dir.join("recovery");
        let opened = records.join("opened");
        fs::create_dir_all(&opened).unwrap();
        let header = header_for(&file, 4);
        write(&records, "good.mmrec", &header, &base(b"BASE"), b"TAIL").unwrap();
        fs::write(records.join("bad.mmrec"), b"MMPDFREC1\nshort").unwrap();
        fs::write(records.join("half.mmrec.tmp"), b"x").unwrap();
        fs::write(opened.join("open-4294967290-1.pdf"), b"x").unwrap();
        fs::write(opened.join("somebody.pdf"), b"x").unwrap();
        assert_eq!(list(&records).len(), 1);
        let left = tidy(&records, &opened);
        assert_eq!(left.len(), 1);
        assert!(!records.join("bad.mmrec").exists());
        assert!(!records.join("half.mmrec.tmp").exists());
        assert!(!opened.join("open-4294967290-1.pdf").exists());
        assert!(!opened.join("somebody.pdf").exists());
        // Ours stays.
        let ours = opened_file(&opened, 7);
        fs::write(&ours, b"x").unwrap();
        tidy(&records, &opened);
        assert!(ours.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn old_records_go() {
        let dir = folder("old");
        let file = dir.join("doc.pdf");
        fs::write(&file, b"BASE").unwrap();
        let records = dir.join("recovery");
        let mut header = header_for(&file, 4);
        header.written = 1_000;
        write(&records, "old.mmrec", &header, &base(b"BASE"), b"TAIL").unwrap();
        assert!(tidy(&records, &records.join("opened")).is_empty());
        assert!(!records.join("old.mmrec").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn this_process_is_alive() {
        assert!(pid_alive(std::process::id()));
        assert!(!pid_alive(4_294_967_290));
    }
}
