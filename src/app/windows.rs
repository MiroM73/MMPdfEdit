//! The main windows of the program (#130). The first one is the root viewport of eframe; every
//! further one is an immediate viewport drawn from the frame of the root, so all of them share one
//! `App`, one worker and one list of tabs.
//!
//! `App::win` is the current window: while a window is drawn it is that one, at any other time the
//! main window that had the focus last. [`App::in_window`] is the one way to work with another one.
//! What would change the windows themselves (a tab moves, a window closes, one comes to the front)
//! is only noted while they are drawn and carried out afterwards ([`App::after_drawing`]).

use crate::app::window_state::{TabKey, WinId, WindowState, tabs_of};
use crate::app::*;
use std::sync::atomic::{AtomicU32, Ordering};

mod session;

/// A new window is this far right of and below the one it came from.
pub(in crate::app) const STEP: egui::Vec2 = egui::vec2(40.0, 40.0);
/// The size of a new window when the one it came from is maximized or on the whole screen.
pub(in crate::app) const DEFAULT_SIZE: egui::Vec2 = egui::vec2(1000.0, 650.0);
/// The least size, the same as of the first window (`main.rs`).
const MIN_SIZE: egui::Vec2 = egui::vec2(500.0, 300.0);

/// All main windows but the current one, and what is to be done with them.
pub(in crate::app) struct Windows {
    others: Vec<WindowState>,
    /// The main window that had the focus last: files of other processes, tool windows and dialogs
    /// belong to it. A tool window with the focus does not change it.
    pub focused: WinId,
    /// A window is being drawn: it stays the current one until it is done.
    drawing: bool,
    /// The backend can open windows (`Context::embed_viewports` is off).
    pub native: bool,
    requests: Vec<Request>,
    /// Bring this window to the front.
    raise: Option<WinId>,
    /// The tab being dragged, for the windows it is dragged over.
    pub carried: Option<tabs::Carried>,
    /// The further windows whose request to close was seen in the last frame. It stays in the input
    /// until the window is drawn, which a minimized one is not.
    close_seen: Vec<WinId>,
    /// A window went; its OS window ends with the next frame that is drawn.
    pub gone: bool,
    /// The window the threads of the worker wake (`note_wake`).
    pub wake: Arc<AtomicU32>,
    last_id: u32,
    uses: u64,
    /// Windows of the last session are being made: the one used last comes to the front when all
    /// of them are shown.
    restoring: bool,
}

impl Windows {
    pub fn new() -> Self {
        Self {
            others: Vec::new(),
            focused: WinId::ROOT,
            drawing: false,
            native: false,
            requests: Vec::new(),
            raise: None,
            carried: None,
            close_seen: Vec::new(),
            gone: false,
            wake: Arc::default(),
            last_id: 0,
            uses: 0,
            restoring: false,
        }
    }

    /// The program has one window only.
    pub fn single(&self) -> bool {
        self.others.is_empty()
    }
}

/// What a window asked for while it was drawn: the tab goes to another place.
struct Request(TabKey, Goal);

/// Where a tab goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) enum Goal {
    /// A new window next to the one the tab is in.
    NewWindow,
    /// A new window with its title bar at this point of the screen (physical pixels; `None`: not
    /// known). The only tab of a window takes its window there.
    Under(Option<egui::Pos2>),
    /// This window: the tab becomes the one with this number in its strip, `None`: the last one.
    Window(WinId, Option<usize>),
}

/// The OS window of a main window.
#[derive(Default)]
pub(in crate::app) struct NativeState {
    /// The inner size it was opened with. Fixed: a builder that changes between frames changes the
    /// open window.
    opened_at: Option<egui::Vec2>,
    /// It was made (hidden) and shown.
    shown: bool,
    /// Not made yet, or made just now: it goes to `normal`.
    to_place: bool,
    /// Where it is and how large, when neither maximized nor on the whole screen.
    normal: Option<(Option<[f32; 2]>, [f32; 2])>,
    maximized: bool,
    /// Physical pixels per logical one on its monitor, when `normal` was noted.
    scale: Option<f32>,
    /// Its controls for screen readers (#144).
    #[cfg(windows)]
    access: Option<window_access::WindowAccess>,
}

