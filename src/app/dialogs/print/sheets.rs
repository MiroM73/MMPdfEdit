//! The preview of finished sheets in the Print window (#260): one side of a sheet, as it is read,
//! with the pages in their cells. Where everything goes comes from `print/layout.rs`, the same
//! functions the print session uses; the pictures of the pages come from the shared
//! [`Pictures`](crate::app::page_preview::Pictures).

use crate::app::page_preview::{PagePreview, PreviewSource, arrow, picture_spec, side_limit};
use crate::app::*;
use crate::print::layout::{self, Layout, Part, Rect, Sheet, Side};

/// What the sheets look like, beside the pages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Look {
    pub layout: Layout,
    pub auto_rotate: bool,
    /// The paper in points, as the sheet comes out.
    pub paper: (f32, f32),
    /// The job prints on both sides.
    pub two_sides: bool,
}

/// The sheet and the side (`true` = back) shown at `at`, as far as they are told.
fn named(look: &Look, at: usize) -> (usize, Option<bool>) {
    match look.layout {
        Layout::Booklet { part: Part::Both } => (at / 2 + 1, Some(at % 2 == 1)),
        Layout::Booklet { part } => (at + 1, Some(part == Part::Back)),
        _ if look.two_sides => (at / 2 + 1, Some(at % 2 == 1)),
        _ => (at + 1, None),
    }
}

fn text(look: &Look, at: usize, count: usize) -> String {
    let (sheet, back) = named(look, at);
    let shown = at + 1;
    match back {
        Some(false) => t!(
            "preview.sheet.front",
            sheet = sheet,
            at = shown,
            count = count
        ),
        Some(true) => t!(
            "preview.sheet.back",
            sheet = sheet,
            at = shown,
            count = count
        ),
        None => t!("preview.sheet", sheet = sheet, at = shown, count = count),
    }
}

/// Fills the rest of `ui` with side `at` of the sheets; `view.ask` comes afterwards.
pub(super) fn ui(
    ui: &mut egui::Ui,
    view: &mut PagePreview,
    at: &mut usize,
    look: &Look,
    source: &PreviewSource,
) {
    view.pictures_of(source.doc).clear_wanted();
    let count = layout::side_count(source.pages.len(), look.layout);
    if count == 0 {
        ui.centered_and_justified(|ui| ui.weak(t!("preview.empty")));
        return;
    }
    *at = (*at).min(count - 1);
    // The arrows first, so the sheet is the one they went to.
    egui::Panel::bottom(ui.scope_id().with("sheet_preview"))
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if arrow(ui, "prev_tab", "preview.prev_sheet", *at > 0) {
                    *at -= 1;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if arrow(ui, "next_tab", "preview.next_sheet", *at + 1 < count) {
                        *at += 1;
                    }
                    ui.centered_and_justified(|ui| ui.label(text(look, *at, count)));
                });
            });
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ui, |ui| sheet(ui, view, at, count, look, source));
}

