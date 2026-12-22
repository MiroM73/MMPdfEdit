//! Portable mode (#127): when `portable.txt` (or a `data\config.json`) lies next to the exe, the
//! settings and all other state files live in `<exe folder>\data` instead of `%APPDATA%\MMPdfEdit`,
//! so a copy on a USB stick takes everything with it.
//!
//! Temporary files (`%TEMP%`) stay where they are; the only thing outside the folder is the
//! default-app registration in the registry that the user asks for.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The marker file next to the exe.
pub const MARKER: &str = "portable.txt";
/// The data folder next to the exe.
pub const DATA_DIR: &str = "data";

/// The data folder of a portable copy in `exe_dir`, `None` for an installed program. A mere folder
/// called `data` is not enough (the exe may lie in Downloads): `portable.txt` must be a file, or
/// `data\config.json` must exist.
pub fn data_dir(exe_dir: &Path) -> Option<PathBuf> {
    let data = exe_dir.join(DATA_DIR);
    (exe_dir.join(MARKER).is_file() || data.join("config.json").is_file()).then_some(data)
}

static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

/// The data folder of this process (decided once from the place of the exe).
pub fn dir() -> Option<&'static Path> {
    DIR.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        data_dir(exe.parent()?)
    })
    .as_deref()
}

/// This is a portable copy.
pub fn is_on() -> bool {
    dir().is_some()
}

/// Creates the data folder and checks that a file can be written there. `Err` carries the reason.
pub fn check_writable(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let probe = dir.join(format!(".write-test-{}", std::process::id()));
    std::fs::write(&probe, b"").map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("mmpdfedit-portable-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn nothing_next_to_the_exe_is_an_installed_program() {
        let d = temp("none");
        assert_eq!(data_dir(&d), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn marker_file_makes_it_portable() {
        let d = temp("marker");
        std::fs::write(d.join(MARKER), b"").unwrap();
        assert_eq!(data_dir(&d), Some(d.join("data")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_bare_data_folder_is_not_enough() {
        let d = temp("bare");
        std::fs::create_dir_all(d.join("data")).unwrap();
        assert_eq!(data_dir(&d), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn data_with_config_makes_it_portable() {
        let d = temp("config");
        std::fs::create_dir_all(d.join("data")).unwrap();
        std::fs::write(d.join("data").join("config.json"), b"{}").unwrap();
        assert_eq!(data_dir(&d), Some(d.join("data")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_folder_called_portable_txt_does_not_count() {
        let d = temp("folder");
        std::fs::create_dir_all(d.join(MARKER)).unwrap();
        assert_eq!(data_dir(&d), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn writable_check_creates_the_folder() {
        let d = temp("write");
        let data = d.join("data");
        assert!(check_writable(&data).is_ok());
        assert!(data.is_dir());
        // A file where the folder should be cannot be written into.
        let file = d.join("file");
        std::fs::write(&file, b"x").unwrap();
        assert!(check_writable(&file.join("sub")).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The per-user folder of the program is derived in one place only (`Config::dir`), so portable
    /// mode cannot be bypassed by a new file.
    #[test]
    fn config_dir_is_used_in_one_place_only() {
        let mut found = Vec::new();
        let mut stack = vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let text = std::fs::read_to_string(&p).unwrap();
                    let needle = ["dirs::", "config_dir("].concat();
                    let appdata = ["\"APP", "DATA\""].concat();
                    if text.contains(&needle) || text.contains(&appdata) {
                        found.push(p.file_name().unwrap().to_string_lossy().into_owned());
                    }
                }
            }
        }
        found.retain(|n| n != "portable.rs");
        found.sort();
        assert_eq!(found, ["config.rs".to_string()], "{found:?}");
    }
}
