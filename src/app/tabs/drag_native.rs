//! What dragging a tab over the screen asks the system for (#130): which window lies under the
//! pointer, whether the mouse still belongs to our window, and the small window with the name of the
//! tab that follows the pointer.
//!
//! egui draws that small window (an immediate viewport), but winit is not asked to show or move it:
//! it would give it a button on the taskbar (its *skip the taskbar* works only for a window that is
//! already shown) and reckon every position with the scale of the monitor the window is still on.

use crate::app::*;

/// The small window is there: elsewhere than on Windows a new window may take the focus, which ends
/// the drag, so only the cursor shows it there.
pub(super) const GHOST: bool = cfg!(windows);

#[cfg(not(windows))]
pub(super) fn window_under(_at: egui::Pos2) -> Option<isize> {
    None
}

#[cfg(not(windows))]
pub(super) fn mouse_lost(_window: isize) -> bool {
    false
}

#[cfg(windows)]
pub(super) use win::{Ghost, mouse_lost, window_under};

#[cfg(windows)]
mod win {
    use super::*;

    /// `HWND` as a number, like in `endsession.rs`.
    type Window = isize;

    /// `POINT` of windef.h.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn WindowFromPoint(point: Point) -> Window;
        fn GetAncestor(window: Window, flags: u32) -> Window;
        fn GetCapture() -> Window;
        fn GetWindowLongPtrW(window: Window, index: i32) -> isize;
        fn SetWindowLongPtrW(window: Window, index: i32, value: isize) -> isize;
        fn SetLayeredWindowAttributes(window: Window, key: u32, alpha: u8, flags: u32) -> i32;
        fn SetWindowPos(
            window: Window,
            after: Window,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            flags: u32,
        ) -> i32;
    }

    /// The top-level window on top at a point of the screen, 0 when there is none.
    pub(in crate::app::tabs) fn window_under(at: egui::Pos2) -> Option<isize> {
        const GA_ROOT: u32 = 2;
        let point = Point {
            x: at.x.round() as i32,
            y: at.y.round() as i32,
        };
        // SAFETY: the point is passed by value; no window (0) has no ancestor (0).
        Some(unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) })
    }

    /// The window had the mouse while a button was held and has it no more: the system took it away,
    /// and nobody will tell that the button was let go.
    pub(in crate::app::tabs) fn mouse_lost(window: Window) -> bool {
        // SAFETY: no arguments; the answer is about the windows of this thread, which draws them.
        window != 0 && unsafe { GetCapture() } != window
    }

    /// The window that follows the pointer.
    #[derive(Default)]
    pub(in crate::app::tabs) struct Ghost {
        /// `None`: not made yet.
        window: Option<isize>,
        /// Where it is; `None`: hidden.
        at: Option<egui::Pos2>,
    }

    impl Ghost {
        /// Draws the window with `name` in it and puts its corner at `at` (physical pixels), or
        /// hides it.
        pub fn show(
            &mut self,
            ctx: &egui::Context,
            name: &str,
            font: &egui::FontId,
            size: egui::Vec2,
            at: Option<egui::Pos2>,
        ) {
            let title = base_title();
            // It never changes: a change would be a command to winit, which would show the window.
            let builder = egui::ViewportBuilder::default()
                .with_title(&title)
                .with_inner_size(size)
                .with_decorations(false)
                .with_resizable(false)
                .with_active(false)
                .with_visible(false)
                .with_mouse_passthrough(true)
                .with_always_on_top();
            let before = self
                .window
                .is_none()
                .then(window_access::HiddenWindows::list);
            // Moved first: drawing may wait for the screen.
            self.put(at.filter(|_| self.at.is_some()));
            let id = egui::ViewportId::from_hash_of("dragged_tab");
            ctx.show_viewport_immediate(id, builder, |ui, _class| {
                let look = ui.visuals().widgets.active;
                let all = ui.ctx().content_rect();
                let painter = ui.painter();
                painter.rect_filled(all, 0.0, look.bg_fill);
                let (stroke, inside) = (look.bg_stroke, egui::StrokeKind::Inside);
                painter.rect_stroke(all, 0.0, stroke, inside);
                let color = look.fg_stroke.color;
                let align = egui::Align2::CENTER_CENTER;
                painter.text(all.center(), align, name, font.clone(), color);
            });
            if let Some(before) = before {
                // Not found: it stays hidden, and 0 keeps it from being looked for again.
                let window = before.handle_made_since(&title).unwrap_or(0);
                prepare(window);
                self.window = Some(window);
            }
            if at.is_some() && self.at.is_none() {
                self.put(at);
                // What was drawn into the hidden window may not be kept.
                ctx.request_repaint();
            }
        }

        fn put(&mut self, at: Option<egui::Pos2>) {
            const TOPMOST: isize = -1;
            const NO_SIZE: u32 = 0x0001;
            const NO_MOVE: u32 = 0x0002;
            const NO_ACTIVATE: u32 = 0x0010;
            const SHOW: u32 = 0x0040;
            const HIDE: u32 = 0x0080;

            let Some(window) = self.window.filter(|w| *w != 0 && at != self.at) else {
                return;
            };
            self.at = at;
            let pos = at.unwrap_or_default();
            let what = if at.is_some() { SHOW } else { HIDE | NO_MOVE };
            // SAFETY: the window belongs to this thread and lives as long as it is drawn; a handle
            // of a window that is gone is refused. TOPMOST is the value of HWND_TOPMOST.
            unsafe {
                SetWindowPos(
                    window,
                    TOPMOST,
                    pos.x.round() as i32,
                    pos.y.round() as i32,
                    0,
                    0,
                    what | NO_SIZE | NO_ACTIVATE,
                );
            }
        }
    }

    /// The window just made, still hidden: never active, not on the taskbar, a little transparent,
    /// and the mouse goes through it.
    fn prepare(window: isize) {
        const EX_STYLE: i32 = -20;
        const TRANSPARENT: isize = 0x0000_0020;
        const TOOL_WINDOW: isize = 0x0000_0080;
        const APP_WINDOW: isize = 0x0004_0000;
        const LAYERED: isize = 0x0008_0000;
        const NO_ACTIVATE: isize = 0x0800_0000;
        const USE_ALPHA: u32 = 2;

        if window == 0 {
            return;
        }
        // SAFETY: a window of this thread, and only its extended style is changed. A layered window
        // is not drawn by the system before its transparency is set.
        unsafe {
            let style = GetWindowLongPtrW(window, EX_STYLE) & !APP_WINDOW;
            let style = style | TRANSPARENT | TOOL_WINDOW | LAYERED | NO_ACTIVATE;
            SetWindowLongPtrW(window, EX_STYLE, style);
            SetLayeredWindowAttributes(window, 0, 235, USE_ALPHA);
        }
    }
}
