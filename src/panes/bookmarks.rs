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

impl SidePane for Bookmarks {
    fn id(&self) -> &'static str {
        "bookmarks"
    }

    fn title(&self) -> &'static str {
        "pane.bookmarks"
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut PaneContext<'_>) -> Option<PaneAction> {
        let doc = ctx.doc;
        let PaneState {
            outline,
            open,
            filter,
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
        let mut go_to = None;
        let mut toggle = None;
        egui::ScrollArea::vertical()
            .id_salt(("bookmarks", doc))
            .auto_shrink([false, false])
            .show_rows(ui, row_height, rows.len(), |ui, range| {
                for row in &rows[range] {
                    ui.horizontal(|ui| {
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
                        let label =
                            ui.add(egui::Label::new(text).truncate().sense(egui::Sense::CLICK));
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
                }
            });
        if let Some(id) = toggle
            && !open.remove(&id)
        {
            open.insert(id);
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
    fn an_empty_outline_has_no_rows() {
        assert!(visible_rows(&[], &HashSet::new(), "").is_empty());
        assert!(branch_ids(&[]).is_empty());
    }
}
