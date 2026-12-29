//! The Thumbnails pane: a small picture of every page, rendered lazily. Only the rows in view (plus
//! one on each side) are asked for, at a small size, so a big document neither fills the memory
//! (each page PDFium touches costs memory, #26) nor keeps the worker busy. The layout is a pure
//! function ([`layout`]) because the pages differ in size.

use std::ops::Range;

use eframe::egui;

use super::{PaneAction, PaneContext, PaneState, SidePane};
use crate::editing::DocEdit;
use crate::pdf::edit::{PageOp, PageState};
use crate::pdf::{DocId, PageSize, RenderSpec, Tile};
use crate::t;

/// Space at the sides of a thumbnail, and the steps its width changes in (points): dragging the
/// edge of the pane does not render everything again for every pixel.
const MARGIN: f32 = 8.0;
const STEP: f32 = 16.0;
const MIN_WIDTH: f32 = 48.0;
/// The page number under a thumbnail, and the gap below it.
const LABEL_HEIGHT: f32 = 16.0;
const GAP: f32 = 8.0;

pub struct Thumbnails;

/// Where a page lies in the scrolled content (points, from the top).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub top: f32,
    /// Height of the picture; the label and the gap come below it.
    pub thumb_height: f32,
    /// The label and the gap below the picture (they scale with the zoom of the pane).
    pub below: f32,
}

impl Row {
    pub fn height(&self) -> f32 {
        self.thumb_height + self.below
    }
}

#[derive(Debug, PartialEq)]
pub struct ThumbLayout {
    pub rows: Vec<Row>,
    pub total: f32,
    /// The gap between two rows.
    pub gap: f32,
}

impl ThumbLayout {
    /// The pages whose rows touch the vertical range `y0..y1`.
    pub fn visible(&self, y0: f32, y1: f32) -> Range<usize> {
        let first = self.rows.partition_point(|r| r.top + r.height() <= y0);
        let end = self.rows.partition_point(|r| r.top < y1);
        first..end.max(first)
    }
}

/// The width of a thumbnail (points) in a pane `available` points wide at the zoom `zoom` of the
/// pane: a multiple of the step.
pub fn thumb_width(available: f32, zoom: f32) -> f32 {
    let step = STEP * zoom;
    (((available - 2.0 * MARGIN * zoom) / step).floor() * step).max(MIN_WIDTH * zoom)
}

/// The rows of all pages for thumbnails `width` points wide (the page shape is kept) with the
/// label and the gap at the zoom `zoom`.
pub fn layout(pages: &[PageSize], width: f32, zoom: f32) -> ThumbLayout {
    let below = (LABEL_HEIGHT + GAP) * zoom;
    let mut rows = Vec::with_capacity(pages.len());
    let mut top = 0.0;
    for p in pages {
        let thumb_height = if p.width > 0.0 {
            (width * p.height / p.width).max(1.0)
        } else {
            width
        };
        let row = Row {
            top,
            thumb_height,
            below,
        };
        top += row.height();
        rows.push(row);
    }
    ThumbLayout {
        rows,
        total: top,
        gap: GAP * zoom,
    }
}

/// The request for the thumbnail of `page`: the whole page `width_px` x `height_px` big.
fn thumb_spec(doc: DocId, page: usize, width_px: u32, height_px: u32, revision: u32) -> RenderSpec {
    RenderSpec {
        doc,
        page,
        width: width_px,
        height: height_px,
        tile: Tile {
            x: 0,
            y: 0,
            w: width_px,
            h: height_px,
        },
        // The thumbnails stay as the paper looks.
        dark: Default::default(),
        revision,
        turn: crate::pageview::Turn::R0,
    }
}

