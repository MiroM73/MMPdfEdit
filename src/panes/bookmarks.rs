//! The Bookmarks pane: the outline of the document as a tree. The tree is flattened into rows by
//! the pure [`visible_rows`] (collapsed branches and the find filter are decided there, and unit
//! tested); the pane draws only the rows in view.

use std::collections::HashSet;

use eframe::egui;

use super::bookmarks_edit::{self as edit, Menu};
use super::{OutlineState, PaneAction, PaneContext, PaneState, SidePane};
use crate::pdf::OutlineItem;
use crate::pdf::edit::outline::TreeOp;
use crate::t;

/// The payload of a bookmark being dragged (its pre-order id).
struct Dragged(usize);

/// Where a dragged bookmark goes, relative to the row it is dropped on.
#[derive(Clone, Copy)]
enum Drop {
    Before,
    After,
    Into,
}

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

    /// The outline changed: the current bookmark is worked out again.
    pub fn reset(&mut self) {
        self.page = None;
        self.click = None;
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
        // The outline can be changed: the permissions allow it, the file can be edited and it
        // is not being printed (#94).
        let editable = ctx.edit.pages_allowed && ctx.edit.failure.is_none() && !ctx.printing;
        let PaneState {
            outline,
            open,
            filter,
            follow,
            marks,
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
                if editable {
                    // Wrapped: the buttons must not widen the pane.
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(t!("bookmarks.add")).clicked() {
                            marks.request = Menu::Add.request(None);
                        }
                        if ui.button(t!("bookmarks.import")).clicked() {
                            marks.request = Menu::Import.request(None);
                        }
                        if ui.button(t!("bookmarks.generate")).clicked() {
                            marks.request = Some(edit::BookmarkRequest::OpenGenerate);
                        }
                    });
                }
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
            if editable
                && ui
                    .small_button("+")
                    .on_hover_text(t!("bookmarks.add"))
                    .clicked()
            {
                let after = marks.selected.and_then(|id| edit::path_of(items, id));
                marks.request = Menu::Add.request(after);
            }
        });
        ui.separator();
        let rows = visible_rows(items, open, filter);
        if rows.is_empty() {
            ui.weak(t!("pane.no_match"));
            return None;
        }
        // F2 renames, Delete deletes the selected bookmark, while the pointer is over the pane
        // and nothing is typed.
        if editable
            && marks.rename.is_none()
            && ui.rect_contains_pointer(ui.max_rect())
            && !ui.ctx().text_edit_focused()
            && let Some(id) = marks.selected
            && let Some(path) = edit::path_of(items, id)
        {
            let (f2, delete) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::NONE, egui::Key::F2),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Delete),
                )
            });
            if f2 && let Some(item) = edit::item_at(items, &path) {
                marks.rename = Some(edit::Rename {
                    id,
                    text: item.title.clone(),
                    focus: true,
                });
            } else if delete {
                marks.request = Menu::Delete.request(Some(path));
            }
        }
        // `show_rows` adds the spacing between rows itself; a row made with `ui.horizontal` is at
        // least `interact_size.y` high, so that is the height it has to be given (else the
        // scroll bar and the rows drift apart in a long outline).
        let zoom = crate::app::zoom_of_pane(ui.ctx());
        let row_height = ui
            .text_style_height(&egui::TextStyle::Body)
            .max(ui.spacing().interact_size.y);
        let tint = ui.visuals().text_color();
        let highlight = ui.visuals().selection.bg_fill;
        let picked = ui.visuals().widgets.hovered.bg_fill;
        let mut go_to = None;
        let mut toggle = None;
        let mut chosen: Option<(Menu, usize)> = None;
        let mut renamed: Option<Option<String>> = None;
        let mut right = None;
        let mut dropped: Option<(usize, usize, Drop)> = None;
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("bookmarks", doc))
            .auto_shrink([false, false]);
        // The current bookmark changed: put its row in the middle (the rows are fixed in height,
        // and the rows are worked out after the ancestors were opened, so its place is known).
        // A bookmark just added goes before it.
        let to_current = std::mem::take(&mut follow.scroll).then_some(follow.current);
        let wanted = marks.reveal.take().or(to_current.flatten());
        if wanted.is_some()
            && let Some(index) = rows.iter().position(|r| Some(r.id) == wanted)
        {
            let step = row_height + ui.spacing().item_spacing.y;
            let offset = index as f32 * step - (ui.available_height() - row_height) / 2.0;
            area = area.vertical_scroll_offset(offset.max(0.0));
        }
        let current = follow.current;
        let selected = marks.selected;
        let rename = &mut marks.rename;
        area.show_rows(ui, row_height, rows.len(), |ui, range| {
            for row in &rows[range] {
                let background = ui.painter().add(egui::Shape::Noop);
                let line = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0 * zoom;
                    ui.add_space(row.depth as f32 * INDENT * zoom);
                    if row.has_children {
                        let icon = if row.open { "next_page" } else { "next_tab" };
                        if let Some(img) = crate::icons::image(icon, ARROW * zoom, tint)
                            && ui.add(egui::Button::image(img).frame(false)).clicked()
                        {
                            toggle = Some(row.id);
                        }
                    } else {
                        ui.add_space(ARROW * zoom + ui.spacing().button_padding.x * 2.0);
                    }
                    if let Some(r) = rename.as_mut().filter(|r| r.id == row.id) {
                        let mut output = egui::TextEdit::singleline(&mut r.text)
                            .desired_width(f32::INFINITY)
                            .show(ui);
                        let edit = output.response.clone();
                        if std::mem::take(&mut r.focus) {
                            // The whole title is selected: typing replaces it.
                            edit.request_focus();
                            let all = egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(r.text.chars().count()),
                            );
                            output.state.cursor.set_char_range(Some(all));
                            output.state.store(ui.ctx(), edit.id);
                        }
                        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                        {
                            renamed = Some(None);
                        } else if edit.lost_focus() {
                            renamed = Some(Some(r.text.clone()));
                        }
                        return;
                    }
                    let mut text = egui::RichText::new(row.title);
                    if row.page.is_none() {
                        text = text.weak();
                    }
                    let sense = if editable {
                        egui::Sense::click_and_drag()
                    } else {
                        egui::Sense::click()
                    };
                    let label = ui.add(
                        egui::Label::new(text)
                            .truncate()
                            .selectable(false)
                            .sense(sense),
                    );
                    if editable {
                        label.dnd_set_drag_payload(Dragged(row.id));
                    }
                    if label.double_clicked() && editable {
                        chosen = Some((Menu::Rename, row.id));
                    } else if label.clicked() {
                        go_to = Some(row.id);
                        if row.page.is_none() && row.has_children {
                            toggle = Some(row.id);
                        }
                    }
                    if label.secondary_clicked() {
                        right = Some(row.id);
                    }
                    label.context_menu(|ui| {
                        let path = edit::path_of(items, row.id);
                        if let Some(what) = edit::menu(ui, items, path.as_deref(), editable) {
                            chosen = Some((what, row.id));
                        }
                    });
                    if row.page.is_some() {
                        label.on_hover_cursor(egui::CursorIcon::PointingHand);
                    }
                });
                // A bookmark dragged over this row: the upper quarter puts it before the row, the
                // lower quarter after it, the middle makes it the last child.
                let row_rect = egui::Rect::from_min_max(
                    line.response.rect.min,
                    egui::pos2(ui.max_rect().right(), line.response.rect.max.y),
                );
                if let Some(dragged) = line.response.dnd_hover_payload::<Dragged>()
                    && dragged.0 != row.id
                    && let Some(pos) = ui.ctx().pointer_interact_pos()
                {
                    let t = (pos.y - row_rect.top()) / row_rect.height().max(1.0);
                    let zone = if t < 0.25 {
                        Drop::Before
                    } else if t > 0.75 {
                        Drop::After
                    } else {
                        Drop::Into
                    };
                    let stroke = egui::Stroke::new(2.0, ui.visuals().selection.stroke.color);
                    match zone {
                        Drop::Before => {
                            ui.painter()
                                .hline(row_rect.x_range(), row_rect.top(), stroke);
                        }
                        Drop::After => {
                            ui.painter()
                                .hline(row_rect.x_range(), row_rect.bottom(), stroke);
                        }
                        Drop::Into => {
                            ui.painter().rect_stroke(
                                row_rect,
                                2.0,
                                stroke,
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                    if line.response.dnd_release_payload::<Dragged>().is_some() {
                        dropped = Some((dragged.0, row.id, zone));
                    }
                }
                let fill = if Some(row.id) == selected {
                    Some(picked)
                } else if Some(row.id) == current {
                    Some(highlight)
                } else {
                    None
                };
                if let Some(fill) = fill {
                    let rect = egui::Rect::from_min_max(
                        line.response.rect.min,
                        egui::pos2(ui.max_rect().right(), line.response.rect.max.y),
                    );
                    ui.painter()
                        .set(background, egui::Shape::rect_filled(rect, 2.0, fill));
                }
            }
        });
        if let Some(id) = toggle
            && !open.remove(&id)
        {
            open.insert(id);
        }
        if right.is_some() {
            marks.selected = right;
        }
        if let Some((from, onto, zone)) = dropped
            && let (Some(from), Some(mut to)) =
                (edit::path_of(items, from), edit::path_of(items, onto))
        {
            match zone {
                Drop::Before => {}
                Drop::After => {
                    if let Some(last) = to.last_mut() {
                        *last += 1;
                    }
                }
                Drop::Into => {
                    let children = edit::item_at(items, &to).map_or(0, |i| i.children.len());
                    to.push(children);
                }
            }
            marks.request = Some(edit::BookmarkRequest::Tree(TreeOp::MoveTo { from, to }));
        }
        if let Some(done) = renamed {
            if let (Some(title), Some(r)) = (done, marks.rename.as_ref())
                && let Some(path) = edit::path_of(items, r.id)
                && edit::item_at(items, &path).is_some_and(|i| i.title != title.trim())
                && !title.trim().is_empty()
            {
                marks.request = Some(edit::BookmarkRequest::Tree(TreeOp::Rename { path, title }));
            }
            marks.rename = None;
        }
        if let Some((what, id)) = chosen {
            let path = edit::path_of(items, id);
            if what != Menu::Add {
                marks.selected = Some(id);
            }
            if what == Menu::ExpandAll {
                *open = branch_ids(items);
            } else if what == Menu::CollapseAll {
                open.clear();
            } else if what == Menu::Rename {
                marks.rename = path
                    .as_deref()
                    .and_then(|p| edit::item_at(items, p))
                    .map(|item| edit::Rename {
                        id,
                        text: item.title.clone(),
                        focus: true,
                    });
            } else {
                marks.request = what.request(path);
            }
        }
        let id = go_to?;
        marks.selected = Some(id);
        let item = edit::path_of(items, id).and_then(|p| edit::item_at(items, &p).cloned())?;
        let target = item.page?;
        follow.clicked(items, open, target, ctx.current_page);
        Some(PaneAction::GoToPlace {
            page: target,
            top: item.top,
            zoom: item.zoom,
        })
    }
}

#[cfg(test)]
#[path = "bookmarks_tests.rs"]
mod tests;
