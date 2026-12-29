//! Tool windows for screen readers and UI Automation (#144).
//!
//! eframe sets AccessKit up for the main window only: egui makes the tree of controls for every
//! viewport, but egui-winit drops it for a window without an adapter. A tool window therefore gets
//! an adapter of its own here:
//!
//! - the window is created hidden, because the adapter has to be there before it is shown,
//! - an egui plugin takes the tree of the window out of its output and puts what the screen reader
//!   asked for (press this button) into its input,
//! - the tree goes to the adapter after the frame, when no lock of egui is held: telling the system
//!   about changes may call back into the window procedure.
//!
//! It costs nothing until a program asks for the controls: only then does egui make the tree.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, PoisonError};

use accesskit_windows::{HWND, SubclassingAdapter};
use eframe::egui;
use egui::accesskit::{ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};

type RawWindow = *mut c_void;

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumThreadWindows(
        thread: u32,
        call: unsafe extern "system" fn(RawWindow, isize) -> i32,
        data: isize,
    ) -> i32;
    fn IsWindowVisible(window: RawWindow) -> i32;
    fn GetWindowTextW(window: RawWindow, text: *mut u16, size: i32) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

/// What the screen reader asked for and the window has not seen yet.
type Requests = Arc<Mutex<Vec<ActionRequest>>>;

fn take(requests: &Requests) -> Vec<ActionRequest> {
    std::mem::take(&mut *requests.lock().unwrap_or_else(PoisonError::into_inner))
}

/// The controls of one open tool window as the system sees them.
pub(in crate::app) struct WindowAccess {
    window: RawWindow,
    adapter: SubclassingAdapter,
    requests: Requests,
}

impl WindowAccess {
    /// For the window that was made since `before` was listed and has the title `title`. It must
    /// not have been shown yet; `None` when there is no such window.
    pub(in crate::app) fn attach(
        ctx: &egui::Context,
        before: &HiddenWindows,
        title: &str,
    ) -> Option<Self> {
        let window = before.made_since(title)?;
        // Does nothing when it is there already.
        ctx.add_plugin(Exchange::default());
        let requests = Requests::default();
        let handler = Handler {
            ctx: ctx.clone(),
            requests: requests.clone(),
        };
        // `HiddenWindows` lists only windows that are not visible: the adapter panics otherwise.
        let adapter = SubclassingAdapter::new(HWND(window), handler.clone(), handler);
        Some(Self {
            window,
            adapter,
            requests,
        })
    }

    /// The handle of the window.
    pub(in crate::app) fn window(&self) -> isize {
        self.window as isize
    }

    /// Right before the window is drawn: hands over what was asked for and says that its tree is
    /// wanted.
    pub(in crate::app) fn before_frame(&self, ctx: &egui::Context, viewport: egui::ViewportId) {
        let requests = take(&self.requests);
        ctx.with_plugin(|exchange: &mut Exchange| exchange.start(viewport, requests));
    }

    /// Right after the window was drawn: tells the system what its controls are now.
    pub(in crate::app) fn after_frame(&mut self, ctx: &egui::Context) {
        let Some(update) = ctx.with_plugin(Exchange::finish).flatten() else {
            return;
        };
        if let Some(events) = self.adapter.update_if_active(|| update) {
            events.raise();
        }
    }
}

/// Called by the system: on the thread of the window or on another one.
#[derive(Clone)]
struct Handler {
    ctx: egui::Context,
    requests: Requests,
}

impl ActivationHandler for Handler {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        // The tree comes with the next frame, as for the main window.
        self.ctx.enable_accesskit();
        self.ctx.request_repaint_of(egui::ViewportId::ROOT);
        None
    }
}

impl ActionHandler for Handler {
    fn do_action(&mut self, request: ActionRequest) {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request);
        // The main window draws the tool windows.
        self.ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// Moves the requests into the input of the window being drawn, and its tree out of the output.
#[derive(Default)]
struct Exchange {
    /// The window being drawn; `None` for every other one, whose tree is left to egui-winit.
    viewport: Option<egui::ViewportId>,
    requests: Vec<ActionRequest>,
    tree: Option<TreeUpdate>,
}

impl Exchange {
    fn start(&mut self, viewport: egui::ViewportId, requests: Vec<ActionRequest>) {
        self.viewport = Some(viewport);
        self.requests = requests;
        self.tree = None;
    }

    fn finish(&mut self) -> Option<TreeUpdate> {
        self.viewport = None;
        self.requests.clear();
        self.tree.take()
    }
}

impl egui::Plugin for Exchange {
    fn debug_name(&self) -> &'static str {
        "tool_window_access"
    }