impl SidePane for Thumbnails {
    fn id(&self) -> &'static str {
        "thumbnails"
    }

    fn title(&self) -> &'static str {
        "pane.thumbnails"
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut PaneContext<'_>) -> Option<PaneAction> {
        let PaneContext {
            doc,
            pages,
            current_page,
            revisions,
            state,
            thumbs_wanted,
            edit,
            printing,
            ..
        } = ctx;
        let printing = *printing;
        let (doc, current) = (*doc, *current_page);
        let available = ui.available_width();
        let zoom = crate::app::zoom_of_pane(ui.ctx());
        let width = thumb_width(available, zoom);
        let ppp = ui.ctx().pixels_per_point();
        let width_px = (width * ppp).round() as u32;
        let layout = layout(pages, width, zoom);
        keep_one_size(state, width_px);

        let mut go_to = None;
        let count = pages.len();
        let state_of_pages = edit.pages_or_identity(count);
        let mut organize = None;
        let mut request = None;
        egui::ScrollArea::vertical()
            .id_salt(("thumbnails", doc))
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                let (area, _) = ui
                    .allocate_exact_size(egui::vec2(available, layout.total), egui::Sense::hover());
                let origin = area.min.to_vec2();
                // The pane follows the view: the page that came into view is scrolled to (not when
                // it is on show already, e.g. after a click on it).
                if state.last_current != Some(current) {
                    state.last_current = Some(current);
                    if let Some(row) = layout.rows.get(current) {
                        let rect = egui::Rect::from_min_size(
                            egui::pos2(0.0, row.top),
                            egui::vec2(available, row.height()),
                        );
                        if !viewport.contains_rect(rect) {
                            ui.scroll_to_rect(rect.translate(origin), Some(egui::Align::Center));
                        }
                    }
                }
                if let Some(pages) = state.drag.clone() {
                    if let Some(op) = drag_page(ui, &layout, area, &state_of_pages, &pages) {
                        organize = Some(op);
                        state.drag = None;
                    } else if !ui.input(|i| i.pointer.any_down()) {
                        state.drag = None;
                    }
                }
                let shown = layout.visible(viewport.min.y, viewport.max.y);
                let first = shown.start.saturating_sub(1);
                let last = (shown.end + 1).min(layout.rows.len());
                for (page, row) in layout.rows.iter().enumerate().take(last).skip(first) {
                    let row = *row;
                    let height_px = (row.thumb_height * ppp).round().max(1.0) as u32;
                    let revision = revisions.get(&page).copied().unwrap_or(0);
                    let spec = thumb_spec(doc, page, width_px, height_px, revision);
                    thumbs_wanted.push(spec);
                    if !shown.contains(&page) {
                        continue; // only asked for, so it is there when scrolled to
                    }
                    let left = area.min.x + (available - width) / 2.0;
                    let picture = egui::Rect::from_min_size(
                        egui::pos2(left, area.min.y + row.top),
                        egui::vec2(width, row.thumb_height),
                    );
                    let cell = egui::Rect::from_min_size(
                        egui::pos2(area.min.x, area.min.y + row.top),
                        egui::vec2(available, row.height()),
                    );
                    let response = ui.interact(
                        cell,
                        ui.scope_id().with(("thumb", page)),
                        egui::Sense::click_and_drag(),
                    );
                    if response.drag_started() {
                        if !state.selected.contains(&page) {
                            state.selected = [page].into();
                            state.anchor = Some(page);
                        }
                        state.drag = Some(state.selected.iter().copied().collect());
                    }
                    if response.clicked() {
                        let keys = ui.input(|i| i.modifiers);
                        pick(state, page, keys);
                        // Picking more pages is not a jump.
                        if !(keys.command || keys.shift) {
                            go_to = Some(page);
                        }
                    }
                    if response.secondary_clicked() && !state.selected.contains(&page) {
                        state.selected = [page].into();
                        state.anchor = Some(page);
                    }
                    let picked = state.selected.contains(&page);
                    paint_thumb(
                        ui,
                        state,
                        page,
                        &spec,
                        picture,
                        cell,
                        (page == current, picked),
                        &response,
                    );
                    let allowed = edit.pages_allowed && !printing;
                    let all = state.selected.len() >= count;
                    response.context_menu(|ui| {
                        let pages: Vec<usize> = state.selected.iter().copied().collect();
                        match page_menu(ui, &pages, allowed, all, &state_of_pages) {
                            Some(Picked::Op(op)) => organize = organize.take().or(Some(op)),
                            Some(Picked::Ask(action)) => request = Some(action),
                            None => {}
                        }
                    });
                }
            });
        // Delete deletes the picked pages while the pointer is over the pane.
        // (A box or a comment that is selected has the key: it deletes that one.)
        let delete = ui.rect_contains_pointer(ui.max_rect())
            && !ui.ctx().egui_wants_keyboard_input()
            && !edit.has_selection()
            && ui.input(|i| i.key_pressed(egui::Key::Delete));
        // Nothing picked: the page in view, as the commands of the ribbon do.
        let pages: Vec<usize> = if state.selected.is_empty() {
            vec![current]
        } else {
            state.selected.iter().copied().collect()
        };
        if delete && pages.len() < count && edit.pages_allowed && !printing {
            organize = Some(PageOp::Delete { pages });
        }
        if let Some(op) = organize {
            ask(edit, op);
        }
        request.or(go_to.map(PaneAction::GoToPage))
    }
}

