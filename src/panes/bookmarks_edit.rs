//! Editing in the Bookmarks pane (#94): the selected bookmark, renaming it in place, its menu, and
//! the pure helpers that link the rows of the pane (pre-order ids) to the paths of the outline
//! tree of the edit session. What the pane asks for is a [`BookmarkRequest`]; the shell
//! (`app/bookmarks.rs`) turns it into a new tree for the session.

use std::collections::HashSet;

use eframe::egui;

use crate::pdf::OutlineItem;
use crate::pdf::edit::outline::{OutlineNode, TreeOp};
use crate::t;

/// What the pane asks the shell to do with the outline.
#[derive(Clone, Debug, PartialEq)]
pub enum BookmarkRequest {
    /// A new bookmark for the place in view: after `after` (at the end when `None`), or as the
    /// last child of it.
    AddHere {
        after: Option<Vec<usize>>,
        child: bool,
    },
    /// A new bookmark made from selected text (#140): the title is the text, it leads to `y`
    /// (view points from the top) of `page` (0-based, as shown) and is put among the others by
    /// that place ([`place_for`]).
    AddAt {
        title: String,
        page: usize,
        y: f32,
    },
    /// The bookmark at `path` leads to the place in view now.
    SetHere {
        path: Vec<usize>,
    },
    /// Any other change of the tree.
    Tree(TreeOp),
    /// Bookmarks read from text (#95), after the ones there are or instead of them.
    Import {
        bookmarks: Vec<crate::outline_text::TextBookmark>,
        append: bool,
    },
    /// Generated bookmarks (#85), after the ones there are or instead of them.
    Generated {
        nodes: Vec<crate::outline_gen::GenNode>,
        append: bool,
    },
    /// Delete every bookmark (asks first).
    DeleteAll,
    /// Open the Import window.
    OpenImport,
    /// Open the Generate window.
    OpenGenerate,
    /// The outline as text: to the clipboard, or into a file.
    CopyText,
    ExportFile,
}

/// A title being typed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rename {
    pub id: usize,
    pub text: String,
    /// Put the cursor into the box in the next frame.
    pub focus: bool,
}

/// The editing state of the pane for one document.
#[derive(Clone, Debug, Default)]
pub struct BookmarkEdit {
    /// The selected bookmark (pre-order id).
    pub selected: Option<usize>,
    pub rename: Option<Rename>,
    /// Output: what the shell has to do.
    pub request: Option<BookmarkRequest>,
    /// Sent with a change: once the session answered it, it becomes `select_after`.
    pub pending_select: Option<(Vec<usize>, bool)>,
    /// Once the new outline is read: select the bookmark at this path (and rename it).
    pub select_after: Option<(Vec<usize>, bool)>,
    /// Scroll the list to this bookmark in the next frame: a new one may be far from the rows in
    /// view (#140).
    pub reveal: Option<usize>,
}

impl BookmarkEdit {
    /// The title being typed is taken, if it is another one.
    pub fn finish_rename(&mut self, items: &[OutlineItem]) {
        if let Some(Rename { id, text, .. }) = self.rename.take()
            && let Some(path) = path_of(items, id)
            && item_at(items, &path).is_some_and(|i| i.title != text.trim())
            && !text.trim().is_empty()
        {
            let rename = TreeOp::Rename { path, title: text };
            self.request = Some(BookmarkRequest::Tree(rename));
        }
    }
}

/// The path of the bookmark with the pre-order id `id`.
pub fn path_of(items: &[OutlineItem], id: usize) -> Option<Vec<usize>> {
    fn go(items: &[OutlineItem], id: usize, counter: &mut usize, path: &mut Vec<usize>) -> bool {
        for (i, item) in items.iter().enumerate() {
            path.push(i);
            if *counter == id {
                return true;
            }
            *counter += 1;
            if go(&item.children, id, counter, path) {
                return true;
            }
            path.pop();
        }
        false
    }
    let mut path = Vec::new();
    go(items, id, &mut 0, &mut path).then_some(path)
}

/// The longest title made from selected text; longer text is cut at a word.
pub const SELECTION_TITLE_MAX: usize = 200;

