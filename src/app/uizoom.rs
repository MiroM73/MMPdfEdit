//! The zoom of the parts of the interface (#176): the interface (ribbon, bars, status bar), the
//! left pane and the separate windows each have a zoom of their own, changed with Ctrl + wheel /
//! Ctrl + Plus / Minus / 0 over the part under the pointer. `Context::set_zoom_factor` is not used
//! (it zooms everything the context draws); a part is drawn with a scaled copy of the style
//! instead (`with_zoom`), and the style of the context is scaled for the time the part is drawn,
//! so that menus, combo box lists and tooltips opened from it scale too.
//!
//! Written without anything specific to MM PdfEdit, so other MM programs can take it over: the
//! zooms live in the egui context (`zoom` / `set_zoom`), the decision which part an event belongs
//! to is the pure `decide`, `take_input` reads and consumes the events of a frame.

use eframe::egui;
use std::ops::RangeInclusive;

/// The range of the zoom of a part.
pub const RANGE: RangeInclusive<f32> = 0.5..=3.0;
/// The step of Ctrl + Plus / Minus.
pub const STEP: f32 = 0.1;

/// What a zoom event can belong to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The page view: not zoomed here, the application does it.
    Document,
    Interface,
    Pane,
    Windows,
}

/// What lies at the pointer, seen by the layers of egui.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Under {
    /// The panels (the background layer): decided by their rectangles.
    Free,
    /// A separate window of the program.
    Window,
    /// An area that belongs to the interface (the content of a minimised ribbon).
    Interface,
    /// A menu, a list, a tooltip or another area: nobody zooms.
    Nobody,
}

/// What the zoom of the frame is based on, the same for all windows.
#[derive(Clone, Default)]
struct State {
    zooms: [Option<f32>; 3],
    /// The factor of the part drawn now.
    current: Option<f32>,
    /// A shortcut is being typed: the zoom keys are left alone.
    capturing: bool,
}

/// What lies where in one OS window (the data of the context is shared by all of them).
#[derive(Clone, Default)]
struct Layout {
    target: Option<Option<Part>>,
    /// The rectangles of the panels of this and of the previous frame.
    rects: Vec<(Part, egui::Rect)>,
    rects_prev: Vec<(Part, egui::Rect)>,
}

fn id() -> egui::Id {
    egui::Id::unique("uizoom_state")
}

fn with_state<R>(ctx: &egui::Context, f: impl FnOnce(&mut State) -> R) -> R {
    ctx.data_mut(|d| f(d.get_temp_mut_or_default::<State>(id())))
}

fn with_layout<R>(ctx: &egui::Context, f: impl FnOnce(&mut Layout) -> R) -> R {
    let id = egui::Id::unique(("uizoom_layout", ctx.viewport_id()));
    ctx.data_mut(|d| f(d.get_temp_mut_or_default::<Layout>(id)))
}

fn slot(part: Part) -> Option<usize> {
    match part {
        Part::Document => None,
        Part::Interface => Some(0),
        Part::Pane => Some(1),
        Part::Windows => Some(2),
    }
}

/// Keeps a zoom inside [`RANGE`]; anything that is not a number is 100 %.
pub fn clamp_zoom(z: f32) -> f32 {
    if z.is_finite() {
        z.clamp(*RANGE.start(), *RANGE.end())
    } else {
        1.0
    }
}

/// One step up or down, rounded to whole percent.
pub fn step(z: f32, up: bool) -> f32 {
    let z = clamp_zoom(z);
    let next = if up { z + STEP } else { z - STEP };
    (clamp_zoom(next) * 100.0).round() / 100.0
}

/// The zoom of a part (1.0 for the document).
pub fn zoom(ctx: &egui::Context, part: Part) -> f32 {
    slot(part)
        .and_then(|s| with_state(ctx, |st| st.zooms[s]))
        .unwrap_or(1.0)
}

pub fn set_zoom(ctx: &egui::Context, part: Part, zoom: f32) {
    if let Some(s) = slot(part) {
        with_state(ctx, |st| st.zooms[s] = Some(clamp_zoom(zoom)));
    }
}

/// The factor of the part drawn right now (1.0 outside of `with_zoom`).
pub fn factor(ctx: &egui::Context) -> f32 {
    with_state(ctx, |st| st.current).unwrap_or(1.0)
}