/// The place a dragged block is dropped at: the number of the page it goes before (the number of
/// pages: at the end), from the vertical position in the scrolled content.
pub fn drop_index(rows: &[Row], y: f32) -> usize {
    rows.iter()
        .position(|row| y < row.top + row.height() / 2.0)
        .unwrap_or(rows.len())
}

/// While pages are dragged: the line where they would go, the scrolling at the ends of the pane,
/// and the drop. Returns the move when the button was released over a place that changes
/// something.
fn drag_page(
    ui: &mut egui::Ui,
    layout: &ThumbLayout,
    area: egui::Rect,
    state: &PageState,
    pages: &[usize],
) -> Option<PageOp> {
    let pointer = ui.input(|i| i.pointer.interact_pos())?;
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    // At the top or the bottom of the pane the list moves.
    let view = ui.clip_rect();
    let zoom = crate::app::zoom_of_pane(ui.ctx());
    let edge = 28.0 * zoom;
    if pointer.y < view.min.y + edge {
        ui.scroll_with_delta(egui::vec2(0.0, 14.0 * zoom));
    } else if pointer.y > view.max.y - edge {
        ui.scroll_with_delta(egui::vec2(0.0, -14.0 * zoom));
    }
    ui.ctx().request_repaint();
    let to = drop_index(&layout.rows, pointer.y - area.min.y);
    // Dropped onto its own place nothing changes: no line, no move.
    state.moved(pages, to)?;
    let line_y = match layout.rows.get(to) {
        Some(row) => row.top - layout.gap / 2.0,
        None => layout
            .rows
            .last()
            .map_or(0.0, |row| row.top + row.height() - layout.gap / 2.0),
    };
    let y = area.min.y + line_y;
    let stroke = egui::Stroke::new(3.0, ui.visuals().selection.stroke.color);
    ui.painter().hline(area.x_range(), y, stroke);
    ui.input(|i| i.pointer.any_released())
        .then(|| PageOp::Move {
            pages: pages.to_vec(),
            to,
        })
}

/// A click on a thumbnail: Ctrl adds or takes away the page, Shift picks the pages from the last
/// one clicked, a plain click picks only this page.
fn pick(state: &mut PaneState, page: usize, keys: egui::Modifiers) {
    if keys.command {
        if !state.selected.remove(&page) {
            state.selected.insert(page);
        }
        state.anchor = Some(page);
    } else if keys.shift {
        let from = state.anchor.unwrap_or(page);
        state.selected = (from.min(page)..=from.max(page)).collect();
    } else {
        state.selected.clear();
        state.anchor = Some(page);
    }
}

/// What was chosen in the menu of a thumbnail: an operation on the pages, or something the
/// program does (a window, a copy of pages).
enum Picked {
    Op(PageOp),
    Ask(PaneAction),
}

