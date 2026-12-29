//! Rotate View (#113): the pages of a document turned on the screen by quarter turns, the file not
//! changed (Organize → Rotate Pages changes it). The turn belongs to the tab and is kept in the
//! session; the maths is in `pageview.rs`, the viewer maps every page <-> screen position through
//! it (`search::PageOnScreen`).
//!
//! egui cannot draw a text field turned, so text is typed only in the upright view: a form text
//! field or a text box being typed in a turned view is dropped with a word in the status bar.

use crate::app::links::GotoPlace;
use crate::app::*;
use crate::pageview::PageTransform;
use crate::pdf::PageSize;
use crate::pdf::links::ViewPlace;

impl App {
    /// The turn of the active document (upright without one).
    pub(in crate::app) fn view_turn(&self) -> Turn {
        self.active_tab().map_or(Turn::R0, |t| t.turn)
    }

    /// View → Rotate View: turns the active document's view to `turn`.
    pub(in crate::app) fn set_view_turn(&mut self, turn: Turn) {
        if self.view_turn() == turn {
            return;
        }
        // What is being typed is kept: it is finished while the editor can still be shown.
        self.finish_typing();
        let Some(tab) = self.win.tab_mut(&mut self.tabs) else {
            return;
        };
        tab.turn = turn;
        if let Some(doc) = tab.doc.as_mut() {
            // Stay on the page that is shown (the layout changes completely).
            doc.stay_on_shown_pages();
        }
    }

    /// A text being typed in a turned view is dropped, once, with the reason in the status bar: a
    /// form field (also one reached with Tab) is cancelled, a text box finished (a new, empty one
    /// is dropped by that). Called every frame after the pages are shown.
    pub(in crate::app) fn upright_typing_only(&mut self) {
        // Typed in another window, it is that one's view that counts (#130).
        if self.view_turn() == Turn::R0 || !self.types_here() {
            return;
        }
        let Some(doc) = self.doc_mut() else { return };
        let field = doc.edit.field_draft().is_some();
        let typing = doc.edit.is_typing();
        if !field && !typing {
            return;
        }
        doc.edit.cancel_field();
        doc.edit.finish_typing();
        self.info(t!("view.rotate.upright_to_type"));
    }
}

/// Where the view is on a page, for Back and for a bookmark or a link made here (#93, #94): `prect`
/// is the turned box of the page and `view` the part of the content in view (both in the
/// coordinates of the scrolled content). Upright, `y` is the page point at the top of the view;
/// turned, it is the highest point of the page in view, and `exact` the one at its top left.
pub(in crate::app) fn view_place(
    page: usize,
    size: PageSize,
    turn: Turn,
    prect: egui::Rect,
    view: egui::Rect,
) -> ViewPlace {
    let scale = prect.width() / turn.turned(size).width.max(1.0);
    let at = PageTransform::new(size, turn, scale.max(f32::MIN_POSITIVE), prect.min);
    let y = [
        view.left_top(),
        view.right_top(),
        view.right_bottom(),
        view.left_bottom(),
    ]
    .map(|c| at.to_page(c).1)
    .into_iter()
    .fold(f32::INFINITY, f32::min);
    ViewPlace {
        page,
        y,
        exact: (turn != Turn::R0).then(|| at.to_page(view.min)),
        turn,
        centre_page: page,
        centre: at.to_page(view.center().clamp(prect.min, prect.max)),
    }
}

/// The page the middle of the view is on, or the nearest one to it (#163): `pages` are the pages in
/// view with their boxes.
pub(in crate::app) fn centre_page(
    pages: impl Iterator<Item = (usize, egui::Rect)>,
    middle: egui::Pos2,
) -> Option<(usize, egui::Rect)> {
    pages.min_by(|a, b| {
        a.1.distance_sq_to_pos(middle)
            .total_cmp(&b.1.distance_sq_to_pos(middle))
    })
}

/// Where the view of a [`GotoPlace`] Back / Forward goes: `place` was recorded at `place.turn`, the
/// view is now turned by `turn`. At the same turn the exact top left is restored (as before); at
/// another one the recorded centre is put in the middle of the view through the current transform,
/// so the same content is shown.
pub(in crate::app) fn goto_for(place: ViewPlace, turn: Turn) -> GotoPlace {
    if place.turn == turn {
        let (x, y) = match place.exact {
            Some((x, y)) => (Some(x), y),
            None => (None, place.y),
        };
        return GotoPlace {
            page: place.page,
            x,
            y: Some(y),
            // A place left in the upright view is its top: shown like a link in a turned one.
            upright: place.exact.is_none(),
            centred: false,
            restored: true,
        };
    }
    GotoPlace {
        page: place.centre_page,
        x: Some(place.centre.0),
        y: Some(place.centre.1),
        upright: false,
        centred: true,
        restored: true,
    }
}

