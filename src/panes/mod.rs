//! Side panes (left of the pages): Bookmarks, Thumbnails, Comments.
//!
//! A pane is a pluggable part: the shell lists [`all`], shows the active one in a side panel and
//! passes it the [`PaneContext`]. Thumbnails and Bookmarks are here (#6), Comments with #13. What a
//! pane remembers per document lives in [`PaneState`].

mod bookmarks;
pub mod bookmarks_edit;
mod comment_filter;
mod comments;
mod thumbnails;

use std::collections::{HashMap, HashSet};

use eframe::egui;

use crate::editing::DocEdit;
use crate::pdf::edit::{AnnotKey, EditError, Listing, Stamp};
use crate::pdf::service::CancelToken;
use crate::pdf::{Bitmap, DocId, OutlineItem, PageSize, PdfError, RenderSpec};

use crate::tilecache::TileCache;

/// The outline (bookmarks) of a document as the pane sees it.
#[derive(Debug, Default, PartialEq)]
pub enum OutlineState {
    /// Asked for, the worker has not answered yet.
    #[default]
    Loading,
    Loaded(Vec<OutlineItem>),
    /// The engine could not read it; the pane says so, the document is not affected.
    Failed,
}

/// The comments of a document read from its file, for the Comments pane while the document has no
/// edit session (#13).
#[derive(Debug, Default, PartialEq)]
pub enum CommentList {
    /// Not asked for yet.
    #[default]
    Unknown,
    Loading,
    Loaded(Listing),
    /// Not asked for again until the document is moved or opened again (the file changed on disk,
    /// or cannot be read).
    Failed(EditError),
}

/// What the side panes keep **per document** (the pane objects themselves are shared by all tabs):
/// the thumbnails, the outline and how the user left the Bookmarks pane.
pub struct PaneState {
    /// Rendered thumbnails (a whole page at thumbnail size), bounded by `Config::thumb_cache_mb`.
    pub thumbs: TileCache<RenderSpec, egui::TextureHandle>,
    /// Thumbnails asked for and not delivered yet. Separate from the tiles of the view, so the
    /// viewer's clean-up never cancels them (and they never use up its request budget).
    pub thumb_pending: HashMap<RenderSpec, CancelToken>,
    /// Pages whose thumbnail could not be rendered: a placeholder is shown, no new tries.
    pub thumb_failed: HashSet<usize>,
    pub outline: OutlineState,
    /// Bookmarks that are expanded, by their position in a pre-order walk of the outline.
    pub open: HashSet<usize>,
    /// Text typed into the Bookmarks find box.
    pub filter: String,
    /// What the panes of the other windows that show the document want: their thumbnails and the
    /// width of these (#130).
    pub others_want: HashSet<RenderSpec>,
    pub others_width: Vec<u32>,
    /// The thumbnails this pane shows.
    pub wanted: HashSet<RenderSpec>,
    /// The comment whose field gets the keyboard once it is shown (Edit), and the one picked in the
    /// last frame: a new one is scrolled into view.
    pub comment_focus: Option<AnnotKey>,
    pub last_picked: Option<AnnotKey>,
    /// The page the Thumbnails pane last scrolled to (it follows the view).
    pub last_current: Option<usize>,
    /// The width (pixels) the thumbnails have now; another width frees the old thumbnails.
    pub thumb_width_px: u32,
    /// How the Bookmarks pane follows the page in view.
    pub follow: bookmarks::BookmarkFollow,
    pub comments: CommentList,
    /// The pages picked in the Thumbnails pane (view indexes), for the page operations (#16).
    pub selected: std::collections::BTreeSet<usize>,
    /// The page the next Shift+click of the pane counts from.
    pub anchor: Option<usize>,
    /// The pages being dragged to another place.
    pub drag: Option<Vec<usize>>,
    /// The label of every page (#80); empty: the pages are called by their numbers.
    pub labels: Vec<String>,
    /// The selected bookmark, the one being renamed, what the pane asks for (#94).
    pub marks: bookmarks_edit::BookmarkEdit,
}

/// What the panes of one window keep: where they are, not what they know. It takes the place of the
/// same fields of [`PaneState`] while its window is the current one (#130).
#[derive(Default)]
pub struct PaneView {
    pub last_current: Option<usize>,
    pub thumb_width_px: u32,
    pub follow: bookmarks::BookmarkFollow,
    pub drag: Option<Vec<usize>>,
    pub wanted: HashSet<RenderSpec>,
    pub comment_focus: Option<AnnotKey>,
    pub last_picked: Option<AnnotKey>,
}