/// `v` points at the zoom of the part drawn now.
pub fn px(ctx: &egui::Context, v: f32) -> f32 {
    v * factor(ctx)
}

fn scale_margin(m: egui::Margin, z: f32) -> egui::Margin {
    let s = |v: i8| (f32::from(v) * z).round().clamp(0.0, 127.0) as i8;
    egui::Margin {
        left: s(m.left),
        right: s(m.right),
        top: s(m.top),
        bottom: s(m.bottom),
    }
}

/// The sizes of a scroll bar style multiplied by `zoom` (for a style set while drawing a part).
pub fn scale_scroll(sc: &mut egui::style::ScrollStyle, zoom: f32) {
    sc.content_margin = scale_margin(sc.content_margin, zoom);
    sc.bar_width *= zoom;
    sc.handle_min_length *= zoom;
    sc.bar_inner_margin *= zoom;
    sc.bar_outer_margin *= zoom;
    sc.floating_width *= zoom;
    sc.floating_allocated_width *= zoom;
}

/// `style` with the text and the sizes of the widgets multiplied by `zoom`. Applied to an
/// unscaled style: a scaled one scaled again would grow twice.
pub fn scale_style(style: &egui::Style, zoom: f32) -> egui::Style {
    let mut s = style.clone();
    if zoom == 1.0 {
        return s;
    }
    for font in s.text_styles.values_mut() {
        font.size *= zoom;
    }
    if let Some(font) = &mut s.override_font_id {
        font.size *= zoom;
    }
    let sp = &mut s.spacing;
    sp.item_spacing *= zoom;
    sp.window_margin = scale_margin(sp.window_margin, zoom);
    sp.button_padding *= zoom;
    sp.menu_margin = scale_margin(sp.menu_margin, zoom);
    sp.indent *= zoom;
    sp.interact_size *= zoom;
    sp.slider_width *= zoom;
    sp.slider_rail_height *= zoom;
    sp.combo_width *= zoom;
    sp.text_edit_width *= zoom;
    sp.extra_text_line_spacing *= zoom;
    sp.icon_width *= zoom;
    sp.icon_width_inner *= zoom;
    sp.icon_spacing *= zoom;
    sp.default_area_size *= zoom;
    sp.tooltip_width *= zoom;
    sp.menu_width *= zoom;
    sp.menu_spacing *= zoom;
    sp.combo_height *= zoom;
    scale_scroll(&mut sp.scroll, zoom);
    s
}

/// Runs `f` with the style of the context scaled by `zoom` (and `factor` telling it), and puts the
/// style back. Setting the style asks for no repaint.
pub fn with_ctx_zoom<R>(ctx: &egui::Context, zoom: f32, f: impl FnOnce() -> R) -> R {
    let zoom = clamp_zoom(zoom);
    let before = with_state(ctx, |st| st.current.replace(zoom));
    let saved = ctx.global_style();
    if zoom != 1.0 {
        ctx.set_global_style(scale_style(&saved, zoom));
    }
    let out = f();
    if zoom != 1.0 {
        ctx.set_global_style(saved);
    }
    with_state(ctx, |st| st.current = before);
    out
}

/// Draws `f` in `ui` at the zoom of `part`: the style of `ui` and of the context are scaled while
/// it runs. The rectangle of the part is noted for the decision of the next frame.
pub fn with_zoom<R>(ui: &mut egui::Ui, part: Part, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let ctx = ui.ctx().clone();
    let z = zoom(&ctx, part);
    let saved = ui.style().clone();
    if z != 1.0 {
        ui.set_style(scale_style(&saved, z));
    }
    let out = with_ctx_zoom(&ctx, z, || f(ui));
    if z != 1.0 {
        ui.set_style(saved);
    }
    // The panel is as wide as its frame; a panel at the top or bottom is as high as its content.
    let (min, max) = (ui.min_rect(), ui.max_rect());
    let rect = if part == Part::Pane {
        max
    } else {
        egui::Rect::from_min_max(min.min, egui::pos2(max.max.x, min.max.y))
    };
    note_rect(&ctx, part, rect.expand(8.0));
    out
}

/// A panel of `part` takes this rectangle (the decision of the next frame uses it).
pub fn note_rect(ctx: &egui::Context, part: Part, rect: egui::Rect) {
    with_layout(ctx, |l| l.rects.push((part, rect)));
}

