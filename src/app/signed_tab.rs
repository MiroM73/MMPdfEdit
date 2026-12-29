//! The tab of a signed version (#173): the bytes one signature covers, opened from the Signatures
//! window. The tab is read-only for good. `DocEdit::read_only` refuses the changes, the service
//! never makes an edit session for it (`PdfService::open_read_only`), and `Action::changes_document`
//! names the commands that are not run. The file is a temporary one (`signedversion.rs`); the tab is
//! not a tab of the original: it has a key of its own no path can have, and it is in no list that
//! outlives it (recent files, session, places).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::document::{file_name, lexical_key};
use crate::app::*;
use crate::pdf::edit::Stamp;
use crate::signedversion::{self, CutError, TempFile};
use crate::view::{ViewMode, ZoomMode};

/// What a tab with a signed version knows of it.
pub(in crate::app) struct SignedVersion {
    /// The path of the document the version was cut out of, and its `lexical_key`.
    pub original: PathBuf,
    pub original_key: String,
    /// The field of the signature; empty when it has no name.
    pub field: String,
    /// The signature was verified (otherwise it could not be, #173).
    pub verified: bool,
    digest: [u8; 32],
    /// Goes when the tab is closed.
    file: TempFile,
}

impl SignedVersion {
    /// Both keys of the original, which no file is written over.
    pub fn original_keys(&self) -> [String; 2] {
        let real = document::path_key(&self.original);
        [self.original_key.clone(), real]
    }
}

/// What the Signatures window asks for.
pub(in crate::app) struct Wanted {
    pub source: PathBuf,
    pub password: Option<String>,
    pub stamp: Stamp,
    pub length: usize,
    pub end: usize,
    pub field: String,
    pub verified: bool,
}

type Made = Result<([u8; 32], TempFile), CutError>;

/// A version being cut out.
pub(in crate::app) struct Cutting {
    answer: Receiver<Made>,
    original: PathBuf,
    original_key: String,
    field: String,
    verified: bool,
    password: Option<String>,
}

/// The tab of a signed version of `original`.
fn signed_tab(version: SignedVersion, zoom: ZoomMode, view: ViewMode) -> DocTab {
    let stem = version.original.file_stem().unwrap_or_default();
    let name = t!("signed.file_name", name = stem.to_string_lossy());
    // The file is not there: what is offered next to the original (Save As) gets this name.
    let path = version.original.with_file_name(format!("{name}.pdf"));
    let mut tab = DocTab::new(path, zoom, view, 0);
    // `lexical_key` makes absolute paths: none is like this.
    let hex: String = version.digest.iter().map(|b| format!("{b:02x}")).collect();
    tab.lexical = format!("signed:{hex}:{}", version.original_key);
    tab.read_from = Some(version.file.path());
    tab.signed = Some(version);
    tab
}

impl DocTab {
    /// The path the tab strip tells: that of the original for a signed version.
    pub(in crate::app) fn shown_path(&self) -> &Path {
        self.signed.as_ref().map_or(&self.path, |s| &s.original)
    }

    /// The original of a signed version, or the document itself.
    fn origin(&self) -> (PathBuf, String) {
        match &self.signed {
            Some(s) => (s.original.clone(), s.original_key.clone()),
            None => (self.path.clone(), self.lexical.clone()),
        }
    }
}

impl App {
    /// The active document is a signed version.
    pub(in crate::app) fn read_only_active(&self) -> bool {
        self.doc().is_some_and(|d| d.edit.read_only())
    }

    /// `true`, and a word why, when the active document may not be changed for good.
    pub(in crate::app) fn refuse_read_only(&mut self) -> bool {
        let refused = self.read_only_active();
        if refused {
            self.info(t!("signed.read_only"));
        }
        refused
    }

    pub(in crate::app) fn cutting_signed(&self) -> bool {
        self.cutting.is_some()
    }

