//! Document tabs: the tab strip (click, middle click, close button, drag to reorder), closing,
//! switching, the recent files list and the session (written while the program runs, restored at
//! start, see `session.rs`).

use crate::app::document::{DocTab, lexical_key};
use crate::app::*;
use crate::session::{Session, SessionEntry};
use crate::view::{ViewMode, ZoomMode};

/// Whether `text` contains the typed `filter` (case-insensitive, surrounding blanks ignored; an
/// empty filter matches everything). Shared by the tab list and the Recent Files list.
fn text_matches(text: &str, filter: &str) -> bool {
    text.to_lowercase().contains(&filter.trim().to_lowercase())
}

mod drag;
mod drag_native;
mod remember;
mod strip;

pub(in crate::app) use drag::{Carried, TabDrag};
pub(in crate::app) use remember::remembered_active;
pub(in crate::app) use strip::index_of_place;

/// What a tab shows as its name (tab menu → Tab Title Style, #92).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum TitleStyle {
    File,
    Title,
    Both,
}

impl TitleStyle {
    pub const ALL: [TitleStyle; 3] = [TitleStyle::File, TitleStyle::Title, TitleStyle::Both];

    /// The value kept in `Config::tab_title` (unknown = the file name).
    pub fn from_id(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|s| s.id() == id)
            .unwrap_or(TitleStyle::File)
    }

    pub fn id(self) -> &'static str {
        match self {
            TitleStyle::File => "file",
            TitleStyle::Title => "title",
            TitleStyle::Both => "both",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TitleStyle::File => "tabmenu.style.file",
            TitleStyle::Title => "tabmenu.style.title",
            TitleStyle::Both => "tabmenu.style.both",
        }
    }
}

/// The name of a tab: the file name, the document title or both. A document without a title (or
/// not opened yet) shows the file name.
pub(in crate::app) fn tab_label(style: TitleStyle, file: &str, title: &str) -> String {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    match style {
        _ if title.is_empty() => file.to_owned(),
        TitleStyle::File => file.to_owned(),
        TitleStyle::Title => title,
        TitleStyle::Both => format!("{title} ({file})"),
    }
}

/// The tab after or before `active` among those of its window (`own`), around the ends.
fn neighbour(own: &[usize], active: usize, forward: bool) -> Option<usize> {
    let at = own.iter().position(|&i| i == active)?;
    let n = own.len();
    let next = if forward { at + 1 } else { at + n - 1 };
    (n > 1).then(|| own[next % n])
}

/// Which tabs a menu command closes, as indices of the strip order (not the sorted list).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum CloseSet {
    Others,
    Right,
}

/// `own` are the tabs of the window in the order of the strip, `clicked` one of them.
pub(in crate::app) fn tabs_to_close(set: CloseSet, own: &[usize], clicked: usize) -> Vec<usize> {
    let mut own = own.iter().copied();
    match set {
        CloseSet::Others => own.filter(|&i| i != clicked).collect(),
        CloseSet::Right => {
            own.find(|&i| i == clicked);
            own.collect()
        }
    }
}

impl App {
    /// The name the tab `index` shows in the strip and in the sorted list.
    pub(in crate::app) fn tab_label_of(&self, index: usize) -> String {
        let mut label = self.plain_label_of(index);
        let holder = self.holder(index);
        if self.tabs.get(holder).is_some_and(|t| t.signed.is_some()) {
            label = t!("signed.tab", name = label);
        }
        self.numbered(index, label)
    }

    /// `tab_label_of` without the words that mark a signed version (#173) and the number of the view.
    fn plain_label_of(&self, index: usize) -> String {
        let style = TitleStyle::from_id(&self.cfg.tab_title);
        let Some(tab) = self.tabs.get(self.holder(index)) else {
            return String::new();
        };
        let title = tab.doc.as_ref().map_or("", |d| d.title.as_str());
        let file = match &tab.signed {
            Some(signed) => document::file_name(&signed.original),
            None => tab.name(),
        };
        tab_label(style, &file, title)
    }

