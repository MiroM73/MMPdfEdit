//! Dragging a tab (#86, #130): inside the strip it goes to another place; away from it the tab is
//! torn off and gets a window of its own when it is released, or goes into the strip of another
//! main window it is released on.
//!
//! The strip the drag began in follows the pointer ([`App::follow_drag`]): its window has the mouse
//! until the button is let go, so the positions keep coming outside of it too, in its own
//! coordinates. What the other windows have to know is in [`Carried`]. The drop only asks for the
//! move (`App::send_tab`), which is carried out when all windows are drawn.

use super::drag_native as native;
use crate::app::window_state::{TabKey, WinId, tabs_of};
use crate::app::windows::Goal;
use crate::app::*;

/// The tab belongs to a strip as long as the pointer is not farther from it than this (logical
/// pixels).
const NEAR: f32 = 40.0;
/// The window with the name of the tab is this far right of and below the pointer.
#[cfg(windows)]
const GHOST_OFFSET: egui::Vec2 = egui::vec2(14.0, 18.0);

/// A tab being dragged, for the window it is in. Its places are counted among the tabs of the
/// window.
pub(in crate::app) struct TabDrag {
    pub from: usize,
    pub key: TabKey,
    /// Left and right edge of every tab when the drag began (nothing is shifted yet).
    pub edges: Vec<(f32, f32)>,
    /// Escape was pressed, or the drag cannot go on: the drop changes nothing.
    pub cancelled: bool,
}

impl TabDrag {
    /// The gap for the tab.
    pub fn width(&self) -> f32 {
        let tab = self.edges.get(self.from);
        tab.map_or(0.0, |&(l, r)| r - l + 4.0)
    }
}

/// Where a dragged tab goes when it is released now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Spot {
    /// Another place in its strip.
    Home,
    /// A window of its own.
    Away,
    /// This place in the strip of another window.
    Into(WinId, usize),
    /// Away, but it is the only tab of a window that cannot be moved: nothing happens.
    Nowhere,
}

/// The dragged tab, for all windows. There is none when the program cannot open windows.
pub(in crate::app) struct Carried {
    key: TabKey,
    /// The window it is dragged from.
    source: WinId,
    /// The gap for it in a strip.
    width: f32,
    /// The pointer in the coordinates of `source`, and on the screen in physical pixels, when they
    /// are known.
    pointer: egui::Pos2,
    at: Option<egui::Pos2>,
    spot: Spot,
    /// The strip of `source` was drawn in this frame.
    seen: bool,
    /// Released: gone after this frame.
    dropped: bool,
    #[cfg(windows)]
    look: Look,
    #[cfg(windows)]
    ghost: Option<native::Ghost>,
}

/// What the window that follows the pointer shows.
#[cfg(windows)]
struct Look {
    name: String,
    font: egui::FontId,
    size: egui::Vec2,
}

/// Where the dragged tab `from` goes when released at `x`: its index among the tabs after the
/// move, i.e. the number of the other tabs whose middle is left of the pointer.
pub(super) fn drag_target(edges: &[(f32, f32)], from: usize, x: f32) -> usize {
    edges
        .iter()
        .enumerate()
        .filter(|&(i, &(left, right))| i != from && (left + right) / 2.0 < x)
        .count()
}

/// The pointer is on the strip or not far from it.
fn near(strip: egui::Rect, pointer: egui::Pos2) -> bool {
    strip.expand(NEAR).contains(pointer)
}

/// The inside of a main window on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Inside {
    /// In physical pixels.
    rect: egui::Rect,
    /// Physical pixels per logical one of the window.
    scale: f32,
}

impl Inside {
    /// `rect` is in the logical pixels of the window, as the backend gives it.
    fn new(rect: egui::Rect, scale: f32) -> Self {
        let rect = egui::Rect::from_min_max(rect.min * scale, rect.max * scale);
        Self { rect, scale }
    }

    fn to_screen(self, pos: egui::Pos2) -> egui::Pos2 {
        self.rect.min + pos.to_vec2() * self.scale
    }

    fn local(self, at: egui::Pos2) -> egui::Pos2 {
        ((at - self.rect.min) / self.scale).to_pos2()
    }
}