    /// Cuts the signed version of the active document out on a thread; the tab comes with the
    /// answer.
    pub(in crate::app) fn open_signed_version(&mut self, ctx: &egui::Context, wanted: Wanted) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        if self.cutting.is_some() {
            return;
        }
        let (original, original_key) = tab.origin();
        let (tx, answer) = channel();
        let repaint = ctx.clone();
        let (source, stamp) = (wanted.source, wanted.stamp);
        let (length, end) = (wanted.length, wanted.end);
        let spawned = std::thread::Builder::new()
            .name("signed-version".into())
            .spawn(move || {
                let made = || {
                    let bytes = signedversion::cut(&source, stamp, length, end)?;
                    let file =
                        TempFile::create(&signedversion::root(), &bytes).map_err(CutError::Io)?;
                    Ok((signedversion::digest(&bytes), file))
                };
                let _ = tx.send(made());
                repaint.request_repaint();
            });
        match spawned {
            Ok(_) => {
                self.cutting = Some(Cutting {
                    answer,
                    original,
                    original_key,
                    field: wanted.field,
                    verified: wanted.verified,
                    password: wanted.password,
                });
            }
            Err(e) => self.info(t!("signed.error", error = e)),
        }
    }

    /// Every frame: opens the version that was cut out, or shows the tab that has it already.
    pub(in crate::app) fn signed_version_frame(&mut self) {
        let Some(cutting) = &self.cutting else {
            return;
        };
        let made = match cutting.answer.try_recv() {
            Ok(made) => made,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(CutError::Io(std::io::Error::other("internal error")))
            }
        };
        let Some(cutting) = self.cutting.take() else {
            return;
        };
        let (digest, file) = match made {
            Ok(made) => made,
            Err(CutError::Changed) => return self.info(t!("signed.changed")),
            Err(CutError::Io(e)) => return self.info(t!("signed.error", error = e)),
        };
        let zoom = self.zoom_for(&cutting.original);
        let version = SignedVersion {
            original: cutting.original,
            original_key: cutting.original_key,
            field: cutting.field,
            verified: cutting.verified,
            digest,
            file,
        };
        let mut tab = signed_tab(version, zoom, self.default_view_mode());
        if let Some(open) = self.tabs.iter().position(|t| t.lexical == tab.lexical) {
            // The file just made goes with `tab`.
            return self.activate_tab(self.view_here(open));
        }
        tab.dark = Dark::new(self.cfg.dark_start, self.cfg.dark_keep_images);
        let index = self.push_tab(tab);
        self.activate_tab(index);
        self.start_opening_with(index, cutting.password);
    }

    /// The bar above a signed version: what it is, and that it cannot be changed.
    pub(in crate::app) fn signed_version_bar(&self, ui: &mut egui::Ui) {
        let Some(signed) = self.active_tab().and_then(|t| t.signed.as_ref()) else {
            return;
        };
        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .inner_margin(6.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let color = ui.visuals().warn_fg_color;
                let text = egui::RichText::new(bar_text(signed)).color(color);
                ui.add(egui::Label::new(text).wrap())
                    .on_hover_text(t!("signed.bar.hint", path = signed.original.display()));
            });
    }

    /// At the start: the files of programs that did not end properly (on a thread).
    pub(in crate::app) fn clean_signed_versions(&self) {
        std::thread::spawn(|| {
            signedversion::remove_unused(&signedversion::root(), std::time::SystemTime::now());
        });
    }

    /// The program ends: the files go now, the threads that remove them would not live long enough.
    pub(in crate::app) fn signed_versions_exit(&mut self) {
        for tab in &mut self.tabs {
            let Some(signed) = tab.signed.take() else {
                continue;
            };
            if let Some(id) = tab.doc.as_ref().map(|d| d.id).or(tab.opening) {
                self.pdf.close(id);
            }
            signed.file.remove_now();
        }
    }
}

fn bar_text(signed: &SignedVersion) -> String {
    let file = file_name(&signed.original);
    let mut text = if signed.field.is_empty() {
        t!("signed.bar", file = file)
    } else {
        t!("signed.bar.field", file = file, field = &signed.field)
    };
    if !signed.verified {
        text = format!("{text} {}", t!("signed.unverified"));
    }
    text
}

/// The name of a tab in the strip, cut to `max` characters: a signed version keeps the words that
/// say what it is.
pub(in crate::app) fn short_label(label: &str, signed: bool, max: usize) -> String {
    let cut = |text: &str, max: usize| {
        if text.chars().count() > max {
            text.chars().take(max - 1).collect::<String>() + "…"
        } else {
            text.to_owned()
        }
    };
    if signed {
        // Longer than other tabs rather than two that look alike.
        t!("signed.tab", name = cut(label, max * 2 / 3))
    } else {
        cut(label, max)
    }
}