    fn input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        if self.viewport == Some(input.viewport_id) {
            let requests = self.requests.drain(..);
            input
                .events
                .extend(requests.map(egui::Event::AccessKitActionRequest));
        }
    }

    fn output_hook(&mut self, _ctx: &egui::Context, output: &mut egui::FullOutput) {
        // A frame may take several passes; the tree of the last one counts.
        if self.viewport.is_some()
            && let Some(tree) = output.platform_output.accesskit_update.take()
        {
            self.tree = Some(tree);
        }
    }
}

/// The top-level windows of this thread that are not shown.
pub(in crate::app) struct HiddenWindows(Vec<RawWindow>);

impl HiddenWindows {
    pub(in crate::app) fn list() -> Self {
        let mut windows: Vec<RawWindow> = Vec::new();
        // SAFETY: `collect` is called only during this call, with `data` pointing to `windows`,
        // which outlives it.
        unsafe {
            EnumThreadWindows(GetCurrentThreadId(), collect, (&raw mut windows) as isize);
        }
        Self(windows)
    }

    /// The window with the title `title` that is not in this list yet, still not shown.
    fn made_since(&self, title: &str) -> Option<RawWindow> {
        let mut now = Self::list().0.into_iter();
        now.find(|w| !self.0.contains(w) && title_of(*w) == title)
    }

    /// The same as a handle.
    pub(in crate::app) fn handle_made_since(&self, title: &str) -> Option<isize> {
        self.made_since(title).map(|w| w as isize)
    }
}

unsafe extern "system" fn collect(window: RawWindow, data: isize) -> i32 {
    // SAFETY: `data` is the vector of `HiddenWindows::list`, borrowed by nobody else during the
    // enumeration.
    unsafe {
        if IsWindowVisible(window) == 0 {
            (*(data as *mut Vec<RawWindow>)).push(window);
        }
    }
    1
}

fn title_of(window: RawWindow) -> String {
    let mut text = [0u16; 512];
    // SAFETY: the buffer and its size; a window that is gone gives 0 characters.
    let len = unsafe { GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32) };
    String::from_utf16_lossy(&text[..usize::try_from(len).unwrap_or(0)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::{Action, NodeId, Role, TreeId};

    fn frame(
        ctx: &egui::Context,
        viewport: egui::ViewportId,
        clicks: &mut usize,
    ) -> Vec<TreeUpdate> {
        let input = egui::RawInput {
            viewport_id: viewport,
            viewports: std::iter::once((viewport, egui::ViewportInfo::default())).collect(),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            if ui.button("Add range").clicked() {
                *clicks += 1;
            }
        });
        let tree = output.platform_output.accesskit_update.clone();
        output.drop_without_applying_deltas();
        tree.into_iter().collect()
    }

    fn button(tree: &TreeUpdate) -> NodeId {
        tree.nodes
            .iter()
            .find(|(_, n)| n.role() == Role::Button)
            .expect("the button is in the tree")
            .0
    }

    #[test]
    fn the_tree_is_taken_and_a_request_presses_the_button() {
        let ctx = egui::Context::default();
        ctx.add_plugin(Exchange::default());
        ctx.enable_accesskit();
        let viewport = egui::ViewportId::ROOT;
        let mut clicks = 0;
        ctx.with_plugin(|e: &mut Exchange| e.start(viewport, Vec::new()));
        assert!(frame(&ctx, viewport, &mut clicks).is_empty());
        let tree = ctx.with_plugin(Exchange::finish).flatten().expect("a tree");
        let press = ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: button(&tree),
            data: None,
        };
        ctx.with_plugin(|e: &mut Exchange| e.start(viewport, vec![press]));
        frame(&ctx, viewport, &mut clicks);
        ctx.with_plugin(Exchange::finish);
        assert_eq!(clicks, 1);
        // Handed over once.
        frame(&ctx, viewport, &mut clicks);
        assert_eq!(clicks, 1);
    }

    #[test]
    fn other_windows_keep_their_tree_and_get_no_request() {
        let ctx = egui::Context::default();
        ctx.add_plugin(Exchange::default());
        ctx.enable_accesskit();
        let mut clicks = 0;
        let own = frame(&ctx, egui::ViewportId::ROOT, &mut clicks);
        assert_eq!(own.len(), 1, "without `start` the tree stays in the output");
        let press = ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: button(&own[0]),
            data: None,
        };
        let other = egui::ViewportId::from_hash_of("other");
        ctx.with_plugin(|e: &mut Exchange| e.start(other, vec![press]));
        frame(&ctx, egui::ViewportId::ROOT, &mut clicks);
        assert_eq!(clicks, 0);
    }
}