impl NativeState {
    /// A window to be made with its corner at `pos` in physical pixels (`None`: the system chooses)
    /// and with an inner size in logical ones. The system makes it hidden where it likes, then it is
    /// moved ([`App::place_made`]): only then the scale is known that positions are reckoned with.
    fn to_be_made(pos: Option<egui::Pos2>, size: egui::Vec2, maximized: bool) -> Self {
        Self {
            opened_at: Some(size),
            normal: Some((pos.map(Into::into), size.into())),
            // The position is in physical pixels.
            scale: Some(1.0),
            maximized,
            to_place: true,
            ..Default::default()
        }
    }

    /// Its corner in physical pixels, also before it is made.
    pub fn corner(&self) -> Option<egui::Pos2> {
        let pos = self.normal?.0?;
        Some(egui::Pos2::from(pos) * self.scale.unwrap_or(1.0))
    }
}

/// What has to happen with windows without tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Settle {
    /// The window goes.
    Remove(WinId),
    /// The first window has no tabs: it takes over those of this one, which goes. (The end of the
    /// first window would be the end of the program.)
    TakeOver(WinId),
}

/// The next window to settle; `windows`: name, number of tabs, when used last. A window without tabs
/// goes, unless it is the only one.
fn settle(windows: &[(WinId, usize, u64)]) -> Option<Settle> {
    if windows.len() < 2 {
        return None;
    }
    let empty = |id: &WinId| windows.iter().any(|(w, tabs, _)| w == id && *tabs == 0);
    let further = || windows.iter().filter(|(id, ..)| *id != WinId::ROOT);
    if let Some((id, ..)) = further().find(|(id, ..)| empty(id)) {
        return Some(Settle::Remove(*id));
    }
    if !empty(&WinId::ROOT) {
        return None;
    }
    further()
        .max_by_key(|(_, _, used)| *used)
        .map(|(id, ..)| Settle::TakeOver(*id))
}

/// Where a new window goes and how large it is: `from` is the outer rectangle of the window it came
/// from, `size` the wanted inner size, `frame` what the borders and the title bar add to it. It does
/// not leave `monitor`: it is made smaller a little, or moved back.
pub(in crate::app) fn placed(
    from: egui::Rect,
    size: egui::Vec2,
    frame: egui::Vec2,
    monitor: Option<egui::Rect>,
) -> (egui::Pos2, egui::Vec2) {
    let mut pos = from.min + STEP;
    let mut size = size;
    let Some(monitor) = monitor else {
        return (pos, size);
    };
    for axis in 0..2 {
        let (low, high) = (monitor.min[axis], monitor.max[axis] - frame[axis]);
        pos[axis] = pos[axis].max(low);
        let room = high - pos[axis];
        if room >= size[axis] {
            continue;
        }
        let least = MIN_SIZE[axis].max(size[axis] * 0.7);
        if room >= least {
            size[axis] = room;
        } else {
            size[axis] = size[axis].min(high - low).max(MIN_SIZE[axis]);
            pos[axis] = (high - size[axis]).max(low);
        }
    }
    (pos, size)
}