/// The window on top at a point, where the system does not tell: the one used last of those that lie
/// there (`windows`: name, when used last, its inside).
fn topmost(windows: &[(WinId, u64, Inside)], at: egui::Pos2) -> Option<WinId> {
    let there = windows.iter().filter(|(.., i)| i.rect.contains(at));
    there.max_by_key(|(_, used, _)| *used).map(|(id, ..)| *id)
}

pub(super) fn gap_id(window: WinId, place: usize) -> egui::Id {
    egui::Id::unique(("tab_gap", window, place))
}

/// Closes the gaps in the strip of a window with `tabs` tabs at once.
pub(super) fn shut_gaps(ctx: &egui::Context, window: WinId, tabs: usize) {
    for place in 0..=tabs {
        ctx.animate_value_with_time(gap_id(window, place), 0.0, 0.0);
    }
}

impl App {
    /// The tab `place` of the current window begins to be dragged; `own` are its tabs.
    pub(super) fn start_drag(&mut self, ui: &egui::Ui, own: &[usize], place: usize, name: &str) {
        let rects = self.win.tab_rects.iter();
        let edges: Vec<(f32, f32)> = rects.map(|r| (r.left(), r.right())).collect();
        if edges.len() != own.len() {
            return;
        }
        let drag = TabDrag {
            from: place,
            key: self.tabs[own[place]].key,
            edges,
            cancelled: false,
        };
        self.windows.carried = self.windows.native.then(|| Carried {
            key: drag.key,
            source: self.win.id,
            width: drag.width(),
            pointer: egui::Pos2::ZERO,
            at: None,
            spot: Spot::Home,
            seen: true,
            dropped: false,
            #[cfg(windows)]
            look: Look::new(ui, name),
            #[cfg(windows)]
            ghost: None,
        });
        #[cfg(not(windows))]
        let _ = (ui, name);
        self.win.tab_drag = Some(drag);
    }

