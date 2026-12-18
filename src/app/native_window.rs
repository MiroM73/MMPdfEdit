//! Tool windows (settings, About, later lists, statistics, ...): one window with its own OS window
//! (egui immediate viewport) that can be moved outside the main window and onto another monitor,
//! or - when the setting `Config::separate_windows` is off or the backend has no native windows
//! (`Context::embed_viewports`) - an `egui::Window` inside the main window. Taken from MM PortLens
//! (`app/native_window.rs`, its issue #42) without the text zoom bar.
//!
//! The position and size are kept in a `config::ToolWindowState`.

use crate::app::*;
use crate::config::ToolWindowState;

/// The fixed look of a tool window.
pub(in crate::app) struct ToolSpec {
    pub title: String,
    /// Inner size of the first window (logical pixels) and its minimum.
    pub default_size: [f32; 2],
    pub min_size: [f32; 2],
    /// A question that must not get lost behind the main window.
    pub on_top: bool,
}

/// One tool window: open or not, and the geometry its native window opened with.
pub(in crate::app) struct ToolWindow {
    /// Unique key: the viewport id and the egui id are derived from it.
    key: &'static str,
    open: bool,
    /// Bring the window to the front in the next frame.
    focus: bool,
    /// Position and size the native window was opened with. Fixed at its first frame: a builder
    /// that changes between frames moves the open window.
    opened_at: Option<(Option<[f32; 2]>, [f32; 2])>,
}

impl ToolWindow {
    pub(in crate::app) const fn new(key: &'static str) -> Self {
        Self {
            key,
            open: false,
            focus: false,
            opened_at: None,
        }
    }

    pub(in crate::app) fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the window, or brings the open one to the front.
    pub(in crate::app) fn open(&mut self) {
        self.open = true;
        self.focus = true;
    }

    pub(in crate::app) fn close(&mut self) {
        self.open = false;
        self.focus = false;
        self.opened_at = None;
    }

    /// Draws the window when it is open. `state` gets the position and size of a native window;
    /// Esc (native) and × close it.
    pub(in crate::app) fn show(
        &mut self,
        ctx: &egui::Context,
        native: bool,
        spec: &ToolSpec,
        state: &mut ToolWindowState,
        content: impl FnOnce(&mut egui::Ui),
    ) {
        if !self.open {
            return;
        }
        let close = if native {
            self.show_native(ctx, spec, state, content)
        } else {
            self.opened_at = None;
            self.show_embedded(ctx, spec, content)
        };
        if close {
            self.close();
        }
    }

    fn show_native(
        &mut self,
        ctx: &egui::Context,
        spec: &ToolSpec,
        state: &mut ToolWindowState,
        content: impl FnOnce(&mut egui::Ui),
    ) -> bool {
        let (pos, size) = *self.opened_at.get_or_insert_with(|| {
            let size = state
                .size
                .map(|[w, h]| [w.max(spec.min_size[0]), h.max(spec.min_size[1])])
                .unwrap_or(spec.default_size);
            (state.pos, size)
        });
        let mut builder = egui::ViewportBuilder::default()
            .with_title(&spec.title)
            .with_icon(Arc::new(egui::IconData {
                rgba: crate::icon::rgba(64),
                width: 64,
                height: 64,
            }))
            .with_inner_size(size)
            .with_min_inner_size(spec.min_size);
        if let Some(pos) = pos {
            builder = builder.with_position(pos);
        }
        if spec.on_top {
            builder = builder.with_window_level(egui::WindowLevel::AlwaysOnTop);
        }
        let viewport = egui::ViewportId::from_hash_of(self.key);
        if self.focus {
            self.focus = false;
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
        }
        let mut content = Some(content);
        ctx.show_viewport_immediate(viewport, builder, |ui, _class| {
            let ctx = ui.ctx().clone();
            egui::CentralPanel::default().show(ui, |ui| {
                if let Some(c) = content.take() {
                    c(ui);
                }
            });
            // Not inside `input`: the context is locked there.
            let ui_zoom = ctx.zoom_factor();
            let (close_requested, geometry) = ctx.input(|i| {
                let vp = i.viewport();
                (vp.close_requested(), window_geometry(vp, ui_zoom))
            });
            // Consumed, so a full screen under it does not leave on the same Esc (#116).
            let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            if let Some((pos, size)) = geometry {
                state.pos = pos;
                state.size = Some(size);
            }
            close_requested || esc
        })
    }