/// Set by the main window every frame: the keys are being captured for a shortcut, so the zoom
/// keys stay as they are (also in the separate windows).
pub fn set_keys_captured(ctx: &egui::Context, on: bool) {
    with_state(ctx, |st| st.capturing = on);
}

/// The start of a frame of a main window: what was noted last frame is what lies under the
/// pointer now.
pub fn begin_frame(ctx: &egui::Context) {
    with_layout(ctx, |l| {
        l.rects_prev = std::mem::take(&mut l.rects);
        l.target = None;
    });
}

/// The part a zoom event belongs to; `None` when nobody zooms. `pos`: the pointer inside the
/// window (`None` outside or unknown: the document, as for the keys).
pub fn decide(pos: Option<egui::Pos2>, under: Under, rects: &[(Part, egui::Rect)]) -> Option<Part> {
    let Some(pos) = pos else {
        return Some(Part::Document);
    };
    match under {
        Under::Window => Some(Part::Windows),
        Under::Interface => Some(Part::Interface),
        Under::Nobody => None,
        Under::Free => Some(
            rects
                .iter()
                .find(|(_, r)| r.contains(pos))
                .map_or(Part::Document, |(p, _)| *p),
        ),
    }
}

/// The zoom keys pressed in this frame: (larger, smaller, reset). Ctrl with `+` / `=`, `-`, `0`
/// (also on the numeric keypad); Shift is ignored (`+` needs it on many layouts) and the physical
/// key counts too, so Ctrl + 0 works where the key gives another character (e.g. on the Slovak
/// layout).
pub fn zoom_keys(events: &[egui::Event]) -> (bool, bool, bool) {
    let (mut plus, mut minus, mut reset) = (false, false, false);
    for e in events {
        let Some(k) = zoom_key_of(e) else { continue };
        match k {
            ZoomKey::Plus => plus = true,
            ZoomKey::Minus => minus = true,
            ZoomKey::Reset => reset = true,
        }
    }
    (plus, minus, reset)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum ZoomKey {
    Plus,
    Minus,
    Reset,
}

fn zoom_key_of(e: &egui::Event) -> Option<ZoomKey> {
    use egui::Key;
    let egui::Event::Key {
        key,
        physical_key,
        pressed: true,
        modifiers,
        ..
    } = e
    else {
        return None;
    };
    if !modifiers.command || modifiers.alt {
        return None;
    }
    let is = |k: Key| *key == k || *physical_key == Some(k);
    if is(Key::Plus) || is(Key::Equals) {
        Some(ZoomKey::Plus)
    } else if is(Key::Minus) {
        Some(ZoomKey::Minus)
    } else if is(Key::Num0) {
        Some(ZoomKey::Reset)
    } else {
        None
    }
}

/// What the document is asked to do with the zoom events of a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DocumentZoom {
    /// The factor of the wheel / pinch (1.0: none).
    pub delta: f32,
    pub keys: (bool, bool, bool),
}

/// Reads the zoom events of this frame, decides once which part they belong to, consumes them and
/// applies them to the interface, the pane or the windows. What belongs to the document is
/// returned (the application zooms it). `native_window`: called inside a separate window, whose
/// input is its own. `capturing`: a shortcut is being typed, the keys stay untouched.
pub fn take_input(
    ctx: &egui::Context,
    under: Under,
    native_window: bool,
    capturing: bool,
) -> DocumentZoom {
    let pos = if native_window {
        // Its rectangles decide nothing; they must not pile up.
        begin_frame(ctx);
        // Inside a window of its own the pointer position of the keys does not matter.
        Some(egui::Pos2::ZERO)
    } else {
        ctx.input(|i| i.pointer.hover_pos())
    };
    let rects = with_layout(ctx, |l| l.rects_prev.clone());
    let target = decide(pos, under, &rects);
    if !native_window {
        with_layout(ctx, |l| l.target = Some(target));
    }
    let delta = ctx.input(|i| i.zoom_delta());
    let capturing = capturing || with_state(ctx, |st| st.capturing);
    let keys = if capturing {
        (false, false, false)
    } else {
        ctx.input(|i| zoom_keys(&i.events))
    };
    if keys != (false, false, false) {
        ctx.input_mut(|i| i.events.retain(|e| zoom_key_of(e).is_none()));
    }
    let Some(target) = target else {
        return DocumentZoom::default();
    };
    if target == Part::Document {
        return DocumentZoom { delta, keys };
    }
    let mut z = zoom(ctx, target);
    if delta != 1.0 {
        z *= delta;
    }
    if keys.0 {
        z = step(z, true);
    }
    if keys.1 {
        z = step(z, false);
    }
    if keys.2 {
        z = 1.0;
    }
    set_zoom(ctx, target, z);
    DocumentZoom::default()
}

