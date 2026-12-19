//! A press on the track of a vertical scroll bar, above or below the handle, turns one page (#174).
//!
//! egui's `ScrollArea` centres the handle under the pointer when the bar is pressed beside the
//! handle, so in a long document one click skips hundreds of pages. This module registers two
//! interaction areas (above and below the handle) **over** the bar after the scroll area is shown:
//! widgets registered later are on top in egui's hit test, so the bar never gets a press on the
//! track, while the handle itself stays egui's (a drag of the handle works as before).
//!
//! The geometry (`vertical_bar`, `areas`, `side_of`) is pure and takes only numbers and rects, so
//! other programs can take this file over as it is; `page_press` is the only part that touches egui
//! input. Known cost: the bar below an own area is not "hovered" for egui, so `track_style` makes
//! the bar look the same hovered or not (full width, no hover opacity step) instead of flickering.

use eframe::egui;

/// Delay before a held press repeats, and the period of the repeat (seconds).
const REPEAT_DELAY: f64 = 0.4;
const REPEAT_PERIOD: f64 = 0.1;

/// On which side of the handle the track was pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Above the handle: one page back.
    Above,
    /// Below the handle: one page forward.
    Below,
}

impl Side {
    /// The step of Previous / Next Page.
    pub fn delta(self) -> isize {
        match self {
            Side::Above => -1,
            Side::Below => 1,
        }
    }
}

/// What the geometry of egui's bar depends on, from `ui.spacing().scroll`.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub bar_width: f32,
    pub outer_margin: f32,
    pub handle_min_length: f32,
}

impl Metrics {
    pub fn of(style: &egui::style::ScrollStyle) -> Self {
        Self {
            bar_width: style.bar_width,
            outer_margin: style.bar_outer_margin,
            handle_min_length: style.handle_min_length,
        }
    }
}

/// Where the vertical bar and its handle are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    /// The whole track: the bar's x range, the viewport's y range.
    pub track: egui::Rect,
    /// The handle's y range.
    pub handle: egui::Rangef,
}

/// The vertical bar as egui's `ScrollArea` places it (`scroll_area.rs`, bars loop), `None` when the
/// content fits and there is no bar.
///
/// `outer`: the rect of the scroll area; `clip_max_x`: right edge of the clip rect; `inner`: where
/// the content is (`ScrollAreaOutput::inner_rect`); `content_h`: the content height; `offset_y`: the
/// scroll offset.
pub fn vertical_bar(
    outer: egui::Rect,
    clip_max_x: f32,
    inner: egui::Rect,
    content_h: f32,
    offset_y: f32,
    m: &Metrics,
) -> Option<Bar> {
    if content_h <= inner.height() || inner.height() <= 0.0 {
        return None;
    }
    // egui moves a bar that would be outside of the clip rect.
    let max_x = outer.max.x.min(clip_max_x) - m.outer_margin;
    let track = egui::Rect::from_min_max(
        egui::pos2(max_x - m.bar_width, inner.min.y),
        egui::pos2(max_x, inner.max.y),
    );
    let len = inner.height();
    let size = (inner.height() / content_h * len).max(m.handle_min_length);
    let max_offset = content_h - inner.height();
    let t = (offset_y / max_offset).clamp(0.0, 1.0);
    let start = track.min.y + t * (len - size).max(0.0);
    Some(Bar {
        track,
        handle: egui::Rangef::new(start, start + size),
    })
}

/// The track above and below the handle; `reserve_bottom` keeps the corner of a horizontal bar free.
pub fn areas(bar: &Bar, reserve_bottom: f32) -> [Option<egui::Rect>; 2] {
    let bottom = bar.track.max.y - reserve_bottom;
    let above = (bar.handle.min > bar.track.min.y).then(|| {
        egui::Rect::from_min_max(bar.track.min, egui::pos2(bar.track.max.x, bar.handle.min))
    });
    let below = (bar.handle.max < bottom).then(|| {
        egui::Rect::from_min_max(
            egui::pos2(bar.track.min.x, bar.handle.max),
            egui::pos2(bar.track.max.x, bottom),
        )
    });
    [above, below]
}

/// Which side of the handle a point is on (`None` on the handle).
pub fn side_of(handle: egui::Rangef, y: f32) -> Option<Side> {
    if y < handle.min {
        Some(Side::Above)
    } else if y > handle.max {
        Some(Side::Below)
    } else {
        None
    }
}

/// The scroll style for the view with a paging track: the bar does not grow or change opacity on
/// hover, because the areas on top of it take the hover from egui's bar.
pub fn track_style(style: &mut egui::style::ScrollStyle) {
    style.floating_width = style.bar_width;
    style.interact_background_opacity = style.active_background_opacity;
    style.interact_handle_opacity = style.active_handle_opacity;
}

