//! The state of one view of a document (#159): the page shown, the scroll position, the zoom and
//! the places to jump to. A document (`DocView`) shares its pages, tiles, text, edits and comments
//! with all its views; everything a view scrolls or jumps on its own lives here.

use crate::app::document::DocView;
use crate::app::*;
use crate::splitview::SplitDir;
use crate::view::ZoomMode;

/// One view of a document.
#[derive(Clone)]
pub(in crate::app) struct ViewState {
    /// The zoom of this view.
    pub zoom: ZoomMode,
    /// The page shown (single mode) or the one in the middle of the view (continuous mode).
    pub current: usize,
    /// The point of a page in the middle of the view (#101: where a paste goes).
    pub view_centre: Option<crate::tools::PagePos>,
    /// The view of the pages on the screen and the page point the pointer was over last (#115:
    /// the Zoom tool and the loupe).
    pub view_rect: egui::Rect,
    pub hover: Option<crate::tools::PagePos>,
    /// The pass of the frame `hover` was set in (the loupe shows the view hovered last, #165).
    pub hover_pass: u64,
    /// Scroll position and content size of the last frame (to keep the place when zooming).
    pub scroll: egui::Vec2,
    pub content: egui::Vec2,
    /// The size of the view and the point of the content in its middle in the last frame (to keep
    /// the place when the zoom or the size of the view changes).
    pub size: egui::Vec2,
    pub middle: Option<crate::view::Anchor>,
    /// The zoom (percent) of the last frame.
    pub percent: f32,
    /// Scroll to this offset in the next frame.
    pub jump: Option<egui::Vec2>,
    /// Show this page in the next frame (resolved when the layout is known).
    pub goto: Option<usize>,
    /// Show this point of a page (view coordinates) in the next frame.
    pub goto_point: Option<(usize, f32, f32)>,
    /// After a jump to a page: that page stays the current one until the user scrolls away from
    /// the vertical offset the jump ended at (a page at the top of the view is "the" page even when
    /// shorter than the view, or when the end of the document stops the scrolling short).
    pub sticky: Option<(usize, f32)>,
    /// Single page mode: how far the wheel / keys pushed against the end of the page (points,
    /// down positive); enough of it turns the page.
    pub overscroll: f32,
    /// After turning back to the previous page, show its end (not its top).
    pub to_bottom: bool,
    /// The places the view jumped away from (links, bookmarks): Back / Forward.
    pub history: crate::pdf::links::History,
    /// Where the top of the view is (set every frame by the viewer).
    pub top: crate::pdf::links::ViewPlace,
    /// Show this place in the next frame (a link, Back / Forward).
    pub goto_place: Option<crate::app::links::GotoPlace>,
    /// The place the view rested at last, for the places reached by reading (#175).
    pub settled: crate::reading::Settled,
    /// An explicit jump (or Back / Forward, a restored place) is on its way: the place it reaches
    /// is the settled one, nothing is recorded for it.
    pub arriving: bool,
    /// Where the top of the view was when the button went down on the scroll bar (#175).
    pub bar_press: Option<crate::pdf::links::ViewPlace>,
    /// What decides the look of the layout in the last frame (zoom, size, mode, turn): a change is
    /// no move of the reader, the places seen are taken as they are (#175).
    pub layout_sig: Option<(i32, i32, i32, crate::view::ViewMode, crate::pageview::Turn)>,
}

impl ViewState {
    pub fn new(zoom: ZoomMode) -> Self {
        Self {
            zoom,
            current: 0,
            view_centre: None,
            view_rect: egui::Rect::NOTHING,
            hover: None,
            hover_pass: 0,
            scroll: egui::Vec2::ZERO,
            content: egui::Vec2::ZERO,
            size: egui::Vec2::ZERO,
            middle: None,
            percent: 0.0,
            jump: None,
            goto: None,
            goto_point: None,
            sticky: None,
            overscroll: 0.0,
            to_bottom: false,
            history: Default::default(),
            top: crate::pdf::links::ViewPlace {
                page: 0,
                y: 0.0,
                exact: None,
                turn: Default::default(),
                centre_page: 0,
                centre: (0.0, 0.0),
            },
            goto_place: None,
            settled: Default::default(),
            arriving: false,
            bar_press: None,
            layout_sig: None,
        }
    }

    /// The second view of a split (#114): the same page, zoom and scroll; nothing waiting to be
    /// jumped to and a Back / Forward list of its own. Its scroll area is a new one, so it is
    /// told the offset to start at.
    pub fn split_copy(&self) -> Self {
        Self {
            jump: Some(self.scroll),
            goto: None,
            goto_point: None,
            goto_place: None,
            sticky: None,
            overscroll: 0.0,
            to_bottom: false,
            history: crate::pdf::links::History::new(self.history.limit()),
            settled: Default::default(),
            arriving: false,
            bar_press: None,
            hover: None,
            hover_pass: 0,
            ..self.clone()
        }
    }