fn sheet(
    ui: &mut egui::Ui,
    view: &mut PagePreview,
    at: &mut usize,
    count: usize,
    look: &Look,
    source: &PreviewSource,
) {
    let area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, egui::Sense::hover());
    let reference = source.pages.first().map(|&page| (source.size)(page));
    let reference = reference.map_or((0.0, 0.0), |s| (s.width, s.height));
    let frame = layout::frame(&Sheet::assumed(look.paper), look.layout, reference);
    let scale = (area.width() / frame.width)
        .min(area.height() / frame.height)
        .max(0.0);
    let paper =
        egui::Rect::from_center_size(area.center(), egui::vec2(frame.width, frame.height) * scale);
    let id = ui.scope_id().with("sheet_picture");
    let response = ui.interact(paper, id, egui::Sense::click());
    if response.clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let forward = pos.x >= paper.center().x;
        *at = if forward {
            (*at + 1).min(count - 1)
        } else {
            at.saturating_sub(1)
        };
        // The arrows were drawn for the side before.
        ui.ctx().request_repaint();
    }
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, text(look, *at, count)));
    let on_screen = |r: Rect| {
        egui::Rect::from_min_size(
            paper.min + egui::vec2(r.x, r.y) * scale,
            egui::vec2(r.w, r.h) * scale,
        )
    };
    ui.painter().rect_filled(paper, 0.0, egui::Color32::WHITE);
    let side: Side = layout::side_at(source.pages, look.layout, *at);
    let faint = egui::Stroke::new(1.0, egui::Color32::from_gray(210));
    let pixels = ui.ctx().pixels_per_point();
    let limit = side_limit(side.pages.iter().flatten().count());
    for (n, &cell) in frame.cells.iter().enumerate() {
        let Some(page) = side.pages.get(n).copied().flatten() else {
            ui.painter()
                .rect_stroke(on_screen(cell), 0.0, faint, egui::StrokeKind::Inside);
            continue;
        };
        let size = (source.size)(page);
        let (placed, turned) = layout::place((size.width, size.height), cell, look.auto_rotate);
        let dest = on_screen(placed);
        // The picture is upright: its space is that of the page before the turn.
        let space = if turned {
            egui::vec2(dest.height(), dest.width())
        } else {
            dest.size()
        };
        let spec = picture_spec(
            source.doc,
            page,
            size,
            space * pixels,
            (source.revision)(page),
            limit,
        );
        let pictures = view.pictures_of(source.doc);
        pictures.want(spec);
        let shown = match pictures.get(&spec) {
            Some(_) => Some(spec),
            None => pictures.stand_in(&spec),
        };
        if let Some(texture) = shown.and_then(|s| pictures.get(&s)) {
            paint(ui, texture.id(), dest, turned);
        } else if pictures.has_failed(&spec) {
            ui.painter().with_clip_rect(dest).text(
                dest.center(),
                egui::Align2::CENTER_CENTER,
                t!("preview.failed"),
                egui::TextStyle::Small.resolve(ui.style()),
                egui::Color32::DARK_GRAY,
            );
        }
        if matches!(look.layout, Layout::Grid { border: true, .. }) {
            let line = egui::Stroke::new(1.0, egui::Color32::BLACK);
            ui.painter()
                .rect_stroke(dest, 0.0, line, egui::StrokeKind::Inside);
        }
    }
    if matches!(look.layout, Layout::Booklet { .. }) {
        // Where the sheet is folded.
        let x = paper.center().x;
        let fold = [egui::pos2(x, paper.top()), egui::pos2(x, paper.bottom())];
        ui.painter()
            .extend(egui::Shape::dashed_line(&fold, faint, 6.0, 4.0));
    }
    let edge = ui.visuals().widgets.noninteractive.bg_stroke;
    ui.painter()
        .rect_stroke(paper, 0.0, edge, egui::StrokeKind::Outside);
}

/// Paints a picture into `dest`, turned by 90 degrees clockwise when `turned`.
fn paint(ui: &egui::Ui, texture: egui::TextureId, dest: egui::Rect, turned: bool) {
    let corners = [
        dest.left_top(),
        dest.right_top(),
        dest.right_bottom(),
        dest.left_bottom(),
    ];
    let (l, t) = (0.0, 0.0);
    let (r, b) = (1.0, 1.0);
    let uv = [(l, t), (r, t), (r, b), (l, b)];
    let mut mesh = egui::Mesh::with_texture(texture);
    for (n, pos) in corners.into_iter().enumerate() {
        // Clockwise: the bottom left corner of the picture comes to the top left.
        let (u, v) = uv[if turned { (n + 3) % 4 } else { n }];
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: egui::pos2(u, v),
            color: egui::Color32::WHITE,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(mesh);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheets_and_their_sides_are_named() {
        let look = |layout, two_sides| Look {
            layout,
            auto_rotate: true,
            paper: (595.0, 842.0),
            two_sides,
        };
        let booklet = |part| look(Layout::Booklet { part }, false);
        assert_eq!(named(&booklet(Part::Both), 0), (1, Some(false)));
        assert_eq!(named(&booklet(Part::Both), 3), (2, Some(true)));
        assert_eq!(named(&booklet(Part::Front), 1), (2, Some(false)));
        assert_eq!(named(&booklet(Part::Back), 1), (2, Some(true)));
        let grid = Layout::Grid {
            count: 4,
            order: Default::default(),
            border: false,
        };
        assert_eq!(named(&look(grid, false), 2), (3, None));
        assert_eq!(named(&look(grid, true), 2), (2, Some(false)));
    }
}
