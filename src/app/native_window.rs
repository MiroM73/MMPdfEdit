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
    /// Its controls for screen readers (#144).
    #[cfg(windows)]
    access: Option<window_access::WindowAccess>,
}

impl ToolWindow {
    pub(in crate::app) const fn new(key: &'static str) -> Self {
        Self {
            key,
            open: false,
            focus: false,
            opened_at: None,
            #[cfg(windows)]
            access: None,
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
mod tests {
    use super::*;

    fn spec() -> ToolSpec {
        ToolSpec {
            title: "t".into(),
            default_size: [100.0, 80.0],
            min_size: [50.0, 40.0],
            on_top: false,
        }
    }

    fn esc_event() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn press_at(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    /// Two windows and a page with a text field, the way `App::ui` orders them.
    struct Harness {
        ctx: egui::Context,
        wins: [ToolWindow; 2],
        open_popup: bool,
        focus_page_field: bool,
        focus_inner_field: bool,
        field: String,
        inner: String,
    }

    #[derive(Debug, PartialEq)]
    struct Out {
        closed: [bool; 2],
        page_saw_esc: bool,
    }

    impl Harness {
        fn new() -> Self {
            Self {
                ctx: egui::Context::default(),
                wins: [ToolWindow::new("a"), ToolWindow::new("b")],
                open_popup: false,
                focus_page_field: false,
                focus_inner_field: false,
                field: String::new(),
                inner: String::new(),
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>, window_field: bool) -> Out {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = Out {
                closed: [false; 2],
                page_saw_esc: false,
            };
            let spec = spec();
            let ctx = self.ctx.clone();
            let mut full = ctx.run_ui(input, |ui| {
                claim_embedded_esc(&ctx, false);
                let page_field = egui::Id::unique("page_field");
                egui::CentralPanel::default().show(ui, |ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut self.field).id(page_field));
                    if std::mem::take(&mut self.focus_page_field) {
                        r.request_focus();
                    }
                });
                if self.open_popup {
                    egui::Popup::open_id(&ctx, egui::Id::unique("menu"));
                }
                for (i, w) in self.wins.iter_mut().enumerate() {
                    if w.open {
                        let inner = &mut self.inner;
                        let want = std::mem::take(&mut self.focus_inner_field);
                        out.closed[i] = w.show_embedded(&ctx, &spec, |ui| {
                            if window_field {
                                let r = ui.text_edit_singleline(inner);
                                if want {
                                    r.request_focus();
                                }
                            }
                        });
                        if out.closed[i] {
                            w.close();
                        }
                    }
                }
                out.page_saw_esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            });
            full.textures_delta.clear();
            out
        }

        fn rect_of(&self, key: &'static str) -> egui::Rect {
            self.ctx
                .memory(|m| m.area_rect(egui::Id::unique(key)))
                .expect("window was shown")
        }
    }

    #[test]
    fn a_just_opened_window_closes_on_esc_and_nobody_else_sees_it() {
        let mut h = Harness::new();
        h.wins[0].open();
        h.frame(vec![], false);
        h.frame(vec![], false);
        let out = h.frame(vec![esc_event()], false);
        assert_eq!(
            out,
            Out {
                closed: [true, false],
                page_saw_esc: false
            }
        );
        // Closed: it swallows nothing any more.
        let out = h.frame(vec![esc_event()], false);
        assert!(out.page_saw_esc && out.closed == [false, false]);
    }

    #[test]
    fn the_clicked_window_closes_and_one_press_closes_one() {
        let mut h = Harness::new();
        h.wins[0].open();
        h.wins[1].open();
        h.frame(vec![], false);
        h.frame(vec![], false);
        // Press on `a`; wherever it overlaps `b` the top one gets it, so aim at a spot of `a`
        // outside `b`, or accept `b` when they sit on each other.
        let (ra, rb) = (h.rect_of("a"), h.rect_of("b"));
        let target = if ra.intersects(rb) && rb.contains(ra.center()) {
            "b"
        } else {
            "a"
        };
        let pos = h.rect_of(target).center();
        h.frame(press_at(pos), false);
        let out = h.frame(vec![esc_event()], false);
        let idx = usize::from(target == "b");
        assert!(out.closed[idx] && !out.closed[1 - idx] && !out.page_saw_esc);
        // The other one does not inherit the focus.
        let out = h.frame(vec![esc_event()], false);
        assert_eq!(out.closed, [false, false]);
        assert!(out.page_saw_esc);
    }

    #[test]
    fn a_press_on_the_page_takes_the_focus_away() {
        let mut h = Harness::new();
        h.wins[0].open();
        h.frame(vec![], false);
        h.frame(vec![], false);
        let r = h.rect_of("a");
        let page = egui::pos2(r.max.x + 300.0, r.max.y + 300.0);
        h.frame(press_at(page), false);
        let out = h.frame(vec![esc_event()], false);
        assert_eq!(
            out,
            Out {
                closed: [false, false],
                page_saw_esc: true
            }
        );
        // A press on the window gives it back.
        h.frame(press_at(r.center()), false);
        let out = h.frame(vec![esc_event()], false);
        assert!(out.closed[0] && !out.page_saw_esc);
    }

    #[test]
    fn an_open_menu_keeps_the_window() {
        let mut h = Harness::new();
        h.wins[0].open();
        h.frame(vec![], false);
        h.open_popup = true;
        h.frame(vec![], false);
        let out = h.frame(vec![esc_event()], false);
        assert_eq!(out.closed, [false, false]);
        assert!(out.page_saw_esc);
    }

    #[test]
    fn a_text_field_outside_keeps_its_esc_and_one_inside_does_not() {
        let mut h = Harness::new();
        h.wins[0].open();
        h.focus_page_field = true;
        h.frame(vec![], true);
        h.frame(vec![], true);
        h.frame(vec![], true);
        let out = h.frame(vec![esc_event()], true);
        assert_eq!(out.closed, [false, false]);
        assert!(out.page_saw_esc);
        // The keyboard in the window's own field: Esc closes the window.
        let mut h = Harness::new();
        h.wins[0].open();
        h.focus_inner_field = true;
        h.frame(vec![], true);
        h.frame(vec![], true);
        h.frame(vec![], true);
        let out = h.frame(vec![esc_event()], true);
        assert!(out.closed[0] && !out.page_saw_esc);
    }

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
        // Neither window has the focus-claim here (`claim_embedded_esc` did not run), and outside
        // of a presentation `show_embedded` does not take the key itself.
        assert_eq!(frame(true), ((false, false), true));
        // Over one it closes one window, and nobody else sees it.
        set_esc_closes_windows(&ctx, true);
        assert_eq!(frame(true), ((false, true), false));
    }

    /// One frame of the main window the way `App::ui` starts it: the zoom decision, a page and one
    /// embedded window. Returns the height of the body text inside the window.
    fn zoom_frame(
        ctx: &egui::Context,
        win: &mut ToolWindow,
        events: Vec<egui::Event>,
    ) -> (f32, bool) {
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            ..Default::default()
        };
        let spec = spec();
        let (mut text, mut doc) = (0.0, false);
        let mut out = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            uizoom::begin_frame(&ctx);
            claim_embedded_esc(&ctx, false);
            let under = crate::app::zoomparts::under_pointer(&ctx);
            uizoom::take_input(&ctx, under, false, false);
            doc = uizoom::document_is_target(&ctx);
            egui::CentralPanel::default().show(ui, |_| {});
            win.show_embedded(&ctx, &spec, |ui| {
                text = ui.text_style_height(&egui::TextStyle::Body);
            });
        });
        out.textures_delta.clear();
        (text, doc)
    }

    #[test]
    fn a_wheel_over_a_window_above_the_page_zooms_the_windows_only() {
        let ctx = egui::Context::default();
        let mut win = ToolWindow::new("zoomed");
        win.open();
        for _ in 0..3 {
            zoom_frame(&ctx, &mut win, vec![]);
        }
        let rect = ctx
            .memory(|m| m.area_rect(egui::Id::unique("zoomed")))
            .expect("shown");
        let (base, _) = zoom_frame(&ctx, &mut win, vec![]);
        let style_before = ctx.global_style();
        // The pointer on the window: the windows get the zoom, the document does not.
        let on_window = egui::Event::PointerMoved(rect.center());
        let (_, doc) = zoom_frame(&ctx, &mut win, vec![on_window, egui::Event::Zoom(1.5)]);
        assert!(!doc);
        assert!((uizoom::zoom(&ctx, uizoom::Part::Windows) - 1.5).abs() < 1e-3);
        assert_eq!(uizoom::zoom(&ctx, uizoom::Part::Interface), 1.0);
        assert_eq!(uizoom::zoom(&ctx, uizoom::Part::Pane), 1.0);
        // The text of the window grows, the style of the context is the one it was.
        let (zoomed, _) = zoom_frame(&ctx, &mut win, vec![]);
        assert!((zoomed - 1.5 * base).abs() < 0.5, "{base} -> {zoomed}");
        assert_eq!(ctx.global_style(), style_before);
        // The pointer on the page: the document gets it, the windows keep their zoom.
        let page = egui::pos2(rect.max.x + 60.0, rect.max.y + 60.0);
        let (_, doc) = zoom_frame(
            &ctx,
            &mut win,
            vec![egui::Event::PointerMoved(page), egui::Event::Zoom(2.0)],
        );
        assert!(doc);
        assert!((uizoom::zoom(&ctx, uizoom::Part::Windows) - 1.5).abs() < 1e-3);
    }

    #[test]
    fn window_content_is_laid_out_at_every_zoom() {
        for zoom in [0.5, 1.0, 2.0, 3.0] {
            let ctx = egui::Context::default();
            uizoom::set_zoom(&ctx, uizoom::Part::Windows, zoom);
            let mut win = ToolWindow::new("fits");
            win.open();
            let mut texts = Vec::new();
            for _ in 0..4 {
                let (text, _) = zoom_frame(&ctx, &mut win, vec![]);
                texts.push(text);
            }
            let base =
                egui::Context::default().global_style().text_styles[&egui::TextStyle::Body].size;
            assert!(
                texts.last().unwrap() >= &(base * zoom * 0.9),
                "{zoom}: {texts:?}"
            );
        }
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
