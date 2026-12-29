//! The windows in the session (`session.rs`, `tabs/remember.rs`): what is written about them, and
//! how those of the last session are made again.

use super::*;
use crate::app::monitor::Monitor;
use crate::session::{Session, SessionWindow, WindowTabs};

/// The title bar in logical pixels, and how much of its width has to be seen to move the window.
const TITLE_BAR: f32 = 32.0;
const TITLE_SEEN: f32 = 100.0;
/// What the borders and the title bar add to the size, in logical pixels.
const FRAME: egui::Vec2 = egui::vec2(16.0, 40.0);

/// The title bar of a window at `pos` (physical pixels) on a monitor with `scale`.
fn title_bar(pos: [f32; 2], size: [f32; 2], scale: f32) -> egui::Rect {
    egui::Rect::from_min_size(pos.into(), egui::vec2(size[0], TITLE_BAR) * scale)
}

/// Where a window of the last session goes: to its place when its title bar can be reached there,
/// otherwise (its monitor is gone or smaller now) inside `monitor`, the nearest one. `pos` counts in
/// physical pixels, `size` in logical ones.
fn brought_back(pos: [f32; 2], size: [f32; 2], monitor: Option<Monitor>) -> ([f32; 2], [f32; 2]) {
    let Some(Monitor { area, scale }) = monitor else {
        return (pos, size);
    };
    let title = title_bar(pos, size, scale);
    let seen = title.intersect(area);
    let enough = title.width().min(TITLE_SEEN * scale);
    if seen.width() >= enough && seen.height() >= title.height() / 2.0 {
        return (pos, size);
    }
    let (mut pos, mut size) = (pos, size);
    for axis in 0..2 {
        let frame = FRAME[axis] * scale;
        let (low, high) = (area.min[axis], area.max[axis]);
        let room = (high - low - frame).max(MIN_SIZE[axis] * scale);
        let inner = (size[axis] * scale).min(room);
        size[axis] = inner / scale;
        pos[axis] = pos[axis].min(high - inner - frame).max(low);
    }
    (pos, size)
}

/// The OS window to be made for `window`.
fn restored(
    window: &SessionWindow,
    monitor: impl Fn(egui::Rect) -> Option<Monitor>,
) -> NativeState {
    let window = window.checked();
    let size = window.size.unwrap_or(DEFAULT_SIZE.into());
    let place = match window.pos {
        Some(pos) => {
            // On which monitor it is does not depend on the scale, which is not known yet.
            let (pos, size) = brought_back(pos, size, monitor(title_bar(pos, size, 1.0)));
            (Some(pos), size)
        }
        None => (None, size),
    };
    NativeState {
        // Made hidden where the system likes, then moved (`place_restored`).
        opened_at: Some((None, place.1.into())),
        normal: Some(place),
        // The position is in physical pixels.
        scale: Some(1.0),
        maximized: window.maximized,
        restoring: true,
        ..Default::default()
    }
}

impl App {
    // ---- writing ---------------------------------------------------------------------------

    /// The windows the session keeps, the first one first: those with a document it remembers
    /// (signed versions are not, #173).
    pub(in crate::app) fn remembered_windows(&self) -> Vec<WinId> {
        let kept = |id: &WinId| {
            let mut tabs = self.tabs.iter();
            tabs.any(|t| t.window == *id && t.signed.is_none())
        };
        self.window_ids().into_iter().filter(kept).collect()
    }

    pub(in crate::app) fn session_window(&self, id: WinId) -> SessionWindow {
        let Some(window) = self.window(id) else {
            return SessionWindow::default();
        };
        let active = window
            .active_index(&self.tabs)
            .or_else(|| tabs_of(&self.tabs, id).first().copied());
        let native = &window.native;
        let scale = native.scale.unwrap_or(1.0);
        let pos = native.normal.and_then(|(pos, _)| pos);
        let entry = SessionWindow {
            active: active.map_or(0, |i| tabs::remembered_active(&self.tabs, i)),
            pos: pos.map(|p| p.map(|v| (v * scale).round())),
            size: native.normal.map(|(_, size)| size),
            maximized: native.maximized,
        };
        // A number that is none would also never equal the one written last.
        entry.checked()
    }

    /// The place among `ids` of the window used last.
    pub(in crate::app) fn last_used_of(&self, ids: &[WinId]) -> usize {
        let used = |id: WinId| {
            let window = self.window(id);
            (id == self.windows.focused, window.map_or(0, |w| w.used))
        };
        let places = 0..ids.len();
        places.max_by_key(|&i| used(ids[i])).unwrap_or(0)
    }

    // ---- making them again -----------------------------------------------------------------

    /// Adds the windows of the last session, without their tabs, and makes the one used last the
    /// current one. The first of them is the root window, which is there already and stays where the
    /// system put it. Returns their names.
    pub(in crate::app) fn restored_windows(
        &mut self,
        last: &Session,
        windows: &[WindowTabs],
        monitor: impl Fn(egui::Rect) -> Option<Monitor>,
    ) -> Vec<WinId> {
        let mut ids = Vec::new();
        for (n, tabs) in windows.iter().enumerate() {
            if n == 0 {
                ids.push(WinId::ROOT);
                continue;
            }
            self.windows.last_id += 1;
            let mut state = WindowState::new(WinId(self.windows.last_id));
            if let Some(window) = last.windows.get(tabs.index) {
                state.native = restored(window, &monitor);
            }
            ids.push(state.id);
            self.windows.others.push(state);
        }
        if ids.len() > 1 {
            self.windows.restoring = true;
            if let Some(at) = windows.iter().position(|w| w.last) {
                self.set_focused(ids[at]);
            }
        }
        ids
    }