    /// The view goes to another main window (`DocView::other_window`).
    pub fn other_window(&mut self) {
        self.jump = self.jump.or(Some(self.scroll));
        // The passes are counted for each window.
        self.hover = None;
        self.hover_pass = 0;
    }

    /// The pages were renumbered (#16): `page` gives the new number of a page. The view stays on
    /// the page it was on (wherever it went); the places remembered for Back mean nothing now.
    pub fn renumbered(&mut self, page: impl Fn(usize) -> Option<usize>, count: usize) {
        let last = count.saturating_sub(1);
        self.history.clear();
        self.settled.reset();
        self.bar_press = None;
        self.current = page(self.current).unwrap_or(self.current).min(last);
        self.goto = Some(self.current);
        self.goto_point = None;
        self.goto_place = None;
        self.sticky = None;
        self.hover = None;
        self.hover_pass = 0;
        self.view_centre = None;
    }
}

/// Which of two views the loupe takes from, given the pass each one's hover was set in (`None`:
/// nothing hovered): the later one; the focused view (0) when both are the same.
pub fn hovered_last(focused: Option<u64>, other: Option<u64>) -> Option<usize> {
    match (focused, other) {
        (None, None) => None,
        (Some(_), None) => Some(0),
        (None, Some(_)) => Some(1),
        (Some(a), Some(b)) => Some(usize::from(b > a)),
    }
}

/// A split document (#114): the second view and how the area is shared. The focused view is
/// always `DocView::view` (every command acts on it); `other` is the one beside it.
pub(in crate::app) struct Split {
    pub dir: SplitDir,
    /// The share of the first (top / left) half.
    pub ratio: f32,
    /// Where the focused view is: 0 = top / left, 1 = bottom / right.
    pub focused_slot: usize,
    pub other: ViewState,
}

impl DocView {
    /// The places of the view that were not recorded yet and are worth recording are pushed before
    /// the view jumps away from `from` (#175): the place rested at last (when a page or more away)
    /// and then `from`. The jump is explicit, so the place it reaches becomes the settled one
    /// without a record of its own.
    pub fn record_jump_from(&mut self, from: crate::pdf::links::ViewPlace) {
        let pages = &self.pages;
        let height = |p: usize| pages.get(p).map_or(800.0, |s| s.height);
        let far =
            |a: &_, b: &_| crate::reading::distance_pages(a, b, height) >= crate::reading::FAR;
        if let Some(settled) = self.view.settled.unrecorded(&from, far) {
            self.view.history.jumped(settled);
        }
        self.view.history.jumped(from);
        self.view.arriving = true;
    }

    /// `record_jump_from` the place the view is at.
    pub fn record_jump(&mut self) {
        self.record_jump_from(self.view.top);
    }

    /// Both views of the window (the focused one first).
    pub fn own_views_mut(&mut self) -> impl Iterator<Item = &mut ViewState> {
        std::iter::once(&mut self.view).chain(self.split.as_mut().map(|s| &mut s.other))
    }

    /// All views of the document, those of other windows (#130) at the end.
    pub fn views_mut(&mut self) -> impl Iterator<Item = &mut ViewState> {
        let own = std::iter::once(&mut self.view).chain(self.split.as_mut().map(|s| &mut s.other));
        own.chain(self.seats.iter_mut().flat_map(|s| s.views_mut()))
    }

    /// The document goes to another main window (#130): its scroll areas are new ones there, so they
    /// are told the offset to start at.
    pub fn other_window(&mut self) {
        self.own_views_mut().for_each(ViewState::other_window);
    }

    pub fn views(&self) -> impl Iterator<Item = &ViewState> {
        let own = std::iter::once(&self.view).chain(self.split.as_ref().map(|s| &s.other));
        own.chain(self.seats.iter().flat_map(|s| s.views()))
    }

    /// The page point under the pointer and the zoom (percent) of the view hovered last: the
    /// loupe shows it whichever half has the focus (#165).
    pub fn hovered_place(&self) -> Option<(crate::tools::PagePos, f32)> {
        let other = self.split.as_ref().map(|s| &s.other);
        let pick = hovered_last(
            self.view.hover.map(|_| self.view.hover_pass),
            other.and_then(|o| o.hover.map(|_| o.hover_pass)),
        )?;
        let view = if pick == 0 {
            &self.view
        } else {
            other.unwrap_or(&self.view)
        };
        Some((view.hover?, view.percent))
    }

    /// The layout changes (view mode, cover page, Rotate View): every view of the window shows
    /// the page it shows now again.
    pub fn stay_on_shown_pages(&mut self) {
        for view in self.own_views_mut() {
            view.goto = Some(view.current);
        }
    }

    /// How the document is split now.
    pub fn split_dir(&self) -> Option<SplitDir> {
        self.split.as_ref().map(|s| s.dir)
    }