/// The menu of a thumbnail: what can be done with the picked pages.
fn page_menu(
    ui: &mut egui::Ui,
    pages: &[usize],
    allowed: bool,
    all: bool,
    state: &PageState,
) -> Option<Picked> {
    let mut op = None;
    let mut ask = None;
    ui.add_enabled_ui(allowed, |ui| {
        let to_start = state.moved(pages, 0).is_some();
        if ui
            .add_enabled(to_start, egui::Button::new(t!("organize.menu.to_start")))
            .clicked()
        {
            op = Some(PageOp::Move {
                pages: pages.to_vec(),
                to: 0,
            });
        }
        let to_end = state.moved(pages, state.len()).is_some();
        if ui
            .add_enabled(to_end, egui::Button::new(t!("organize.menu.to_end")))
            .clicked()
        {
            op = Some(PageOp::Move {
                pages: pages.to_vec(),
                to: state.len(),
            });
        }
        ui.separator();
        if ui.button(t!("organize.menu.rotate_left")).clicked() {
            op = Some(PageOp::Rotate {
                pages: pages.to_vec(),
                quarters: -1,
            });
        }
        if ui.button(t!("organize.menu.rotate_right")).clicked() {
            op = Some(PageOp::Rotate {
                pages: pages.to_vec(),
                quarters: 1,
            });
        }
        ui.separator();
        if ui.button(t!("organize.menu.duplicate")).clicked() {
            ask = Some(PaneAction::DuplicatePages);
        }
        if ui.button(t!("organize.menu.replace")).clicked() {
            ask = Some(PaneAction::ReplacePages);
        }
        if ui.button(t!("organize.menu.crop")).clicked() {
            ask = Some(PaneAction::CropPages);
        }
        let delete = ui.add_enabled(!all, egui::Button::new(t!("organize.menu.delete")));
        if delete.clicked() {
            op = Some(PageOp::Delete {
                pages: pages.to_vec(),
            });
        }
    });
    let picked = ask.map(Picked::Ask).or(op.map(Picked::Op));
    if picked.is_some() {
        ui.close();
    }
    picked
}

/// Asks for an operation of the pane. The pane picks the pages; the document is refused only when
/// it is busy, then the click is simply lost (the next one works).
fn ask(edit: &mut DocEdit, op: PageOp) {
    edit.request_pages(op);
}

/// Thumbnails of another width are of no use (the pane was resized): free them, unless another
/// window shows them.
fn keep_one_size(state: &mut PaneState, width_px: u32) {
    if state.thumb_width_px != width_px {
        state.thumb_width_px = width_px;
        let others = &state.others_width;
        state
            .thumbs
            .retain(|k| k.width == width_px || others.contains(&k.width));
        state.thumb_failed.clear();
    }
}

