//! The zoom of the parts of the interface in the application (#176): which part a Ctrl + wheel or
//! Ctrl + Plus / Minus / 0 belongs to, the start values from the settings and the zoom of a
//! document the program does not know yet. The mechanism is `uizoom.rs`.

use crate::app::uizoom::{self, Part, Under};
use crate::app::*;
use crate::view::ZoomMode;

impl App {
    /// The start of the frame, before anything reads the wheel or the keys: decides once which
    /// part is under the pointer, applies the event to the interface, the pane or the windows and
    /// consumes it; the document is zoomed here when the keys belong to it (the wheel is taken by
    /// `show_view`, which asks `uizoom::document_is_target`).
    pub(in crate::app) fn route_zoom(&mut self, ctx: &egui::Context) {
        uizoom::begin_frame(ctx);
        uizoom::set_keys_captured(ctx, self.shortcuts_dlg.capturing());
        let under = under_pointer(ctx);
        let input = uizoom::take_input(ctx, under, false, false);
        let (plus, minus, reset) = input.keys;
        if self.presenting() {
            return;
        }
        if plus {
            self.step_zoom(true);
        }
        if minus {
            self.step_zoom(false);
        }
        if reset {
            self.set_zoom_mode(ZoomMode::Percent(100.0));
        }
    }

    /// The zooms of the settings, at the start.
    pub(in crate::app) fn apply_zoom_settings(&self, ctx: &egui::Context) {
        for part in [Part::Interface, Part::Pane, Part::Windows] {
            self.apply_zoom_setting(ctx, part);
        }
    }

    /// The zoom of the settings for one part: Preferences changed it. The other parts keep the
    /// zoom the wheel gave them.
    pub(in crate::app) fn apply_zoom_setting(&self, ctx: &egui::Context, part: Part) {
        let value = match part {
            Part::Document => return,
            Part::Interface => self.cfg.zoom_interface,
            Part::Pane => self.cfg.zoom_pane,
            Part::Windows => self.cfg.zoom_windows,
        };
        uizoom::set_zoom(ctx, part, value.unwrap_or(1.0));
    }

    /// The zoom a new document starts with when the settings say so (`None` = the last zoom used).
    pub(in crate::app) fn new_document_zoom(&self) -> Option<ZoomMode> {
        new_document_zoom(&self.cfg.zoom_new_mode, self.cfg.zoom_new_percent)
    }
}

/// The zoom of the setting for new documents; `None` = Default (the last zoom used).
fn new_document_zoom(mode: &str, percent: f32) -> Option<ZoomMode> {
    match mode {
        "fit_page" => Some(ZoomMode::FitPage),
        "fit_width" => Some(ZoomMode::FitWidth),
        "percent" => Some(ZoomMode::from_config("percent", percent)),
        _ => None,
    }
}

/// What lies at the pointer by the layers: a window of the program, the content of the minimised
/// ribbon, a menu or another area, or only the panels.
pub(in crate::app) fn under_pointer(ctx: &egui::Context) -> Under {
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return Under::Free;
    };
    match ctx.layer_id_at(pos) {
        None => Under::Free,
        Some(l) if l.order == egui::Order::Background => Under::Free,
        Some(l) if native_window::is_window_layer(ctx, l) => Under::Window,
        Some(l) if l == egui::LayerId::new(egui::Order::Middle, ribbon::popup_id()) => {
            Under::Interface
        }
        Some(_) => Under::Nobody,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zoom_of_new_documents() {
        assert_eq!(new_document_zoom("", 150.0), None);
        assert_eq!(new_document_zoom("junk", 150.0), None);
        assert_eq!(
            new_document_zoom("fit_page", 150.0),
            Some(ZoomMode::FitPage)
        );
        assert_eq!(
            new_document_zoom("fit_width", 150.0),
            Some(ZoomMode::FitWidth)
        );
        assert_eq!(
            new_document_zoom("percent", 150.0),
            Some(ZoomMode::Percent(150.0))
        );
        // A value outside of the range of the page zoom is brought into it.
        assert_eq!(
            new_document_zoom("percent", 1.0),
            Some(ZoomMode::Percent(crate::view::ZOOM_MIN))
        );
    }
}
