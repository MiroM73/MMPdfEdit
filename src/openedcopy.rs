//! The copies of attached files that were opened with their program (#249): each lies in a folder of
//! its own among the temporary files. The user may have edited and saved it there, and then it is the
//! only one with the changes. So a record next to the folder says what was written, and a later start
//! removes only a copy that is old **and** still exactly that. A copy without a record (made by an
//! older version) is left alone.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::signedversion::{is_version, make_root, own_folder, own_root, private_folder};

/// Unchanged copies older than this are removed.
pub const MAX_AGE: Duration = crate::recovery::MAX_AGE;
/// A longer record is not one of ours.
const MAX_RECORD: u64 = 64 * 1024;

/// What was written into the folder of the same name.
#[derive(Serialize, Deserialize)]
struct Record {
    /// The name of the file in the folder.
    name: String,
    len: u64,
    sha256: [u8; 32],
    /// Seconds since 1970.
    written: u64,
}

/// The folder of all these copies.
pub fn root() -> PathBuf {
    crate::signedversion::temp_base().join("attachments")
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Writes `data` as `name` (a safe file name) into a new folder under `root`.
pub fn create(root: &Path, name: &str, data: &[u8], now: SystemTime) -> io::Result<PathBuf> {
    make_root(root)?;
    let time = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let folder = root.join(format!("{}-{time}", std::process::id()));
    private_folder(&folder)?;
    let path = folder.join(name);
    if let Err(e) = File::create_new(&path).and_then(|mut f| f.write_all(data)) {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&folder);
        return Err(e);
    }
    let record = Record {
        name: name.to_owned(),
        len: data.len() as u64,
        sha256: Sha256::digest(data).into(),
        written: seconds(now),
    };
    // Without a record the copy only stays for ever: no reason not to open it.
    if let Ok(json) = serde_json::to_vec(&record) {
        let _ = std::fs::write(record_path(&folder), json);
    }
    Ok(path)
}

fn record_path(folder: &Path) -> PathBuf {
    folder.with_extension("json")
}

fn read_record(path: &Path) -> Option<Record> {
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut text = Vec::new();
    let file = File::open(path).ok()?;
    file.take(MAX_RECORD).read_to_end(&mut text).ok()?;
    let record: Record = serde_json::from_slice(&text).ok()?;
    // Nothing but a plain name: the file is in the folder and nowhere else.
    let name = Path::new(&record.name);
    (name.file_name() == Some(name.as_os_str())).then_some(record)
}

