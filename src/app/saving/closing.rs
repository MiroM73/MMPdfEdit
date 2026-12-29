//! Closing tabs and the window: the question about unsaved changes, and the waiting until every
//! document is saved or given up.

use super::*;
use crate::app::window_state::tabs_of;

impl App {
    /// Closes a tab at the user's request: asks first when it has unsaved changes.
    pub(in crate::app) fn request_close_tab(&mut self, index: usize) {
        let Some(doc) = self.tabs.get_mut(index).and_then(|t| t.doc.as_mut()) else {
            self.close_tab(index);
            return;
        };
        doc.edit.finish_all();
        let id = doc.id;
        if !self.would_lose(id) {
            self.close_tab(index);
        } else if !self.exiting() {
            self.start_closing(Then::CloseTab(id));
        }
    }

    /// Closes the tabs `indices` (Close Other Tabs, Close Tabs to the Right): what has nothing to
    /// lose goes at once, the documents with unsaved changes are asked about one by one (Cancel
    /// keeps them). `keep` is the tab to show again when it is over (the question shows the
    /// documents it is about).
    pub(in crate::app) fn request_close_tabs(&mut self, indices: &[usize], keep: Option<usize>) {
        if self.saving.closing.is_some() {
            // A question is open: it would be replaced and its tabs forgotten.
            self.info(t!("tabmenu.closing_busy"));
            return;
        }
        let keep = keep
            .and_then(|i| self.tabs.get(i))
            .map(|t| t.lexical.clone());
        let (mut docless, mut ids) = (Vec::new(), Vec::new());
        for &index in indices {
            let Some(tab) = self.tabs.get_mut(index) else {
                continue;
            };
            match tab.doc.as_mut() {
                Some(doc) => {
                    doc.edit.finish_all();
                    ids.push(doc.id);
                }
                None => docless.push(index),
            }
        }
        // From the end, so the indices that are left stay right.
        docless.sort_unstable_by(|a, b| b.cmp(a));
        for index in docless {
            self.close_tab(index);
        }
        let (lossy, easy): (Vec<DocId>, Vec<DocId>) =
            ids.into_iter().partition(|id| self.would_lose(*id));
        for id in easy {
            if let Some(index) = self.tab_of(id) {
                self.close_tab(index);
            }
        }
        if lossy.is_empty() {
            self.show_tab_of(keep.as_deref());
        } else {
            self.start_closing(Then::CloseTabs { ids: lossy, keep });
        }
    }

    /// Shows the tab whose `DocTab::lexical` is `key`.
    fn show_tab_of(&mut self, key: Option<&str>) {
        if let Some(index) = key.and_then(|k| self.tabs.iter().position(|t| t.matches(k))) {
            self.activate_tab(index);
        }
    }

    /// The program is about to end.
    fn exiting(&self) -> bool {
        let then = self.saving.closing.as_ref().map(|c| &c.then);
        matches!(then, Some(Then::Exit | Then::Restart(_)))
    }

    fn start_closing(&mut self, then: Then) {
        let shown = match then {
            Then::CloseWindow(id) => self.window(id).and_then(|w| w.active),
            _ => None,
        };
        self.saving.closing = Some(Closing {
            then,
            discarded: HashSet::new(),
            asking: None,
            front: false,
            shown,
        });
    }

    /// × or Alt+F4 of a window while there are others: asks about its documents only and closes
    /// it with its tabs. When it is the first one, another one takes its place then
    /// (`settle_windows`).
    pub(in crate::app) fn request_close_window(&mut self, ctx: &egui::Context, id: WinId) {
        if let Some(closing) = &self.saving.closing {
            // The question that is open comes first.
            if !matches!(closing.then, Then::CloseWindow(asked) if asked == id) {
                self.info(t!("tabmenu.closing_busy"));
            }
            if self.unsaved_win.is_open() {
                self.unsaved_win.open();
            }
            return;
        }
        let mut lossy = false;
        for index in tabs_of(&self.tabs, id) {
            if let Some(doc) = self.tabs[index].doc.as_mut() {
                doc.edit.finish_all();
                let doc = doc.id;
                lossy |= self.would_lose(doc);
            }
        }
        if lossy {
            self.start_closing(Then::CloseWindow(id));
        } else {
            self.close_window(ctx, id);
        }
        ctx.request_repaint();
    }

    /// Nothing in the window is left to ask about.
    fn close_window(&mut self, ctx: &egui::Context, id: WinId) {
        if id == WinId::ROOT && self.windows.single() {
            // The others were closed meanwhile: the last window ends the program, which keeps its
            // tabs for the next start.
            self.exit_now(ctx);
        } else {
            self.close_tabs_of_window(id);
        }
    }

    /// The first window is called by the name of the one whose place it took.
    pub(in crate::app) fn closing_window_renamed(&mut self, from: WinId, to: WinId) {
        if let Some(closing) = &mut self.saving.closing
            && let Then::CloseWindow(id) = &mut closing.then
            && *id == from
        {
            *id = to;
        }
    }

    /// Home → Exit: closes the program with all its windows.
    pub(in crate::app) fn request_exit(&mut self, ctx: &egui::Context) {
        if !self.anything_unsaved() {
            self.exit_now(ctx);
        } else if self.exiting() {
            self.unsaved_win.open();
        } else {
            self.start_closing(Then::Exit);
        }
    }