impl PaneState {
    pub fn swap_view(&mut self, other: &mut PaneView) {
        std::mem::swap(&mut self.last_current, &mut other.last_current);
        std::mem::swap(&mut self.thumb_width_px, &mut other.thumb_width_px);
        std::mem::swap(&mut self.follow, &mut other.follow);
        std::mem::swap(&mut self.drag, &mut other.drag);
        std::mem::swap(&mut self.wanted, &mut other.wanted);
        std::mem::swap(&mut self.comment_focus, &mut other.comment_focus);
        std::mem::swap(&mut self.last_picked, &mut other.last_picked);
    }

    pub fn new(thumb_cache_bytes: usize) -> Self {
        Self {
            thumbs: TileCache::new(thumb_cache_bytes),
            thumb_pending: HashMap::new(),
            thumb_failed: HashSet::new(),
            outline: OutlineState::default(),
            open: HashSet::new(),
            filter: String::new(),
            others_want: HashSet::new(),
            others_width: Vec::new(),
            wanted: HashSet::new(),
            comment_focus: None,
            last_picked: None,
            last_current: None,
            thumb_width_px: 0,
            follow: bookmarks::BookmarkFollow::default(),
            comments: CommentList::default(),
            selected: Default::default(),
            anchor: None,
            drag: None,
            labels: Vec::new(),
            marks: Default::default(),
        }
    }

    /// Cancels the thumbnail requests that are on their way (the pages were renumbered, #16).
    pub fn release_requests(&mut self) {
        for token in self.thumb_pending.values() {
            token.cancel();
        }
        self.thumb_pending.clear();
    }

    /// Cancels the thumbnail requests and frees the thumbnails (a tab that is left, closed or
    /// failed). The outline and the state of the Bookmarks pane are small and stay.
    pub fn release_thumbs(&mut self) {
        for token in self.thumb_pending.values() {
            token.cancel();
        }
        self.thumb_pending.clear();
        self.thumbs.retain(|_| false);
        self.thumb_failed.clear();
    }

    /// Cancels the requests nobody wants any more (`wanted`: what the pane shows now). An empty
    /// list - the pane is hidden or another one is shown - cancels all of them, but not those another
    /// window shows.
    pub fn cancel_unwanted_thumbs(&mut self, wanted: &[RenderSpec]) {
        self.wanted = wanted.iter().copied().collect();
        self.thumb_pending.retain(|spec, token| {
            let keep = self.wanted.contains(spec) || self.others_want.contains(spec);
            if !keep {
                token.cancel();
            }
            keep
        });
    }

    /// Takes the worker's answer for a thumbnail request; `true` = make a texture of the bitmap.
    ///
    /// An answer nobody waits for (cancelled meanwhile, or the tab released its thumbnails) is
    /// dropped - even an error, so a stale error cannot mark a page as failed on an inactive tab.
    /// A thumbnail never fails the document: an error only marks the page.
    pub fn accept_thumb(&mut self, spec: &RenderSpec, result: &Result<Bitmap, PdfError>) -> bool {
        let wanted = self.thumb_pending.remove(spec).is_some();
        match result {
            Ok(_) => wanted,
            // A page that is not there any more: nothing to show, nothing wrong.
            Err(PdfError::NoSuchTarget) => false,
            Err(_) => {
                if wanted {
                    self.thumb_failed.insert(spec.page);
                }
                false
            }
        }
    }
}

/// What a pane may look at and change: the document shown (its page sizes, the page in view and
/// the per-document state) and the output the shell acts on. The pane never touches the PDF
/// engine - it says which thumbnails it shows and the shell asks the worker for them.
pub struct PaneContext<'a> {
    pub doc: DocId,
    pub pages: &'a [PageSize],
    pub current_page: usize,
    /// How often each page was changed: a thumbnail of an older revision is outdated.
    pub revisions: &'a HashMap<usize, u32>,
    pub state: &'a mut PaneState,
    /// The annotations and what is done with them (the Comments pane).
    pub edit: &'a mut DocEdit,
    /// The window is the one the document is typed into; another one that shows it too has no
    /// editors (#130).
    pub live: bool,
    /// The document is being printed: it must not change.
    pub printing: bool,
    /// Output: the thumbnails the pane shows now (the shell requests the missing ones and cancels
    /// the requests that are not listed any more).
    pub thumbs_wanted: Vec<RenderSpec>,
}

