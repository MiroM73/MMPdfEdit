//! The Bookmarks pane: the outline of the document as a tree. The tree is flattened into rows by
//! the pure [`visible_rows`] (collapsed branches and the find filter are decided there, and unit
//! tested); the pane draws only the rows in view.

use std::collections::HashSet;

use eframe::egui;

use super::{OutlineState, PaneAction, PaneContext, PaneState, SidePane};
use crate::pdf::OutlineItem;
use crate::t;

/// Indent of one level (points) and the size of the expand / collapse arrow.
const INDENT: f32 = 14.0;
const ARROW: f32 = 12.0;

pub struct Bookmarks;

/// One line of the flattened tree.
#[derive(Debug, PartialEq)]
pub struct Row<'a> {
    /// The position of the bookmark in a pre-order walk of the whole outline: stable while the
    /// user expands, collapses or filters.
    pub id: usize,
    pub depth: usize,
    pub title: &'a str,
    pub page: Option<usize>,
    pub has_children: bool,
    /// Its children are shown below it.
    pub open: bool,
}

fn count_nodes(items: &[OutlineItem]) -> usize {
    items.iter().map(|i| 1 + count_nodes(&i.children)).sum()
}

fn walk<'a>(
    items: &'a [OutlineItem],
    depth: usize,
    counter: &mut usize,
    open: &HashSet<usize>,
    filter: Option<&str>,
    out: &mut Vec<Row<'a>>,
) {
    for item in items {
        let id = *counter;
        *counter += 1;
        let row = |has_children, open| Row {
            id,
            depth,
            title: &item.title,
            page: item.page,
            has_children,
            open,
        };
        match filter {
            None => {
                let has_children = !item.children.is_empty();
                let is_open = has_children && open.contains(&id);
                out.push(row(has_children, is_open));
                if is_open {
                    walk(&item.children, depth + 1, counter, open, None, out);
                } else {
                    // The hidden descendants keep their numbers.
                    *counter += count_nodes(&item.children);
                }
            }
            Some(text) => {
                // A match is shown with the way to it; the branches on that way are open, and a
                // bookmark without a match below it has no arrow (there is nothing to open).
                let mut below = Vec::new();
                walk(&item.children, depth + 1, counter, open, filter, &mut below);
                if item.title.to_lowercase().contains(text) || !below.is_empty() {
                    out.push(row(!below.is_empty(), !below.is_empty()));
                    out.extend(below);
                }
            }
        }
    }
}

/// The rows to show. `open`: the expanded bookmarks. A `filter` (case-insensitive, trimmed; empty
/// = none) shows the bookmarks whose title contains it, and their parents, ignoring `open`.
pub fn visible_rows<'a>(
    items: &'a [OutlineItem],
    open: &HashSet<usize>,
    filter: &str,
) -> Vec<Row<'a>> {
    let filter = filter.trim().to_lowercase();
    let mut rows = Vec::new();
    let mut counter = 0;
    let filter = (!filter.is_empty()).then_some(filter.as_str());
    walk(items, 0, &mut counter, open, filter, &mut rows);
    rows
}

/// The ids of all bookmarks that have children (what "Expand all" opens).
pub fn branch_ids(items: &[OutlineItem]) -> HashSet<usize> {
    fn go(items: &[OutlineItem], counter: &mut usize, out: &mut HashSet<usize>) {
        for item in items {
            let id = *counter;
            *counter += 1;
            if !item.children.is_empty() {
                out.insert(id);
                go(&item.children, counter, out);
            }
        }
    }
    let mut out = HashSet::new();
    go(items, &mut 0, &mut out);
    out
}

/// The bookmark of the section the reader is in: the last one in document order (pre-order walk of
/// the tree, the numbering of [`Row::id`]) whose page is <= `page`. Bookmarks without a page are
/// skipped; `None` before the first bookmark with a page.
pub fn current_bookmark(items: &[OutlineItem], page: usize) -> Option<usize> {
    fn go(items: &[OutlineItem], page: usize, counter: &mut usize, best: &mut Option<usize>) {
        for item in items {
            let id = *counter;
            *counter += 1;
            if item.page.is_some_and(|p| p <= page) {
                *best = Some(id);
            }
            go(&item.children, page, counter, best);
        }
    }
    let mut best = None;
    go(items, page, &mut 0, &mut best);
    best
}