/// The first window becomes what the window `from` was: its place, its size, maximized or on the
/// whole screen (`full`; `root_full`: the first window is on it now).
fn become_commands(
    from: &NativeState,
    root: &egui::ViewportInfo,
    root_full: bool,
    full: bool,
) -> Vec<egui::ViewportCommand> {
    use egui::ViewportCommand as Cmd;
    let mut commands = Vec::new();
    if root.minimized == Some(true) {
        commands.push(Cmd::Minimized(false));
    }
    if root_full && !full {
        commands.push(Cmd::Fullscreen(false));
    }
    if let Some((pos, [w, h])) = from.normal {
        if root.maximized == Some(true) {
            commands.push(Cmd::Maximized(false));
        }
        if let Some([x, y]) = pos {
            // Logical pixels of the monitor of the other window.
            let scale = from.scale.unwrap_or(1.0) / root.native_pixels_per_point.unwrap_or(1.0);
            commands.push(Cmd::OuterPosition(egui::pos2(x * scale, y * scale)));
        }
        commands.push(Cmd::InnerSize(egui::vec2(w, h)));
    }
    if from.maximized {
        commands.push(Cmd::Maximized(true));
    }
    if full && !root_full {
        commands.push(Cmd::Fullscreen(true));
    }
    commands
}

/// The main window that has the focus now, if one has it.
fn focused_now(
    windows: impl Iterator<Item = WinId>,
    has_focus: impl Fn(egui::ViewportId) -> bool,
) -> Option<WinId> {
    let mut windows = windows;
    windows.find(|id| has_focus(id.viewport()))
}

fn minimized(ctx: &egui::Context, id: WinId) -> bool {
    ctx.input(|i| {
        let info = i.raw.viewports.get(&id.viewport());
        info.is_some_and(|v| v.minimized == Some(true))
    })
}

/// The window `id` among the current one and the others (borrows only these two fields of `App`).
fn find_window<'a>(
    win: &'a mut WindowState,
    others: &'a mut [WindowState],
    id: WinId,
) -> Option<&'a mut WindowState> {
    std::iter::once(win).chain(others).find(|w| w.id == id)
}

/// Swaps the state of the window `id` into `win`; `false`: there is no such window.
fn swap_in(win: &mut WindowState, others: &mut [WindowState], id: WinId) -> bool {
    if win.id == id {
        return true;
    }
    let Some(other) = others.iter_mut().find(|w| w.id == id) else {
        return false;
    };
    std::mem::swap(win, other);
    true
}

impl App {
    // ---- looking windows up ----------------------------------------------------------------

    /// Every main window, the current one included.
    pub(in crate::app) fn all_windows(&self) -> impl Iterator<Item = &WindowState> {
        std::iter::once(&self.win).chain(&self.windows.others)
    }

    pub(in crate::app) fn window(&self, id: WinId) -> Option<&WindowState> {
        self.all_windows().find(|w| w.id == id)
    }

    pub(in crate::app) fn window_ids(&self) -> Vec<WinId> {
        let mut ids: Vec<WinId> = self.all_windows().map(|w| w.id).collect();
        ids.sort_unstable();
        ids
    }

    /// The windows a tab of `window` can go to, named by their active document.
    pub(in crate::app) fn other_windows(&self, window: WinId) -> Vec<(WinId, String)> {
        let name = |id| {
            let index = self.window(id).and_then(|w| w.active_index(&self.tabs));
            index.map_or_else(base_title, |i| self.tab_label_of(i))
        };
        let ids = self.window_ids().into_iter().filter(|id| *id != window);
        ids.map(|id| (id, name(id))).collect()
    }

    /// The window that shows the document (its tab is the active one there).
    pub(in crate::app) fn window_showing(&self, doc: DocId) -> Option<WinId> {
        let tab = &self.tabs[self.tab_of(doc)?];
        let window = self.window(tab.window)?;
        (window.active == Some(tab.key)).then_some(window.id)
    }

    /// The tabs of the current window.
    pub(in crate::app) fn own_tabs(&self) -> Vec<usize> {
        tabs_of(&self.tabs, self.win.id)
    }

    /// The main windows that are asked to close; a request is told once.
    pub(in crate::app) fn close_requests(&mut self, ctx: &egui::Context) -> Vec<WinId> {
        let mut ids = self.window_ids();
        ctx.input(|i| {
            ids.retain(|id| {
                let info = i.raw.viewports.get(&id.viewport());
                info.is_some_and(egui::ViewportInfo::close_requested)
            });
        });
        let before = std::mem::replace(&mut self.windows.close_seen, ids.clone());
        // The one of the root does not stay.
        ids.retain(|id| *id == WinId::ROOT || !before.contains(id));
        ids
    }

