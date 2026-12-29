//! The documents and their tabs: `DocView` (an open document, its views in `viewstate.rs`),
//! `DocTab` and the keys that tell two paths of the same file apart. Every document lives in a tab
//! (`DocTab`, tab strip and session in `tabs/`); opening and the answers of the PDF worker are in
//! `opening.rs`, the zoom and the page navigation in `viewmode.rs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::app::second_view::{Seat, Shown};
use crate::app::viewstate::{Split, ViewState};
use crate::app::window_state::{TabKey, WinId};
use crate::app::*;
use crate::panes::PaneState;
use crate::pdf::service::CancelToken;
use crate::pdf::{DocId, PageSize, RenderSpec};
use crate::previews::Previews;
use crate::tilecache::TileCache;
use crate::tools::{Selection, TextPos};
use crate::view::{ViewMode, ZoomMode};

/// How many tile requests may be waiting in the worker at once.
pub(in crate::app) const MAX_PENDING_TILES: usize = 96;

/// A document shown in the view.
pub(in crate::app) struct DocView {
    pub id: DocId,
    pub pages: Vec<PageSize>,
    /// The view of the document (its own page, scroll and zoom).
    pub view: ViewState,
    /// Split View (#114): the second view beside the focused one.
    pub split: Option<Split>,
    /// The views of the other windows that show the document (#130, `second_view.rs`).
    pub seats: Vec<Seat>,
    /// What the view showed in its last frame, for the frames of the other windows.
    pub shown: Shown,
    /// The tab (view) that is typed into.
    pub typing_in: Option<TabKey>,
    /// Rendered tiles as textures, bounded by `Config::tile_cache_mb`.
    pub tiles: TileCache<RenderSpec, egui::TextureHandle>,
    /// Tiles asked for and not delivered yet.
    pub pending: HashMap<RenderSpec, CancelToken>,
    /// The pages the engine cannot draw (it crashed on them, or was stopped, #27) and what the view
    /// says instead of them. They are not asked for again until they change.
    pub failed_pages: HashMap<usize, String>,
    /// Small pictures of the pages around the view, shown until their tiles arrive.
    pub previews: Previews<egui::TextureHandle>,
    /// What the side panes keep for this document (thumbnails, outline, ...).
    pub pane: PaneState,
    /// The text of the pages (selection, hits), the selection, the search and the hit to show.
    pub text: search::TextState,
    pub selection: Option<Selection>,
    /// Where the last click on the text was (Shift+click selects from there).
    pub caret: Option<TextPos>,
    pub find: search::FindState,
    pub reveal: Option<search::Reveal>,
    /// The window that searched for it.
    pub reveal_in: Option<WinId>,
    /// How often each page was changed (editing, #12); pages that were not are not listed.
    pub revisions: HashMap<usize, u32>,
    /// The text annotations and what the typewriter is doing with them.
    pub edit: crate::editing::DocEdit,
    /// A click of the Hand tool that waits for the Comments pane's list of the file (#68).
    pub pick_waiting: Option<crate::tools::PagePos>,
    /// A push button of the form was clicked: what it does is done by the next frame (#122).
    pub pressed_button: Option<crate::pdf::field_design::ButtonAction>,
    /// A field that a signature locks was clicked: the next frame says why nothing happens (#188).
    pub locked_field: Option<crate::pdf::field_lock::Blocked>,
    /// Whether a page has comments, as far as it was asked (#70): a click on a page without any
    /// does not read the file.
    pub comment_pages: HashMap<usize, bool>,
    /// A click that waits for that answer.
    pub count_waiting: Option<crate::tools::PagePos>,
    /// The document has form fields to fill (#15): their list is read from the file at once.
    /// Fields made here (#122) count too: [`Self::is_form`].
    pub has_form: bool,
    /// The title of the document information; empty when there is none (tab title style, #92).
    pub title: String,
    /// The form has scripts the program does not run (#76); the status bar marks it.
    pub scripts: bool,
    /// The form is an XFA form the program does not show (#79); the status bar marks it.
    pub xfa: bool,
    /// How many signature fields hold a signature (#109, #199): the status bar says "Signed" for these.
    pub signatures: usize,
    /// Signatures the file holds and the document does not list any more (#230), once that was looked for.
    pub lost_signatures: usize,
    /// The permissions of the file forbid printing / copying (#81).
    pub print_denied: bool,
    pub copy_denied: bool,
    /// What the permissions allow; everything once the owner password was entered (#172).
    pub rights: crate::pdf::Rights,
    /// The links of the pages near the view (#93).
    pub links: crate::app::links::LinkCache,
    /// A change of the outline asked for before the session was ready, with the outline the
    /// pane showed then (#94).
    pub outline_queued: Option<(
        crate::panes::bookmarks_edit::BookmarkRequest,
        Vec<crate::pdf::OutlineItem>,
    )>,
}