/// Paints a picture of the upright page (a preview, a thumbnail) into the turned box `dest`.
pub(in crate::app) fn paint_turned(
    painter: &egui::Painter,
    texture: egui::TextureId,
    dest: egui::Rect,
    turn: Turn,
) {
    let mut mesh = egui::Mesh::with_texture(texture);
    let corners = [
        (dest.left_top(), egui::pos2(0.0, 0.0)),
        (dest.right_top(), egui::pos2(1.0, 0.0)),
        (dest.right_bottom(), egui::pos2(1.0, 1.0)),
        (dest.left_bottom(), egui::pos2(0.0, 1.0)),
    ];
    for (pos, fraction) in corners {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: turn.uv_at(fraction),
            color: egui::Color32::WHITE,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::document::DocTab;
    use crate::view::{ViewMode, ZoomMode};

    #[test]
    fn a_new_tab_is_upright() {
        let tab = DocTab::new("a.pdf".into(), ZoomMode::FitWidth, ViewMode::Continuous, 0);
        assert_eq!(tab.turn, Turn::R0);
    }

    #[test]
    fn the_place_in_view_is_found_at_every_turn() {
        let size = PageSize {
            width: 600.0,
            height: 800.0,
        };
        let view = |x, y| egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(300.0, 200.0));
        // Upright: the top of the view, nothing else (as before #113); 2 screen points per point.
        let prect = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(1200.0, 1600.0));
        let p = view_place(3, size, Turn::R0, prect, view(50.0, 410.0));
        assert_eq!((p.page, p.y, p.exact), (3, 200.0, None));
        // Above the page (in the gap): negative, so Back returns to exactly there.
        assert_eq!(view_place(3, size, Turn::R0, prect, view(0.0, 0.0)).y, -5.0);
        // Turned by 90°: the box is 1600 x 1200; the top left of the view is a point near the
        // left side of the page, the highest point of the page in view is at its right edge.
        let prect = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(1600.0, 1200.0));
        for turn in [Turn::R90, Turn::R180, Turn::R270] {
            let prect = if turn.swaps() {
                prect
            } else {
                egui::Rect::from_min_size(prect.min, egui::vec2(1200.0, 1600.0))
            };
            let v = view(410.0, 210.0);
            let p = view_place(0, size, turn, prect, v);
            let at = PageTransform::new(size, turn, 2.0, prect.min);
            let (x, y) = p.exact.unwrap();
            assert!(
                (at.to_screen(x, y) - v.min).length() < 0.01,
                "{turn:?}: exact"
            );
            let highest = [
                v.left_top(),
                v.right_top(),
                v.right_bottom(),
                v.left_bottom(),
            ]
            .map(|c| at.to_page(c).1);
            assert!(
                highest.iter().all(|&h| h >= p.y - 0.01),
                "{turn:?}: highest"
            );
        }
    }

    /// Only a strip of page 2 is at the top of the view, page 3 fills the rest: Back at another turn
    /// goes to page 3 (found in the UI check of #163: it went to page 2).
    #[test]
    fn the_centre_is_on_the_page_in_the_middle() {
        let size = PageSize {
            width: 600.0,
            height: 800.0,
        };
        let page =
            |top: f32| egui::Rect::from_min_size(egui::pos2(0.0, top), egui::vec2(600.0, 800.0));
        let pages = [(2, page(0.0)), (3, page(810.0))];
        let view = egui::Rect::from_min_size(egui::pos2(0.0, 790.0), egui::vec2(600.0, 500.0));
        let (middle, prect) = centre_page(pages.into_iter(), view.center()).unwrap();
        assert_eq!(middle, 3);
        let centre = view_place(middle, size, Turn::R0, prect, view);
        let place = ViewPlace {
            centre_page: centre.centre_page,
            centre: centre.centre,
            ..view_place(2, size, Turn::R0, page(0.0), view)
        };
        assert_eq!(goto_for(place, Turn::R0).page, 2, "the exact top");
        let go = goto_for(place, Turn::R90);
        assert_eq!((go.page, go.x, go.y), (3, Some(300.0), Some(230.0)));
        // Beside the pages the point is still on the page.
        let beside = view.translate(egui::vec2(-900.0, 0.0));
        assert_eq!(view_place(3, size, Turn::R0, prect, beside).centre.0, 0.0);
    }

    /// Back after turning shows the same content: the centre recorded at one turn is in the middle
    /// of the view when it is replayed at another (#163); at the same turn the exact top left.
    #[test]
    fn back_after_turning_returns_to_the_same_content() {
        let size = PageSize {
            width: 600.0,
            height: 800.0,
        };
        let avail = egui::vec2(300.0, 200.0);
        // The box of the page turned by `turn` at 2 screen points per point, at (10, 10).
        let prect = |turn: Turn| {
            let b = turn.turned(size);
            egui::Rect::from_min_size(
                egui::pos2(10.0, 10.0),
                egui::vec2(b.width * 2.0, b.height * 2.0),
            )
        };
        let view = |scroll: egui::Vec2| egui::Rect::from_min_size(scroll.to_pos2(), avail);
        for from in Turn::ALL {
            let recorded = view_place(2, size, from, prect(from), view(egui::vec2(310.0, 410.0)));
            for to in Turn::ALL {
                let go = goto_for(recorded, to);
                let at = PageTransform::new(size, to, 2.0, prect(to).min);
                if from == to {
                    // As before: the exact top left (turned) or the top (upright).
                    assert!(!go.centred, "{from:?}");
                    assert_eq!(go.y, Some(recorded.exact.map_or(recorded.y, |e| e.1)));
                    assert_eq!(go.upright, recorded.exact.is_none());
                    continue;
                }
                assert!(go.centred && !go.upright, "{from:?} -> {to:?}");
                let (x, y) = at.scroll_to(go.x, go.y, go.upright, avail);
                let scroll = egui::vec2(x.unwrap() - avail.x / 2.0, y.unwrap() - avail.y / 2.0);
                let back = view_place(2, size, to, prect(to), view(scroll));
                assert!(
                    (back.centre.0 - recorded.centre.0).abs() < 0.01
                        && (back.centre.1 - recorded.centre.1).abs() < 0.01,
                    "{from:?} -> {to:?}: {:?} vs {:?}",
                    back.centre,
                    recorded.centre
                );
            }
        }
    }
}