    /// View → Split Horizontally / Vertically: the checked one again removes the split, the other
    /// turns it; a new second view starts as a copy of the focused one.
    pub fn choose_split(&mut self, chosen: SplitDir) {
        match crate::splitview::toggled(self.split_dir(), chosen) {
            None => self.unsplit(),
            Some(dir) => match &mut self.split {
                Some(split) => split.dir = dir,
                None => {
                    self.split = Some(Split {
                        dir,
                        ratio: 0.5,
                        focused_slot: 0,
                        other: self.view.split_copy(),
                    })
                }
            },
        }
    }

    /// View → Remove Split: the focused view stays.
    pub fn unsplit(&mut self) {
        if let Some(split) = self.split.take()
            && split.focused_slot != 0
        {
            // The single view has the scroll area of the first half: it is told where it was.
            self.view.jump = Some(self.view.scroll);
        }
    }

    /// The other view takes the focus (it becomes `view`).
    pub fn focus_other(&mut self) {
        if let Some(split) = &mut self.split {
            std::mem::swap(&mut self.view, &mut split.other);
            split.focused_slot = 1 - split.focused_slot;
        }
    }
}

impl App {
    /// View → Split Horizontally / Vertically (#114) for the active document.
    pub(in crate::app) fn choose_split(&mut self, dir: SplitDir) {
        if let Some(doc) = self.doc_mut() {
            doc.choose_split(dir);
        }
    }

    /// View → Remove Split: the focused view stays.
    pub(in crate::app) fn remove_split(&mut self) {
        if let Some(doc) = self.doc_mut() {
            doc.unsplit();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_loupe_takes_from_the_view_hovered_last() {
        assert_eq!(hovered_last(None, None), None);
        assert_eq!(hovered_last(Some(3), None), Some(0));
        assert_eq!(hovered_last(None, Some(3)), Some(1));
        assert_eq!(hovered_last(Some(3), Some(7)), Some(1));
        assert_eq!(hovered_last(Some(7), Some(3)), Some(0));
        assert_eq!(hovered_last(Some(5), Some(5)), Some(0));
    }

    use super::*;

    fn doc() -> DocView {
        let mut doc = DocView::for_test();
        doc.view.current = 7;
        doc.view.scroll = egui::vec2(10.0, 900.0);
        doc.view.zoom = ZoomMode::Percent(150.0);
        doc.view.goto = Some(3);
        doc.view.history.jumped(doc.view.top);
        doc
    }

    #[test]
    fn the_second_view_starts_as_a_copy() {
        let mut doc = doc();
        doc.choose_split(SplitDir::Horizontal);
        let other = &doc.split.as_ref().unwrap().other;
        assert_eq!(other.current, 7);
        assert_eq!(other.zoom, ZoomMode::Percent(150.0));
        // The new scroll area starts where the view is; nothing else is pending.
        assert_eq!(other.jump, Some(egui::vec2(10.0, 900.0)));
        assert_eq!(other.goto, None);
        assert!(!other.history.can_go_back());
        // The focused view is not touched.
        assert_eq!(doc.view.goto, Some(3));
        assert!(doc.view.history.can_go_back());
    }

    #[test]
    fn choosing_again_unsplits_the_other_direction_turns() {
        let mut doc = doc();
        doc.choose_split(SplitDir::Horizontal);
        doc.choose_split(SplitDir::Vertical);
        assert_eq!(doc.split_dir(), Some(SplitDir::Vertical));
        doc.choose_split(SplitDir::Vertical);
        assert_eq!(doc.split_dir(), None);
    }

    #[test]
    fn the_focus_swaps_the_views_and_unsplit_keeps_the_focused_one() {
        let mut doc = doc();
        doc.choose_split(SplitDir::Vertical);
        doc.split.as_mut().unwrap().other.current = 20;
        doc.focus_other();
        assert_eq!(doc.view.current, 20);
        assert_eq!(doc.split.as_ref().unwrap().focused_slot, 1);
        assert_eq!(doc.views().map(|v| v.current).collect::<Vec<_>>(), [20, 7]);
        doc.view.jump = None;
        doc.unsplit();
        assert_eq!(doc.view.current, 20);
        assert!(doc.split.is_none());
        // It moves into the scroll area of the first half: told where it was.
        assert_eq!(doc.view.jump, Some(doc.view.scroll));
    }

    #[test]
    fn renumbering_keeps_every_view_on_its_page() {
        let mut doc = doc();
        doc.choose_split(SplitDir::Horizontal);
        doc.split.as_mut().unwrap().other.current = 9;
        // Pages 0..=4 deleted: 7 -> 2, 9 -> 4; 6 pages left.
        for view in doc.views_mut() {
            view.renumbered(|p| p.checked_sub(5), 6);
        }
        assert_eq!(doc.views().map(|v| v.current).collect::<Vec<_>>(), [2, 4]);
        // A deleted page: the view stays within the document.
        let mut v = ViewState::new(ZoomMode::FitWidth);
        v.current = 30;
        v.renumbered(|_| None, 6);
        assert_eq!(v.current, 5);
        assert!(!v.history.can_go_back());
    }
}
