//! What is decided about the windows without a window.

use super::*;
use egui::{Rect, ViewportCommand as Cmd, pos2, vec2};

const A: WinId = WinId(1);
const B: WinId = WinId(2);

#[test]
fn a_window_without_tabs_goes_unless_it_is_the_only_one() {
    assert_eq!(settle(&[(WinId::ROOT, 0, 0)]), None);
    assert_eq!(settle(&[(WinId::ROOT, 1, 1), (A, 2, 2)]), None);
    let gone = settle(&[(WinId::ROOT, 1, 1), (A, 2, 2), (B, 0, 3)]);
    assert_eq!(gone, Some(Settle::Remove(B)));
}

#[test]
fn the_first_window_takes_over_the_one_used_last() {
    let used = |a, b| settle(&[(WinId::ROOT, 0, 9), (A, 1, a), (B, 1, b)]);
    assert_eq!(used(3, 4), Some(Settle::TakeOver(B)));
    assert_eq!(used(4, 3), Some(Settle::TakeOver(A)));
    // An empty one is no help: it goes first, and the last one stays without tabs.
    let empty = settle(&[(WinId::ROOT, 0, 9), (A, 0, 1)]);
    assert_eq!(empty, Some(Settle::Remove(A)));
}

const FRAME: egui::Vec2 = vec2(16.0, 40.0);

fn monitor() -> Rect {
    Rect::from_min_size(pos2(0.0, 0.0), vec2(1920.0, 1040.0))
}

fn outer((pos, size): (egui::Pos2, egui::Vec2)) -> Rect {
    Rect::from_min_size(pos, size + FRAME)
}

#[test]
fn a_new_window_is_a_step_from_the_one_it_came_from() {
    let from = Rect::from_min_size(pos2(100.0, 100.0), vec2(1016.0, 690.0));
    let size = from.size() - FRAME;
    let (pos, same) = placed(from, size, FRAME, Some(monitor()));
    assert_eq!((pos, same), (from.min + STEP, size));
    // Nothing is known of the monitor.
    assert_eq!(placed(from, size, FRAME, None), (from.min + STEP, size));
}

#[test]
fn a_new_window_does_not_leave_the_monitor() {
    let left = Rect::from_min_size(pos2(-1920.0, 0.0), vec2(1920.0, 1040.0));
    for screen in [monitor(), left] {
        for (x, y) in [(0.0, 0.0), (900.0, 400.0), (1800.0, 900.0), (-300.0, -50.0)] {
            for size in [
                vec2(500.0, 300.0),
                vec2(1000.0, 650.0),
                vec2(1904.0, 1000.0),
            ] {
                let from = Rect::from_min_size(screen.min + vec2(x, y), size + FRAME);
                let new = placed(from, size, FRAME, Some(screen));
                assert!(screen.contains_rect(outer(new)), "{from:?} -> {new:?}");
                assert!(new.1.x >= MIN_SIZE.x && new.1.y >= MIN_SIZE.y, "{new:?}");
            }
        }
    }
    // As large as the monitor: a little smaller, so that the other one is still seen.
    let new = placed(monitor(), monitor().size() - FRAME, FRAME, Some(monitor()));
    assert_eq!(new.0, pos2(40.0, 40.0));
    assert_eq!(outer(new).max, monitor().max);
}

#[test]
fn a_window_larger_than_the_monitor_starts_at_its_corner() {
    let small = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 200.0));
    let (pos, size) = placed(small, vec2(900.0, 700.0), FRAME, Some(small));
    assert_eq!((pos, size), (small.min, MIN_SIZE));
}

fn native() -> NativeState {
    NativeState {
        normal: Some((Some([200.0, 100.0]), [800.0, 600.0])),
        ..Default::default()
    }
}

#[test]
fn the_first_window_goes_where_the_other_one_was() {
    let root = egui::ViewportInfo::default();
    assert_eq!(
        become_commands(&native(), &root, false, false),
        [
            Cmd::OuterPosition(pos2(200.0, 100.0)),
            Cmd::InnerSize(vec2(800.0, 600.0)),
        ]
    );
    // Not drawn yet: nothing is known.
    assert!(become_commands(&NativeState::default(), &root, false, false).is_empty());
}

#[test]
fn the_position_counts_in_the_pixels_of_the_monitor() {
    let from = NativeState {
        scale: Some(1.5),
        ..native()
    };
    let root = egui::ViewportInfo {
        native_pixels_per_point: Some(1.0),
        ..Default::default()
    };
    let commands = become_commands(&from, &root, false, false);
    assert_eq!(commands[0], Cmd::OuterPosition(pos2(300.0, 150.0)));
}