/// The title of a bookmark made from selected text: lines and repeated blanks become one space;
/// a long text is cut on a word boundary (with `…`); nothing left gives `untitled`.
pub fn title_from_text(text: &str, untitled: &str) -> String {
    let one = crate::pdf::edit::outline::clean_title(text);
    if one.is_empty() {
        return untitled.to_owned();
    }
    if one.chars().count() <= SELECTION_TITLE_MAX {
        return one;
    }
    let head: String = one.chars().take(SELECTION_TITLE_MAX).collect();
    // Whole words only, unless the text is one long word.
    let cut = match head.rfind(' ') {
        Some(i) if i > 0 => &head[..i],
        _ => &head[..],
    };
    format!("{}…", cut.trim_end())
}

/// Where a new bookmark for the place `y` (view points from the top) of `page` goes (#140): the
/// path it is inserted at. The last bookmark in the order of the list that leads to the place or
/// before it (page, then height; a bookmark without a height leads to the top of its page) is
/// taken: when the next one in the list is its child, the new one becomes its first child,
/// otherwise its next sibling; when there is none, the new one is the first of the list.
/// Bookmarks without a page are skipped, the list need not be sorted.
pub fn place_for(items: &[OutlineItem], page: usize, y: f32) -> Vec<usize> {
    fn go(
        items: &[OutlineItem],
        (page, y): (usize, f32),
        path: &mut Vec<usize>,
        best: &mut Option<(Vec<usize>, bool)>,
    ) {
        for (i, item) in items.iter().enumerate() {
            path.push(i);
            if let Some(p) = item.page {
                let top = item.top.unwrap_or(0.0).max(0.0);
                if p < page || (p == page && top <= y) {
                    *best = Some((path.clone(), !item.children.is_empty()));
                }
            }
            go(&item.children, (page, y), path, best);
            path.pop();
        }
    }
    let mut best = None;
    go(items, (page, y), &mut Vec::new(), &mut best);
    match best {
        None => vec![0],
        Some((mut path, true)) => {
            path.push(0);
            path
        }
        Some((mut path, false)) => {
            if let Some(last) = path.last_mut() {
                *last += 1;
            }
            path
        }
    }
}

/// The pre-order id of the bookmark at `path`.
pub fn id_of(items: &[OutlineItem], path: &[usize]) -> Option<usize> {
    let mut id = 0;
    let mut list = items;
    for (depth, &index) in path.iter().enumerate() {
        if index >= list.len() {
            return None;
        }
        id += list[..index]
            .iter()
            .map(|i| 1 + count(&i.children))
            .sum::<usize>();
        if depth + 1 < path.len() {
            id += 1;
        }
        list = &list[index].children;
    }
    Some(id)
}

fn count(items: &[OutlineItem]) -> usize {
    items.iter().map(|i| 1 + count(&i.children)).sum()
}

/// Whether the rows of the pane are the tree of the session (same titles, same nesting): an edit
/// addressed by a path of the pane must hit the same bookmark in the session.
pub fn same_shape(nodes: &[OutlineNode], items: &[OutlineItem]) -> bool {
    nodes.len() == items.len()
        && nodes
            .iter()
            .zip(items)
            .all(|(n, i)| n.title == i.title && same_shape(&n.children, &i.children))
}

/// The open bookmarks named by the titles on the way to them: they stay open when the tree
/// changes under them.
pub fn open_paths(items: &[OutlineItem], open: &HashSet<usize>) -> HashSet<Vec<String>> {
    fn go(
        items: &[OutlineItem],
        open: &HashSet<usize>,
        counter: &mut usize,
        way: &mut Vec<String>,
        out: &mut HashSet<Vec<String>>,
    ) {
        for item in items {
            let id = *counter;
            *counter += 1;
            way.push(item.title.clone());
            if open.contains(&id) {
                out.insert(way.clone());
            }
            go(&item.children, open, counter, way, out);
            way.pop();
        }
    }
    let mut out = HashSet::new();
    go(items, open, &mut 0, &mut Vec::new(), &mut out);
    out
}

/// The ids of the bookmarks named by `paths` (see [`open_paths`]).
pub fn open_ids(items: &[OutlineItem], paths: &HashSet<Vec<String>>) -> HashSet<usize> {
    fn go(
        items: &[OutlineItem],
        paths: &HashSet<Vec<String>>,
        counter: &mut usize,
        way: &mut Vec<String>,
        out: &mut HashSet<usize>,
    ) {
        for item in items {
            let id = *counter;
            *counter += 1;
            way.push(item.title.clone());
            if paths.contains(way) {
                out.insert(id);
            }
            go(&item.children, paths, counter, way, out);
            way.pop();
        }
    }
    let mut out = HashSet::new();
    go(items, paths, &mut 0, &mut Vec::new(), &mut out);
    out
}