    /// The end of the first window is the end of the program.
    fn exit_now(&mut self, ctx: &egui::Context) {
        self.saving.allow_close = true;
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
    }

    /// Something would be lost if the program ended now. Finishes what is being typed.
    fn anything_unsaved(&mut self) -> bool {
        for doc in self.tabs.iter_mut().filter_map(|t| t.doc.as_mut()) {
            doc.edit.finish_all();
        }
        !self.saving.jobs.is_empty()
            || self
                .tabs
                .iter()
                .filter_map(|t| t.doc.as_ref())
                .any(|d| d.edit.unsaved())
    }

    /// The first window is asked to close (×, Alt+F4): held back while something is unsaved, or
    /// while there are other windows, which go on without it. Called in `logic`, where the root is
    /// the current viewport.
    pub(in crate::app) fn guard_window_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.saving.allow_close {
            return;
        }
        // The end of the Windows session is about all of them.
        let one_window = !self.windows.single() && !crate::endsession::ending();
        if !one_window && !self.anything_unsaved() {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        if one_window {
            self.request_close_window(ctx, WinId::ROOT);
            self.settle_windows(ctx);
            self.show_raised(ctx);
            if self.saving.closing.is_none() {
                return;
            }
        } else if self.exiting() {
            self.unsaved_win.open();
        } else {
            self.start_closing(Then::Exit);
        }
        // No focus for the main window: it would cover the question.
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    }

    /// An update is installed: restart into it, after asking about unsaved changes.
    pub(in crate::app) fn restart_when_saved(&mut self, ctx: &egui::Context, exe: PathBuf) {
        if self.anything_unsaved() {
            self.start_closing(Then::Restart(exe));
        } else {
            self.restart_now(ctx, &exe);
        }
    }

    fn restart_now(&mut self, ctx: &egui::Context, exe: &Path) {
        match self.restart_after_update(exe) {
            Ok(()) => self.exit_now(ctx),
            Err(error) => self.info(error),
        }
    }

    pub(in crate::app) fn cancel_closing(&mut self) {
        if let Some(closing) = self.saving.closing.take() {
            self.unsaved_win.close();
            if matches!(closing.then, Then::Restart(_)) {
                self.info(t!("update.installed_later"));
            }
            // The window stays as it was, not at the document asked about last.
            if let Some(shown) = closing.shown
                && let Some(index) = self.tabs.iter().position(|t| t.key == shown)
            {
                self.show_tab(index);
            }
        }
    }

    /// Moves the closing on: asks about the next unsaved document, or closes.
    pub(in crate::app) fn advance_closing(&mut self, ctx: &egui::Context) {
        let Some(closing) = &self.saving.closing else {
            return;
        };
        // The documents the closing is about; the whole program asks about every one.
        let only: Option<Vec<DocId>> = match &closing.then {
            Then::CloseTab(id) => Some(vec![*id]),
            Then::CloseTabs { ids, .. } => Some(ids.clone()),
            // Also those opened in it or moved to it since.
            Then::CloseWindow(id) => Some(
                tabs_of(&self.tabs, *id)
                    .into_iter()
                    .filter_map(|i| self.tabs[i].doc.as_ref().map(|d| d.id))
                    .collect(),
            ),
            Then::Exit | Then::Restart(_) => None,
        };
        let waiting = match &only {
            Some(ids) => ids.iter().any(|id| self.saving.busy(*id)),
            None => !self.saving.jobs.is_empty(),
        };
        let next = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .filter(|d| only.as_ref().is_none_or(|ids| ids.contains(&d.id)))
            .find(|d| !closing.discarded.contains(&d.id) && d.edit.unsaved())
            .map(|d| d.id);
        let asked = closing.asking;
        let then = closing.then.clone();
        if waiting {
            self.unsaved_win.close();
            if let Some(closing) = &mut self.saving.closing {
                closing.asking = None;
            }
            return;
        }
        if let Some(id) = next {
            if asked != Some(id) {
                let before = self.win.id;
                if let Some(index) = self.tab_of(id) {
                    self.activate_tab(index);
                }
                // The document may be in another window.
                let front = self.win.id != before;
                if let Some(closing) = &mut self.saving.closing {
                    closing.asking = Some(id);
                    closing.front = front;
                }
                self.unsaved_win.open();
                ctx.request_repaint();
            } else if let Some(closing) = &mut self.saving.closing
                && std::mem::take(&mut closing.front)
            {
                // That window has come to the front since: the keyboard goes back to the question.
                self.unsaved_win.open();
                ctx.request_repaint();
            }
            return;
        }
        self.saving.closing = None;
        self.unsaved_win.close();
        match then {
            Then::CloseTab(id) => {
                if let Some(index) = self.tab_of(id) {
                    self.close_tab(index);
                }
            }
            Then::CloseTabs { ids, keep } => {
                for id in ids {
                    if let Some(index) = self.tab_of(id) {
                        self.close_tab(index);
                    }
                }
                self.show_tab_of(keep.as_deref());
            }
            Then::Exit => self.exit_now(ctx),
            Then::CloseWindow(id) => self.close_window(ctx, id),
            Then::Restart(exe) => self.restart_now(ctx, &exe),
        }
        ctx.request_repaint();
    }
}