    /// Whether a main window can be seen (not minimized).
    pub(in crate::app) fn any_window_shown(&self, ctx: &egui::Context) -> bool {
        !self.window_ids().into_iter().all(|id| minimized(ctx, id))
    }

    /// Which window the threads of the worker wake: eframe draws a minimized root at most every
    /// 100 ms, but at once when a further window that is shown asks for it.
    fn note_wake(&self, ctx: &egui::Context) {
        let mut id = WinId::ROOT;
        if !self.windows.single() && minimized(ctx, id) {
            let ids = self.window_ids().into_iter();
            id = ids.rev().find(|id| !minimized(ctx, *id)).unwrap_or(id);
        }
        self.windows.wake.store(id.0, Ordering::Relaxed);
    }

    // ---- the current window ----------------------------------------------------------------

    /// Makes `id` the current window by swapping its state in; `false`: there is no such window.
    fn make_current(&mut self, id: WinId) -> bool {
        swap_in(&mut self.win, &mut self.windows.others, id)
    }

    /// Runs `f` with `id` as the current window and puts the one before back. `None`: there is no
    /// such window.
    pub(in crate::app) fn in_window<R>(
        &mut self,
        id: WinId,
        f: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        let before = self.win.id;
        if !self.make_current(id) {
            return None;
        }
        let out = f(self);
        self.make_current(before);
        Some(out)
    }

    fn set_focused(&mut self, id: WinId) {
        if !self.make_current(id) {
            return;
        }
        self.windows.focused = id;
        if self.win.used != self.windows.uses || self.windows.uses == 0 {
            self.windows.uses += 1;
            self.win.used = self.windows.uses;
        }
    }

    /// The start of a frame: which main window the user works with.
    pub(in crate::app) fn follow_focus(&mut self, ctx: &egui::Context) {
        self.windows.native = !ctx.embed_viewports();
        let now = ctx.input(|i| {
            focused_now(self.all_windows().map(|w| w.id), |viewport| {
                let info = i.raw.viewports.get(&viewport);
                info.is_some_and(|v| v.focused == Some(true))
            })
        });
        self.set_focused(now.unwrap_or(self.windows.focused));
        self.note_wake(ctx);
    }

    /// Brings a window to the front and makes it the one the program works with. While windows are
    /// drawn that waits until they are done.
    pub(in crate::app) fn raise_window(&mut self, id: WinId) {
        self.windows.raise = Some(id);
        if !self.windows.drawing {
            self.set_focused(id);
        }
    }

    /// Carries out `raise_window`.
    pub(in crate::app) fn show_raised(&mut self, ctx: &egui::Context) {
        let Some(id) = self.windows.raise.take() else {
            return;
        };
        self.set_focused(id);
        // A window that was not drawn yet comes to the front when it is made.
        if self.win.id == id && (id == WinId::ROOT || self.win.native.shown) {
            let viewport = id.viewport();
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
        }
    }

    // ---- drawing ---------------------------------------------------------------------------

    /// Draws all main windows, and the tool windows: from the root, so that their parent does not
    /// change, or inside the main window they belong to when they are not windows of their own.
    pub(in crate::app) fn draw_windows(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let focused = self.windows.focused;
        let inside = !self.cfg.separate_windows || !self.windows.native;
        self.windows.gone = false;
        self.windows.drawing = true;
        self.in_window(WinId::ROOT, |app| app.window_frame(ui));
        let mut done = false;
        for id in self.window_ids() {
            if id != WinId::ROOT {
                self.in_window(id, |app| app.draw_further(&ctx, inside, id == focused));
                done |= inside && id == focused;
            }
        }
        self.windows.drawing = false;
        if !done {
            self.set_focused(focused);
            self.program_work(&ctx);
            self.program_polls(&ctx);
        }
        self.tool_windows(&ctx, inside.then_some(WinId::ROOT));
        // They may have brought another window to the front.
        self.set_focused(self.windows.focused);
        self.in_window(WinId::ROOT, |app| app.window_end(&ctx));
        self.carry_tab(&ctx);
        self.after_drawing(&ctx);
    }