#[test]
fn maximized_and_full_screen_are_taken_over() {
    let from = NativeState {
        maximized: true,
        ..native()
    };
    let root = egui::ViewportInfo {
        minimized: Some(true),
        maximized: Some(true),
        ..Default::default()
    };
    let commands = become_commands(&from, &root, true, false);
    assert_eq!(commands[0], Cmd::Minimized(false));
    assert_eq!(commands[1], Cmd::Fullscreen(false));
    assert_eq!(commands[2], Cmd::Maximized(false));
    assert_eq!(commands.last(), Some(&Cmd::Maximized(true)));
    // The other one was on the whole screen: last, so that leaving it goes back to the size.
    let commands = become_commands(&native(), &egui::ViewportInfo::default(), false, true);
    assert_eq!(commands.last(), Some(&Cmd::Fullscreen(true)));
    let commands = become_commands(&native(), &egui::ViewportInfo::default(), true, true);
    assert!(!commands.iter().any(|c| matches!(c, Cmd::Fullscreen(_))));
}

#[test]
fn a_tool_window_with_the_focus_is_no_main_window() {
    let ids = || [WinId::ROOT, A, B].into_iter();
    let tool = egui::ViewportId::from_hash_of("print");
    assert_eq!(focused_now(ids(), |v| v == A.viewport()), Some(A));
    assert_eq!(focused_now(ids(), |v| v == tool), None);
}

#[test]
fn a_state_swapped_in_goes_back_whole() {
    let mut win = WindowState::new(WinId::ROOT);
    win.find_input = "root".into();
    let mut others = vec![WindowState::new(A), WindowState::new(B)];
    others[1].find_input = "b".into();
    let names = |win: &WindowState, others: &[WindowState]| {
        let mut all: Vec<(WinId, String)> = std::iter::once(win)
            .chain(others)
            .map(|w| (w.id, w.find_input.clone()))
            .collect();
        all.sort();
        all
    };
    let before = names(&win, &others);
    // From one to another and back, not always over the first one.
    for id in [B, A, WinId::ROOT, B, WinId::ROOT] {
        assert!(swap_in(&mut win, &mut others, id));
        assert_eq!(win.id, id);
        assert_eq!(names(&win, &others), before);
    }
    assert_eq!(win.find_input, "root");
    assert!(!swap_in(&mut win, &mut others, WinId(7)));
    assert_eq!(win.id, WinId::ROOT);
}

/// Runs `f` as a frame of the window `id`.
fn frame<R>(ctx: &egui::Context, id: WinId, mut f: impl FnMut(&mut egui::Ui) -> R) -> R {
    let viewport = id.viewport();
    let input = egui::RawInput {
        viewport_id: viewport,
        viewports: std::iter::once((viewport, egui::ViewportInfo::default())).collect(),
        ..Default::default()
    };
    let mut out = None;
    let output = ctx.run_ui(input, |ui| out = Some(f(ui)));
    output.drop_without_applying_deltas();
    out.expect("the frame ran")
}

/// `Context::data` is one for all windows: what belongs to one of them must not be found in
/// another one.
#[test]
fn what_is_kept_in_the_context_is_kept_for_each_window() {
    let ctx = egui::Context::default();
    let id = |w| frame(&ctx, w, |ui| window_state::window_id(ui.ctx(), "x"));
    assert_eq!(id(A), id(A));
    assert_ne!(id(A), id(B));

    let part = uizoom::Part::Pane;
    let all = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0));
    frame(&ctx, A, |ui| uizoom::note_rect(ui.ctx(), part, all));
    let target = |w| {
        frame(&ctx, w, |ui| {
            uizoom::begin_frame(ui.ctx());
            uizoom::take_input(ui.ctx(), uizoom::Under::Free, false, false);
            uizoom::document_is_target(ui.ctx())
        })
    };
    // Without a pointer it is the document; what counts is that the decision of one window is not
    // the one of another.
    assert!(target(A));
    assert!(!frame(&ctx, B, |ui| uizoom::document_is_target(ui.ctx())));
    // The zooms are common.
    frame(&ctx, A, |ui| uizoom::set_zoom(ui.ctx(), part, 1.5));
    assert_eq!(frame(&ctx, B, |ui| uizoom::zoom(ui.ctx(), part)), 1.5);
}
