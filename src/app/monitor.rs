//! Where a further main window may go: the part of a monitor that windows can use.

use eframe::egui;

/// The monitor the window with the handle `window` is on, without the taskbar, in logical pixels.
/// Where the system is not asked (not Windows, or it gave no answer) the monitor is worked out
/// from its size, as if all of them were equally large.
pub(in crate::app) fn area(info: &egui::ViewportInfo, window: isize) -> Option<egui::Rect> {
    let scale = info.native_pixels_per_point.filter(|s| *s > 0.0);
    if let Some([left, top, right, bottom]) = work_area(window) {
        let at = |x: i32, y: i32| egui::pos2(x as f32, y as f32) / scale.unwrap_or(1.0);
        return Some(egui::Rect::from_min_max(at(left, top), at(right, bottom)));
    }
    guessed(info.outer_rect?.center(), info.monitor_size?)
}

/// The monitor `at` lies on when every monitor has `size` and the first one starts at zero.
fn guessed(at: egui::Pos2, size: egui::Vec2) -> Option<egui::Rect> {
    if size.x < 1.0 || size.y < 1.0 {
        return None;
    }
    let min = egui::pos2(
        (at.x / size.x).floor() * size.x,
        (at.y / size.y).floor() * size.y,
    );
    Some(egui::Rect::from_min_size(min, size))
}

/// Left, top, right and bottom in physical pixels; `None` without a window.
#[cfg(windows)]
fn work_area(window: isize) -> Option<[i32; 4]> {
    use std::ffi::c_void;

    /// `RECT` of windef.h.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    /// `MONITORINFO` of winuser.h.
    #[repr(C)]
    #[derive(Default)]
    struct MonitorInfo {
        size: u32,
        monitor: Rect,
        work: Rect,
        flags: u32,
    }
    const MONITOR_DEFAULTTONEAREST: u32 = 2;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MonitorFromWindow(window: *mut c_void, flags: u32) -> *mut c_void;
        fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
    }

    if window == 0 {
        return None;
    }
    let mut info = MonitorInfo {
        size: size_of::<MonitorInfo>() as u32,
        ..Default::default()
    };
    // SAFETY: a handle of a window that is gone gives the nearest monitor or null, which the second
    // call refuses; `info` is a MONITORINFO that says its own size and outlives the call.
    let known = unsafe {
        let monitor = MonitorFromWindow(window as *mut c_void, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &raw mut info) != 0
    };
    let w = info.work;
    (known && w.right > w.left && w.bottom > w.top).then_some([w.left, w.top, w.right, w.bottom])
}

#[cfg(not(windows))]
fn work_area(_window: isize) -> Option<[i32; 4]> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect, pos2, vec2};

    #[test]
    fn the_monitor_is_guessed_from_its_size() {
        let size = vec2(1920.0, 1080.0);
        let at = |x, y| guessed(pos2(x, y), size).map(|r| r.min);
        assert_eq!(at(100.0, 100.0), Some(pos2(0.0, 0.0)));
        assert_eq!(at(2000.0, 100.0), Some(pos2(1920.0, 0.0)));
        // A monitor on the left has negative coordinates.
        assert_eq!(at(-10.0, 100.0), Some(pos2(-1920.0, 0.0)));
        assert_eq!(guessed(pos2(0.0, 0.0), vec2(0.0, 0.0)), None);
    }

    #[test]
    fn without_a_window_the_size_the_backend_gives_counts() {
        let info = egui::ViewportInfo {
            outer_rect: Some(Rect::from_min_size(pos2(20.0, 20.0), vec2(300.0, 200.0))),
            monitor_size: Some(vec2(800.0, 600.0)),
            ..Default::default()
        };
        let expected = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        assert_eq!(area(&info, 0), Some(expected));
        assert_eq!(area(&egui::ViewportInfo::default(), 0), None);
    }
}
