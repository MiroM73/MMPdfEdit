//! The signed version of a document (#173): the bytes a signature covers, cut out of the file and
//! written to a private folder of the temporary files, where a read-only tab shows them
//! (`app/signed_tab.rs`). A folder is in use while its lock is held; a later start removes those of
//! a program that did not end properly.

use std::fs::{File, TryLockError};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest as _, Sha256};

use crate::pdf::edit::{Stamp, file_stamp};
use crate::sigverify::{Integrity, SigReport};

const LOCK_NAME: &str = "in-use";
/// Never a name from the document: its fields and its file name are not to be trusted here.
const FILE_NAME: &str = "signed.pdf";
/// A folder without a lock file is being made just now, unless it is older than this.
const UNLOCKED_AGE: Duration = Duration::from_secs(60 * 60);
/// How often and how long the engine is given to let go of the file.
const TRIES: u32 = 100;
const PAUSE: Duration = Duration::from_millis(100);

/// Whether the signed version of a signature can be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    No,
    /// The signature is right for these bytes, which end here.
    Verified(usize),
    /// The bytes are those the signature names, but it could not be verified.
    Unverified(usize),
}

/// Something was added after the signature, and what it covers is known.
pub fn offer(sig: &SigReport) -> Offer {
    match (sig.signed_end, sig.integrity) {
        _ if sig.covers_whole_file => Offer::No,
        (Some(end), Integrity::Intact) => Offer::Verified(end),
        (Some(end), Integrity::Cannot) => Offer::Unverified(end),
        _ => Offer::No,
    }
}

#[derive(Debug)]
pub enum CutError {
    /// The file is not the one that was checked.
    Changed,
    Io(io::Error),
}

/// The first `end` bytes of the file, when it still is the file that was checked: `stamp` and
/// `length` are those of the check. Slow for a large file: not for the UI thread.
pub fn cut(path: &Path, stamp: Stamp, length: usize, end: usize) -> Result<Vec<u8>, CutError> {
    if stamp.is_none() || file_stamp(path) != stamp {
        return Err(CutError::Changed);
    }
    let mut bytes = std::fs::read(path).map_err(CutError::Io)?;
    if file_stamp(path) != stamp || bytes.len() != length || end == 0 || end > length {
        return Err(CutError::Changed);
    }
    bytes.truncate(end);
    Ok(bytes)
}

/// What tells two signed versions apart.
pub fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// The folder of all signed versions.
pub fn root() -> PathBuf {
    temp_base().join("signed")
}

/// The folder of the program among the temporary files. Those of Windows are the user's own; elsewhere
/// all users share one folder, so each gets one with its number.
pub(crate) fn temp_base() -> PathBuf {
    #[cfg(unix)]
    let own = format!("MMPdfEdit-{}", user());
    #[cfg(not(unix))]
    let own = "MMPdfEdit";
    std::env::temp_dir().join(own)
}

#[cfg(unix)]
fn user() -> u32 {
    unsafe extern "C" {
        fn getuid() -> u32;
    }
    // SAFETY: the call has no arguments and always succeeds.
    unsafe { getuid() }
}

/// Whether this is a folder and no link to one, and on Unix only this user's.
pub(crate) fn own_folder(folder: &Path) -> io::Result<()> {
    let found = std::fs::symlink_metadata(folder)?;
    #[cfg(windows)]
    let link = {
        use std::os::windows::fs::MetadataExt as _;
        const REPARSE_POINT: u32 = 0x400;
        found.file_attributes() & REPARSE_POINT != 0
    };
    #[cfg(unix)]
    let link = {
        use std::os::unix::fs::MetadataExt as _;
        found.uid() != user() || found.mode() & 0o077 != 0
    };
    #[cfg(not(any(windows, unix)))]
    let link = false;
    if link || !found.is_dir() {
        return Err(io::Error::other(
            "the temporary folder of the program is a link",
        ));
    }
    Ok(())
}

