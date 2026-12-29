//! Tool windows (settings, About, later lists, statistics, ...): one window with its own OS window
//! (egui immediate viewport) that can be moved outside the main window and onto another monitor,
//! or - when the setting `Config::separate_windows` is off or the backend has no native windows
//! (`Context::embed_viewports`) - an `egui::Window` inside the main window. Taken from MM PortLens
//! (`app/native_window.rs`, its issue #42) without the text zoom bar.
//!
//! The position and size are kept in a `config::ToolWindowState`.

use crate::app::window_state::WinId;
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
    /// The main window it was opened from and works with (#130); `None`: it belongs to the program
    /// and goes with the main window used last.
    owner: Option<WinId>,
    /// The document it was opened for, when its fields are about that one only.
    doc: Option<DocId>,
    /// Bring the window to the front in the next frame.
    focus: bool,
    /// Position and size the native window was opened with. Fixed at its first frame: a builder
    /// that changes between frames moves the open window.
    opened_at: Option<(Option<[f32; 2]>, [f32; 2])>,
    /// Its controls for screen readers (#144).
    #[cfg(windows)]
    access: Option<window_access::WindowAccess>,
}

impl ToolWindow {
    pub(in crate::app) const fn new(key: &'static str) -> Self {
        Self {
            key,
            open: false,
            owner: None,
            doc: None,
            focus: false,
            opened_at: None,
            #[cfg(windows)]
            access: None,
        }
    }

    pub(in crate::app) fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the window for the main window `from`, whose document it works with from now on.
    /// `busy`: it is in the middle of a job, which stays with the main window it was started in.
    pub(in crate::app) fn open_from(&mut self, from: WinId, busy: bool) {
        self.open_for((from, None), busy);
    }

    /// `open_from` for one document (`App::here`): the window goes where its tab goes
    /// (`dialogs_follow`), and its button works while it is shown (`other_document`).
    pub(in crate::app) fn open_for(&mut self, from: (WinId, Option<DocId>), busy: bool) {
        if self.owner.is_none() || !busy {
            self.owner = Some(from.0);
            self.doc = from.1;
        }
        self.open();
    }

    pub(in crate::app) fn doc(&self) -> Option<DocId> {
        self.doc
    }

    pub(in crate::app) fn owner(&self) -> Option<WinId> {
        self.owner
    }

    pub(in crate::app) fn set_owner(&mut self, owner: Option<WinId>) {
        self.owner = owner;
    }

    /// Opens the window, or brings the open one to the front. It keeps its main window.
    pub(in crate::app) fn open(&mut self) {
        self.open = true;
        self.focus = true;
    }

    pub(in crate::app) fn close(&mut self) {
        self.open = false;
        self.focus = false;
        self.forget_window();
    }