impl DocView {
    /// Ends everything typed into the document: a field, a text box, a comment and the name of a
    /// bookmark, which becomes a request of the pane (`App::end_typing_in` carries it out).
    pub fn finish_typed(&mut self) {
        self.typing_in = None;
        self.edit.finish_all();
        self.edit.finish_form_nudge();
        if let crate::panes::OutlineState::Loaded(items) = &self.pane.outline {
            self.pane.marks.finish_rename(items);
        }
    }

    /// The `revision` of the render jobs of a page.
    pub fn revision(&self, page: usize) -> u32 {
        self.revisions.get(&page).copied().unwrap_or(0)
    }

    /// A page looks different now: it is rendered again (the old pictures stand in meanwhile).
    pub fn page_changed(&mut self, page: usize) {
        *self.revisions.entry(page).or_insert(0) += 1;
        self.edit.snap_page_changed(page);
        self.failed_pages.remove(&page);
        self.links.forget(page);
        self.pane.thumb_failed.remove(&page);
    }
}

/// A document tab. Without `doc` the tab is not shown yet: it is being opened, waits for its first
/// activation (restored session) or failed (`error`).
pub(in crate::app) struct DocTab {
    /// Names the tab, also after others were closed or moved.
    pub key: TabKey,
    /// The document it shows, named by its first tab: several windows can show the same one (#130,
    /// `second_view.rs`).
    pub of: TabKey,
    /// Another view of the document has it now, and all that is known of the file: `doc`, `path`,
    /// `error` ... are empty here.
    pub parked: bool,
    /// The main window it is in (#130).
    pub window: WinId,
    pub path: PathBuf,
    /// `lexical_key` of `path`: found without touching the file system (#57).
    pub lexical: String,
    /// `path_key` of `path` (canonical), known once the worker opened the file – the file system is
    /// asked only then, when the drive or share has just answered.
    pub canonical: Option<String>,
    pub doc: Option<DocView>,
    /// The worker is opening the file.
    pub opening: Option<DocId>,
    /// Why the document cannot be shown; the tab offers to open it again.
    pub error: Option<String>,
    /// The zoom the document opens with; once it is open, the zoom of its focused view is
    /// `doc.view.zoom` (`zoom()` / `set_zoom()` answer for both).
    pub start_zoom: ZoomMode,
    /// Single page, continuous or two pages: each document has its own (#112).
    pub view: ViewMode,
    /// Rotate View (#113): how the pages of this document are turned on the screen (the file is
    /// not changed). A new document starts upright.
    pub turn: Turn,
    /// Right-to-left spreads in the two-page modes (#158): the choice of the user, `None` =
    /// what the document asks for (`doc_right_to_left`).
    pub rtl: Option<bool>,
    /// The document asks for right-to-left spreads (`/ViewerPreferences /Direction /R2L`).
    pub doc_right_to_left: bool,
    /// Page to show once the document is open (restored session), 0-based.
    pub page: usize,
    /// Night reading of this document.
    pub dark: Dark,
    /// The file needs a password: the form shown in the tab. Never stored anywhere (not in the
    /// settings, not in the session); it only travels in the open request.
    pub password: Option<PasswordPrompt>,
    /// A recovered document (#62) is read from a file made for it, while this tab has the path of
    /// the original.
    pub read_from: Option<PathBuf>,
    pub restored: Option<recover::Restored>,
    /// The file is being moved or renamed (#87).
    pub relocating: bool,
    /// The tab comes from the last session (it opens where it was, #175).
    pub from_session: bool,
    /// The tab shows a signed version (#173): read-only, and in no list that outlives it.
    pub signed: Option<signed_tab::SignedVersion>,
}

/// The state of the password form of a tab.
#[derive(Default)]
pub(in crate::app) struct PasswordPrompt {
    /// What is typed (the characters are hidden in the box); emptied when it is sent.
    pub input: String,
    /// The last password sent was wrong.
    pub wrong: bool,
    /// Put the cursor into the box in the next frame.
    pub focus: bool,
}