/// A new outline arrives for the pane (read again after a change): the open bookmarks stay open
/// and the selection stays on its bookmark (both are kept by pre-order id, which a change
/// shifts); a bookmark the change asked for is selected (and renamed).
pub fn outline_replaced(state: &mut crate::panes::PaneState, new: &[OutlineItem]) {
    state.follow.reset();
    let marks = &mut state.marks;
    marks.rename = None;
    if let crate::panes::OutlineState::Loaded(old) = &state.outline {
        let paths = open_paths(old, &state.open);
        state.open = open_ids(new, &paths);
        marks.selected = marks
            .selected
            .and_then(|id| path_of(old, id))
            .and_then(|path| id_of(new, &path));
    }
    if let Some((path, rename)) = marks.select_after.take()
        && let Some(id) = id_of(new, &path)
    {
        state.open.extend(ids_above(new, &path));
        marks.selected = Some(id);
        if rename && let Some(item) = item_at(new, &path) {
            // A new bookmark is seen: scrolled to, and not hidden by the filter.
            marks.reveal = Some(id);
            state.filter.clear();
            marks.rename = Some(Rename {
                id,
                text: item.title.clone(),
                focus: true,
            });
        }
    }
}

/// The ids of the bookmarks above `path` (they are opened so it can be seen).
pub fn ids_above(items: &[OutlineItem], path: &[usize]) -> Vec<usize> {
    (1..path.len())
        .filter_map(|n| id_of(items, &path[..n]))
        .collect()
}

/// The menu of a bookmark (`path`) or of the empty pane (`None`). Returns what was chosen.
/// `editable`: the outline may be changed (else only what reads it is offered).
pub fn menu(
    ui: &mut egui::Ui,
    items: &[OutlineItem],
    path: Option<&[usize]>,
    editable: bool,
) -> Option<Menu> {
    let mut chosen = None;
    let mut entry = |ui: &mut egui::Ui, key: &str, enabled: bool, what: Menu| {
        if ui
            .add_enabled(enabled, egui::Button::new(t!(key)))
            .clicked()
        {
            chosen = Some(what);
            ui.close();
        }
    };
    if editable {
        entry(ui, "bookmarks.add", true, Menu::Add);
    }
    if editable && let Some((&last, parent)) = path.and_then(|p| p.split_last()) {
        let siblings = if parent.is_empty() {
            items.len()
        } else {
            item_at(items, parent).map_or(0, |p| p.children.len())
        };
        entry(ui, "bookmarks.add_child", true, Menu::AddChild);
        ui.separator();
        entry(ui, "bookmarks.rename", true, Menu::Rename);
        entry(ui, "bookmarks.set_dest", true, Menu::SetHere);
        entry(ui, "bookmarks.delete", true, Menu::Delete);
        ui.separator();
        entry(ui, "bookmarks.move_up", last > 0, Menu::Up);
        entry(ui, "bookmarks.move_down", last + 1 < siblings, Menu::Down);
        entry(ui, "bookmarks.indent", last > 0, Menu::Indent);
        entry(ui, "bookmarks.outdent", !parent.is_empty(), Menu::Outdent);
    }
    if editable {
        ui.separator();
    }
    entry(ui, "pane.expand_all", true, Menu::ExpandAll);
    entry(ui, "pane.collapse_all", true, Menu::CollapseAll);
    ui.separator();
    entry(ui, "bookmarks.copy_text", true, Menu::CopyText);
    entry(ui, "bookmarks.export", true, Menu::ExportFile);
    if editable {
        entry(ui, "bookmarks.import", true, Menu::Import);
        entry(
            ui,
            "bookmarks.delete_all",
            !items.is_empty(),
            Menu::DeleteAll,
        );
    }
    chosen
}

/// The bookmark at `path` of the rows.
pub fn item_at<'a>(items: &'a [OutlineItem], path: &[usize]) -> Option<&'a OutlineItem> {
    let (&first, rest) = path.split_first()?;
    let item = items.get(first)?;
    if rest.is_empty() {
        Some(item)
    } else {
        item_at(&item.children, rest)
    }
}