    /// The current window was just made, hidden: one of the last session goes to its place now that
    /// the scale of the monitor it was made on is known (`info`). `false`: it is not one.
    pub(super) fn place_restored(
        &mut self,
        ctx: &egui::Context,
        info: &egui::ViewportInfo,
    ) -> bool {
        if !std::mem::take(&mut self.win.native.restoring) {
            return false;
        }
        let viewport = self.win.id.viewport();
        for command in become_commands(&self.win.native, info, false, false) {
            ctx.send_viewport_cmd_to(viewport, command);
        }
        true
    }

    /// The windows of the last session are shown at the end of this frame, in any order: in the next
    /// one the window used last comes to the front.
    pub(super) fn raise_restored(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.windows.restoring) {
            self.windows.raise = Some(self.windows.focused);
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect, pos2, vec2};

    fn monitor(x: f32, scale: f32) -> Monitor {
        Monitor {
            area: Rect::from_min_size(pos2(x, 0.0), vec2(1920.0, 1040.0)),
            scale,
        }
    }

    #[test]
    fn a_window_that_can_be_reached_stays_where_it_was() {
        let size = [800.0, 600.0];
        let left = monitor(-1920.0, 1.5);
        // At a corner, beside the edge (snapped), mostly outside but with a piece of its title bar.
        for (at, on) in [
            ([0.0, 0.0], monitor(0.0, 1.0)),
            ([-8.0, 0.0], monitor(0.0, 1.0)),
            ([1800.0, 1000.0], monitor(0.0, 1.0)),
            ([-650.0, 500.0], monitor(0.0, 1.0)),
            ([-1900.0, 40.0], left),
        ] {
            assert_eq!(brought_back(at, size, Some(on)), (at, size), "{at:?}");
        }
        // Nothing is known of the monitors.
        assert_eq!(
            brought_back([5000.0, 0.0], size, None),
            ([5000.0, 0.0], size)
        );
    }

    #[test]
    fn a_window_on_no_monitor_comes_to_the_nearest_one() {
        for scale in [1.0, 1.25, 2.0] {
            let on = monitor(0.0, scale);
            for at in [
                [2500.0, 100.0],
                [-20_000.0, 300.0],
                [100.0, -900.0],
                [100.0, 5000.0],
                [99_000.0, 99_000.0],
            ] {
                for size in [[500.0, 300.0], [800.0, 450.0], [9000.0, 9000.0]] {
                    let (pos, size) = brought_back(at, size, Some(on));
                    let outer = (egui::Vec2::from(size) + FRAME) * scale;
                    let rect = Rect::from_min_size(pos.into(), outer);
                    assert!(on.area.expand(0.1).contains_rect(rect), "{at:?} {rect:?}");
                }
            }
        }
        // Not made smaller without need.
        let (pos, size) = brought_back([2500.0, 100.0], [800.0, 600.0], Some(monitor(0.0, 1.0)));
        assert_eq!((pos, size), ([1104.0, 100.0], [800.0, 600.0]));
        // Smaller than the least window: the title bar is what has to be seen.
        let small = Monitor {
            area: Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 200.0)),
            scale: 1.0,
        };
        let (pos, size) = brought_back([900.0, 900.0], [800.0, 600.0], Some(small));
        assert_eq!((pos, size), ([0.0, 0.0], MIN_SIZE.into()));
    }

    /// Two monitors with different scales: the position is right on both.
    #[test]
    fn the_position_does_not_depend_on_where_the_window_is_made() {
        let window = SessionWindow {
            pos: Some([2100.0, 300.0]),
            size: Some([800.0, 600.0]),
            maximized: true,
            ..Default::default()
        };
        let native = restored(&window, |_| Some(monitor(1920.0, 1.5)));
        for made_on in [1.0, 1.5] {
            let info = egui::ViewportInfo {
                native_pixels_per_point: Some(made_on),
                ..Default::default()
            };
            let commands = become_commands(&native, &info, false, false);
            let logical = pos2(2100.0 / made_on, 300.0 / made_on);
            assert_eq!(
                commands,
                [
                    egui::ViewportCommand::OuterPosition(logical),
                    egui::ViewportCommand::InnerSize(vec2(800.0, 600.0)),
                    egui::ViewportCommand::Maximized(true),
                ]
            );
        }
    }

    #[test]
    fn a_window_without_a_place_gets_the_usual_size() {
        let native = restored(&SessionWindow::default(), |_| panic!("no position"));
        assert_eq!(native.normal, Some((None, DEFAULT_SIZE.into())));
        let broken = SessionWindow {
            pos: Some([f32::NAN, 0.0]),
            size: Some([1e30, 5.0]),
            ..Default::default()
        };
        let native = restored(&broken, |_| panic!("no position"));
        assert_eq!(native.normal, Some((None, DEFAULT_SIZE.into())));
    }
}