/// Checks `root` and the folder it is in: behind a link everything would happen somewhere else.
pub(crate) fn own_root(root: &Path) -> io::Result<()> {
    root.parent().map_or(Ok(()), own_folder)?;
    own_folder(root)
}

/// Makes `root` and the folder it is in where they are missing.
pub(crate) fn make_root(root: &Path) -> io::Result<()> {
    for folder in root.parent().into_iter().chain([root]) {
        match private_folder(folder) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
    }
    own_root(root)
}

/// Whether locking failed because the file system has no locks at all.
fn no_locks(error: &io::Error) -> bool {
    #[cfg(windows)]
    const CODES: [i32; 2] = [1, 50]; // ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED
    #[cfg(not(windows))]
    const CODES: [i32; 2] = [37, 38]; // ENOLCK, ENOSYS (Linux)
    error.kind() == io::ErrorKind::Unsupported
        || error
            .raw_os_error()
            .is_some_and(|code| CODES.contains(&code))
}

/// Removes the two files of a signed version and its folder, nothing else: a folder with something
/// more in it stays.
fn remove_folder(folder: &Path) -> io::Result<()> {
    for name in [FILE_NAME, LOCK_NAME] {
        match std::fs::remove_file(folder.join(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    std::fs::remove_dir(folder)
}

/// A signed version on disk. The file goes with this value.
#[derive(Debug)]
pub struct TempFile {
    folder: PathBuf,
    /// Held as long as the file is needed.
    lock: Option<File>,
}

impl TempFile {
    /// Writes `bytes` to a new folder under `root`.
    pub fn create(root: &Path, bytes: &[u8]) -> io::Result<Self> {
        make_root(root)?;
        let time = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let folder = root.join(format!("{}-{time}", std::process::id()));
        private_folder(&folder)?;
        // From here on the folder goes when something fails.
        let mut made = Self { folder, lock: None };
        let lock = File::create_new(made.folder.join(LOCK_NAME))?;
        // Without its lock the folder would go when another program starts. (On a file system that
        // has no locks nobody gets one, so there it stays.)
        match lock.try_lock() {
            Err(TryLockError::Error(e)) if no_locks(&e) => {}
            locked => locked?,
        }
        made.lock = Some(lock);
        File::create_new(made.path())?.write_all(bytes)?;
        Ok(made)
    }

    pub fn path(&self) -> PathBuf {
        self.folder.join(FILE_NAME)
    }

    /// Removes the file, waiting for the engine to let go of it. `false`: it is still there.
    fn remove(&mut self, tries: u32) -> bool {
        for turn in 0..tries {
            if turn > 0 {
                std::thread::sleep(PAUSE);
            }
            match std::fs::remove_file(self.path()) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => continue,
                _ => {}
            }
            self.lock = None;
            if remove_folder(&self.folder).is_ok() || !self.folder.exists() {
                return true;
            }
        }
        false
    }

    /// Removes the file now, at the end of the program, within about a second. What stays goes at
    /// the next start.
    pub fn remove_now(mut self) {
        self.remove(10);
        std::mem::forget(self);
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // Nothing more to do when `rest` itself goes, also when the thread does not start.
        let mut rest = std::mem::ManuallyDrop::new(Self {
            folder: std::mem::take(&mut self.folder),
            lock: self.lock.take(),
        });
        // The engine closes the document in its own time; the window does not wait for it.
        let _ = std::thread::Builder::new()
            .name("signed-remove".into())
            .spawn(move || {
                rest.remove(TRIES);
            });
    }
}

/// A new folder that only this user may open (the temporary files of Windows are the user's own).
pub(crate) fn private_folder(folder: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new().mode(0o700).create(folder)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir(folder)
    }
}

/// Removes the folders of signed versions under `root` that no running program uses.
pub fn remove_unused(root: &Path, now: SystemTime) -> usize {
    if own_root(root).is_err() {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(is_version))
        .map(|e| e.path())
        .filter(|folder| own_folder(folder).is_ok() && unused(folder, now))
        .filter(|folder| remove_folder(folder).is_ok())
        .count()
}

/// `<process>-<time>`, the names [`TempFile::create`] gives.
pub(crate) fn is_version(name: &str) -> bool {
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    name.split_once('-')
        .is_some_and(|(process, time)| number(process) && number(time))
}

fn unused(folder: &Path, now: SystemTime) -> bool {
    match File::options().write(true).open(folder.join(LOCK_NAME)) {
        // The lock is given back when `lock` is dropped, just before the folder is removed.
        Ok(lock) => lock.try_lock().is_ok(),
        Err(_) => std::fs::metadata(folder)
            .and_then(|m| m.modified())
            .is_ok_and(|made| now.duration_since(made).is_ok_and(|age| age > UNLOCKED_AGE)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sigverify::verify_file;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mmpdfedit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        private_folder(&dir).unwrap();
        dir
    }

    /// A folder for signed versions as [`root`] says, in a folder of its own.
    fn versions(dir: &Path) -> PathBuf {
        let root = dir.join("signed");
        make_root(&root).unwrap();
        root
    }

    fn sample(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/signatures")
            .join(name)
    }

    fn gone(path: &Path) -> bool {
        (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            !path.exists()
        })
    }

    #[test]
    fn the_file_lives_as_long_as_its_owner() {
        let dir = folder("signed-own");
        let root = dir.join("signed");
        let made = TempFile::create(&root, b"abc").unwrap();
        let other = TempFile::create(&root, b"def").unwrap();
        assert_ne!(made.path(), other.path());
        assert_eq!(std::fs::read(made.path()).unwrap(), b"abc");
        // In use: another program leaves them alone.
        assert_eq!(remove_unused(&root, SystemTime::now()), 0);
        let (first, second) = (made.folder.clone(), other.folder.clone());
        drop(made);
        assert!(gone(&first));
        other.remove_now();
        assert!(!second.exists() && root.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_a_crash_left_goes_at_the_next_start() {
        let dir = folder("signed-crash");
        let root = versions(&dir);
        let left = root.join("1-1");
        private_folder(&left).unwrap();
        std::fs::write(left.join(FILE_NAME), b"x").unwrap();
        // Without a lock file it may be a folder being made now.
        let now = SystemTime::now();
        assert_eq!(remove_unused(&root, now), 0);
        assert_eq!(remove_unused(&root, now + UNLOCKED_AGE * 2), 1);
        assert!(!left.exists());
        private_folder(&left).unwrap();
        std::fs::write(left.join(FILE_NAME), b"x").unwrap();
        std::fs::write(left.join(LOCK_NAME), b"").unwrap();
        assert_eq!(remove_unused(&root, now), 1);
        assert!(!left.exists());
        assert_eq!(remove_unused(&root.join("missing"), now), 0);
        // Another name, or something else in it: not one of these folders.
        for name in ["photos", "1-", "1-1-1", "x1-1"] {
            private_folder(&root.join(name)).unwrap();
        }
        private_folder(&left).unwrap();
        std::fs::write(left.join("a.jpg"), b"x").unwrap();
        assert_eq!(remove_unused(&root, now + UNLOCKED_AGE * 2), 0);
        assert!(left.join("a.jpg").exists() && root.join("photos").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A link to the folder `to` (a junction on Windows, which needs no rights).
    fn link(from: &Path, to: &Path) {
        #[cfg(windows)]
        {
            let mut command = std::process::Command::new("cmd");
            command.args(["/C", "mklink", "/J"]).arg(from).arg(to);
            assert!(command.output().unwrap().status.success());
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, from).unwrap();
    }

    #[test]
    fn nothing_is_made_or_removed_behind_a_link() {
        let dir = folder("signed-link");
        let victim = dir.join("victim");
        let photos = victim.join("1-1");
        private_folder(&victim).unwrap();
        private_folder(&photos).unwrap();
        std::fs::write(photos.join(FILE_NAME), b"x").unwrap();
        let later = SystemTime::now() + UNLOCKED_AGE * 2;
        // The folder itself, and the one it is in.
        link(&dir.join("root"), &victim);
        private_folder(&victim.join("signed")).unwrap();
        private_folder(&victim.join("signed").join("2-2")).unwrap();
        for root in [dir.join("root"), dir.join("root").join("signed")] {
            assert_eq!(remove_unused(&root, later), 0);
            assert!(TempFile::create(&root, b"x").is_err());
        }
        // In a real one: a version that is a link, and one with a link in it.
        let root = versions(&folder("signed-link-in"));
        link(&root.join("1-1"), &photos);
        private_folder(&root.join("2-2")).unwrap();
        link(&root.join("2-2").join("x"), &photos);
        assert_eq!(remove_unused(&root, later), 0);
        assert!(photos.join(FILE_NAME).exists() && victim.join("signed").join("2-2").exists());
        for made in [
            dir.join("root"),
            root.join("1-1"),
            root.join("2-2").join("x"),
        ] {
            let _ = std::fs::remove_dir(&made).or_else(|_| std::fs::remove_file(&made));
        }
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_the_file_that_was_checked_is_cut() {
        let dir = folder("signed-cut");
        let path = dir.join("a.pdf");
        std::fs::write(&path, b"signed+more").unwrap();
        let stamp = file_stamp(&path);
        assert_eq!(cut(&path, stamp, 11, 6).unwrap(), b"signed");
        let changed =
            |stamp, length, end| matches!(cut(&path, stamp, length, end), Err(CutError::Changed));
        assert!(changed(stamp, 12, 6) && changed(stamp, 11, 12) && changed(stamp, 11, 0));
        assert!(changed(None, 11, 6));
        std::fs::write(&path, b"Signed+other").unwrap();
        assert!(changed(stamp, 11, 6));
        std::fs::remove_file(&path).unwrap();
        assert!(changed(stamp, 11, 6));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn it_is_offered_only_for_a_signature_that_fits_its_bytes() {
        let report = verify_file(&sample("signed_two.pdf"), None).unwrap();
        let mut sig = report.signatures[0].clone();
        let end = sig.signed_end.unwrap();
        assert!(!sig.covers_whole_file && end < report.file_len);
        for (integrity, wanted) in [
            (Integrity::Intact, Offer::Verified(end)),
            (Integrity::Cannot, Offer::Unverified(end)),
            (Integrity::DigestMismatch, Offer::No),
            (Integrity::Broken, Offer::No),
        ] {
            sig.integrity = integrity;
            assert_eq!(offer(&sig), wanted);
        }
        // Malformed or not found, and the last signature, which covers everything.
        sig.integrity = Integrity::Intact;
        sig.signed_end = None;
        assert_eq!(offer(&sig), Offer::No);
        assert!(report.signatures.iter().any(|s| s.covers_whole_file));
        for whole in report.signatures.iter().filter(|s| s.covers_whole_file) {
            assert_eq!(offer(whole), Offer::No);
        }
    }

    /// The cut bytes are the file as it was signed: the signature covers all of them.
    #[test]
    fn the_signed_version_is_covered_completely() {
        let path = sample("signed_two.pdf");
        let report = verify_file(&path, None).unwrap();
        let sig = &report.signatures[0];
        let end = sig.signed_end.unwrap();
        let bytes = cut(&path, report.stamp, report.file_len, end).unwrap();
        let alone = crate::sigverify::verify_bytes(&bytes, None).unwrap();
        let same = alone.signatures.iter().find(|s| s.field == sig.field);
        assert!(same.unwrap().covers_whole_file);
        assert_eq!(same.unwrap().integrity, sig.integrity);
    }
}