    /// The native window is gone (closed, or drawn inside the main window from now on).
    fn forget_window(&mut self) {
        self.opened_at = None;
        #[cfg(windows)]
        {
            self.access = None;
        }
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
            self.forget_window();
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
        #[cfg(windows)]
        let first = self.opened_at.is_none();
        let (pos, size) = *self.opened_at.get_or_insert_with(|| {
            let size = state
                .size
                .map(|[w, h]| [w.max(spec.min_size[0]), h.max(spec.min_size[1])])
                .unwrap_or(spec.default_size);
            (state.pos, size)
        });
        let mut builder = egui::ViewportBuilder::default()
            .with_title(&spec.title)
            .with_icon(window_icon())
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
        // The first frame makes the window, hidden: its controls have to be announced to the system
        // before it is shown (#144).
        #[cfg(windows)]
        let before = first.then(window_access::HiddenWindows::list);
        #[cfg(windows)]
        if first {
            builder = builder.with_visible(false);
        } else if let Some(access) = &self.access {
            access.before_frame(ctx, viewport);
        }
        let mut content = Some(content);
        let close = ctx.show_viewport_immediate(viewport, builder, |ui, _class| {
            let ctx = ui.ctx().clone();
            // A window of its own has its own input: the zoom events of the windows (#176).
            uizoom::take_input(&ctx, native_under(&ctx), true, false);
            egui::CentralPanel::default().show(ui, |ui| {
                uizoom::with_zoom(ui, uizoom::Part::Windows, |ui| {
                    if let Some(c) = content.take() {
                        zoomed_content(ui, spec.min_size, c);
                    }
                });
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
        });
        #[cfg(windows)]
        if let Some(before) = before {
            self.access = window_access::WindowAccess::attach(ctx, &before, &spec.title);
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
        } else if let Some(access) = &mut self.access {
            access.after_frame(ctx);
        }
        close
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
            // Just opened: Esc is this window's until the page or a pane is pressed (#168).
            with_focus(ctx, |s| s.focused = Some(id));
        }
        with_focus(ctx, |s| s.shown.push(id));
        let field = ctx
            .text_edit_focused()
            .then(|| ctx.memory(|m| m.focused()))
            .flatten();
        let mut open = true;
        let popup = egui::Popup::is_any_open(ctx);
        // The title bar, the frame and everything opened from the window are drawn with the
        // scaled style of the context (#176).
        let zoom = uizoom::zoom(ctx, uizoom::Part::Windows);
        let screen = ctx.content_rect().size() * 0.9;
        let default_size = (egui::Vec2::from(spec.default_size) * zoom).min(screen);
        uizoom::with_ctx_zoom(ctx, zoom, || {
            egui::Window::new(&spec.title)
                .id(id)
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .default_size(default_size)
                .min_size(spec.min_size)
                .show(ctx, |ui| zoomed_content(ui, spec.min_size, content));
        });
        // Outside of a presentation the window with the focus claimed its Esc at the start of the
        // frame (`claim_embedded_esc`), before the page could act on it.
        let claimed = with_focus(ctx, |s| {
            let c = s.closing == Some(id);
            if c {
                s.closing = None;
            }
            c
        });
        // Over a presentation Esc closes the window on top before it leaves the presentation
        // (#164), whoever has the focus. Consumed, so one press closes one window. The Esc that
        // closes a menu is the menu's.
        let top = ctx.top_layer_id() == Some(egui::LayerId::new(egui::Order::Middle, id));
        let esc = esc_closes_windows(ctx)
            && top
            && !popup
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        with_focus(ctx, |s| s.text_field = field);
        let close = !open || esc || claimed;
        if close {
            with_focus(ctx, |s| {
                if s.focused == Some(id) {
                    s.focused = None;
                }
            });
        }
        close
    }
}

/// The icon of every OS window opened after the first one. One for all frames: a new one would be
/// sent to the system again.
pub(in crate::app) fn window_icon() -> Arc<egui::IconData> {
    static ICON: std::sync::OnceLock<Arc<egui::IconData>> = std::sync::OnceLock::new();
    let make = || {
        Arc::new(egui::IconData {
            rgba: crate::icon::rgba(64),
            width: 64,
            height: 64,
        })
    };
    ICON.get_or_init(make).clone()
}

/// The content of a window at the zoom of the windows: up to 100 % as it is; larger, it is laid out
/// in at least `min_size` times the zoom inside a scroll area (scroll bars only when needed), so
/// that a window smaller than that does not cut it off.
fn zoomed_content(ui: &mut egui::Ui, min_size: [f32; 2], content: impl FnOnce(&mut egui::Ui)) {
    let zoom = uizoom::factor(ui.ctx());
    if zoom > 1.001 {
        uizoom::scrolling(ui, egui::Vec2::from(min_size) * zoom, content);
    } else {
        content(ui);
    }
}

/// What lies at the pointer inside a window of its own: its content, or a menu / list above it.
fn native_under(ctx: &egui::Context) -> uizoom::Under {
    let layer = ctx
        .input(|i| i.pointer.hover_pos())
        .and_then(|p| ctx.layer_id_at(p));
    match layer {
        Some(l) if l.order > egui::Order::Middle => uizoom::Under::Nobody,
        _ => uizoom::Under::Window,
    }
}

/// Which embedded window has the keyboard (Esc), kept in the egui context (#168) for every main
/// window (#130).
#[derive(Clone, Default)]
struct EmbeddedFocus {
    /// Opened or pressed last; a press on the page or a pane takes it away.
    focused: Option<egui::Id>,
    /// Shown in the previous frame / in this one.
    live: Vec<egui::Id>,
    shown: Vec<egui::Id>,
    /// The text field that had the keyboard at the end of the previous frame: egui takes the
    /// focus off a text field on Esc before our code runs, so it cannot be asked at the start.
    text_field: Option<egui::Id>,
    /// The focused window whose Esc was claimed at the start of this frame: it closes when shown.
    closing: Option<egui::Id>,
}

fn with_focus<R>(ctx: &egui::Context, f: impl FnOnce(&mut EmbeddedFocus) -> R) -> R {
    let id = window_state::window_id(ctx, "embedded_focus");
    ctx.data_mut(|d| f(d.get_temp_mut_or_default::<EmbeddedFocus>(id)))
}

/// The start of the frame, before anything reads Esc: a press moves the focus (to the embedded
/// window under the pointer, or to nobody when it hit the page, a pane or a bar; a menu or a
/// drop-down above the windows changes nothing), and an Esc is consumed for the window with the
/// focus, which closes when it is shown later in the frame. Not over a presentation (there Esc
/// closes the window on top, #164), not while a shortcut is being captured, not while a menu is
/// open, and not when the keyboard is in a text field outside the window (Find bar).
pub(in crate::app) fn claim_embedded_esc(ctx: &egui::Context, capturing: bool) {
    let presenting = esc_closes_windows(ctx);
    let (live, mut focused, text_field) = with_focus(ctx, |s| {
        s.live = std::mem::take(&mut s.shown);
        s.closing = None;
        (s.live.clone(), s.focused, s.text_field)
    });
    let layer_of = |id: egui::Id| egui::LayerId::new(egui::Order::Middle, id);
    let press = ctx
        .input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()))
        .flatten();
    if let Some(pos) = press {
        match ctx.layer_id_at(pos) {
            Some(l) if l.order != egui::Order::Middle && l.order != egui::Order::Background => {}
            Some(l) => focused = live.iter().copied().find(|id| layer_of(*id) == l),
            None => focused = None,
        }
        with_focus(ctx, |s| s.focused = focused);
    }
    let Some(id) = focused.filter(|id| live.contains(id)) else {
        return;
    };
    if presenting || capturing || egui::Popup::is_any_open(ctx) {
        return;
    }
    if !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        return;
    }
    if let Some(field) = text_field {
        let inside = ctx
            .read_response(field)
            .is_some_and(|r| r.layer_id == layer_of(id));
        if !inside {
            return;
        }
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        with_focus(ctx, |s| s.closing = Some(id));
    }
}

