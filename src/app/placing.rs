//! Where a main window goes on the screen (#130): a new one next to the window its tab came from or
//! under the pointer a tab was dropped at, and a window that is dragged by its only tab. Points of
//! the screen are in physical pixels, the only ones all monitors have in common; positions and sizes
//! of windows are in the logical pixels of their monitor.

use crate::app::window_state::WinId;
use crate::app::windows::{DEFAULT_SIZE, STEP, placed};
use crate::app::*;

/// Where the pointer holds the title bar: this far from the left edge (in a narrow window in the
/// middle) and below the top.
const GRIP: egui::Vec2 = egui::vec2(120.0, 16.0);
/// Two windows closer than this lie on top of each other.
const SAME: f32 = 8.0;

/// The place of a new window.
pub(in crate::app) struct Place {
    /// In physical pixels; `None`: the system chooses.
    pub pos: Option<egui::Pos2>,
    /// In logical ones.
    pub size: egui::Vec2,
}

/// The corner of a window whose title bar is under the pointer; everything in logical pixels.
fn under_pointer(pointer: egui::Pos2, width: f32) -> egui::Pos2 {
    pointer - egui::vec2(GRIP.x.min(width / 2.0), GRIP.y)
}

/// [`placed`], a further step right and below as long as one of the windows at `taken` has the
/// place already. When there is no room for that, the steps start in the corner of the monitor.
fn placed_beside(
    from: egui::Rect,
    size: egui::Vec2,
    frame: egui::Vec2,
    monitor: Option<egui::Rect>,
    taken: &[egui::Pos2],
) -> (egui::Pos2, egui::Vec2) {
    let free = |at: egui::Pos2| !taken.iter().any(|t| (*t - at).abs().max_elem() < SAME);
    let corner = monitor.map(|m| egui::Rect::from_min_size(m.min - STEP, size));
    for start in std::iter::once(from).chain(corner) {
        for n in 0..=taken.len() {
            let from = start.translate(STEP * n as f32);
            let place = placed(from, size, frame, monitor);
            if free(place.0) {
                return place;
            }
        }
    }
    placed(from, size, frame, monitor)
}

/// Physical pixels per logical one.
fn scale_of(info: &egui::ViewportInfo) -> f32 {
    let scale = info.native_pixels_per_point.filter(|s| *s > 0.0);
    scale.unwrap_or(1.0)
}

impl App {
    /// The place of a new window: next to the window `from`, or with its title bar at the point `at`
    /// of the screen. Never exactly on another main window, and inside the monitor.
    pub(in crate::app) fn place_for_new(
        &self,
        ctx: &egui::Context,
        from: WinId,
        at: Option<egui::Pos2>,
    ) -> Place {
        let unknown = Place {
            pos: None,
            size: DEFAULT_SIZE,
        };
        let Some(info) = ctx.input(|i| i.raw.viewports.get(&from.viewport()).cloned()) else {
            return unknown;
        };
        let (Some(outer), Some(inner)) = (info.outer_rect, info.inner_rect) else {
            return unknown;
        };
        let whole = info.maximized == Some(true) || info.fullscreen == Some(true);
        let size = if whole { DEFAULT_SIZE } else { inner.size() };
        let frame = if whole {
            egui::vec2(16.0, 40.0)
        } else {
            (outer.size() - inner.size()).max(egui::Vec2::ZERO)
        };
        let handle = self.window(from).map_or(0, |w| w.window_handle);
        let (start, monitor, scale) = match at {
            None => (outer, monitor::area(&info, handle), scale_of(&info)),
            Some(at) => {
                let (area, scale) = monitor::under(at, &info, handle);
                let corner = under_pointer(at / scale, size.x + frame.x);
                // `placed` goes a step from the window it is given.
                let start = egui::Rect::from_min_size(corner - STEP, size);
                (start, area, scale)
            }
        };
        let taken: Vec<egui::Pos2> = self.corners(ctx).iter().map(|p| *p / scale).collect();
        let (pos, size) = placed_beside(start, size, frame, monitor, &taken);
        Place {
            pos: Some(pos * scale),
            size,
        }
    }

    /// Where the main windows are on the screen, the ones just being made included.
    fn corners(&self, ctx: &egui::Context) -> Vec<egui::Pos2> {
        let corner = |w: &window_state::WindowState| {
            if w.id != WinId::ROOT {
                return w.native.corner();
            }
            ctx.input(|i| {
                let info = i.raw.viewports.get(&w.id.viewport())?;
                Some(info.outer_rect?.min * scale_of(info))
            })
        };
        self.all_windows().filter_map(corner).collect()
    }

    /// Moves the window `id` so that its title bar is at the point `at` of the screen; not a
    /// maximized one, nor one on the whole screen.
    pub(in crate::app) fn move_window_under(&self, ctx: &egui::Context, id: WinId, at: egui::Pos2) {
        let info = ctx.input(|i| i.raw.viewports.get(&id.viewport()).cloned());
        let (Some(info), Some(window)) = (info, self.window(id)) else {
            return;
        };
        let Some(outer) = info.outer_rect.filter(|_| can_move(&info)) else {
            return;
        };
        let (area, scale) = monitor::under(at, &info, window.window_handle);
        let mut corner = under_pointer(at / scale, outer.width());
        if let Some(area) = area {
            corner.y = corner.y.max(area.top());
        }
        // The command counts in the pixels of the monitor the window is on now.
        let pos = corner * scale / scale_of(&info);
        ctx.send_viewport_cmd_to(id.viewport(), egui::ViewportCommand::OuterPosition(pos));
    }
}

/// The window has a place of its own on the screen: it is neither maximized nor on the whole of it.
pub(in crate::app) fn can_move(info: &egui::ViewportInfo) -> bool {
    info.maximized != Some(true) && info.fullscreen != Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect, pos2, vec2};

    const FRAME: egui::Vec2 = vec2(16.0, 40.0);
    const SIZE: egui::Vec2 = vec2(800.0, 500.0);

    fn monitor() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(1920.0, 1040.0))
    }

    #[test]
    fn windows_made_one_after_the_other_do_not_cover_each_other() {
        for start in [pos2(100.0, 100.0), pos2(1100.0, 480.0), pos2(0.0, 0.0)] {
            let from = Rect::from_min_size(start, SIZE + FRAME);
            let mut taken = vec![start];
            for _ in 0..12 {
                let (pos, size) = placed_beside(from, SIZE, FRAME, Some(monitor()), &taken);
                assert!(!taken.contains(&pos), "{pos:?} in {taken:?}");
                let new = Rect::from_min_size(pos, size + FRAME);
                assert!(monitor().contains_rect(new), "{new:?}");
                taken.push(pos);
            }
        }
        let from = Rect::from_min_size(pos2(100.0, 100.0), SIZE + FRAME);
        let second = placed_beside(from, SIZE, FRAME, None, &[from.min, from.min + STEP]);
        assert_eq!(second, (from.min + STEP * 2.0, SIZE));
    }

    #[test]
    fn a_monitor_without_room_ends_the_search() {
        let small = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 200.0));
        let from = Rect::from_min_size(small.min, SIZE);
        let (pos, _) = placed_beside(from, SIZE, FRAME, Some(small), &[small.min]);
        assert_eq!(pos, small.min);
    }

    #[test]
    fn the_title_bar_is_under_the_pointer() {
        let pointer = pos2(700.0, 300.0);
        assert_eq!(under_pointer(pointer, 800.0), pos2(580.0, 284.0));
        // A narrow window is held in the middle.
        assert_eq!(under_pointer(pointer, 200.0), pos2(600.0, 284.0));
    }
}