/// The ids of the bookmarks above bookmark `id` (the branches to open to show it), outermost
/// first. Empty for a top-level bookmark or an unknown id.
pub fn ancestors(items: &[OutlineItem], id: usize) -> Vec<usize> {
    fn go(items: &[OutlineItem], id: usize, counter: &mut usize, path: &mut Vec<usize>) -> bool {
        for item in items {
            let this = *counter;
            *counter += 1;
            if this == id {
                return true;
            }
            path.push(this);
            if go(&item.children, id, counter, path) {
                return true;
            }
            path.pop();
        }
        false
    }
    let mut path = Vec::new();
    if go(items, id, &mut 0, &mut path) {
        path
    } else {
        Vec::new()
    }
}

/// How the pane follows the page in view (kept per document).
#[derive(Debug, Default)]
pub struct BookmarkFollow {
    /// The page the current bookmark was last worked out for (recomputed only when the page in
    /// view changes).
    page: Option<usize>,
    /// The bookmark of the section in view (position in the pre-order walk), highlighted.
    pub current: Option<usize>,
    /// The current bookmark changed: its row is to be scrolled into view.
    scroll: bool,
    /// The user clicked a bookmark: `(the page it goes to, the page that was in view)`. The
    /// highlight is already right, so the pane does not follow while the view is still on the old
    /// page; the first other page ends the hold, whether or not it is the target.
    click: Option<(usize, usize)>,
}

impl BookmarkFollow {
    /// Works out the current bookmark when the page in view changed and, when the bookmark
    /// changed, expands its ancestors in `open` and asks for a scroll to its row. The user's own
    /// collapsing is respected between two changes.
    pub fn update(&mut self, items: &[OutlineItem], open: &mut HashSet<usize>, page: usize) {
        if let Some((target, from)) = self.click {
            if page == from && page != target {
                return; // the view is still on its way to the clicked bookmark
            }
            self.click = None;
            if page == target {
                self.page = Some(page); // arrived: the highlight is right already
                return;
            }
        }
        if self.page == Some(page) {
            return;
        }
        self.page = Some(page);
        let current = current_bookmark(items, page);
        if current != self.current {
            self.current = current;
            if let Some(id) = current {
                open.extend(ancestors(items, id));
                self.scroll = true;
            }
        }
    }

    /// The user clicked a bookmark that leads to `page` (`shown`: the page in view now): highlight
    /// what the view will show there. That may be a child of the clicked bookmark (it comes later
    /// on the same page), so its ancestors are opened to keep the highlight visible.
    pub fn clicked(
        &mut self,
        items: &[OutlineItem],
        open: &mut HashSet<usize>,
        page: usize,
        shown: usize,
    ) {
        self.current = current_bookmark(items, page);
        if let Some(id) = self.current {
            open.extend(ancestors(items, id));
        }
        self.scroll = false;
        self.click = (page != shown).then_some((page, shown));
        self.page = Some(page);
    }
}