/// Registers the two areas over the track and returns the side of a new press, or of a repeat while
/// the button is held (after a delay, until the handle reaches the pointer). `id` must be unique per
/// scroll area (document and slot).
pub fn page_press(ui: &egui::Ui, id: egui::Id, bar: &Bar, reserve_bottom: f32) -> Option<Side> {
    let now = ui.input(|i| i.time);
    let key = id.with("next");
    let mut fired = None;
    let mut held = false;
    for (side, rect) in [Side::Above, Side::Below]
        .into_iter()
        .zip(areas(bar, reserve_bottom))
    {
        let Some(rect) = rect else { continue };
        let response = ui.interact(rect, id.with(side as u8), egui::Sense::click_and_drag());
        if !response.is_pointer_button_down_on() {
            continue;
        }
        held = true;
        let pressed = ui.input(|i| i.pointer.primary_pressed());
        let next: Option<f64> = ui.data(|d| d.get_temp(key));
        let over = ui
            .input(|i| i.pointer.latest_pos())
            .is_some_and(|p| rect.contains(p) && side_of(bar.handle, p.y) == Some(side));
        let due = if pressed {
            Some(now + REPEAT_DELAY)
        } else if over && next.is_some_and(|n| now >= n) {
            Some(now + REPEAT_PERIOD)
        } else {
            None
        };
        if let Some(due) = due {
            fired = Some(side);
            ui.data_mut(|d| d.insert_temp(key, due));
            ui.request_repaint_after(std::time::Duration::from_secs_f64(due - now));
        } else if over && let Some(n) = next {
            ui.request_repaint_after(std::time::Duration::from_secs_f64((n - now).max(0.0)));
        }
    }
    if !held {
        ui.data_mut(|d| d.remove::<f64>(key));
    }
    fired
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: Metrics = Metrics {
        bar_width: 10.0,
        outer_margin: 0.0,
        handle_min_length: 12.0,
    };

    fn inner() -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(0.0, 20.0), egui::vec2(400.0, 500.0))
    }

    fn bar(content_h: f32, offset: f32) -> Option<Bar> {
        vertical_bar(inner(), 400.0, inner(), content_h, offset, &M)
    }

    #[test]
    fn content_that_fits_has_no_bar() {
        assert!(bar(500.0, 0.0).is_none());
        assert!(bar(300.0, 0.0).is_none());
    }

    #[test]
    fn handle_follows_the_offset() {
        // Content twice the viewport: the handle is half of the track.
        let top = bar(1000.0, 0.0).unwrap();
        assert_eq!(top.track.x_range(), egui::Rangef::new(390.0, 400.0));
        assert_eq!((top.handle.min, top.handle.max), (20.0, 270.0));
        let mid = bar(1000.0, 250.0).unwrap();
        assert_eq!((mid.handle.min, mid.handle.max), (145.0, 395.0));
        let end = bar(1000.0, 500.0).unwrap();
        assert_eq!((end.handle.min, end.handle.max), (270.0, 520.0));
        // A rubber-banded offset stays in the track.
        let over = bar(1000.0, 900.0).unwrap();
        assert_eq!(over.handle.max, 520.0);
    }

    #[test]
    fn a_very_long_document_has_a_handle_of_the_minimum_length() {
        let b = bar(5_000_000.0, 0.0).unwrap();
        assert_eq!(b.handle.max - b.handle.min, 12.0);
        let end = bar(5_000_000.0, 5_000_000.0 - 500.0).unwrap();
        assert_eq!(end.handle.max, 520.0);
    }

    #[test]
    fn the_bar_follows_the_clip_rect_and_the_margin() {
        let m = Metrics {
            outer_margin: 2.0,
            ..M
        };
        let b = vertical_bar(inner(), 380.0, inner(), 1000.0, 0.0, &m).unwrap();
        assert_eq!(b.track.x_range(), egui::Rangef::new(368.0, 378.0));
    }

    #[test]
    fn areas_lie_above_and_below_the_handle() {
        let mid = bar(1000.0, 250.0).unwrap();
        let [above, below] = areas(&mid, 0.0);
        let (above, below) = (above.unwrap(), below.unwrap());
        assert_eq!((above.min.y, above.max.y), (20.0, 145.0));
        assert_eq!((below.min.y, below.max.y), (395.0, 520.0));
        assert_eq!(above.x_range(), mid.track.x_range());
        // At the ends one side has no area (a click there does nothing more).
        let [a, b] = areas(&bar(1000.0, 0.0).unwrap(), 0.0);
        assert!(a.is_none() && b.is_some());
        let [a, b] = areas(&bar(1000.0, 500.0).unwrap(), 0.0);
        assert!(a.is_some() && b.is_none());
        // The corner of a horizontal bar stays free.
        let [_, b] = areas(&bar(1000.0, 250.0).unwrap(), 14.0);
        assert_eq!(b.unwrap().max.y, 506.0);
    }

    #[test]
    fn side_of_a_point() {
        let h = egui::Rangef::new(100.0, 200.0);
        assert_eq!(side_of(h, 50.0), Some(Side::Above));
        assert_eq!(side_of(h, 150.0), None);
        assert_eq!(side_of(h, 250.0), Some(Side::Below));
        assert_eq!(Side::Above.delta(), -1);
        assert_eq!(Side::Below.delta(), 1);
    }

    // ---- with egui running frames ----

    struct Harness {
        ctx: egui::Context,
        time: f64,
        pointer: egui::Pos2,
    }

    struct Frame {
        pressed: Option<Side>,
        offset: f32,
        bar: Option<Bar>,
    }

    impl Harness {
        fn new() -> Self {
            Self {
                ctx: egui::Context::default(),
                time: 0.0,
                pointer: egui::pos2(0.0, 0.0),
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>, offset: Option<f32>) -> Frame {
            self.time += 0.016;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 400.0),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut result = None;
            let mut output = self.ctx.run_ui(input, |ui| {
                let mut style = ui.style().spacing.scroll;
                track_style(&mut style);
                ui.style_mut().spacing.scroll = style;
                let outer = ui.available_rect_before_wrap();
                let mut area = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .id_salt("test_area");
                if let Some(y) = offset {
                    area = area.vertical_scroll_offset(y);
                }
                let out = area.show_viewport(ui, |ui, _| {
                    ui.allocate_exact_size(egui::vec2(100.0, 4000.0), egui::Sense::hover());
                });
                let off = out.state.clamped_offset().y;
                let bar = vertical_bar(
                    outer,
                    ui.clip_rect().max.x,
                    out.inner_rect,
                    out.content_size.y,
                    off,
                    &Metrics::of(&ui.spacing().scroll),
                );
                let pressed =
                    bar.and_then(|b| page_press(ui, ui.scope_id().with("track"), &b, 0.0));
                result = Some(Frame {
                    pressed,
                    offset: off,
                    bar,
                });
            });
            output.textures_delta.clear();
            result.unwrap()
        }

        fn idle(&mut self, n: usize) -> Frame {
            let mut last = None;
            for _ in 0..n {
                last = Some(self.frame(vec![], None));
            }
            last.unwrap()
        }

        fn move_to(&mut self, pos: egui::Pos2) -> Frame {
            self.pointer = pos;
            self.frame(vec![egui::Event::PointerMoved(pos)], None)
        }

        fn button(&mut self, pressed: bool) -> Frame {
            self.frame(
                vec![egui::Event::PointerButton {
                    pos: self.pointer,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }],
                None,
            )
        }
    }

    #[test]
    fn a_press_on_the_track_pages_and_leaves_the_offset_alone() {
        let mut h = Harness::new();
        h.frame(vec![], Some(1000.0));
        let f = h.idle(4);
        let bar = f.bar.expect("a bar");
        assert!((f.offset - 1000.0).abs() < 0.5);
        // Below the handle.
        let x = bar.track.center().x;
        h.move_to(egui::pos2(x, bar.handle.max + 30.0));
        let down = h.button(true);
        assert_eq!(down.pressed, Some(Side::Below));
        assert!((down.offset - 1000.0).abs() < 0.5, "offset {}", down.offset);
        let held = h.idle(3);
        assert_eq!(held.pressed, None, "no repeat before the delay");
        assert!((held.offset - 1000.0).abs() < 0.5);
        h.button(false);
        // Above the handle.
        h.move_to(egui::pos2(x, bar.handle.min - 30.0));
        let down = h.button(true);
        assert_eq!(down.pressed, Some(Side::Above));
        assert!((down.offset - 1000.0).abs() < 0.5);
        h.button(false);
    }

    #[test]
    fn a_held_press_repeats_after_the_delay() {
        let mut h = Harness::new();
        h.frame(vec![], Some(1000.0));
        let bar = h.idle(4).bar.unwrap();
        h.move_to(egui::pos2(bar.track.center().x, bar.handle.max + 30.0));
        assert_eq!(h.button(true).pressed, Some(Side::Below));
        let mut repeats = 0;
        for _ in 0..60 {
            if h.frame(vec![], None).pressed.is_some() {
                repeats += 1;
            }
        }
        // 0.96 s held: the first repeat after 0.4 s, then every 0.1 s.
        assert!((4..=7).contains(&repeats), "repeats {repeats}");
    }

    #[test]
    fn dragging_the_handle_still_scrolls_and_does_not_page() {
        let mut h = Harness::new();
        h.frame(vec![], Some(1000.0));
        let f = h.idle(4);
        let bar = f.bar.unwrap();
        let x = bar.track.center().x;
        let start = egui::pos2(x, bar.handle.center());
        h.move_to(start);
        let down = h.button(true);
        assert_eq!(down.pressed, None);
        // Far into the area below the handle while the button is down.
        let mut last = None;
        for step in 1..=10 {
            last = Some(h.move_to(egui::pos2(x, start.y + 20.0 * step as f32)));
            assert_eq!(last.as_ref().unwrap().pressed, None);
        }
        let held = h.idle(40);
        assert_eq!(held.pressed, None, "a drag never repeats a page turn");
        assert!(
            last.unwrap().offset > 1100.0,
            "the handle drag scrolls the area"
        );
        h.button(false);
    }

    #[test]
    fn a_press_on_the_handle_does_not_page() {
        let mut h = Harness::new();
        let bar = h.idle(5).bar.unwrap();
        h.move_to(egui::pos2(bar.track.center().x, bar.handle.center()));
        assert_eq!(h.button(true).pressed, None);
    }
}
