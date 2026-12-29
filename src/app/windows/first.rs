//! The place and the size of the first window (#130). They are in the settings, not in the session:
//! the window comes back where it was also without a document and with the session switched off.

use super::*;
use crate::app::monitor::Monitor;
use crate::config::MainWindowState;
use crate::session::SessionWindow;

impl App {
    /// At the start, before the first frame: the first window goes to where it was the last time.
    /// Returns its corner in physical pixels, its size in logical ones and the scale they are
    /// reckoned with; `None`: the system chooses the place, as at the very first start.
    pub(in crate::app) fn restore_first_window(
        &mut self,
        monitor: impl Fn(egui::Rect) -> Option<Monitor>,
    ) -> Option<(egui::Pos2, egui::Vec2, f32)> {
        let last = &self.cfg.main_window;
        last.size?;
        let window = SessionWindow {
            pos: last.pos,
            size: last.size,
            maximized: last.maximized,
            ..Default::default()
        };
        let native = session::restored(&window, &monitor);
        let place = native.normal.and_then(|(pos, size)| {
            let (pos, size) = (egui::Pos2::from(pos?), egui::Vec2::from(size));
            let scale = monitor(egui::Rect::from_min_size(pos, size)).map_or(1.0, |m| m.scale);
            Some((pos, size, scale))
        });
        self.in_window(WinId::ROOT, |app| app.win.native = native);
        place
    }

    /// The end of the frame of the first window: where it is, for the next start.
    pub(super) fn first_window_end(&mut self, ctx: &egui::Context) {
        self.note_native(ctx);
        let info = ctx.input(|i| i.viewport().clone());
        self.place_made(ctx, &info);
        let native = &self.win.native;
        let Some((pos, size)) = native.normal else {
            return;
        };
        let scale = native.scale.unwrap_or(1.0);
        let now = MainWindowState {
            pos: pos.map(|p| p.map(|v| (v * scale).round())),
            size: Some(size),
            maximized: native.maximized,
        };
        if now != self.cfg.main_window {
            self.cfg.main_window = now;
            self.cfg_dirty = true;
        }
    }
}