#[allow(clippy::too_many_arguments)] // all of it is needed to draw one cell
fn paint_thumb(
    ui: &egui::Ui,
    state: &mut PaneState,
    page: usize,
    spec: &RenderSpec,
    picture: egui::Rect,
    cell: egui::Rect,
    (current, picked): (bool, bool),
    response: &egui::Response,
) {
    let zoom = crate::app::zoom_of_pane(ui.ctx());
    let painter = ui.painter();
    if picked {
        let fill = ui.visuals().selection.bg_fill.gamma_multiply(0.5);
        painter.rect_filled(cell.shrink(1.0), 3.0, fill);
    }
    painter.rect_filled(picture, 0.0, egui::Color32::WHITE);
    // A changed page shows its old thumbnail until the new one arrives.
    let cached = match state.thumbs.contains(spec) {
        true => Some(*spec),
        false => state
            .thumbs
            .keys()
            .filter(|k| k.page == page && k.width == spec.width)
            .max_by_key(|k| k.revision)
            .copied(),
    };
    if let Some(texture) = cached.and_then(|s| state.thumbs.get(&s)) {
        painter.image(
            texture.id(),
            picture,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    } else if state.thumb_failed.contains(&page) {
        painter.text(
            picture.center(),
            egui::Align2::CENTER_CENTER,
            t!("pane.thumb_failed"),
            egui::FontId::proportional(11.0 * zoom),
            egui::Color32::GRAY,
        );
    }
    let visuals = ui.visuals();
    let stroke = if current {
        egui::Stroke::new(2.0, visuals.selection.stroke.color)
    } else if response.hovered() {
        egui::Stroke::new(1.5, visuals.widgets.hovered.fg_stroke.color)
    } else {
        egui::Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color)
    };
    painter.rect_stroke(picture, 0.0, stroke, egui::StrokeKind::Outside);
    let color = if current {
        visuals.selection.stroke.color
    } else {
        visuals.text_color()
    };
    painter.text(
        egui::pos2(cell.center().x, picture.max.y + 3.0 * zoom),
        egui::Align2::CENTER_TOP,
        crate::pagelabels::label(&state.labels, page),
        egui::FontId::proportional(11.0 * zoom),
        color,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(w: f32, h: f32) -> PageSize {
        PageSize {
            width: w,
            height: h,
        }
    }

    #[test]
    fn a_drop_goes_before_the_row_whose_upper_half_it_is_in() {
        let rows = layout(&[page(100.0, 100.0); 3], 100.0, 1.0).rows;
        let middle = |i: usize| rows[i].top + rows[i].height() / 2.0;
        assert_eq!(drop_index(&rows, -5.0), 0);
        assert_eq!(drop_index(&rows, middle(0) - 1.0), 0);
        assert_eq!(drop_index(&rows, middle(0) + 1.0), 1);
        assert_eq!(drop_index(&rows, middle(2) - 1.0), 2);
        assert_eq!(drop_index(&rows, middle(2) + 1.0), 3);
        assert_eq!(drop_index(&rows, 10_000.0), 3);
        assert_eq!(drop_index(&[], 4.0), 0);
    }

    #[test]
    fn the_width_is_a_multiple_of_the_step_with_a_minimum() {
        assert_eq!(thumb_width(190.0, 1.0), 160.0);
        // At double zoom everything is twice as large: the same thumbnail in a pane twice as wide.
        assert_eq!(thumb_width(380.0, 2.0), 320.0);
        assert_eq!(thumb_width(200.0, 1.0), 176.0);
        assert_eq!(thumb_width(203.9, 1.0), 176.0);
        assert_eq!(thumb_width(10.0, 1.0), MIN_WIDTH);
    }

    #[test]
    fn label_and_gap_scale_with_the_zoom_of_the_pane() {
        let one = layout(&[page(100.0, 100.0); 2], 100.0, 1.0);
        let two = layout(&[page(100.0, 100.0); 2], 200.0, 2.0);
        assert_eq!(two.rows[0].height(), 2.0 * one.rows[0].height());
        assert_eq!(two.total, 2.0 * one.total);
        assert_eq!(two.gap, 2.0 * one.gap);
        assert_eq!(drop_index(&two.rows, two.rows[1].top + 1.0), 1);
    }

    #[test]
    fn rows_follow_the_page_shape() {
        let l = layout(
            &[page(100.0, 200.0), page(200.0, 100.0), page(0.0, 0.0)],
            100.0,
            1.0,
        );
        assert_eq!(l.rows[0].thumb_height, 200.0);
        assert_eq!(l.rows[1].thumb_height, 50.0);
        assert_eq!(
            l.rows[2].thumb_height, 100.0,
            "a broken page size is not fatal"
        );
        assert_eq!(l.rows[1].top, 200.0 + LABEL_HEIGHT + GAP);
        assert_eq!(
            l.total,
            l.rows[2].top + 100.0 + LABEL_HEIGHT + GAP,
            "the content ends with the last row"
        );
        assert!(layout(&[], 100.0, 1.0).rows.is_empty());
    }

    #[test]
    fn only_the_rows_in_view_are_visible() {
        // Ten equal rows, each 100 + 16 + 8 = 124 points high.
        let l = layout(&[page(100.0, 100.0); 10], 100.0, 1.0);
        assert_eq!(l.visible(0.0, 10.0), 0..1);
        assert_eq!(
            l.visible(0.0, 124.0),
            0..1,
            "the second row starts exactly at 124"
        );
        assert_eq!(l.visible(0.0, 125.0), 0..2);
        assert_eq!(l.visible(124.0, 300.0), 1..3);
        assert_eq!(l.visible(5000.0, 6000.0), 10..10, "below the end: nothing");
        assert_eq!(l.visible(0.0, 100000.0), 0..10);
        assert_eq!(layout(&[], 100.0, 1.0).visible(0.0, 100.0), 0..0);
    }

    #[test]
    fn a_thumbnail_is_the_whole_page_at_its_size() {
        let s = thumb_spec(3, 7, 160, 226, 0);
        assert_eq!((s.doc, s.page, s.width, s.height), (3, 7, 160, 226));
        assert_eq!(
            s.tile,
            Tile {
                x: 0,
                y: 0,
                w: 160,
                h: 226
            }
        );
    }
}