impl DocTab {
    pub fn new(path: PathBuf, zoom: ZoomMode, view: ViewMode, page: usize) -> Self {
        let key = TabKey::next();
        Self {
            key,
            of: key,
            parked: false,
            window: WinId::ROOT,
            lexical: lexical_key(&path),
            canonical: None,
            path,
            doc: None,
            opening: None,
            error: None,
            start_zoom: zoom,
            view,
            turn: Turn::R0,
            rtl: None,
            doc_right_to_left: false,
            page,
            dark: Dark::Off,
            password: None,
            read_from: None,
            restored: None,
            relocating: false,
            from_session: false,
            signed: None,
        }
    }

    /// Whether `key` (a `lexical_key` or a `path_key`) names the file of this tab. Of several views
    /// of a document only the one that has it matches.
    pub fn matches(&self, key: &str) -> bool {
        !self.parked && (self.lexical == key || self.canonical.as_deref() == Some(key))
    }

    /// The worker says the file needs a password (none was sent, or a wrong one): shows the form,
    /// marking the repeated failure as a wrong password.
    pub fn password_needed(&mut self) {
        let wrong = self.password.is_some();
        self.password = Some(PasswordPrompt {
            input: String::new(),
            wrong,
            focus: true,
        });
    }

    /// Takes the typed password for sending (the form stays, so that a failure is a wrong
    /// password); `None` when nothing is typed.
    pub fn take_password(&mut self) -> Option<String> {
        let prompt = self.password.as_mut()?;
        let typed = std::mem::take(&mut prompt.input);
        (!typed.is_empty()).then_some(typed)
    }

    pub fn name(&self) -> String {
        if let Some(signed) = &self.signed {
            return t!("signed.tab", name = file_name(&signed.original));
        }
        file_name(&self.path)
    }

    /// `name` with the mark of unsaved changes.
    pub fn marked_name(&self, name: String) -> String {
        if self.doc.as_ref().is_some_and(|d| d.edit.unsaved()) {
            format!("*{name}")
        } else {
            name
        }
    }

    /// The page shown now (or to be shown).
    pub fn page(&self) -> usize {
        self.doc.as_ref().map_or(self.page, |d| d.view.current)
    }

    /// The zoom of the document (of its focused view once it is open).
    pub fn zoom(&self) -> ZoomMode {
        self.doc.as_ref().map_or(self.start_zoom, |d| d.view.zoom)
    }

    /// Sets the zoom of the document (of its focused view once it is open).
    pub fn set_zoom(&mut self, zoom: ZoomMode) {
        self.start_zoom = zoom;
        if let Some(doc) = &mut self.doc {
            doc.view.zoom = zoom;
        }
    }

    /// Frees the textures of a tab that is no longer shown (the memory of many open tabs stays
    /// small); they are rendered again when the tab is shown.
    pub fn release_tiles(&mut self) {
        if let Some(doc) = &mut self.doc {
            for token in doc.pending.values() {
                token.cancel();
            }
            doc.pending.clear();
            doc.tiles.retain(|_| false);
            doc.previews.release();
            doc.pane.release_thumbs();
            doc.shown = Shown::default();
        }
    }
}

/// Another tab than `index` that shows the file with the canonical key `canonical`.
pub(in crate::app) fn duplicate_tab(
    tabs: &[DocTab],
    index: usize,
    canonical: &str,
) -> Option<usize> {
    tabs.iter()
        .enumerate()
        .position(|(i, t)| i != index && t.matches(canonical))
}

