//! Writing a document to a file (#14). The new content goes into a temporary file next to the
//! target, is flushed to disk and only then takes the place of the target, so a failure leaves the
//! old file as it was. Nothing here needs PDFium; it runs on a thread of its own (a share that
//! stopped answering makes every call wait).

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::pdf::edit::{Snapshot, Stamp, file_stamp};

/// What to write.
pub enum Content {
    /// A document being edited: the file as it was read, followed by the changes.
    Edited(Snapshot),
    /// A document that was not edited: its file as it is.
    CopyOf(PathBuf),
    /// A file made elsewhere (a cleaned copy, #60).
    Bytes(Vec<u8>),
}

#[derive(Debug)]
pub enum SaveError {
    /// The target is not the file that was read or saved last: another program changed it.
    Changed,
    ReadOnly,
    /// The changes appended to this encrypted file would leave protected text unencrypted.
    TextReadable,
    Io(io::Error),
    /// The target is gone and the new content could not take its place: it stays in `temporary`.
    Stranded {
        temporary: PathBuf,
        error: io::Error,
    },
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changed => f.write_str("the file was changed by another program"),
            Self::ReadOnly => f.write_str("the file is read-only"),
            Self::TextReadable => f.write_str("the changed text would not be encrypted"),
            Self::Io(e) => e.fmt(f),
            Self::Stranded { temporary, error } => {
                write!(f, "{error}; the new content is in {}", temporary.display())
            }
        }
    }
}

