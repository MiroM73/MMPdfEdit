//! The Recent Files list: what an entry shows and which entries point to a file that is gone.
//!
//! Asking the file system about a file on an unreachable network share can block for tens of
//! seconds, so `ExistCheck` does it on background threads - one per drive / share, so that a dead
//! share does not hold back the answers about the local disks.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc;

/// Longer full paths are shortened in the middle, so one deep path does not make a huge popup.
pub const MAX_PATH_CHARS: usize = 80;

/// The drive (`c:`) or share (`\\server\share`) of a path, `""` for anything else. Pure text:
/// it must not touch the file system.
pub fn root_of(path: &str) -> String {
    let p = path.replace('/', "\\");
    if let Some(rest) = p.strip_prefix(r"\\") {
        let share: Vec<&str> = rest.split('\\').take(2).collect();
        return format!(r"\\{}", share.join("\\")).to_lowercase();
    }
    match p.as_bytes() {
        [drive, b':', ..] if drive.is_ascii_alphabetic() => p[..2].to_lowercase(),
        _ => String::new(),
    }
}

/// Which of `paths` (all of one `root`) are gone, asking `exists`. Windows answers "not found" for
/// a file of an unreachable server or of a drive that is not there, so the drive / share is asked
/// first: when it does not answer, nothing on it counts as gone. An error also keeps the entry.
fn find_gone(
    root: &str,
    paths: Vec<String>,
    exists: impl Fn(&str) -> std::io::Result<bool>,
) -> Vec<(String, bool)> {
    let reachable = root.is_empty() || matches!(exists(&format!(r"{root}\")), Ok(true));
    paths
        .into_iter()
        .map(|p| {
            let gone = reachable && matches!(exists(&p), Ok(false));
            (p, gone)
        })
        .collect()
}

/// A path of at most about `max` characters: the beginning, `…` and the whole file name.
/// `None` = it is short enough already.
pub fn elide_middle(path: &str, max: usize) -> Option<String> {
    if path.chars().count() <= max {
        return None;
    }
    // The file name with the separator in front of it.
    let name = &path[path.rfind(['\\', '/']).unwrap_or(0)..];
    let head = max.saturating_sub(name.chars().count() + 1);
    let head: String = path.chars().take(head).collect();
    Some(format!("{head}…{name}"))
}

/// The text of an entry and of its tooltip: the file name with the path in the tooltip, or the
/// other way round with `full_path`.
pub fn label(path: &str, name: String, full_path: bool) -> (String, String) {
    if !full_path {
        return (name, path.to_owned());
    }
    match elide_middle(path, MAX_PATH_CHARS) {
        // A shortened path is shown whole in the tooltip.
        Some(short) => (short, path.to_owned()),
        None => (path.to_owned(), name),
    }
}

/// Which of the files are gone, found out in the background. The answers are kept, so the next
/// opening of the list starts from the last known state.
pub struct ExistCheck {
    missing: HashSet<String>,
    /// Roots a thread is still working on (no second thread is started for them).
    busy: HashSet<String>,
    tx: mpsc::Sender<Answer>,
    rx: mpsc::Receiver<Answer>,
}

/// What one thread found: its root and, per path, whether the file is gone.
type Answer = (String, Vec<(String, bool)>);

impl Default for ExistCheck {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            missing: HashSet::new(),
            busy: HashSet::new(),
            tx,
            rx,
        }
    }
}

impl ExistCheck {
    /// Asks about `files`; `repaint` is called when an answer arrived.
    pub fn start(&mut self, files: &[String], repaint: impl Fn() + Clone + Send + 'static) {
        let mut roots: HashMap<String, Vec<String>> = HashMap::new();
        for f in files {
            roots.entry(root_of(f)).or_default().push(f.clone());
        }
        for (root, paths) in roots {
            if !self.busy.insert(root.clone()) {
                continue;
            }
            let (tx, repaint, name) = (self.tx.clone(), repaint.clone(), root.clone());
            let spawned = std::thread::Builder::new()
                .name("recent-files".into())
                .spawn(move || {
                    let found = find_gone(&name, paths, |p| Path::new(p).try_exists());
                    // The receiver is gone when the program ends.
                    let _ = tx.send((name, found));
                    repaint();
                });
            if spawned.is_err() {
                self.busy.remove(&root);
            }
        }
    }

    /// Takes the answers that arrived.
    pub fn poll(&mut self) {
        while let Ok((root, found)) = self.rx.try_recv() {
            self.busy.remove(&root);
            for (path, gone) in found {
                if gone {
                    self.missing.insert(path);
                } else {
                    self.missing.remove(&path);
                }
            }
        }
    }

    /// Known to be gone (`false` also while nobody knows yet).
    pub fn is_missing(&self, path: &str) -> bool {
        self.missing.contains(path)
    }

    /// A thread is still checking files.
    pub fn is_busy(&self) -> bool {
        !self.busy.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn the_root_is_the_drive_or_the_share() {
        assert_eq!(root_of(r"D:\Docs\a.pdf"), "d:");
        assert_eq!(root_of("d:/Docs/a.pdf"), "d:");
        assert_eq!(root_of(r"\\Server\Share\x\a.pdf"), r"\\server\share");
        assert_eq!(root_of("/home/a.pdf"), "");
        assert_eq!(root_of("a.pdf"), "");
        assert_eq!(root_of("ž:"), "");
    }

    #[test]
    fn a_long_path_keeps_its_beginning_and_the_file_name() {
        assert_eq!(elide_middle(r"D:\a\b.pdf", 20), None);
        let long = r"D:\Documents\Invoices\2026\December\Invoice.pdf";
        let short = elide_middle(long, 30).unwrap();
        assert_eq!(short, r"D:\Documents\Invo…\Invoice.pdf");
        assert_eq!(short.chars().count(), 30);
        // A name longer than the limit is not cut; non-ASCII paths are counted in characters.
        assert_eq!(
            elide_middle(r"D:\x\dlhý názov.pdf", 5).unwrap(),
            r"…\dlhý názov.pdf"
        );
        assert_eq!(
            elide_middle("čččččččččč.pdf", 5).unwrap(),
            "…čččččččččč.pdf"
        );
    }

    #[test]
    fn the_tooltip_shows_the_other_form() {
        let name = || "b.pdf".to_owned();
        assert_eq!(
            label(r"D:\a\b.pdf", name(), false),
            ("b.pdf".into(), r"D:\a\b.pdf".into())
        );
        assert_eq!(
            label(r"D:\a\b.pdf", name(), true),
            (r"D:\a\b.pdf".into(), "b.pdf".into())
        );
        let long = format!(r"D:\{}\b.pdf", "x".repeat(200));
        let (text, tip) = label(&long, name(), true);
        assert!(text.chars().count() <= MAX_PATH_CHARS && text.ends_with(r"\b.pdf"));
        assert_eq!(tip, long);
    }

    #[test]
    fn nothing_is_gone_on_a_drive_or_share_that_does_not_answer() {
        let paths = || vec![r"x:\a.pdf".to_owned(), r"x:\b.pdf".to_owned()];
        let gone = |found: Vec<(String, bool)>| found.into_iter().filter(|(_, g)| *g).count();
        // The drive is there, one file is not.
        let found = find_gone("x:", paths(), |p| Ok(p != r"x:\b.pdf"));
        assert_eq!(found[1], (r"x:\b.pdf".to_owned(), true));
        assert_eq!(gone(found), 1);
        // "Not found" for everything, the drive included: it is not there, keep the entries.
        assert_eq!(gone(find_gone("x:", paths(), |_| Ok(false))), 0);
        let denied = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(gone(find_gone("x:", paths(), |_| Err(denied()))), 0);
        // No drive or share to ask (other systems, relative paths).
        assert_eq!(gone(find_gone("", paths(), |_| Ok(false))), 2);
    }

    #[test]
    fn missing_files_are_found_in_the_background() {
        let dir = std::env::temp_dir().join(format!("mmpdfedit-recent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let there = dir.join("there.pdf").to_string_lossy().into_owned();
        let gone = dir.join("gone.pdf").to_string_lossy().into_owned();
        std::fs::write(&there, b"x").unwrap();
        let files = [there.clone(), gone.clone()];
        let wait = |check: &mut ExistCheck| {
            let start = Instant::now();
            while check.is_busy() && start.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(5));
                check.poll();
            }
            assert!(!check.is_busy());
        };
        let mut check = ExistCheck::default();
        assert!(!check.is_missing(&gone), "not known yet");
        check.start(&files, || {});
        wait(&mut check);
        assert!(check.is_missing(&gone) && !check.is_missing(&there));
        // The file came back: the next check shows it again.
        std::fs::write(&gone, b"x").unwrap();
        check.start(&files, || {});
        wait(&mut check);
        assert!(!check.is_missing(&gone));
        let _ = std::fs::remove_dir_all(dir);
    }
}