/// Removes the copies under `root` that are older than [`MAX_AGE`] and unchanged. Returns how many
/// went. Slow for large files: not for the UI thread.
pub fn remove_old(root: &Path, now: SystemTime) -> usize {
    if own_root(root).is_err() {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let records = entries.flatten().map(|e| e.path()).filter(|path| {
        path.extension().is_some_and(|e| e == "json")
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(is_version)
    });
    let mut removed = 0;
    for path in records {
        let Some(record) = read_record(&path) else {
            continue;
        };
        if seconds(now).saturating_sub(record.written) < MAX_AGE.as_secs() {
            continue;
        }
        let folder = path.with_extension("");
        let done = match remove_unchanged(&folder, &record) {
            Ok(gone) => {
                removed += usize::from(gone);
                true
            }
            // The user has deleted it.
            Err(e) => e.kind() == io::ErrorKind::NotFound,
        };
        if done {
            // Only when it is empty: what another program saved there stays.
            if own_folder(&folder).is_ok() {
                let _ = std::fs::remove_dir(&folder);
            }
            let _ = std::fs::remove_file(&path);
        }
    }
    removed
}

/// Removes the file of `record` when it is what was written; `false`: it was changed and belongs to
/// the user now. An error (it is open in a program, for example): to be tried at the next start.
fn remove_unchanged(folder: &Path, record: &Record) -> io::Result<bool> {
    own_folder(folder)?;
    let path = folder.join(&record.name);
    if !std::fs::symlink_metadata(&path)?.is_file() {
        return Ok(false);
    }
    // Held until the file is gone, so nobody can write to it after it was compared.
    let mut file = open_alone(&path)?;
    if file.metadata()?.len() != record.len {
        return Ok(false);
    }
    let mut hash = Sha256::new();
    let mut piece = vec![0; 1 << 20];
    loop {
        match file.read(&mut piece)? {
            0 => break,
            n => hash.update(&piece[..n]),
        }
    }
    if <[u8; 32]>::from(hash.finalize()) != record.sha256 {
        return Ok(false);
    }
    std::fs::remove_file(&path)?;
    Ok(true)
}

/// Opens the file for reading. On Windows it fails while any program has the file open, and until
/// it is closed the others can only delete it.
fn open_alone(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_SHARE_DELETE: u32 = 4;
        options.share_mode(FILE_SHARE_DELETE);
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `root` of its own for a test, removed at the end.
    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Self {
            let base = std::env::temp_dir()
                .join(format!("mmpdfedit-opened-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            Self(base.join("attachments"))
        }

        fn copy(&self, name: &str) -> PathBuf {
            create(&self.0, name, b"attached", SystemTime::now()).unwrap()
        }

        fn records(&self) -> usize {
            let entries = std::fs::read_dir(&self.0).unwrap().flatten();
            entries
                .filter(|e| e.path().extension().is_some_and(|e| e == "json"))
                .count()
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    fn later() -> SystemTime {
        SystemTime::now() + MAX_AGE + Duration::from_secs(60)
    }

    #[test]
    fn only_an_old_copy_goes() {
        let root = Root::new("old");
        let path = root.copy("a.txt");
        assert_eq!(std::fs::read(&path).unwrap(), b"attached");
        let almost = SystemTime::now() + MAX_AGE - Duration::from_secs(60);
        assert_eq!(remove_old(&root.0, almost), 0);
        assert!(path.exists());
        assert_eq!(remove_old(&root.0, later()), 1);
        assert!(!path.parent().unwrap().exists());
        assert_eq!(root.records(), 0);
        assert_eq!(remove_old(&root.0.join("missing"), later()), 0);
    }

    /// Also with the length and the time it had before.
    #[test]
    fn a_changed_copy_stays_for_good() {
        let root = Root::new("changed");
        for new in [&b"ATTACHED"[..], b"longer than before"] {
            let path = root.copy("a.txt");
            let time = std::fs::metadata(&path).unwrap().modified().unwrap();
            std::fs::write(&path, new).unwrap();
            let file = File::options().write(true).open(&path).unwrap();
            file.set_modified(time).unwrap();
            drop(file);
            assert_eq!(remove_old(&root.0, later()), 0);
            assert_eq!(std::fs::read(&path).unwrap(), new);
            assert_eq!(root.records(), 0);
            // Not even when it gets the old content again.
            std::fs::write(&path, b"attached").unwrap();
            assert_eq!(remove_old(&root.0, later()), 0);
            assert!(path.exists());
        }
    }

    #[test]
    fn what_the_program_did_not_write_stays() {
        let root = Root::new("foreign");
        let path = root.copy("a.txt");
        let beside = path.with_file_name("a (2).txt");
        std::fs::write(&beside, b"saved by another program").unwrap();
        // As older versions made them: no record.
        let old = root.copy("b.txt");
        std::fs::remove_file(record_path(old.parent().unwrap())).unwrap();
        std::fs::write(root.0.join("notes.json"), b"{}").unwrap();
        std::fs::write(root.0.join("1-2.json"), b"no record").unwrap();
        assert_eq!(remove_old(&root.0, later()), 1);
        assert!(!path.exists());
        assert!(beside.exists() && old.exists());
        assert!(root.0.join("notes.json").exists() && root.0.join("1-2.json").exists());
    }

    #[test]
    fn a_copy_the_user_deleted_leaves_nothing() {
        let root = Root::new("deleted");
        let (file, folder) = (root.copy("a.txt"), root.copy("b.txt"));
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_dir_all(folder.parent().unwrap()).unwrap();
        assert_eq!(remove_old(&root.0, later()), 0);
        assert!(!file.parent().unwrap().exists());
        assert_eq!(root.records(), 0);
    }

    /// A record cannot lead out of its folder.
    #[test]
    fn a_record_with_a_path_is_ignored() {
        let root = Root::new("path");
        let path = root.copy("a.txt");
        let victim = root.0.join("victim.txt");
        std::fs::write(&victim, b"attached").unwrap();
        let record = record_path(path.parent().unwrap());
        for name in ["../victim.txt", "..", "", victim.to_str().unwrap()] {
            let mut changed = read_record(&record).unwrap_or(Record {
                name: String::new(),
                len: 8,
                sha256: Sha256::digest(b"attached").into(),
                written: 0,
            });
            changed.name = name.to_owned();
            std::fs::write(&record, serde_json::to_vec(&changed).unwrap()).unwrap();
            assert_eq!(remove_old(&root.0, later()), 0, "{name}");
            assert!(victim.exists() && path.exists());
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_copy_that_is_open_waits_for_the_next_start() {
        let root = Root::new("open");
        let path = root.copy("a.txt");
        let reader = File::open(&path).unwrap();
        assert_eq!(remove_old(&root.0, later()), 0);
        assert!(path.exists());
        assert_eq!(root.records(), 1);
        drop(reader);
        assert_eq!(remove_old(&root.0, later()), 1);
        assert!(!path.exists());
    }

    /// The folder was replaced by a link to another one: nothing behind it is touched.
    #[test]
    fn a_link_is_not_followed() {
        let root = Root::new("link");
        let path = root.copy("a.txt");
        let folder = path.parent().unwrap();
        let elsewhere = root.0.parent().unwrap().join("elsewhere");
        std::fs::rename(folder, &elsewhere).unwrap();
        #[cfg(windows)]
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([folder, elsewhere.as_path()])
            .output()
            .is_ok_and(|o| o.status.success());
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&elsewhere, folder).is_ok();
        assert!(made);
        assert_eq!(remove_old(&root.0, later()), 0);
        assert!(elsewhere.join("a.txt").exists());
        let _ = std::fs::remove_dir(folder).or_else(|_| std::fs::remove_file(folder));
    }
}