    /// Draws the current window, which is not the root. `inside`: with the tool windows that belong
    /// to it, and, when it is the `focused` one, those of the program.
    fn draw_further(&mut self, ctx: &egui::Context, inside: bool, focused: bool) {
        let id = self.win.id;
        let viewport = id.viewport();
        // The title it is made with; the document is named by a command (`update_title`).
        let title = base_title();
        let size = self.win.native.opened_at.unwrap_or(DEFAULT_SIZE);
        let mut builder = egui::ViewportBuilder::default()
            .with_title(&title)
            .with_icon(native_window::window_icon())
            .with_inner_size(size)
            .with_min_inner_size(MIN_SIZE)
            .with_drag_and_drop(true);
        // The first frame makes the window, hidden: its controls have to be announced to the system
        // before it is shown (#144), as for the tool windows.
        let first = !self.win.native.shown;
        #[cfg(windows)]
        let before = first.then(window_access::HiddenWindows::list);
        if cfg!(windows) && first {
            builder = builder.with_visible(false);
        }
        #[cfg(windows)]
        if let Some(access) = &self.win.native.access {
            access.before_frame(ctx, viewport);
        }
        let mut info = egui::ViewportInfo::default();
        // egui may run it more than once for a frame, like the frame of the root.
        ctx.show_viewport_immediate(viewport, builder, |ui, _class| {
            let ctx = ui.ctx().clone();
            self.window_frame(ui);
            if inside {
                self.windows.drawing = false;
                if focused {
                    self.program_work(&ctx);
                    self.program_polls(&ctx);
                }
                self.make_current(id);
                self.tool_windows(&ctx, Some(id));
                // They may have brought another window to the front.
                self.make_current(id);
                self.windows.drawing = true;
            }
            self.window_end(&ctx);
            self.note_native(&ctx);
            info = ctx.input(|i| i.viewport().clone());
        });
        #[cfg(windows)]
        if let Some(before) = before {
            let access = window_access::WindowAccess::attach(ctx, &before, &title);
            self.win.window_handle = access.as_ref().map_or(0, |a| a.window());
            self.win.native.access = access;
        } else if let Some(access) = &mut self.win.native.access {
            access.after_frame(ctx);
        }
        if first {
            self.win.native.shown = true;
            self.place_made(ctx, &info);
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Visible(true));
            // Of those of the last session the one used last gets it (`raise_restored`).
            if !self.windows.restoring {
                ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
            }
        }
    }

    /// The current window was just made, hidden: it goes to its place now that the scale of the
    /// monitor it was made on is known (`info`).
    fn place_made(&mut self, ctx: &egui::Context, info: &egui::ViewportInfo) {
        if std::mem::take(&mut self.win.native.to_place) {
            for command in become_commands(&self.win.native, info, false, false) {
                ctx.send_viewport_cmd_to(self.win.id.viewport(), command);
            }
        }
    }

    /// The end of the frame of a further window: where it is.
    fn note_native(&mut self, ctx: &egui::Context) {
        let native = &mut self.win.native;
        ctx.input(|i| {
            let info = i.viewport();
            // It is not in its place in its first frame.
            if info.minimized != Some(true) && !native.to_place {
                native.maximized = info.maximized == Some(true);
            }
            if info.fullscreen != Some(true)
                && !native.to_place
                && let Some(at) = native_window::window_geometry(info, 1.0)
            {
                native.normal = Some(at);
                native.scale = info.native_pixels_per_point;
            }
        });
    }

    // ---- what is done after the drawing ----------------------------------------------------

    /// Tab menu and View → Move to New Window (`to` = `None`) / Move to Window.
    pub(in crate::app) fn move_tab_to_window(&mut self, index: usize, to: Option<WinId>) {
        let goal = to.map_or(Goal::NewWindow, |id| Goal::Window(id, None));
        if let Some(tab) = self.tabs.get(index) {
            self.send_tab(tab.key, goal);
        }
    }

    /// The tab goes to `goal` as soon as the windows are drawn.
    pub(in crate::app) fn send_tab(&mut self, tab: TabKey, goal: Goal) {
        self.windows.requests.push(Request(tab, goal));
    }

    /// Carries out what the windows asked for while they were drawn.
    fn after_drawing(&mut self, ctx: &egui::Context) {
        for Request(tab, goal) in std::mem::take(&mut self.windows.requests) {
            self.move_tab_now(ctx, tab, goal);
            // The state of another window is drawn in the next frame.
            ctx.request_repaint();
        }
        self.settle_windows(ctx);
        self.show_raised(ctx);
        self.raise_restored(ctx);
    }

    fn move_tab_now(&mut self, ctx: &egui::Context, key: TabKey, goal: Goal) {
        let Some(index) = self.tabs.iter().position(|t| t.key == key) else {
            return;
        };
        let from = self.tabs[index].window;
        let only = tabs_of(&self.tabs, from).len() < 2;
        let (to, place) = match goal {
            Goal::Window(to, place) if to != from && self.window(to).is_some() => (to, place),
            // The only tab of a window has nowhere new to go.
            Goal::NewWindow if self.windows.native && !only => {
                (self.new_window(ctx, from, None), None)
            }
            Goal::Under(at) if self.windows.native && !only => {
                (self.new_window(ctx, from, at), None)
            }
            Goal::Under(Some(at)) => return self.move_window_under(ctx, from, at),
            _ => return,
        };
        let mut tab = self.tabs.remove(index);
        let shown = self.window(from).is_some_and(|w| w.active == Some(key));
        self.dialogs_follow((from, to), tab.doc.as_ref().map(|d| d.id), shown);
        if shown && let Some(doc) = tab.doc.as_mut() {
            // What is being typed or drawn ends as when the tab is left.
            doc.edit.finish_all();
        }
        self.tab_removed(from, key, index);
        tab.window = to;
        if let Some(doc) = tab.doc.as_mut() {
            doc.other_window();
        }
        let at = match place {
            Some(place) => tabs::index_of_place(&self.tabs, to, place),
            None => self.tabs.len(),
        };
        self.tabs.insert(at, tab);
        self.show_tab(at);
        self.session_structure_changed = true;
        self.raise_window(to);
    }

    /// Adds the state of a new window: next to `from`, or with its title bar at the point `at` of
    /// the screen. Its OS window is made when it is drawn.
    fn new_window(&mut self, ctx: &egui::Context, from: WinId, at: Option<egui::Pos2>) -> WinId {
        let place = self.place_for_new(ctx, from, at);
        self.windows.last_id += 1;
        let id = WinId(self.windows.last_id);
        let mut state = WindowState::new(id);
        state.native = NativeState::to_be_made(place.pos, place.size, false);
        self.windows.others.push(state);
        id
    }

    /// Closes the tabs of a window whose documents were saved or given up; the window goes with
    /// them (`settle_windows`).
    pub(in crate::app) fn close_tabs_of_window(&mut self, id: WinId) {
        for index in tabs_of(&self.tabs, id).into_iter().rev() {
            self.close_tab(index);
        }
    }

    /// Lets go of the windows without tabs.
    pub(in crate::app) fn settle_windows(&mut self, ctx: &egui::Context) {
        loop {
            let windows: Vec<(WinId, usize, u64)> = self
                .all_windows()
                .map(|w| (w.id, tabs_of(&self.tabs, w.id).len(), w.used))
                .collect();
            match settle(&windows) {
                None => return,
                Some(Settle::Remove(id)) => self.remove_window(id),
                Some(Settle::TakeOver(id)) => self.take_over(ctx, id),
            }
            ctx.request_repaint();
        }
    }

    /// The state of a window without tabs goes; its OS window ends because it is not drawn any
    /// more.
    fn remove_window(&mut self, id: WinId) {
        self.in_window(id, |app| app.stop_find());
        self.end_dialogs_of(id);
        self.windows.gone = true;
        let next = self
            .all_windows()
            .filter(|w| w.id != id)
            .max_by_key(|w| w.used)
            .map(|w| w.id);
        if let Some(next) = next {
            if self.windows.focused == id {
                self.raise_window(next);
            }
            if self.win.id == id {
                self.make_current(next);
            }
        }
        self.windows.others.retain(|w| w.id != id);
    }

    /// The first window takes the place of the window `from`: its tabs, its state, its position
    /// and size. The OS window of `from` ends.
    fn take_over(&mut self, ctx: &egui::Context, from: WinId) {
        self.in_window(WinId::ROOT, |app| app.stop_find());
        self.end_dialogs_of(WinId::ROOT);
        self.windows.gone = true;
        if !self.make_current(from) {
            return;
        }
        let Some(at) = self.windows.others.iter().position(|w| w.id == WinId::ROOT) else {
            return;
        };
        let root = self.windows.others.remove(at);
        let info = ctx.input(|i| i.raw.viewports.get(&egui::ViewportId::ROOT).cloned());
        for command in become_commands(
            &self.win.native,
            &info.unwrap_or_default(),
            root.full_screen.is_some(),
            self.win.full_screen.is_some(),
        ) {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, command);
        }
        self.win.id = WinId::ROOT;
        self.win.native = root.native;
        self.win.window_handle = root.window_handle;
        // Sent again: it is the title of another OS window.
        self.win.title.clear();
        self.win.ribbon_popup = None;
        self.win.tab_drag = None;
        self.win.scroll_to_active_tab = true;
        // The frames are counted for each window.
        self.win.recent_shown = 0;
        for tab in self.tabs.iter_mut() {
            if tab.window == from {
                tab.window = WinId::ROOT;
                if let Some(doc) = tab.doc.as_mut() {
                    doc.other_window();
                }
            }
        }
        self.find_window_renamed(from, WinId::ROOT);
        self.closing_window_renamed(from, WinId::ROOT);
        self.dialogs_renamed(from, WinId::ROOT);
        self.raise_window(WinId::ROOT);
    }

    /// Makes the tab `index` the active one of its window; the tab left there frees its textures.
    pub(in crate::app) fn show_tab(&mut self, index: usize) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let (key, id) = (tab.key, tab.window);
        let window = find_window(&mut self.win, &mut self.windows.others, id);
        let Some(window) = window.filter(|w| w.active != Some(key)) else {
            return;
        };
        if let Some(old) = window.tab_mut(&mut self.tabs) {
            old.release_tiles();
        }
        window.active = Some(key);
        window.scroll_to_active_tab = true;
    }

    /// The tab `index` was taken out of the list (`closed`, of the window `id`).
    pub(in crate::app) fn tab_removed(&mut self, id: WinId, closed: TabKey, index: usize) {
        if let Some(window) = find_window(&mut self.win, &mut self.windows.others, id) {
            window.tab_closed(&self.tabs, closed, index);
            window.scroll_to_active_tab = true;
        }
    }

    /// Every window's shown document.
    pub(in crate::app) fn shown_docs(&mut self) -> impl Iterator<Item = &mut document::DocView> {
        let shown: Vec<TabKey> = self.all_windows().filter_map(|w| w.active).collect();
        self.tabs
            .iter_mut()
            .filter(move |t| shown.contains(&t.key))
            .filter_map(|t| t.doc.as_mut())
    }
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "windows_app_tests.rs"]
mod app_tests;
