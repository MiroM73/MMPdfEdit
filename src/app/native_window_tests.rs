//! Tool windows in headless frames.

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
fn zoom_frame(ctx: &egui::Context, win: &mut ToolWindow, events: Vec<egui::Event>) -> (f32, bool) {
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
        let base = egui::Context::default().global_style().text_styles[&egui::TextStyle::Body].size;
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

#[test]
fn a_window_belongs_to_the_one_it_was_opened_from() {
    let mut w = ToolWindow::new("owned");
    w.open();
    assert_eq!(w.owner(), None);
    w.open_from(WinId(1), false);
    assert_eq!(w.owner(), Some(WinId(1)));
    // In the middle of a job it only comes to the front.
    w.open_from(WinId(2), true);
    assert_eq!(w.owner(), Some(WinId(1)));
    // What it does after it was closed is still for that window.
    w.close();
    assert_eq!(w.owner(), Some(WinId(1)));
    w.open_from(WinId(2), false);
    assert_eq!(w.owner(), Some(WinId(2)));
}

#[test]
fn every_window_has_the_same_icon() {
    assert!(Arc::ptr_eq(&window_icon(), &window_icon()));
}