/// An entry of the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    Add,
    AddChild,
    Rename,
    SetHere,
    Delete,
    Up,
    Down,
    Indent,
    Outdent,
    /// Done by the pane itself.
    ExpandAll,
    CollapseAll,
    CopyText,
    ExportFile,
    Import,
    DeleteAll,
}

impl Menu {
    /// The request for the bookmark at `path` (`None` = the empty pane); `None` for Rename, which
    /// the pane does itself.
    pub fn request(self, path: Option<Vec<usize>>) -> Option<BookmarkRequest> {
        let tree = |op| Some(BookmarkRequest::Tree(op));
        match (self, path) {
            (Self::Add, after) => Some(BookmarkRequest::AddHere {
                after,
                child: false,
            }),
            (Self::AddChild, Some(path)) => Some(BookmarkRequest::AddHere {
                after: Some(path),
                child: true,
            }),
            (Self::SetHere, Some(path)) => Some(BookmarkRequest::SetHere { path }),
            (Self::Delete, Some(path)) => tree(TreeOp::Delete { path }),
            (Self::Up, Some(path)) => tree(TreeOp::MoveUp { path }),
            (Self::Down, Some(path)) => tree(TreeOp::MoveDown { path }),
            (Self::Indent, Some(path)) => tree(TreeOp::Indent { path }),
            (Self::Outdent, Some(path)) => tree(TreeOp::Outdent { path }),
            (Self::CopyText, _) => Some(BookmarkRequest::CopyText),
            (Self::ExportFile, _) => Some(BookmarkRequest::ExportFile),
            (Self::Import, _) => Some(BookmarkRequest::OpenImport),
            (Self::DeleteAll, _) => Some(BookmarkRequest::DeleteAll),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::edit::outline::OutlineTarget;

    fn item(title: &str, children: Vec<OutlineItem>) -> OutlineItem {
        OutlineItem {
            title: title.into(),
            children,
            ..OutlineItem::default()
        }
    }

    /// 0 A (1 a1 (2 x), 3 a2), 4 B
    fn items() -> Vec<OutlineItem> {
        vec![
            item(
                "A",
                vec![item("a1", vec![item("x", vec![])]), item("a2", vec![])],
            ),
            item("B", vec![]),
        ]
    }

    #[test]
    fn ids_and_paths_go_both_ways() {
        let t = items();
        let all = [
            (0, vec![0]),
            (1, vec![0, 0]),
            (2, vec![0, 0, 0]),
            (3, vec![0, 1]),
            (4, vec![1]),
        ];
        for (id, path) in all {
            assert_eq!(path_of(&t, id), Some(path.clone()), "{id}");
            assert_eq!(id_of(&t, &path), Some(id), "{path:?}");
        }
        assert_eq!(path_of(&t, 5), None);
        assert_eq!(id_of(&t, &[2]), None);
        assert_eq!(ids_above(&t, &[0, 0, 0]), vec![0, 1]);
    }

    #[test]
    fn the_shape_compares_titles_and_nesting() {
        let node = |title: &str, children| OutlineNode {
            children,
            ..OutlineNode::new(title, OutlineTarget::None)
        };
        let nodes = vec![
            node(
                "A",
                vec![node("a1", vec![node("x", vec![])]), node("a2", vec![])],
            ),
            node("B", vec![]),
        ];
        assert!(same_shape(&nodes, &items()));
        let mut other = nodes.clone();
        other[0].children.pop();
        assert!(!same_shape(&other, &items()));
        other = nodes;
        other[1].title = "C".into();
        assert!(!same_shape(&other, &items()));
    }

    fn at(
        title: &str,
        page: Option<usize>,
        top: Option<f32>,
        children: Vec<OutlineItem>,
    ) -> OutlineItem {
        OutlineItem {
            title: title.into(),
            page,
            top,
            children,
            ..Default::default()
        }
    }

    #[test]
    fn a_new_bookmark_is_placed_by_where_it_leads() {
        // No bookmarks: the first of the list.
        assert_eq!(place_for(&[], 3, 10.0), vec![0]);
        // Chapter 1 (page 5), Chapter 2 (page 30), 0-based pages 4 and 29.
        let flat = vec![
            at("1", Some(4), None, vec![]),
            at("2", Some(29), None, vec![]),
        ];
        assert_eq!(place_for(&flat, 2, 0.0), vec![0], "before the first");
        assert_eq!(place_for(&flat, 11, 300.0), vec![1], "between two");
        assert_eq!(place_for(&flat, 40, 0.0), vec![2], "after the last");
        // Equal page: the height decides, equal height counts as "before the selection".
        let heights = vec![
            at("a", Some(4), Some(100.0), vec![]),
            at("b", Some(4), Some(300.0), vec![]),
        ];
        assert_eq!(place_for(&heights, 4, 50.0), vec![0]);
        assert_eq!(place_for(&heights, 4, 100.0), vec![1]);
        assert_eq!(place_for(&heights, 4, 200.0), vec![1]);
        assert_eq!(place_for(&heights, 4, 300.0), vec![2]);
        // A bookmark without a height leads to the top of its page.
        assert_eq!(place_for(&flat, 4, 0.0), vec![1]);
    }

    #[test]
    fn a_new_bookmark_goes_into_nested_lists() {
        // 1(1.1 1.2(1.2.1)) 2
        let tree = vec![
            at(
                "1",
                Some(0),
                None,
                vec![
                    at("1.1", Some(1), None, vec![]),
                    at(
                        "1.2",
                        Some(5),
                        None,
                        vec![at("1.2.1", Some(6), None, vec![])],
                    ),
                ],
            ),
            at("2", Some(10), None, vec![]),
        ];
        assert_eq!(place_for(&tree, 0, 50.0), vec![0, 0], "first child of 1");
        assert_eq!(place_for(&tree, 3, 0.0), vec![0, 1], "next sibling of 1.1");
        assert_eq!(
            place_for(&tree, 5, 20.0),
            vec![0, 1, 0],
            "first child of 1.2"
        );
        assert_eq!(
            place_for(&tree, 8, 0.0),
            vec![0, 1, 1],
            "end of a nested list"
        );
        assert_eq!(place_for(&tree, 12, 0.0), vec![2], "after the last");
    }

    #[test]
    fn bookmarks_without_a_page_are_skipped_and_the_last_one_in_list_order_wins() {
        let tree = vec![
            at("late", Some(20), None, vec![]),
            at("none", None, None, vec![]),
            at("early", Some(2), None, vec![]),
            at("web", None, None, vec![]),
        ];
        // Unsorted: "early" is the last in the list that leads before page 5.
        assert_eq!(place_for(&tree, 5, 0.0), vec![3]);
        // Only "late" and "early" count: before everything gives the first of the list.
        assert_eq!(place_for(&tree, 0, 0.0), vec![0]);
        let only_none = vec![at("n", None, None, vec![])];
        assert_eq!(place_for(&only_none, 5, 0.0), vec![0]);
    }

    #[test]
    fn a_new_bookmark_is_revealed_even_when_the_filter_hid_it() {
        let new = vec![at(
            "1",
            Some(0),
            None,
            vec![at("New", Some(1), None, vec![])],
        )];
        let mut state = crate::panes::PaneState::new(1000);
        state.filter = "xyz".into();
        // Selected only: the list and the filter stay.
        state.marks.select_after = Some((vec![0], false));
        outline_replaced(&mut state, &new);
        assert_eq!((state.marks.reveal, state.filter.as_str()), (None, "xyz"));
        // Added (its title is typed next).
        state.marks.select_after = Some((vec![0, 0], true));
        outline_replaced(&mut state, &new);
        assert_eq!(state.marks.reveal, Some(1));
        assert!(state.filter.is_empty() && state.open.contains(&0));
    }

    #[test]
    fn the_title_of_a_selection_is_one_short_line() {
        assert_eq!(
            title_from_text("  1.  Intro\n duction \t", "New"),
            "1. Intro duction"
        );
        assert_eq!(title_from_text(" \n\t ", "New"), "New");
        let words = "word ".repeat(100);
        let title = title_from_text(&words, "New");
        assert!(title.ends_with("word…") && title.chars().count() <= SELECTION_TITLE_MAX + 1);
        let long = "x".repeat(500);
        assert_eq!(
            title_from_text(&long, "New").chars().count(),
            SELECTION_TITLE_MAX + 1
        );
    }

    #[test]
    fn open_bookmarks_stay_open_by_their_titles() {
        let t = items();
        let open: HashSet<usize> = [0, 1].into();
        let paths = open_paths(&t, &open);
        // B moves to the front: A is now 1, a1 is 2.
        let mut moved = t.clone();
        moved.rotate_right(1);
        assert_eq!(open_ids(&moved, &paths), [1, 2].into());
    }
}