impl From<io::Error> for SaveError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Writes `content` to `target` and returns the stamp of the new file. With `expected` the target
/// is replaced only while it still has that stamp.
pub fn write(
    target: &Path,
    content: &Content,
    expected: Option<Stamp>,
) -> Result<Stamp, SaveError> {
    if matches!(content, Content::Edited(snapshot) if snapshot.text_readable) {
        return Err(SaveError::TextReadable);
    }
    // A link stays a link: the file it points to is replaced.
    let target = fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    let unchanged = || match expected {
        Some(stamp) if file_stamp(&target) != stamp => Err(SaveError::Changed),
        _ => Ok(()),
    };
    unchanged()?;
    let old = fs::metadata(&target).ok();
    if old.as_ref().is_some_and(|m| m.permissions().readonly()) {
        return Err(SaveError::ReadOnly);
    }

    let (temporary, mut file) = temporary_next_to(&target)?;
    let written = fill(&mut file, content).and_then(|()| file.sync_all());
    drop(file);
    let ready = written
        .map_err(SaveError::from)
        // Again: writing a large file takes a while.
        .and_then(|()| unchanged());
    if let Err(error) = ready {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    // Windows keeps the rights of the replaced file by itself.
    #[cfg(not(windows))]
    if let Some(old) = &old {
        let _ = fs::set_permissions(&temporary, old.permissions());
    }
    put_in_place(&temporary, &target, old.is_some())?;
    Ok(file_stamp(&target))
}

/// A new file in the folder of `target`, under a name nothing else has.
fn temporary_next_to(target: &Path) -> io::Result<(PathBuf, File)> {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let process = std::process::id();
    loop {
        let n = NUMBER.fetch_add(1, Ordering::Relaxed);
        let path = target.with_file_name(format!("mmpdfedit-{process}-{n}.saving"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            // Left over from a program that was killed.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
}

fn fill(file: &mut File, content: &Content) -> io::Result<()> {
    match content {
        Content::Edited(snapshot) => {
            snapshot.base.copy_to(0, file)?;
            file.write_all(&snapshot.tail)
        }
        Content::CopyOf(source) => io::copy(&mut File::open(source)?, file).map(drop),
        Content::Bytes(bytes) => file.write_all(bytes),
    }
}

/// The temporary file becomes the target. After a failure the temporary file is removed, unless it
/// is the only copy left.
fn put_in_place(temporary: &Path, target: &Path, existed: bool) -> Result<(), SaveError> {
    let moved = if existed {
        replace(temporary, target)
    } else {
        fs::rename(temporary, target)
    };
    let Err(error) = moved else {
        return Ok(());
    };
    if !existed || matches!(target.try_exists(), Ok(true)) {
        let _ = fs::remove_file(temporary);
        return Err(SaveError::Io(error));
    }
    // `ReplaceFileW` can fail after it removed the old file (ERROR_UNABLE_TO_MOVE_REPLACEMENT
    // without a backup name).
    match fs::rename(temporary, target) {
        Ok(()) => Ok(()),
        Err(_) => Err(SaveError::Stranded {
            temporary: temporary.to_path_buf(),
            error,
        }),
    }
}

/// Replaces an existing file, keeping its access rights, attributes and alternate streams.
#[cfg(windows)]
fn replace(temporary: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};

    /// A share may refuse to take over the access rights: the content matters more.
    const REPLACEFILE_IGNORE_MERGE_ERRORS: u32 = 2;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReplaceFileW(
            replaced: *const u16,
            replacement: *const u16,
            backup: *const u16,
            flags: u32,
            exclude: *mut core::ffi::c_void,
            reserved: *mut core::ffi::c_void,
        ) -> i32;
    }

    let wide = |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain([0]).collect() };
    let (replaced, replacement) = (wide(target), wide(temporary));
    // SAFETY: both names are NUL-terminated UTF-16 buffers that live through the call; there is no
    // backup name, and the two reserved pointers must be null.
    let ok = unsafe {
        ReplaceFileW(
            replaced.as_ptr(),
            replacement.as_ptr(),
            null(),
            REPLACEFILE_IGNORE_MERGE_ERRORS,
            null_mut(),
            null_mut(),
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace(temporary: &Path, target: &Path) -> io::Result<()> {
    fs::rename(temporary, target)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// An empty folder of its own for one test.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mm-save-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn edited(base: &str, tail: &str) -> Content {
        Content::Edited(Snapshot {
            password: None,
            file: None,
            base: Arc::new(base.as_bytes().to_vec().into()),
            tail: Arc::new(tail.into()),
            text_readable: false,
        })
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_new_and_an_existing_file_are_written() {
        let dir = folder("write");
        let path = dir.join("a.pdf");
        let first = write(&path, &edited("base", "-one"), None).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"base-one");
        // The stamp of the first save lets the second one through.
        let second = write(&path, &edited("base", "-second"), Some(first)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"base-second");
        assert_eq!(second, file_stamp(&path));
        assert_eq!(names(&dir), ["a.pdf"]);

        let copy = dir.join("b.pdf");
        write(&copy, &Content::CopyOf(path), None).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), b"base-second");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_changed_meanwhile_is_not_replaced() {
        let dir = folder("changed");
        let path = dir.join("a.pdf");
        fs::write(&path, "mine").unwrap();
        let stamp = file_stamp(&path);
        fs::write(&path, "of another program").unwrap();
        let result = write(&path, &edited("new", ""), Some(stamp));
        assert!(matches!(result, Err(SaveError::Changed)));
        assert_eq!(fs::read(&path).unwrap(), b"of another program");
        // A file that is gone is not brought back either.
        fs::remove_file(&path).unwrap();
        let result = write(&path, &edited("new", ""), Some(stamp));
        assert!(matches!(result, Err(SaveError::Changed)));
        assert!(names(&dir).is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failure_keeps_the_old_file_and_leaves_nothing_behind() {
        let dir = folder("failure");
        let path = dir.join("a.pdf");
        fs::write(&path, "old").unwrap();
        // The source of the copy cannot be read.
        let result = write(&path, &Content::CopyOf(dir.join("missing")), None);
        assert!(matches!(result, Err(SaveError::Io(_))));
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(names(&dir), ["a.pdf"]);

        let mut rights = fs::metadata(&path).unwrap().permissions();
        rights.set_readonly(true);
        fs::set_permissions(&path, rights.clone()).unwrap();
        let result = write(&path, &edited("new", ""), None);
        assert!(matches!(result, Err(SaveError::ReadOnly)));
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(names(&dir), ["a.pdf"]);
        #[allow(clippy::permissions_set_readonly_false)] // a file of this test
        rights.set_readonly(false);
        fs::set_permissions(&path, rights).unwrap();
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_held_by_another_program_stays() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = folder("held");
        let path = dir.join("a.pdf");
        fs::write(&path, "old").unwrap();
        // Others may read it, nobody may write or delete it.
        let held = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        let result = write(&path, &edited("new", ""), None);
        assert!(matches!(result, Err(SaveError::Io(_))), "{result:?}");
        drop(held);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(names(&dir), ["a.pdf"]);
        let _ = fs::remove_dir_all(dir);
    }
}