/// What a pane asks the shell to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PaneAction {
    GoToPage(usize),
    /// A bookmark: the page, the place on it to put at the top of the view, the zoom (#94).
    GoToPlace {
        page: usize,
        top: Option<f32>,
        zoom: Option<f32>,
    },
    /// Shows a point of a page (view coordinates) near the top of the view.
    GoToPoint {
        page: usize,
        x: f32,
        y: f32,
    },
    /// Starts typing into a text box: the typewriter becomes the tool. The stamp is the one of
    /// the list the key comes from (see `DocEdit::request`).
    TypeInto(AnnotKey, Option<Stamp>),
    /// The attached file of a comment (#100): save it, or open it (asked first).
    SaveAttachment(AnnotKey),
    OpenAttachment(AnnotKey),
    /// The menu of the thumbnails (#103): replace or duplicate the picked pages.
    ReplacePages,
    CropPages,
    DuplicatePages,
}

pub trait SidePane {
    /// Stable id kept in the settings; it is also the id of the icon of the pane strip.
    fn id(&self) -> &'static str;
    /// Translation key of the title.
    fn title(&self) -> &'static str;
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut PaneContext<'_>) -> Option<PaneAction>;
}

/// All panes, in the order of the pane strip.
pub fn all() -> Vec<Box<dyn SidePane>> {
    vec![
        Box::new(bookmarks::Bookmarks),
        Box::new(thumbnails::Thumbnails),
        Box::new(comments::Comments::new()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::Tile;
    use std::collections::HashSet;

    fn spec(page: usize) -> RenderSpec {
        RenderSpec {
            doc: 1,
            page,
            width: 4,
            height: 6,
            tile: Tile {
                x: 0,
                y: 0,
                w: 4,
                h: 6,
            },
            dark: Default::default(),
            revision: 0,
            turn: crate::pageview::Turn::R0,
        }
    }

    fn bitmap() -> Result<Bitmap, PdfError> {
        Ok(Bitmap {
            width: 4,
            height: 6,
            rgba: vec![0; 96],
        })
    }

    #[test]
    fn a_wanted_thumbnail_is_kept_an_unwanted_one_dropped() {
        let mut st = PaneState::new(1000);
        st.thumb_pending.insert(spec(1), CancelToken::default());
        assert!(st.accept_thumb(&spec(1), &bitmap()), "wanted");
        assert!(st.thumb_pending.is_empty());
        assert!(
            !st.accept_thumb(&spec(1), &bitmap()),
            "not pending any more"
        );
        assert!(!st.accept_thumb(&spec(2), &bitmap()), "never asked for");
    }

    /// A failed thumbnail marks its page only; a stale or "no such page" error marks nothing.
    #[test]
    fn thumbnail_errors_only_mark_the_page() {
        let mut st = PaneState::new(1000);
        st.thumb_pending.insert(spec(3), CancelToken::default());
        let failure = Err(PdfError::Failed("boom".into()));
        assert!(!st.accept_thumb(&spec(3), &failure));
        assert!(st.thumb_failed.contains(&3));
        // Cancelled / released while the worker rendered it: the late error is ignored.
        assert!(!st.accept_thumb(&spec(4), &failure));
        st.thumb_pending.insert(spec(5), CancelToken::default());
        assert!(!st.accept_thumb(&spec(5), &Err(PdfError::NoSuchTarget)));
        assert_eq!(st.thumb_failed, HashSet::from([3]));
    }

    #[test]
    fn releasing_and_cancelling_cancel_the_tokens() {
        let mut st = PaneState::new(1000);
        let (keep, drop, gone) = (
            CancelToken::default(),
            CancelToken::default(),
            CancelToken::default(),
        );
        st.thumb_pending.insert(spec(0), keep.clone());
        st.thumb_pending.insert(spec(1), drop.clone());
        st.cancel_unwanted_thumbs(&[spec(0)]);
        assert!(!keep.is_cancelled() && drop.is_cancelled());
        assert_eq!(st.thumb_pending.len(), 1);
        st.thumb_pending.insert(spec(2), gone.clone());
        st.thumb_failed.insert(9);
        st.release_thumbs();
        assert!(keep.is_cancelled() && gone.is_cancelled());
        assert!(st.thumb_pending.is_empty() && st.thumb_failed.is_empty());
    }

    #[test]
    fn ids_unique_and_titles_translated() {
        let mut ids = HashSet::new();
        for p in all() {
            assert!(ids.insert(p.id()), "duplicate pane id {}", p.id());
            for (code, map) in crate::i18n::builtin_catalogs() {
                assert!(map.contains_key(p.title()), "{code}: missing {}", p.title());
            }
        }
    }
}
