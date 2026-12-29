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

/// The monitor under the point `at` of the screen (physical pixels): the part windows can use, in
/// its own logical pixels, and how many physical ones each of them has. `info` and `window` are of
/// the window the point comes from; they answer where the system is not asked.
pub(in crate::app) fn under(
    at: egui::Pos2,
    info: &egui::ViewportInfo,
    window: isize,
) -> (Option<egui::Rect>, f32) {
    // Without a handle (not Windows, or no window at all) the system is not asked.
    let point = egui::Rect::from_min_size(at.floor(), egui::Vec2::splat(1.0));
    if window != 0
        && let Some(Monitor { area, scale }) = nearest(point)
    {
        let area = egui::Rect::from_min_max(area.min / scale, area.max / scale);
        return (Some(area), scale);
    }
    let scale = info.native_pixels_per_point.filter(|s| *s > 0.0);
    let scale = scale.unwrap_or(1.0);
    let area = info.monitor_size.and_then(|size| guessed(at / scale, size));
    (area, scale)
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
    if window == 0 {
        return None;
    }
    // SAFETY: a handle of a window that is gone gives the nearest monitor or null.
    let monitor = unsafe { win::MonitorFromWindow(window as _, win::MONITOR_DEFAULTTONEAREST) };
    win::work_area_of(monitor)
}

#[cfg(not(windows))]
fn work_area(_window: isize) -> Option<[i32; 4]> {
    None
}

/// A monitor in the physical pixels of the whole desktop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct Monitor {
    /// Without the taskbar.
    pub area: egui::Rect,
    /// Physical pixels per logical one.
    pub scale: f32,
}

/// The monitor that has most of `rect` (physical pixels), or the one nearest to it. `None` where
/// the system is not asked.
#[cfg(windows)]
pub(in crate::app) fn nearest(rect: egui::Rect) -> Option<Monitor> {
    let rect = win::Rect {
        left: rect.min.x as i32,
        top: rect.min.y as i32,
        right: rect.max.x as i32,
        bottom: rect.max.y as i32,
    };
    // SAFETY: `rect` is a RECT that outlives the call.
    let monitor = unsafe { win::MonitorFromRect(&raw const rect, win::MONITOR_DEFAULTTONEAREST) };
    let [left, top, right, bottom] = win::work_area_of(monitor)?;
    let at = |x: i32, y: i32| egui::pos2(x as f32, y as f32);
    Some(Monitor {
        area: egui::Rect::from_min_max(at(left, top), at(right, bottom)),
        scale: win::scale_of(monitor),
    })
}

#[cfg(not(windows))]
pub(in crate::app) fn nearest(_rect: egui::Rect) -> Option<Monitor> {
    None
}

/// Moves a window of this thread that is not shown yet: its corner to `pos`, its inside to `size`,
/// both in physical pixels. It stays hidden and in its place among the others.
#[cfg(windows)]
pub(in crate::app) fn put(window: isize, pos: egui::Pos2, size: egui::Vec2) {
    let (mut outer, mut inner) = (win::Rect::default(), win::Rect::default());
    // SAFETY: a handle that is no window is refused; both RECTs outlive the calls.
    unsafe {
        if win::GetWindowRect(window as _, &raw mut outer) == 0
            || win::GetClientRect(window as _, &raw mut inner) == 0
        {
            return;
        }
        let border = |outer: i32, inner: i32| (outer - inner).max(0);
        win::SetWindowPos(
            window,
            0,
            pos.x.round() as i32,
            pos.y.round() as i32,
            size.x.round() as i32 + border(outer.right - outer.left, inner.right),
            size.y.round() as i32 + border(outer.bottom - outer.top, inner.bottom),
            win::SWP_NOZORDER | win::SWP_NOACTIVATE,
        );
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    /// `RECT` of windef.h.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Rect {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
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
    pub const SWP_NOZORDER: u32 = 0x0004;
    pub const SWP_NOACTIVATE: u32 = 0x0010;
    pub const MONITOR_DEFAULTTONEAREST: u32 = 2;
    const MDT_EFFECTIVE_DPI: i32 = 0;

    #[link(name = "user32")]
    unsafe extern "system" {
        pub fn MonitorFromWindow(window: *mut c_void, flags: u32) -> *mut c_void;
        pub fn MonitorFromRect(rect: *const Rect, flags: u32) -> *mut c_void;
        pub fn GetWindowRect(window: *mut c_void, rect: *mut Rect) -> i32;
        pub fn GetClientRect(window: *mut c_void, rect: *mut Rect) -> i32;
        pub fn SetWindowPos(
            window: isize,
            after: isize,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            flags: u32,
        ) -> i32;
        fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
    }
    #[link(name = "shcore")]
    unsafe extern "system" {
        fn GetDpiForMonitor(monitor: *mut c_void, kind: i32, x: *mut u32, y: *mut u32) -> i32;
    }

    /// Left, top, right and bottom of the part without the taskbar.
    pub fn work_area_of(monitor: *mut c_void) -> Option<[i32; 4]> {
        let mut info = MonitorInfo {
            size: size_of::<MonitorInfo>() as u32,
            ..Default::default()
        };
        // SAFETY: null or a monitor that is gone is refused; `info` is a MONITORINFO that says its
        // own size and outlives the call.
        let known = unsafe { GetMonitorInfoW(monitor, &raw mut info) != 0 };
        let w = info.work;
        (known && w.right > w.left && w.bottom > w.top)
            .then_some([w.left, w.top, w.right, w.bottom])
    }

    pub fn scale_of(monitor: *mut c_void) -> f32 {
        let (mut x, mut y) = (0, 0);
        // SAFETY: null or a monitor that is gone is refused; both numbers outlive the call.
        let result =
            unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut x, &raw mut y) };
        if result == 0 && x > 0 {
            x as f32 / 96.0
        } else {
            1.0
        }
    }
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

    /// Whatever is asked for, the answer is a monitor that exists.
    #[test]
    fn the_nearest_monitor_is_a_real_one() {
        for x in [0.0, -99_000.0, 99_000.0, f32::NAN, f32::INFINITY] {
            let rect = Rect::from_min_size(pos2(x, 0.0), vec2(800.0, 32.0));
            if let Some(monitor) = nearest(rect) {
                assert!(monitor.area.is_positive() && monitor.scale >= 0.5);
            }
        }
    }

    #[test]
    fn a_point_of_the_screen_is_on_the_monitor_under_it() {
        // Two monitors of 1920 x 1080 physical pixels at 150 %.
        let info = egui::ViewportInfo {
            monitor_size: Some(vec2(1280.0, 720.0)),
            native_pixels_per_point: Some(1.5),
            ..Default::default()
        };
        let second = Rect::from_min_size(pos2(1280.0, 0.0), vec2(1280.0, 720.0));
        assert_eq!(under(pos2(2000.0, 100.0), &info, 0), (Some(second), 1.5));
        let unknown = egui::ViewportInfo::default();
        assert_eq!(under(pos2(5.0, 5.0), &unknown, 0), (None, 1.0));
    }
}