    fn show_embedded(
        &mut self,
        ctx: &egui::Context,
        spec: &ToolSpec,
        content: impl FnOnce(&mut egui::Ui),
    ) -> bool {
        let id = egui::Id::unique(self.key);
        if self.focus {
            self.focus = false;
            ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, id));
        }
        let mut open = true;
        let popup = egui::Popup::is_any_open(ctx);
        egui::Window::new(&spec.title)
            .id(id)
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(spec.default_size)
            .min_size(spec.min_size)
            .show(ctx, content);
        // Over a presentation Esc closes the window on top before it leaves the presentation
        // (#164). Consumed, so one press closes one window. The Esc that closes a menu is the
        // menu's. Elsewhere Esc stays with the page: these windows have no focus of their own, so
        // it is not known whether the key was meant for them (#168).
        let top = ctx.top_layer_id() == Some(egui::LayerId::new(egui::Order::Middle, id));
        let esc = esc_closes_windows(ctx)
            && top
            && !popup
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        !open || esc
    }
}

fn esc_flag() -> egui::Id {
    egui::Id::unique("esc_closes_embedded_windows")
}

/// Whether Esc closes an embedded window; set every frame before the windows are shown
/// (`App::presentation_keys`).
pub(in crate::app) fn set_esc_closes_windows(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(esc_flag(), on));
}

fn esc_closes_windows(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(esc_flag())).unwrap_or(false)
}

/// The position and size of a native window in logical pixels (egui points include the zoom);
/// `None` while minimized / maximized or before the size is known (a maximized window keeps the
/// last normal geometry).
fn window_geometry(vp: &egui::ViewportInfo, zoom: f32) -> Option<(Option<[f32; 2]>, [f32; 2])> {
    if vp.minimized == Some(true) || vp.maximized == Some(true) {
        return None;
    }
    let inner = vp.inner_rect?;
    Some((
        vp.outer_rect.map(|r| [r.min.x * zoom, r.min.y * zoom]),
        [inner.width() * zoom, inner.height() * zoom],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn over_a_presentation_esc_closes_the_embedded_window_on_top() {
        let ctx = egui::Context::default();
        let spec = ToolSpec {
            title: "t".into(),
            default_size: [100.0, 80.0],
            min_size: [50.0, 40.0],
            on_top: false,
        };
        let (mut below, mut above) = (ToolWindow::new("below"), ToolWindow::new("above"));
        let mut frame = |esc: bool| {
            let mut input = egui::RawInput::default();
            if esc {
                input.events.push(egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut closed = (false, false);
            let mut left = false;
            let mut out = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                closed = (
                    below.show_embedded(&ctx, &spec, |_| {}),
                    above.show_embedded(&ctx, &spec, |_| {}),
                );
                left = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            });
            out.textures_delta.clear();
            (closed, left)
        };
        frame(false);
        assert_eq!(frame(false), ((false, false), false));
        // Outside of a presentation the key is not taken.
        assert_eq!(frame(true), ((false, false), true));
        // Over one it closes one window, and nobody else sees it.
        set_esc_closes_windows(&ctx, true);
        assert_eq!(frame(true), ((false, true), false));
    }

    #[test]
    fn geometry_in_logical_pixels() {
        let vp = egui::ViewportInfo {
            outer_rect: Some(egui::Rect::from_min_size(
                egui::pos2(100.0, 50.0),
                egui::vec2(410.0, 330.0),
            )),
            inner_rect: Some(egui::Rect::from_min_size(
                egui::pos2(105.0, 80.0),
                egui::vec2(400.0, 300.0),
            )),
            ..Default::default()
        };
        let (pos, size) = window_geometry(&vp, 1.5).unwrap();
        assert_eq!(pos, Some([150.0, 75.0]));
        assert_eq!(size, [600.0, 450.0]);
        let min = egui::ViewportInfo {
            minimized: Some(true),
            ..vp
        };
        assert_eq!(window_geometry(&min, 1.0), None);
    }

    #[test]
    fn open_focus_close() {
        let mut w = ToolWindow::new("test_tool");
        w.open();
        assert!(w.open && w.focus);
        w.opened_at = Some((None, [1.0, 1.0]));
        // Opening again only focuses.
        w.focus = false;
        w.open();
        assert!(w.focus && w.opened_at.is_some());
        // Closing forgets the opening geometry, so the next one uses the remembered state.
        w.close();
        assert!(!w.open && w.opened_at.is_none());
    }
}