    /// In the strip the drag began in, before its tabs are drawn: where the tab would go now.
    /// `None`: nothing is dragged from here, or not any more.
    pub(super) fn follow_drag(&mut self, ui: &egui::Ui, own: &[usize]) -> Option<Spot> {
        let drag = self.win.tab_drag.as_ref().filter(|d| !d.cancelled)?;
        // The places are those of the beginning: a tab that came or went ends the drag.
        let same = drag.edges.len() == own.len()
            && own.get(drag.from).map(|&i| self.tabs[i].key) == Some(drag.key);
        let (focused, lost, pointer) = ui.input(|i| {
            let held = i.pointer.primary_down() && !i.any_touches();
            let lost = held && native::mouse_lost(self.win.window_handle);
            (i.focused, lost, i.pointer.interact_pos())
        });
        if !same || !focused || lost {
            self.win.tab_drag = self.win.tab_drag.take().map(|d| TabDrag {
                cancelled: true,
                ..d
            });
            return None;
        }
        let source = self.win.id;
        let Some(carried) = &self.windows.carried else {
            return Some(Spot::Home);
        };
        if carried.source != source {
            return Some(Spot::Home);
        }
        // Between leaving the window and the next move the pointer is nowhere.
        let pointer = pointer.unwrap_or(carried.pointer);
        let ctx = ui.ctx();
        let at = self.inside(ctx, source).map(|i| i.to_screen(pointer));
        let spot = self.spot_at(ctx, pointer, at, own.len());
        if spot == Spot::Nowhere {
            ctx.set_cursor_icon(egui::CursorIcon::NoDrop);
        }
        let carried = self.windows.carried.as_mut()?;
        carried.pointer = pointer;
        carried.at = at;
        carried.seen = true;
        if carried.spot != spot {
            carried.spot = spot;
            // The strips drawn before this one show it in the next frame.
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(spot)
    }

    /// `pointer` is in the coordinates of the current window, `at` on the screen.
    fn spot_at(
        &self,
        ctx: &egui::Context,
        pointer: egui::Pos2,
        at: Option<egui::Pos2>,
        tabs: usize,
    ) -> Spot {
        let other = at.and_then(|at| Some((self.main_window_at(ctx, at)?, at)));
        match other.filter(|(id, _)| *id != self.win.id) {
            Some((id, at)) => {
                if let Some(place) = self.place_in_strip(ctx, id, at) {
                    return Spot::Into(id, place);
                }
            }
            None => {
                if self.win.strip_rect.is_none_or(|r| near(r, pointer)) {
                    return Spot::Home;
                }
            }
        }
        let stuck = tabs < 2 && !ctx.input(|i| placing::can_move(i.viewport()));
        if stuck { Spot::Nowhere } else { Spot::Away }
    }

    /// The inside of a main window on the screen; `None`: minimized, or the system does not tell.
    fn inside(&self, ctx: &egui::Context, id: WinId) -> Option<Inside> {
        ctx.input(|i| {
            let info = i.raw.viewports.get(&id.viewport())?;
            let rect = info.inner_rect.filter(|_| info.minimized != Some(true))?;
            Some(Inside::new(
                rect,
                info.native_pixels_per_point.unwrap_or(1.0),
            ))
        })
    }

    /// The main window that is seen at a point of the screen; `None`: another window or nothing.
    fn main_window_at(&self, ctx: &egui::Context, at: egui::Pos2) -> Option<WinId> {
        let mut windows = self.all_windows();
        if self.all_windows().any(|w| w.window_handle != 0)
            && let Some(top) = native::window_under(at)
        {
            let there = windows.find(|w| w.window_handle != 0 && w.window_handle == top);
            return there.map(|w| w.id);
        }
        let all: Vec<_> = windows
            .filter_map(|w| Some((w.id, w.used, self.inside(ctx, w.id)?)))
            .collect();
        topmost(&all, at)
    }

    /// The place a tab released at `at` gets in the strip of the window `id`; `None`: it is not near
    /// the strip.
    fn place_in_strip(&self, ctx: &egui::Context, id: WinId, at: egui::Pos2) -> Option<usize> {
        let window = self.window(id).filter(|w| w.full_screen.is_none())?;
        let pointer = self.inside(ctx, id)?.local(at);
        window.strip_rect.filter(|r| near(*r, pointer))?;
        let rects = window.tab_rects.iter();
        let edges: Vec<(f32, f32)> = rects.map(|r| (r.left(), r.right())).collect();
        Some(drag_target(&edges, usize::MAX, pointer.x))
    }

    /// The gap in the strip of the current window for a tab dragged from another one: its place and
    /// width.
    pub(super) fn gap_for_carried(&self) -> Option<(usize, f32)> {
        let carried = self.windows.carried.as_ref()?;
        match carried.spot {
            Spot::Into(id, place) if id == self.win.id => Some((place, carried.width)),
            _ => None,
        }
    }

    /// The tab was released away from its strip.
    pub(super) fn drop_carried(&mut self, tab: TabKey, spot: Spot) {
        let Some(carried) = self.windows.carried.as_mut() else {
            return;
        };
        carried.dropped = true;
        let goal = match spot {
            Spot::Home | Spot::Nowhere => return,
            Spot::Away => Goal::Under(carried.at),
            Spot::Into(id, place) => Goal::Window(id, Some(place)),
        };
        self.send_tab(tab, goal);
    }

    /// After all windows were drawn: ends a drag that is over, and lets the small window follow the
    /// pointer.
    pub(in crate::app) fn carry_tab(&mut self, ctx: &egui::Context) {
        let Some(mut carried) = self.windows.carried.take() else {
            return;
        };
        let (key, seen) = (carried.key, std::mem::take(&mut carried.seen));
        let going_on = self.in_window(carried.source, |app| {
            let drag = &mut app.win.tab_drag;
            if !seen {
                // Its strip is not shown any more (full screen): nobody would end the drag.
                *drag = None;
            }
            drag.as_ref().is_some_and(|d| d.key == key && !d.cancelled)
        });
        if carried.dropped || going_on != Some(true) {
            // The gap in another window must not stay, nor close while the tab takes its place.
            for id in self.all_windows().map(|w| w.id).collect::<Vec<_>>() {
                if id != carried.source {
                    let tabs = tabs_of(&self.tabs, id).len();
                    self.in_window(id, |app| {
                        if std::mem::take(&mut app.win.gap_open) {
                            shut_gaps(ctx, id, tabs);
                            ctx.request_repaint();
                        }
                    });
                }
            }
            return;
        }
        #[cfg(windows)]
        carried.follow(ctx, self.inside(ctx, carried.source));
        self.windows.carried = Some(carried);
    }
}

#[cfg(windows)]
impl Look {
    fn new(ui: &egui::Ui, name: &str) -> Self {
        let font = egui::TextStyle::Button.resolve(ui.style());
        let color = ui.visuals().text_color();
        let text = ui
            .painter()
            .layout_no_wrap(name.to_owned(), font.clone(), color);
        Self {
            name: name.to_owned(),
            font,
            size: text.size() + egui::vec2(20.0, 10.0),
        }
    }
}

#[cfg(windows)]
impl Carried {
    /// The window with the name of the tab: made when the tab leaves its strip for the first time,
    /// hidden when it comes back.
    fn follow(&mut self, ctx: &egui::Context, source: Option<Inside>) {
        let away = self.spot != Spot::Home;
        if !away && self.ghost.is_none() {
            return;
        }
        let scale = source.map_or(1.0, |i| i.scale);
        let at = self.at.filter(|_| away).map(|at| at + GHOST_OFFSET * scale);
        let look = &self.look;
        let ghost = self.ghost.get_or_insert_default();
        ghost.show(ctx, &look.name, &look.font, look.size, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect, pos2, vec2};

    #[test]
    fn a_dragged_tab_goes_before_the_first_tab_whose_middle_is_right_of_the_pointer() {
        let edges = [(0.0, 100.0), (104.0, 204.0), (208.0, 308.0), (312.0, 412.0)];
        // Tab 1 is held: the others are 0, 2, 3 and the result counts those left of the pointer.
        assert_eq!(drag_target(&edges, 1, 10.0), 0);
        assert_eq!(drag_target(&edges, 1, 40.0), 0);
        assert_eq!(drag_target(&edges, 1, 120.0), 1);
        assert_eq!(drag_target(&edges, 1, 300.0), 2);
        assert_eq!(drag_target(&edges, 1, 900.0), 3);
        // Over its own place: it stays.
        assert_eq!(drag_target(&edges, 0, 40.0), 0);
        assert_eq!(drag_target(&edges, 3, 400.0), 3);
    }

    #[test]
    fn a_tab_is_torn_off_away_from_the_strip() {
        let strip = Rect::from_min_size(pos2(0.0, 120.0), vec2(1000.0, 30.0));
        for (x, y) in [(5.0, 130.0), (500.0, 81.0), (500.0, 189.0), (-39.0, 130.0)] {
            assert!(near(strip, pos2(x, y)), "{x} {y}");
        }
        for (x, y) in [(500.0, 79.0), (500.0, 191.0), (1041.0, 130.0)] {
            assert!(!near(strip, pos2(x, y)), "{x} {y}");
        }
    }

    #[test]
    fn a_point_goes_from_one_window_to_another_over_the_pixels_of_the_screen() {
        // 150 % on the first monitor, 100 % on the second one right of it.
        let source = Inside::new(
            Rect::from_min_size(pos2(100.0, 50.0), vec2(800.0, 600.0)),
            1.5,
        );
        let other = Inside::new(
            Rect::from_min_size(pos2(1920.0, 0.0), vec2(1000.0, 700.0)),
            1.0,
        );
        assert_eq!(source.rect.min, pos2(150.0, 75.0));
        let at = source.to_screen(pos2(1300.0, 40.0));
        assert_eq!(at, pos2(2100.0, 135.0));
        assert_eq!(other.local(at), pos2(180.0, 135.0));
        assert_eq!(source.local(at), pos2(1300.0, 40.0));
        // Left of and above the window, on a monitor with negative coordinates.
        assert_eq!(source.to_screen(pos2(-200.0, -100.0)), pos2(-150.0, -75.0));
    }

    #[test]
    fn of_windows_that_overlap_the_one_used_last_is_on_top() {
        let inside =
            |x: f32| Inside::new(Rect::from_min_size(pos2(x, 0.0), vec2(100.0, 100.0)), 1.0);
        let windows = [
            (WinId::ROOT, 3, inside(0.0)),
            (WinId(1), 7, inside(50.0)),
            (WinId(2), 9, inside(500.0)),
        ];
        assert_eq!(topmost(&windows, pos2(20.0, 50.0)), Some(WinId::ROOT));
        assert_eq!(topmost(&windows, pos2(70.0, 50.0)), Some(WinId(1)));
        assert_eq!(topmost(&windows, pos2(300.0, 50.0)), None);
    }
}