impl SidePane for Bookmarks {
    fn id(&self) -> &'static str {
        "bookmarks"
    }

    fn title(&self) -> &'static str {
        "pane.bookmarks"
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut PaneContext<'_>) -> Option<PaneAction> {
        let doc = ctx.doc;
        let page = ctx.current_page;
        let PaneState {
            outline,
            open,
            filter,
            follow,
            ..
        } = &mut *ctx.state;
        let items = match outline {
            OutlineState::Loading => {
                ui.weak(t!("pane.loading"));
                return None;
            }
            OutlineState::Failed => {
                ui.weak(t!("pane.bookmarks_failed"));
                return None;
            }
            OutlineState::Loaded(items) if items.is_empty() => {
                ui.weak(t!("pane.no_bookmarks"));
                return None;
            }
            OutlineState::Loaded(items) => items,
        };
        follow.update(items, open, page);
        ui.add(
            egui::TextEdit::singleline(filter)
                .hint_text(t!("pane.find"))
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            if ui.small_button(t!("pane.expand_all")).clicked() {
                *open = branch_ids(items);
            }
            if ui.small_button(t!("pane.collapse_all")).clicked() {
                open.clear();
            }
        });
        ui.separator();
        let rows = visible_rows(items, open, filter);
        if rows.is_empty() {
            ui.weak(t!("pane.no_match"));
            return None;
        }
        // `show_rows` adds the spacing between rows itself; a row made with `ui.horizontal` is at
        // least `interact_size.y` high, so that is the height it has to be given (else the
        // scroll bar and the rows drift apart in a long outline).
        let row_height = ui
            .text_style_height(&egui::TextStyle::Body)
            .max(ui.spacing().interact_size.y);
        let tint = ui.visuals().text_color();
        let highlight = ui.visuals().selection.bg_fill;
        let mut go_to = None;
        let mut toggle = None;
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("bookmarks", doc))
            .auto_shrink([false, false]);
        // The current bookmark changed: put its row in the middle (the rows are fixed in height,
        // and the rows are worked out after the ancestors were opened, so its place is known).
        if std::mem::take(&mut follow.scroll)
            && let Some(index) = rows.iter().position(|r| Some(r.id) == follow.current)
        {
            let step = row_height + ui.spacing().item_spacing.y;
            let offset = index as f32 * step - (ui.available_height() - row_height) / 2.0;
            area = area.vertical_scroll_offset(offset.max(0.0));
        }
        let current = follow.current;
        area.show_rows(ui, row_height, rows.len(), |ui, range| {
            for row in &rows[range] {
                let background = ui.painter().add(egui::Shape::Noop);
                let line = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.add_space(row.depth as f32 * INDENT);
                    if row.has_children {
                        let icon = if row.open { "next_page" } else { "next_tab" };
                        if let Some(img) = crate::icons::image(icon, ARROW, tint)
                            && ui.add(egui::Button::image(img).frame(false)).clicked()
                        {
                            toggle = Some(row.id);
                        }
                    } else {
                        ui.add_space(ARROW + ui.spacing().button_padding.x * 2.0);
                    }
                    let mut text = egui::RichText::new(row.title);
                    if row.page.is_none() {
                        text = text.weak();
                    }
                    let label = ui.add(egui::Label::new(text).truncate().sense(egui::Sense::CLICK));
                    if label.clicked() {
                        match row.page {
                            Some(page) => go_to = Some(page),
                            None if row.has_children => toggle = Some(row.id),
                            None => {}
                        }
                    }
                    if row.page.is_some() {
                        label.on_hover_cursor(egui::CursorIcon::PointingHand);
                    }
                });
                if Some(row.id) == current {
                    let rect = egui::Rect::from_min_max(
                        line.response.rect.min,
                        egui::pos2(ui.max_rect().right(), line.response.rect.max.y),
                    );
                    ui.painter()
                        .set(background, egui::Shape::rect_filled(rect, 2.0, highlight));
                }
            }
        });
        if let Some(id) = toggle
            && !open.remove(&id)
        {
            open.insert(id);
        }
        if let Some(page) = go_to {
            follow.clicked(items, open, page, ctx.current_page);
        }
        go_to.map(PaneAction::GoToPage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, page: Option<usize>, children: Vec<OutlineItem>) -> OutlineItem {
        OutlineItem {
            title: title.into(),
            page,
            children,
        }
    }

    /// 0 Chapter 1 (1 Section A (2 Detail), 3 Section B), 4 Chapter 2, 5 Appendix.
    fn tree() -> Vec<OutlineItem> {
        vec![
            item(
                "Chapter 1",
                Some(0),
                vec![
                    item("Section A", Some(1), vec![item("Detail", Some(2), vec![])]),
                    item("Section B", Some(3), vec![]),
                ],
            ),
            item("Chapter 2", Some(4), vec![]),
            item("Appendix", None, vec![]),
        ]
    }

    fn ids(rows: &[Row<'_>]) -> Vec<usize> {
        rows.iter().map(|r| r.id).collect()
    }

    #[test]
    fn collapsed_tree_shows_the_top_level_only() {
        let t = tree();
        let rows = visible_rows(&t, &HashSet::new(), "");
        assert_eq!(ids(&rows), vec![0, 4, 5]);
        assert!(rows[0].has_children && !rows[0].open);
        assert!(!rows[1].has_children);
    }

    #[test]
    fn opening_a_branch_shows_its_children_and_ids_stay_stable() {
        let t = tree();
        let rows = visible_rows(&t, &HashSet::from([0]), "");
        assert_eq!(ids(&rows), vec![0, 1, 3, 4, 5]);
        assert_eq!(rows[1].depth, 1);
        // "Detail" (2) stays hidden while "Section A" (1) is closed; ids after it did not move.
        let rows = visible_rows(&t, &HashSet::from([0, 1]), "");
        assert_eq!(ids(&rows), vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(rows[2].depth, 2);
        // An open mark on a bookmark without children means nothing.
        let rows = visible_rows(&t, &HashSet::from([4]), "");
        assert!(!rows[1].open);
    }

    #[test]
    fn expand_all_opens_every_branch() {
        let t = tree();
        let all = branch_ids(&t);
        assert_eq!(all, HashSet::from([0, 1]));
        assert_eq!(visible_rows(&t, &all, "").len(), 6);
    }

    #[test]
    fn the_filter_keeps_matches_and_their_parents_without_touching_the_open_set() {
        let t = tree();
        let open = HashSet::new();
        let rows = visible_rows(&t, &open, "  DETAIL ");
        assert_eq!(ids(&rows), vec![0, 1, 2]);
        assert!(rows[0].open && rows[1].open && !rows[2].open);
        assert!(!rows[2].has_children);
        let rows = visible_rows(&t, &open, "chapter");
        assert_eq!(
            ids(&rows),
            vec![0, 4],
            "matching parents do not drag in their children"
        );
        assert!(!rows[0].has_children, "so no arrow that opens nothing");
        assert!(visible_rows(&t, &open, "zzz").is_empty());
        assert_eq!(visible_rows(&t, &open, "   ").len(), 3, "blank = no filter");
    }

    #[test]
    fn the_current_bookmark_is_the_last_one_in_document_order_not_after_the_page() {
        let t = tree(); // ids: 0 p0, 1 p1, 2 p2, 3 p3, 4 p4, 5 no page
        assert_eq!(current_bookmark(&t, 0), Some(0));
        assert_eq!(current_bookmark(&t, 1), Some(1));
        assert_eq!(current_bookmark(&t, 2), Some(2));
        assert_eq!(current_bookmark(&t, 3), Some(3));
        assert_eq!(
            current_bookmark(&t, 99),
            Some(4),
            "the bookmark without a page is skipped"
        );
        assert_eq!(current_bookmark(&[], 5), None);
    }

    #[test]
    fn nothing_is_current_before_the_first_bookmark() {
        let t = vec![item("Late", Some(3), vec![])];
        assert_eq!(current_bookmark(&t, 2), None);
        assert_eq!(current_bookmark(&t, 3), Some(0));
        let only_blank = vec![item("Web", None, vec![item("Also", None, vec![])])];
        assert_eq!(current_bookmark(&only_blank, 9), None);
    }

    #[test]
    fn document_order_wins_over_page_order_and_the_later_one_on_the_same_page() {
        // 0 A p5, 1 A1 (child of A) p2 - an earlier page than its parent, 2 B p5, 3 C p5, 4 D p9
        let t = vec![
            item("A", Some(5), vec![item("A1", Some(2), vec![])]),
            item("B", Some(5), vec![]),
            item("C", Some(5), vec![]),
            item("D", Some(9), vec![]),
        ];
        // Page 2: only A1 qualifies (A is on page 5), although its parent comes first.
        assert_eq!(current_bookmark(&t, 2), Some(1));
        // Page 5: A, A1, B and C qualify; C is the last in the walk (the later one wins).
        assert_eq!(current_bookmark(&t, 5), Some(3));
        assert_eq!(current_bookmark(&t, 6), Some(3));
        assert_eq!(current_bookmark(&t, 9), Some(4));
    }

    #[test]
    fn ancestors_lead_to_the_bookmark_outermost_first() {
        let t = tree();
        assert_eq!(ancestors(&t, 2), vec![0, 1]);
        assert_eq!(ancestors(&t, 3), vec![0]);
        assert!(ancestors(&t, 0).is_empty());
        assert!(ancestors(&t, 4).is_empty());
        assert!(ancestors(&t, 77).is_empty());
    }

    #[test]
    fn following_expands_and_scrolls_only_when_the_current_bookmark_changes() {
        let t = tree();
        let mut f = BookmarkFollow::default();
        let mut open = HashSet::new();
        f.update(&t, &mut open, 2);
        assert_eq!(f.current, Some(2));
        assert_eq!(open, HashSet::from([0, 1]));
        assert!(std::mem::take(&mut f.scroll));
        // The user collapses; the same page does not fight it, nor does a page of the same bookmark.
        open.clear();
        f.update(&t, &mut open, 2);
        assert!(open.is_empty() && !f.scroll);
        // A page that has the same current bookmark again changes nothing either.
        f.update(&t, &mut open, 2);
        assert!(open.is_empty() && !f.scroll);
        // Scrolling on to another bookmark follows again.
        f.update(&t, &mut open, 3);
        assert_eq!(f.current, Some(3));
        assert_eq!(open, HashSet::from([0]));
        assert!(f.scroll);
    }

    #[test]
    fn a_click_that_the_view_never_follows_does_not_freeze_the_pane() {
        let t = tree();
        let mut open = HashSet::new();
        // The view went to another page than the bookmark's (e.g. the target was clamped).
        let mut f = BookmarkFollow::default();
        f.clicked(&t, &mut open, 3, 0);
        f.update(&t, &mut open, 4);
        assert_eq!(f.current, Some(4));
        let mut f = BookmarkFollow::default();
        f.clicked(&t, &mut open, 99, 0);
        f.update(&t, &mut open, 4);
        assert_eq!(f.current, Some(4));
        // The view was already on the page of the bookmark: nothing to hold.
        let mut f = BookmarkFollow::default();
        f.clicked(&t, &mut open, 3, 3);
        assert_eq!((f.current, f.click), (Some(3), None));
    }

    #[test]
    fn clicking_a_collapsed_parent_opens_the_child_that_wins_the_page() {
        // Chapter (p5) and its first section (p5): the section comes later, so it is current.
        let t = vec![item(
            "Chapter",
            Some(5),
            vec![item("Section", Some(5), vec![])],
        )];
        let mut f = BookmarkFollow::default();
        let mut open = HashSet::new();
        f.clicked(&t, &mut open, 5, 0);
        assert_eq!(f.current, Some(1));
        assert_eq!(
            open,
            HashSet::from([0]),
            "so the highlighted row is visible"
        );
        assert!(!f.scroll);
    }

    #[test]
    fn a_click_keeps_its_highlight_until_the_view_got_there() {
        let t = tree();
        let mut f = BookmarkFollow::default();
        let mut open = HashSet::new();
        f.update(&t, &mut open, 0);
        f.scroll = false;
        // Click "Section B" (page 3) while the view still shows page 0.
        f.clicked(&t, &mut open, 3, 0);
        assert_eq!(f.current, Some(3));
        f.update(&t, &mut open, 0);
        assert_eq!(f.current, Some(3), "the view has not moved yet");
        f.update(&t, &mut open, 3);
        assert_eq!(
            (f.current, f.scroll),
            (Some(3), false),
            "arrived, no scroll"
        );
        f.update(&t, &mut open, 4);
        assert_eq!(f.current, Some(4), "and it follows again");
    }

    #[test]
    fn an_empty_outline_has_no_rows() {
        assert!(visible_rows(&[], &HashSet::new(), "").is_empty());
        assert!(branch_ids(&[]).is_empty());
    }
}