/// Whether the path is the original of the signed version in the tab.
pub(in crate::app) fn is_original(tab: &DocTab, path: &Path) -> bool {
    let key = lexical_key(path);
    tab.signed.as_ref().is_some_and(|s| {
        s.original_key == key
            || (path.exists() && document::path_key(path) == document::path_key(&s.original))
    })
}

#[cfg(test)]
pub(in crate::app) mod tests {
    use super::*;

    fn version(root: &Path, bytes: &[u8]) -> SignedVersion {
        let original = root.join("contract.pdf");
        SignedVersion {
            original_key: lexical_key(&original),
            original,
            field: "Buyer".into(),
            verified: true,
            digest: signedversion::digest(bytes),
            file: TempFile::create(&root.join("own").join("signed"), bytes).unwrap(),
        }
    }

    fn root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mmpdfedit-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub(in crate::app) fn tab(root: &Path, bytes: &[u8]) -> DocTab {
        signed_tab(version(root, bytes), ZoomMode::FitWidth, ViewMode::Single)
    }

    #[test]
    fn a_signed_version_is_no_tab_of_the_original() {
        let root = root("signed-tab");
        let tab_a = tab(&root, b"a");
        let original = root.join("contract.pdf");
        assert!(!tab_a.matches(&lexical_key(&original)));
        assert!(!tab_a.matches(&lexical_key(&tab_a.path)));
        assert!(is_original(&tab_a, &original) && !is_original(&tab_a, &tab_a.path));
        let keys = tab_a.signed.as_ref().unwrap().original_keys();
        assert_eq!(keys[0], lexical_key(&original));
        std::fs::write(&original, b"x").unwrap();
        assert!(keys.contains(&document::path_key(&original)));
        // The same version again is the same tab, another one is not.
        assert_eq!(tab_a.lexical, tab(&root, b"a").lexical);
        assert_ne!(tab_a.lexical, tab(&root, b"b").lexical);
        // It is read from the temporary file, and a version of a version names the original.
        assert_eq!(
            tab_a.read_from,
            tab_a.signed.as_ref().map(|s| s.file.path())
        );
        assert_eq!(tab_a.origin().0, original);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_name_says_what_it_is() {
        let root = root("signed-name");
        let tab = tab(&root, b"a");
        assert_eq!(tab.name(), t!("signed.tab", name = "contract.pdf"));
        let long = short_label(&"x".repeat(80), true, 28);
        assert!(long.contains('…') && long.ends_with(&t!("signed.tab", name = "")[..]));
        assert_eq!(short_label("a.pdf", false, 28), "a.pdf");
        assert_eq!(short_label(&"x".repeat(80), false, 28).chars().count(), 28);
        let mut signed = version(&root, b"a");
        assert!(bar_text(&signed).contains("Buyer") && bar_text(&signed).contains("contract.pdf"));
        assert!(!bar_text(&signed).contains(&t!("signed.unverified")));
        signed.verified = false;
        assert!(bar_text(&signed).ends_with(&t!("signed.unverified")));
        let _ = std::fs::remove_dir_all(root);
    }

    /// The session of the next start knows nothing of it (#173); the original is the active tab.
    #[test]
    fn the_session_leaves_signed_versions_out() {
        let root = root("signed-session");
        let plain = |name: &str| {
            let path = root.join(name);
            DocTab::new(path, ZoomMode::FitWidth, ViewMode::Single, 0)
        };
        let signed = tab(&root, b"a");
        let tabs = vec![signed, plain("a.pdf"), plain("contract.pdf")];
        let active = |i| tabs::remembered_active(&tabs, i);
        assert_eq!((active(0), active(1), active(2)), (1, 0, 1));
        // In another window than its original: a neighbour of its own window.
        let mut two = tabs;
        two.push(plain("d.pdf"));
        two[0].window = window_state::WinId(1);
        two[3].window = window_state::WinId(1);
        let active = |i| tabs::remembered_active(&two, i);
        assert_eq!((active(0), active(1), active(3)), (2, 0, 2));
        let tabs = two;
        let alone = [tab(&root, b"a")];
        assert_eq!(tabs::remembered_active(&alone, 0), 0);
        drop((tabs, alone));
        let _ = std::fs::remove_dir_all(root);
    }
}
