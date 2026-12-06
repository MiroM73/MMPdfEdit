//! Side panes (left of the pages): Bookmarks, Thumbnails, Comments.
//!
//! A pane is a pluggable part: the shell lists [`all`], shows the active one in a side panel and
//! passes it the [`PaneContext`]. The real panes come with their issues (#6 Thumbnails and
//! Bookmarks, #13 Comments); until then each is a placeholder.
#![allow(dead_code)] // the side panel (#6) is the first user of this module

use eframe::egui;

use crate::t;

/// What a pane may look at.
#[derive(Clone, Copy, Debug, Default)]
pub struct PaneContext {
    pub page_count: usize,
    pub current_page: usize,
}

/// What a pane asks the shell to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneAction {
    GoToPage(usize),
}

pub trait SidePane {
    fn id(&self) -> &'static str;
    /// Translation key of the title.
    fn title(&self) -> &'static str;
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &PaneContext) -> Option<PaneAction>;
}

/// A pane that is not implemented yet.
struct Placeholder {
    id: &'static str,
    title: &'static str,
}

impl SidePane for Placeholder {
    fn id(&self) -> &'static str {
        self.id
    }
    fn title(&self) -> &'static str {
        self.title
    }
    fn ui(&mut self, ui: &mut egui::Ui, _ctx: &PaneContext) -> Option<PaneAction> {
        ui.weak(t!("pane.placeholder"));
        None
    }
}

/// All panes, in the order of the tab strip.
pub fn all() -> Vec<Box<dyn SidePane>> {
    vec![
        Box::new(Placeholder {
            id: "bookmarks",
            title: "pane.bookmarks",
        }),
        Box::new(Placeholder {
            id: "thumbnails",
            title: "pane.thumbnails",
        }),
        Box::new(Placeholder {
            id: "comments",
            title: "pane.comments",
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_unique_and_titles_translated() {
        let mut ids = HashSet::new();
        for p in all() {
            assert!(ids.insert(p.id()), "duplicate pane id {}", p.id());
            for (code, map) in crate::i18n::builtin_catalogs() {
                assert!(map.contains_key(p.title()), "{code}: missing {}", p.title());
                assert!(map.contains_key("pane.placeholder"), "{code}: placeholder");
            }
        }
    }
}