/// Whether `layer` is the layer of an embedded tool window shown in the last frame.
pub(in crate::app) fn is_window_layer(ctx: &egui::Context, layer: egui::LayerId) -> bool {
    with_focus(ctx, |s| {
        s.live
            .iter()
            .any(|id| egui::LayerId::new(egui::Order::Middle, *id) == layer)
    })
}

fn esc_flag(ctx: &egui::Context) -> egui::Id {
    window_state::window_id(ctx, "esc_closes_embedded_windows")
}

/// Whether Esc closes an embedded window of this main window; set every frame before the windows are shown
/// (`App::presentation_keys`).
pub(in crate::app) fn set_esc_closes_windows(ctx: &egui::Context, on: bool) {
    let id = esc_flag(ctx);
    ctx.data_mut(|d| d.insert_temp(id, on));
}

fn esc_closes_windows(ctx: &egui::Context) -> bool {
    let id = esc_flag(ctx);
    ctx.data(|d| d.get_temp(id)).unwrap_or(false)
}

/// The position and size of a native window in logical pixels (egui points include the zoom);
/// `None` while minimized / maximized or before the size is known (a maximized window keeps the
/// last normal geometry).
pub(in crate::app) fn window_geometry(
    vp: &egui::ViewportInfo,
    zoom: f32,
) -> Option<(Option<[f32; 2]>, [f32; 2])> {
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
#[path = "native_window_tests.rs"]
mod tests;