    /// Shows the tab `index` in its window, and brings that one to the front when it is not the
    /// current one.
    pub(in crate::app) fn activate_tab(&mut self, index: usize) {
        let Some(window) = self.tabs.get(index).map(|t| t.window) else {
            return;
        };
        self.show_tab(index);
        if window != self.win.id {
            self.raise_window(window);
        }
    }

    /// Opens the document of the active tab when that has not happened yet (restored session).
    pub(in crate::app) fn open_active_tab(&mut self) {
        let Some(index) = self.active() else {
            return;
        };
        let tab = &self.tabs[index];
        if tab.doc.is_none()
            && tab.opening.is_none()
            && tab.error.is_none()
            && tab.password.is_none()
        {
            self.start_opening(index);
        }
    }

    pub(in crate::app) fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if self.has_other_views(index) {
            return self.close_view(index);
        }
        let tab = self.tabs.remove(index);
        self.tab_removed(tab.window, tab.key, index);
        self.places_closed(&tab);
        Self::forget_restored(tab.restored);
        if let Some(mut doc) = tab.doc {
            for token in doc.pending.values() {
                token.cancel();
            }
            doc.previews.release();
            doc.pane.release_thumbs();
            doc.clear_find();
            self.pdf.close(doc.id);
            self.recovery_closed(doc.id);
            self.find_all_closed(doc.id);
            self.copy_closed(doc.id);
        }
        // Being opened: not waited for, the engine may hang on it (#27).
        if let Some(id) = tab.opening {
            self.pdf.close(id);
        }
        self.session_structure_changed = true;
    }

    /// The next or the previous tab of the current window.
    pub(in crate::app) fn switch_tab(&mut self, forward: bool) {
        let own = self.own_tabs();
        if let Some(active) = self.active()
            && let Some(next) = neighbour(&own, active, forward)
        {
            self.activate_tab(next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn a_tab_shows_the_file_name_the_title_or_both() {
        let name = "scan 3.pdf";
        assert_eq!(tab_label(TitleStyle::File, name, "Report"), name);
        assert_eq!(tab_label(TitleStyle::Title, name, "Report"), "Report");
        assert_eq!(
            tab_label(TitleStyle::Both, name, "Report"),
            "Report (scan 3.pdf)"
        );
        // No title (or only blanks): the file name; a title over several lines is one line.
        assert_eq!(tab_label(TitleStyle::Title, name, "  \n "), name);
        assert_eq!(tab_label(TitleStyle::Both, name, ""), name);
        assert_eq!(tab_label(TitleStyle::Title, name, "A\r\n  B\tC"), "A B C");
        for style in TitleStyle::ALL {
            assert_eq!(TitleStyle::from_id(style.id()), style);
        }
        assert_eq!(TitleStyle::from_id("nonsense"), TitleStyle::File);
    }

    #[test]
    fn the_menu_closes_tabs_by_strip_order() {
        let all = [0, 1, 2, 3];
        assert_eq!(tabs_to_close(CloseSet::Others, &all, 1), [0, 2, 3]);
        assert_eq!(tabs_to_close(CloseSet::Right, &all, 1), [2, 3]);
        assert!(tabs_to_close(CloseSet::Right, &all, 3).is_empty());
        assert!(tabs_to_close(CloseSet::Others, &[0], 0).is_empty());
        // Only the tabs of the window of the clicked one.
        assert_eq!(tabs_to_close(CloseSet::Others, &[1, 4, 6], 4), [1, 6]);
        assert_eq!(tabs_to_close(CloseSet::Right, &[1, 4, 6], 4), [6]);
    }

    #[test]
    fn ctrl_tab_goes_around_the_tabs_of_the_window() {
        let own = [1, 4, 6];
        assert_eq!(neighbour(&own, 1, true), Some(4));
        assert_eq!(neighbour(&own, 6, true), Some(1));
        assert_eq!(neighbour(&own, 1, false), Some(6));
        assert_eq!(neighbour(&own, 4, false), Some(1));
        assert_eq!(neighbour(&[4], 4, true), None);
        assert_eq!(neighbour(&own, 2, true), None);
    }

    #[test]
    fn text_matches_ignores_case_and_surrounding_blanks() {
        assert!(text_matches(r"D:\Docs\Invoice.pdf", ""));
        assert!(text_matches(r"D:\Docs\Invoice.pdf", " invoice "));
        assert!(text_matches(r"D:\Docs\Invoice.pdf", r"docs\inv"));
        assert!(!text_matches(r"D:\Docs\Invoice.pdf", "report"));
    }

    #[test]
    fn lexical_key_needs_no_file_system() {
        if cfg!(windows) {
            let key = lexical_key(Path::new(r"C:\Docs\a\..\Invoice.pdf"));
            assert_eq!(key, r"c:\docs\invoice.pdf");
            assert_eq!(lexical_key(Path::new(r"\\?\c:\DOCS\.\Invoice.PDF")), key);
            // A server that does not answer is not asked (#57): it would take ~20 s.
            let start = std::time::Instant::now();
            let unc = lexical_key(Path::new(r"\\10.255.255.9\Share\x\..\Doc.pdf"));
            assert_eq!(unc, r"\\10.255.255.9\share\doc.pdf");
            assert!(start.elapsed() < std::time::Duration::from_secs(1));
        } else {
            assert_eq!(lexical_key(Path::new("/docs/./a.pdf")), "/docs/a.pdf");
        }
    }

    /// A tab whose canonical name is known is found under that name, also when it was opened under
    /// another one (8.3 short name, mapped drive) – the merge after the worker opened a file.

    #[test]
    fn another_name_of_an_open_file_is_a_duplicate() {
        use crate::app::document::duplicate_tab;
        let short = PathBuf::from("/docs/LONGNA~1/a.pdf");
        let long = PathBuf::from("/docs/Long name/a.pdf");
        let mut first = DocTab::new(short, ZoomMode::FitWidth, ViewMode::Continuous, 0);
        first.canonical = Some(lexical_key(&long));
        let second = DocTab::new(long.clone(), ZoomMode::FitWidth, ViewMode::Continuous, 0);
        let other = DocTab::new(
            PathBuf::from("/docs/b.pdf"),
            ZoomMode::FitWidth,
            ViewMode::Continuous,
            0,
        );
        let tabs = vec![first, other, second];
        assert_eq!(duplicate_tab(&tabs, 2, &lexical_key(&long)), Some(0));
        // A tab is not a duplicate of itself; an unknown file has none.
        assert_eq!(duplicate_tab(&tabs[..1], 0, &lexical_key(&long)), None);
        assert_eq!(
            duplicate_tab(&tabs, 1, &lexical_key(Path::new("/c.pdf"))),
            None
        );
        assert!(tabs[0].matches(&lexical_key(Path::new("/docs/LONGNA~1/./a.pdf"))));
    }

    #[test]
    fn one_file_has_one_key() {
        use crate::app::document::path_key;
        let dir = std::env::temp_dir().join(format!("mmpdfedit-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Doc.pdf");
        std::fs::write(&file, b"x").unwrap();
        let other = dir.join(".").join("Doc.pdf");
        assert_eq!(path_key(&file), path_key(&other));
        if cfg!(windows) {
            assert_eq!(path_key(&file), path_key(&dir.join("DOC.PDF")));
            assert!(!path_key(&file).starts_with(r"\\"), "{}", path_key(&file));
        }
        // A file that is gone (Recent Files, restored session) keeps the key it had.
        let existing = path_key(&file);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(path_key(&file), existing);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn verbatim_prefix_is_removed() {
        use crate::app::document::strip_verbatim;
        assert_eq!(strip_verbatim(r"\\?\C:\a\b.pdf"), r"C:\a\b.pdf");
        assert_eq!(
            strip_verbatim(r"\\?\UNC\server\share\b.pdf"),
            r"\\server\share\b.pdf"
        );
        assert_eq!(
            strip_verbatim(r"\\server\share\b.pdf"),
            r"\\server\share\b.pdf"
        );
        assert_eq!(strip_verbatim("/home/a.pdf"), "/home/a.pdf");
    }
}