/// Whether the zoom events of this frame belong to the document (decided by `take_input`).
pub fn document_is_target(ctx: &egui::Context) -> bool {
    with_layout(ctx, |l| l.target) == Some(Some(Part::Document))
}

/// `content` in a scroll area that has `min` as its least size: a window narrower than its
/// zoomed content scrolls instead of cutting it off. The content is laid out in the room it has
/// (as without the scroll area) or in `min` when that is larger.
pub fn scrolling(ui: &mut egui::Ui, min: egui::Vec2, content: impl FnOnce(&mut egui::Ui)) {
    let avail = ui.available_size();
    let size = egui::vec2(avail.x.max(min.x), avail.y.max(min.y));
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.allocate_ui(size, content);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, Pos2, Rect, pos2};

    fn key(key: Key, physical: Option<Key>, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: physical,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn limits_steps_and_rounding() {
        assert_eq!(clamp_zoom(1.0), 1.0);
        assert_eq!(clamp_zoom(0.1), 0.5);
        assert_eq!(clamp_zoom(9.0), 3.0);
        assert_eq!(clamp_zoom(f32::NAN), 1.0);
        let mut z = 1.0;
        for _ in 0..10 {
            z = step(z, true);
        }
        assert_eq!(z, 2.0);
        for _ in 0..10 {
            z = step(z, false);
        }
        assert_eq!(z, 1.0);
        assert_eq!(step(3.0, true), 3.0);
        assert_eq!(step(0.5, false), 0.5);
    }

    #[test]
    fn zoom_keys_with_ctrl_and_physical_keys() {
        let ctrl = Modifiers::COMMAND;
        let ctrl_shift = Modifiers {
            shift: true,
            ..Modifiers::COMMAND
        };
        assert_eq!(
            zoom_keys(&[key(Key::Plus, None, ctrl_shift)]),
            (true, false, false)
        );
        assert_eq!(
            zoom_keys(&[key(Key::Equals, None, ctrl)]),
            (true, false, false)
        );
        assert_eq!(
            zoom_keys(&[key(Key::Minus, None, ctrl)]),
            (false, true, false)
        );
        assert_eq!(
            zoom_keys(&[key(Key::Num0, None, ctrl)]),
            (false, false, true)
        );
        // Slovak layout: the 0 key types another character, the physical key is Num0.
        assert_eq!(
            zoom_keys(&[key(Key::Space, Some(Key::Num0), ctrl)]),
            (false, false, true)
        );
        // Without Ctrl, with Alt, or released: nothing.
        assert_eq!(
            zoom_keys(&[key(Key::Plus, None, Modifiers::NONE)]),
            (false, false, false)
        );
        let alt = Modifiers {
            alt: true,
            ..Modifiers::COMMAND
        };
        assert_eq!(
            zoom_keys(&[key(Key::Minus, None, alt)]),
            (false, false, false)
        );
    }

    #[test]
    fn scaled_style_grows_text_and_widgets_and_one_is_no_change() {
        let base = egui::Style::default();
        assert_eq!(scale_style(&base, 1.0), base);
        let big = scale_style(&base, 2.0);
        let body = |s: &egui::Style| s.text_styles[&egui::TextStyle::Body].size;
        assert_eq!(body(&big), 2.0 * body(&base));
        assert_eq!(big.spacing.interact_size, base.spacing.interact_size * 2.0);
        assert_eq!(big.spacing.item_spacing, base.spacing.item_spacing * 2.0);
        assert_eq!(big.spacing.indent, base.spacing.indent * 2.0);
        assert_eq!(big.spacing.slider_width, base.spacing.slider_width * 2.0);
        assert_eq!(
            big.spacing.scroll.bar_width,
            base.spacing.scroll.bar_width * 2.0
        );
    }

    #[test]
    fn the_part_under_the_pointer_decides() {
        let rects = [
            (
                Part::Interface,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(500.0, 100.0)),
            ),
            (
                Part::Pane,
                Rect::from_min_max(pos2(0.0, 100.0), pos2(100.0, 500.0)),
            ),
        ];
        let at = |x, y, under| decide(Some(pos2(x, y)), under, &rects);
        assert_eq!(at(10.0, 10.0, Under::Free), Some(Part::Interface));
        assert_eq!(at(10.0, 300.0, Under::Free), Some(Part::Pane));
        assert_eq!(at(300.0, 300.0, Under::Free), Some(Part::Document));
        // A window lies over the page, a menu over the ribbon: the layer wins, never what is below.
        assert_eq!(at(300.0, 300.0, Under::Window), Some(Part::Windows));
        assert_eq!(at(10.0, 10.0, Under::Window), Some(Part::Windows));
        assert_eq!(at(10.0, 10.0, Under::Nobody), None);
        assert_eq!(at(300.0, 300.0, Under::Nobody), None);
        assert_eq!(at(300.0, 300.0, Under::Interface), Some(Part::Interface));
        // No pointer position (outside of the window): the document.
        assert_eq!(decide(None, Under::Free, &rects), Some(Part::Document));
        let _: Option<Pos2> = None;
    }

    /// One frame of a context with the given events and the panels drawn the way the application
    /// does it. Returns what the document was left with.
    fn frame(ctx: &egui::Context, events: Vec<Event>, under: Under, pointer: Pos2) -> DocumentZoom {
        let mut input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(600.0, 600.0))),
            ..Default::default()
        };
        input.events.insert(0, Event::PointerMoved(pointer));
        let mut left = DocumentZoom::default();
        let mut out = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            begin_frame(&ctx);
            left = take_input(&ctx, under, false, false);
            egui::Panel::top("bar").show(ui, |ui| {
                with_zoom(ui, Part::Interface, |ui| {
                    ui.label("bar");
                });
            });
            egui::Panel::left("pane").show(ui, |ui| {
                with_zoom(ui, Part::Pane, |ui| {
                    ui.label("pane");
                });
            });
        });
        out.textures_delta.clear();
        left
    }

    fn wheel(factor: f32) -> Vec<Event> {
        vec![Event::Zoom(factor)]
    }

    #[test]
    fn an_event_zooms_only_the_part_under_the_pointer() {
        let ctx = egui::Context::default();
        frame(&ctx, vec![], Under::Free, pos2(300.0, 300.0));
        frame(&ctx, vec![], Under::Free, pos2(300.0, 300.0));
        // Over the page: the document gets it, nothing else changes.
        let left = frame(&ctx, wheel(1.5), Under::Free, pos2(500.0, 500.0));
        assert!(left.delta > 1.4);
        assert_eq!(zoom(&ctx, Part::Interface), 1.0);
        assert_eq!(zoom(&ctx, Part::Windows), 1.0);
        // Over a window above the page: the windows only, the document gets nothing.
        let left = frame(&ctx, wheel(1.5), Under::Window, pos2(500.0, 500.0));
        assert_eq!(left, DocumentZoom::default());
        assert!(zoom(&ctx, Part::Windows) > 1.4);
        assert_eq!(zoom(&ctx, Part::Interface), 1.0);
        assert_eq!(zoom(&ctx, Part::Pane), 1.0);
        // Over the bar: the interface.
        frame(&ctx, wheel(0.5), Under::Free, pos2(300.0, 5.0));
        assert!(zoom(&ctx, Part::Interface) < 0.6);
        // Over a menu: nobody.
        let before = (zoom(&ctx, Part::Interface), zoom(&ctx, Part::Windows));
        frame(&ctx, wheel(2.0), Under::Nobody, pos2(300.0, 5.0));
        assert_eq!(
            before,
            (zoom(&ctx, Part::Interface), zoom(&ctx, Part::Windows))
        );
    }

    #[test]
    fn keys_follow_the_pointer_and_are_consumed() {
        let ctx = egui::Context::default();
        frame(&ctx, vec![], Under::Free, pos2(300.0, 300.0));
        let plus = || vec![key(Key::Plus, None, Modifiers::COMMAND)];
        frame(&ctx, plus(), Under::Window, pos2(300.0, 300.0));
        assert_eq!(zoom(&ctx, Part::Windows), 1.1);
        frame(&ctx, plus(), Under::Window, pos2(300.0, 300.0));
        assert_eq!(zoom(&ctx, Part::Windows), 1.2);
        frame(
            &ctx,
            vec![key(Key::Num0, None, Modifiers::COMMAND)],
            Under::Window,
            pos2(300.0, 300.0),
        );
        assert_eq!(zoom(&ctx, Part::Windows), 1.0);
        // Over the page the key goes to the document.
        let left = frame(&ctx, plus(), Under::Free, pos2(500.0, 500.0));
        assert_eq!(left.keys, (true, false, false));
        assert_eq!(zoom(&ctx, Part::Windows), 1.0);
        // A key that is consumed is not seen by the rest of the frame.
        let mut seen = true;
        let mut input = egui::RawInput {
            events: vec![key(Key::Plus, None, Modifiers::COMMAND)],
            ..Default::default()
        };
        input.events.insert(0, Event::PointerMoved(pos2(1.0, 1.0)));
        let mut out = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            begin_frame(&ctx);
            take_input(&ctx, Under::Window, false, false);
            seen = ctx.input(|i| zoom_keys(&i.events) != (false, false, false));
        });
        out.textures_delta.clear();
        assert!(!seen);
        // While a shortcut is captured the keys stay.
        let mut seen = false;
        let mut input = egui::RawInput {
            events: vec![key(Key::Plus, None, Modifiers::COMMAND)],
            ..Default::default()
        };
        input.events.insert(0, Event::PointerMoved(pos2(1.0, 1.0)));
        let before = zoom(&ctx, Part::Windows);
        let mut out = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            begin_frame(&ctx);
            take_input(&ctx, Under::Window, false, true);
            seen = ctx.input(|i| zoom_keys(&i.events) != (false, false, false));
        });
        out.textures_delta.clear();
        assert!(seen && zoom(&ctx, Part::Windows) == before);
    }

    #[test]
    fn the_style_of_the_context_is_restored_and_a_part_is_scaled() {
        let ctx = egui::Context::default();
        let body =
            |ctx: &egui::Context| ctx.global_style().text_styles[&egui::TextStyle::Body].size;
        let base = body(&ctx);
        set_zoom(&ctx, Part::Interface, 2.0);
        set_zoom(&ctx, Part::Pane, 0.5);
        let mut inside = (0.0, 0.0, 0.0, 0.0);
        let mut after_ui = 0.0;
        let mut out = egui::FullOutput::default();
        // The first frames of a context size their areas and ask for more frames; the later ones
        // must not be asked for by the change of the style.
        for _ in 0..4 {
            out.textures_delta.clear();
            out = ctx.run_ui(Default::default(), |ui| {
                let ctx = ui.ctx().clone();
                egui::Panel::top("a").show(ui, |ui| {
                    with_zoom(ui, Part::Interface, |ui| {
                        inside.0 = body(&ctx);
                        inside.1 = egui::TextStyle::Body.resolve(ui.style()).size;
                        inside.2 = factor(&ctx);
                    });
                });
                egui::Panel::left("b").show(ui, |ui| {
                    with_zoom(ui, Part::Pane, |_| inside.3 = body(&ctx));
                    after_ui = egui::TextStyle::Body.resolve(ui.style()).size;
                });
                assert_eq!(factor(&ctx), 1.0);
            });
        }
        out.textures_delta.clear();
        assert_eq!(inside, (2.0 * base, 2.0 * base, 2.0, 0.5 * base));
        // Nothing leaks into what is drawn later.
        assert_eq!(after_ui, base);
        assert_eq!(body(&ctx), base);
        // No repaint is asked for by the change of the style.
        assert!(
            out.viewport_output
                .values()
                .all(|v| v.repaint_delay > std::time::Duration::from_millis(500))
        );
    }

    #[test]
    fn content_fits_or_scrolls_at_every_zoom() {
        let ctx = egui::Context::default();
        for zoom in [0.5, 1.0, 2.0, 3.0] {
            let min = egui::vec2(200.0, 100.0) * zoom;
            let mut shown = None;
            for _ in 0..3 {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            Pos2::ZERO,
                            egui::vec2(220.0, 150.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            scrolling(ui, min, |ui| {
                                ui.set_min_size(min);
                                shown = Some(ui.min_rect().size());
                            });
                        });
                    },
                );
                out.textures_delta.clear();
            }
            // The content always has its whole size, the window only shows a part of it.
            let size = shown.unwrap();
            assert!(
                size.x >= min.x - 0.5 && size.y >= min.y - 0.5,
                "{zoom}: {size:?}"
            );
        }
    }
}
