//! Lists the PDF files of a folder (and its subfolders) for the folder search. Pure file system
//! code, run on a thread of its own: it never touches the UI or the PDF engine.
//!
//! A folder is walked once: directory links (symlinks, junctions) are followed, but a directory
//! that was already visited (by its canonical path) is not entered again, so a link back to a
//! parent cannot loop. The walk stops at `max_files` files (and a sane number of directories).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// More PDF files than this are not listed (`Scan::truncated`).
pub const MAX_FILES: usize = 5000;
/// More directories than this are not entered.
const MAX_DIRS: usize = 50_000;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Scan {
    /// The PDF files in walking order (files of a folder first, then its subfolders; names sorted).
    pub files: Vec<PathBuf>,
    /// The limit was reached; there are more files (or folders) than listed.
    pub truncated: bool,
    /// Folders that could not be read (no access).
    pub unreadable: usize,
}

fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

/// Walks `root`; `cancel` ends the walk early (the files found so far are returned).
pub fn scan(root: &Path, recursive: bool, max_files: usize, cancel: &AtomicBool) -> Scan {
    let mut out = Scan::default();
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut stack = vec![root.to_path_buf()];
    let mut dirs = 0;
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        // The canonical path is what makes links back to a parent harmless.
        let key = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !visited.insert(key) {
            continue;
        }
        dirs += 1;
        if dirs > MAX_DIRS {
            out.truncated = true;
            break;
        }
        let Ok(read) = fs::read_dir(&dir) else {
            out.unreadable += 1;
            continue;
        };
        let mut files = Vec::new();
        let mut subdirs = Vec::new();
        for entry in read.flatten() {
            let path = entry.path();
            // `metadata` follows links: a link to a folder is a folder, a broken link is nothing.
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                subdirs.push(path);
            } else if meta.is_file() && is_pdf(&path) {
                files.push(path);
            }
        }
        let by_name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
        files.sort_by_key(by_name);
        subdirs.sort_by_key(by_name);
        for file in files {
            if out.files.len() >= max_files {
                out.truncated = true;
                return out;
            }
            out.files.push(file);
        }
        if recursive {
            // Pushed in reverse so the stack pops them in name order.
            stack.extend(subdirs.into_iter().rev());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("mmpdfedit-scan-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    fn names(scan: &Scan, root: &Path) -> Vec<String> {
        scan.files
            .iter()
            .map(|p| {
                p.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/")
            })
            .collect()
    }

    #[test]
    fn lists_pdfs_of_the_folder_and_its_subfolders() {
        let root = temp_dir("list");
        for f in ["b.pdf", "a.PDF", "note.txt", "sub/c.pdf", "sub/deep/d.pdf"] {
            touch(&root.join(f));
        }
        let no = AtomicBool::new(false);
        let all = scan(&root, true, MAX_FILES, &no);
        assert_eq!(
            names(&all, &root),
            ["a.PDF", "b.pdf", "sub/c.pdf", "sub/deep/d.pdf"]
        );
        let top = scan(&root, false, MAX_FILES, &no);
        assert_eq!(names(&top, &root), ["a.PDF", "b.pdf"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_limit_truncates_and_cancel_stops() {
        let root = temp_dir("limit");
        for i in 0..5 {
            touch(&root.join(format!("f{i}.pdf")));
        }
        let no = AtomicBool::new(false);
        let limited = scan(&root, true, 3, &no);
        assert_eq!(limited.files.len(), 3);
        assert!(limited.truncated);
        let stop = AtomicBool::new(true);
        assert!(scan(&root, true, MAX_FILES, &stop).files.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    /// A link back to a parent must not make the walk loop (skipped when links cannot be made).
    #[test]
    fn a_link_to_a_parent_does_not_loop() {
        let root = temp_dir("loop");
        touch(&root.join("sub/a.pdf"));
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&root, root.join("sub/back")).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(&root, root.join("sub/back")).is_ok();
        if !linked {
            eprintln!("skipped, no symlinks");
            let _ = fs::remove_dir_all(&root);
            return;
        }
        let no = AtomicBool::new(false);
        let found = scan(&root, true, MAX_FILES, &no);
        assert_eq!(names(&found, &root), ["sub/a.pdf"]);
        let _ = fs::remove_dir_all(&root);
    }
}
