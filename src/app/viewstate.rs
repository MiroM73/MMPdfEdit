//! The state of one view of a document (#159): the page shown, the scroll position, the zoom and
//! the places to jump to. A document (`DocView`) shares its pages, tiles, text, edits and comments
//! with all its views; everything a view scrolls or jumps on its own lives here.

use crate::app::*;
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
    /// Scroll position and content size of the last frame (to keep the place when zooming).
    pub scroll: egui::Vec2,
    pub content: egui::Vec2,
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
}

impl ViewState {
    pub fn new(zoom: ZoomMode) -> Self {
        Self {
            zoom,
            current: 0,
            view_centre: None,
            view_rect: egui::Rect::NOTHING,
            hover: None,
            scroll: egui::Vec2::ZERO,
            content: egui::Vec2::ZERO,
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
            },
            goto_place: None,
        }
    }
}
