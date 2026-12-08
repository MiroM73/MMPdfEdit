//! The About window (a tool window, see `native_window.rs`).

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;

impl App {
    pub(in crate::app) fn about_window(&mut self, ctx: &egui::Context) {
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("about.title"),
            default_size: [420.0, 160.0],
            min_size: [300.0, 120.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.about, ToolWindow::new("about"));
        let mut state = std::mem::take(&mut self.cfg.about_window);
        let before = state.clone();
        let lang = self.lang_code.clone();
        window.show(ctx, native, &spec, &mut state, |ui| {
            ui.heading(base_title());
            ui.label(t!("about.text"));
            ui.label(t!("about.language", code = &lang));
        });
        self.about = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.about_window = state;
    }
}