/// The key two spellings of a path share without asking the file system: absolute (`.` and `..`
/// resolved as text), without the `\\?\` prefix, on Windows case-insensitive. Safe on the UI
/// thread also for a path on an unreachable share (#57). Other names of the same file (8.3 short
/// names, a mapped drive and its share, links) get other keys – `path_key` tells those apart.
pub(in crate::app) fn lexical_key(path: &Path) -> String {
    // The prefix first: `absolute` leaves a verbatim path as it is (`.` and `..` included).
    let plain = PathBuf::from(strip_verbatim(&path.to_string_lossy()));
    let abs = std::path::absolute(&plain).unwrap_or(plain);
    let text = abs.to_string_lossy().into_owned();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

/// The key two paths of the same file share: absolute, without the `\\?\` prefix, on Windows
/// case-insensitive. An existing file (canonicalized) and a missing one (its folder canonicalized,
/// else only made absolute) get the same key – also when the folder is spelled with a short 8.3
/// name (`RUNNER~1`). **Asks the file system** (about 20 s for a path on a server that does not
/// answer): on the UI thread only for a file the worker has just opened (#57).
pub(in crate::app) fn path_key(path: &Path) -> String {
    let full = canonical_or_absolute(path);
    let text = strip_verbatim(&full.to_string_lossy());
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

fn canonical_or_absolute(path: &Path) -> PathBuf {
    if let Ok(full) = std::fs::canonicalize(path) {
        return full;
    }
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    if let (Some(parent), Some(name)) = (abs.parent(), abs.file_name())
        && let Ok(parent) = std::fs::canonicalize(parent)
    {
        return parent.join(name);
    }
    abs
}

/// Removes the Windows verbatim prefix `canonicalize` adds: `\\?\C:\a` → `C:\a`,
/// `\\?\UNC\server\share` → `\\server\share`.
pub(in crate::app) fn strip_verbatim(text: &str) -> String {
    if let Some(rest) = text
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| text.strip_prefix(r"\\?\unc\"))
    {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        text.to_owned()
    }
}

impl DocView {
    /// Whether the document has form fields now: those of the file, or made here (#122).
    pub fn is_form(&self) -> bool {
        self.has_form || self.edit.has_fields()
    }

    #[cfg(test)]
    pub(in crate::app) fn for_test() -> Self {
        Self::new(1, Vec::new(), ZoomMode::FitWidth, 1024, 1024)
    }

    pub(in crate::app) fn new(
        id: DocId,
        pages: Vec<PageSize>,
        zoom: ZoomMode,
        cache_bytes: usize,
        thumb_bytes: usize,
    ) -> Self {
        Self {
            id,
            pages,
            view: ViewState::new(zoom),
            split: None,
            seats: Vec::new(),
            shown: Shown::default(),
            typing_in: None,
            tiles: TileCache::new(cache_bytes),
            pending: HashMap::new(),
            failed_pages: HashMap::new(),
            previews: Previews::default(),
            pane: PaneState::new(thumb_bytes),
            text: search::TextState::default(),
            selection: None,
            caret: None,
            find: search::FindState::default(),
            reveal: None,
            reveal_in: None,
            revisions: HashMap::new(),
            edit: Default::default(),
            pick_waiting: None,
            pressed_button: None,
            locked_field: None,
            comment_pages: HashMap::new(),
            count_waiting: None,
            has_form: false,
            title: String::new(),
            scripts: false,
            xfa: false,
            signatures: 0,
            lost_signatures: 0,
            print_denied: false,
            copy_denied: false,
            rights: crate::pdf::Rights::ALL,
            links: Default::default(),
            outline_queued: None,
        }
    }
}

pub(in crate::app) fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

impl App {
    /// The document of the active tab, if it is open.
    pub(in crate::app) fn doc(&self) -> Option<&DocView> {
        self.win.doc(&self.tabs)
    }

    pub(in crate::app) fn doc_mut(&mut self) -> Option<&mut DocView> {
        self.win.doc_mut(&mut self.tabs)
    }
}

#[cfg(test)]
mod password_tests {
    use super::*;

    fn tab() -> DocTab {
        DocTab::new(
            PathBuf::from("locked.pdf"),
            ZoomMode::FitWidth,
            ViewMode::Continuous,
            0,
        )
    }

    #[test]
    fn first_failure_asks_without_complaint() {
        let mut t = tab();
        t.password_needed();
        let p = t.password.as_ref().unwrap();
        assert!(!p.wrong && p.focus && p.input.is_empty());
    }

    #[test]
    fn failure_after_sending_is_a_wrong_password() {
        let mut t = tab();
        t.password_needed();
        t.password.as_mut().unwrap().input = "nope".into();
        assert_eq!(t.take_password().as_deref(), Some("nope"));
        // The typed text is gone from the form as soon as it is taken.
        assert!(t.password.as_ref().unwrap().input.is_empty());
        t.password_needed();
        assert!(t.password.as_ref().unwrap().wrong);
    }

    #[test]
    fn empty_input_sends_nothing() {
        let mut t = tab();
        assert_eq!(t.take_password(), None);
        t.password_needed();
        assert_eq!(t.take_password(), None);
    }
}
