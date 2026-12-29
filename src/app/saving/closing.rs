//! Closing tabs and the window: the question about unsaved changes, and the waiting until every
//! document is saved or given up.

use super::*;

/// How often `logic` may run without `ui` before a held request to close is judged all the same: a
/// window the system never lets draw has to close too.
const HELD_PASSES: u32 = 3;

impl App {
    /// Closes a tab at the user's request: asks first when it has unsaved changes.
    pub(in crate::app) fn request_close_tab(&mut self, index: usize) {
        // The document goes on in another window (#130): nothing is lost.
        if self.has_other_views(index) {
            return self.close_tab(index);
        }
        let Some(doc) = self.tabs.get_mut(index).and_then(|t| t.doc.as_mut()) else {
            self.close_tab(index);
            return;
        };
        doc.edit.finish_all();
        let id = doc.id;
        if !self.would_lose(id) {
            self.close_tab(index);
        } else if let Some(closing) = &self.saving.closing {
            // A question is open: it would be replaced and what it is about forgotten.
            if !matches!(closing.then, Then::CloseTab(asked) if asked == id) {
                self.info(t!("tabmenu.closing_busy"));
            }
            self.show_question();
        } else {
            self.start_closing(Then::CloseTab(id));
        }
    }

    /// The question that is open comes to the front.
    fn show_question(&mut self) {
        if self.unsaved_win.is_open() {
            self.unsaved_win.open();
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
            .and_then(|i| self.tabs.get(self.holder(i)))
            .map(|t| t.lexical.clone());
        let (mut docless, mut ids) = (Vec::new(), Vec::new());
        for &index in indices {
            if self.has_other_views(index) {
                docless.push(index);
                continue;
            }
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
            self.activate_tab(self.view_here(index));
        }
    }

    /// The program is about to end.
    fn exiting(&self) -> bool {
        let then = self.saving.closing.as_ref().map(|c| &c.then);
        matches!(then, Some(Then::Exit | Then::Restart(_)))
    }

    fn start_closing(&mut self, then: Then) {
        let shown = match &then {
            Then::CloseWindows(ids) => self.shown_in(ids),
            _ => Vec::new(),
        };
        self.saving.closing = Some(Closing {
            then,
            discarded: HashMap::new(),
            asking: None,
            front: false,
            shown,
        });
    }

    /// The active tabs of the windows.
    fn shown_in(&self, ids: &[WinId]) -> Vec<TabKey> {
        let windows = ids.iter().filter_map(|id| self.window(*id));
        windows.filter_map(|w| w.active).collect()
    }

    /// The user chose Don't Save for the document.
    pub(in crate::app) fn give_up(&mut self, id: DocId) {
        let Some(doc) = self.doc_by_id(id) else {
            return;
        };
        doc.edit.finish_all();
        let requests = doc.edit.requests();
        if let Some(closing) = &mut self.saving.closing {
            closing.discarded.insert(id, requests);
        }
        self.recovery_discarded(id);
    }

    /// × or Alt+F4 of windows while there are others: asks about their documents only and closes
    /// them with their tabs. When the first one is among them, another one takes its place then
    /// (`settle_windows`).
    fn request_close_windows(&mut self, ctx: &egui::Context, ids: Vec<WinId>) {
        let shown = self.shown_in(&ids);
        if let Some(closing) = &mut self.saving.closing {
            if let Then::CloseWindows(asked) = &mut closing.then {
                // One question for all of them.
                if ids.iter().any(|id| !asked.contains(id)) {
                    closing.shown.extend(shown);
                    asked.extend(ids);
                    asked.sort_unstable();
                    asked.dedup();
                }
            } else {
                // The question that is open comes first.
                self.info(t!("tabmenu.closing_busy"));
            }
            self.show_question();
            return;
        }
        let mut lossy = false;
        for index in 0..self.tabs.len() {
            if ids.contains(&self.tabs[index].window)
                && !self.lives_outside(index, &ids)
                && let Some(doc) = self.tabs[index].doc.as_mut()
            {
                doc.edit.finish_all();
                let doc = doc.id;
                lossy |= self.would_lose(doc);
            }
        }
        if lossy {
            self.start_closing(Then::CloseWindows(ids));
        } else {
            self.close_windows(ctx, &ids);
        }
    }

    /// Nothing in the windows is left to ask about.
    fn close_windows(&mut self, ctx: &egui::Context, ids: &[WinId]) {
        if self.window_ids().iter().all(|id| ids.contains(id)) {
            // The others were closed meanwhile: the last window ends the program, which keeps its
            // tabs for the next start.
            self.exit_now(ctx);
        } else {
            for id in ids {
                self.close_tabs_of_window(*id);
            }
        }
    }

    /// The first window is called by the name of the one whose place it took.
    pub(in crate::app) fn closing_window_renamed(&mut self, from: WinId, to: WinId) {
        if let Some(closing) = &mut self.saving.closing
            && let Then::CloseWindows(ids) = &mut closing.then
        {
            // The first window itself is gone with that.
            ids.retain(|id| *id != to);
            for id in ids.iter_mut().filter(|id| **id == from) {
                *id = to;
            }
        }
        if let Some(held) = &mut self.saving.held {
            held.ids.retain(|id| *id != to);
            for id in held.ids.iter_mut().filter(|id| **id == from) {
                *id = to;
            }
        }
    }

    /// Home → Exit: closes the program with all its windows.
    pub(in crate::app) fn request_exit(&mut self, ctx: &egui::Context) {
        if !self.anything_unsaved() {
            self.exit_now(ctx);
        } else if self.exiting() {
            self.unsaved_win.open();
        } else if let Some(closing) = &mut self.saving.closing
            && matches!(closing.then, Then::CloseWindows(_))
        {
            // The rest is asked about as well; what was given up stays so.
            closing.then = Then::Exit;
            self.show_question();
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
                .any(|t| t.relocating || t.doc.as_ref().is_some_and(|d| d.edit.unsaved()))
    }

    /// The input of this frame, before `logic`. That of the root is known; what waits for the other
    /// windows (main windows, dialogs) is seen only when they are drawn.
    pub(in crate::app) fn note_input(&mut self, input: &egui::RawInput) {
        self.saving.input_waits = !input.events.is_empty() || input.viewports.len() > 1;
    }

    /// `ui` has handled the input of this frame.
    pub(in crate::app) fn input_handled(&mut self) {
        if let Some(held) = &mut self.saving.held {
            held.drawn = true;
        }
    }

    /// The windows whose request to close is to be judged now, and whether it was held back before.
    /// `logic` runs before `ui`: a change asked for by input of the same frame is not known yet, so
    /// a request that comes with input waits until `ui` has run (#245). Not at the end of the
    /// Windows session, and not while everything is hidden, where no `ui` follows.
    fn close_to_judge(&mut self, ctx: &egui::Context) -> (Vec<WinId>, bool) {
        let mut asked = self.close_requests(ctx);
        let root_asked = asked.contains(&WinId::ROOT);
        let held = self.saving.held.take();
        let was_held = held.is_some();
        let (drawn, passes) = held.as_ref().map_or((false, 0), |h| (h.drawn, h.passes));
        asked.extend(held.into_iter().flat_map(|h| h.ids));
        // A window may have gone meanwhile.
        asked.retain(|id| self.window(*id).is_some());
        asked.sort_unstable();
        asked.dedup();
        let wait = if was_held {
            !drawn && passes < HELD_PASSES
        } else {
            self.saving.input_waits
        };
        if asked.is_empty() || !wait || crate::endsession::ending() || !ui_follows(ctx) {
            return (asked, was_held);
        }
        if root_asked {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::CancelClose);
        }
        self.saving.held = Some(HeldClose {
            ids: asked,
            drawn: false,
            passes: passes + 1,
        });
        ctx.request_repaint();
        (Vec::new(), false)
    }

    /// Main windows are asked to close (×, Alt+F4, all of them from the taskbar): held back while
    /// something is unsaved. While others stay they go on without these; when none stays it is the
    /// end of the program. Called in `logic`, which also runs while every window is minimized.
    pub(in crate::app) fn guard_window_close(&mut self, ctx: &egui::Context) {
        if self.saving.allow_close {
            return;
        }
        let (asked, was_held) = self.close_to_judge(ctx);
        if asked.is_empty() {
            return;
        }
        let root = asked.contains(&WinId::ROOT);
        let mut closing = asked.clone();
        if let Some(Then::CloseWindows(ids)) = self.saving.closing.as_ref().map(|c| &c.then) {
            closing.extend(ids);
        }
        // The end of the Windows session is about all of them.
        let all =
            crate::endsession::ending() || self.window_ids().iter().all(|id| closing.contains(id));
        if all && root && !self.anything_unsaved() {
            if was_held {
                // The request itself was cancelled.
                self.exit_now(ctx);
            }
            return;
        }
        if root {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if all {
            self.request_exit(ctx);
        } else {
            self.request_close_windows(ctx, asked.clone());
            self.settle_windows(ctx);
            self.show_raised(ctx);
        }
        ctx.request_repaint();
        // The question needs a main window that is shown (`work_while_hidden`). No focus for it: it
        // would cover the question.
        if self.saving.closing.is_some() && (root || !self.any_window_shown(ctx)) {
            let show = if root { WinId::ROOT } else { asked[0] };
            let restore = egui::ViewportCommand::Minimized(false);
            ctx.send_viewport_cmd_to(show.viewport(), restore);
        }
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
            // The windows stay as they were, not at the document asked about last.
            for shown in closing.shown {
                if let Some(index) = self.tabs.iter().position(|t| t.key == shown) {
                    self.show_tab(index);
                }
            }
        }
    }

    /// The document to ask about: the one asked about now until it is answered, then the next with
    /// something to lose. `only`: the documents the closing is about.
    fn next_to_ask(&self, only: Option<&[DocId]>, asked: Option<DocId>) -> Option<DocId> {
        let closing = self.saving.closing.as_ref()?;
        let open: Vec<DocId> = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .filter(|d| only.is_none_or(|ids| ids.contains(&d.id)))
            .filter(|d| !closing.given_up(d) && d.edit.unsaved())
            .map(|d| d.id)
            .collect();
        let same = asked.filter(|id| open.contains(id) && !closing.discarded.contains_key(id));
        same.or(open.first().copied())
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
            Then::CloseWindows(windows) => Some(
                (0..self.tabs.len())
                    .filter(|&i| windows.contains(&self.tabs[i].window))
                    .filter(|&i| !self.lives_outside(i, windows))
                    .filter_map(|i| self.tabs[i].doc.as_ref().map(|d| d.id))
                    .collect(),
            ),
            Then::Exit | Then::Restart(_) => None,
        };
        let waiting = match &only {
            Some(ids) => ids.iter().any(|id| self.working_on(*id)),
            None => !self.saving.jobs.is_empty() || self.tabs.iter().any(|t| t.relocating),
        };
        let asked = closing.asking;
        let then = closing.then.clone();
        let mut next = self.next_to_ask(only.as_deref(), asked);
        if next.is_none() && !waiting {
            // What was typed after its document was given up is a change too.
            for doc in self.tabs.iter_mut().filter_map(|t| t.doc.as_mut()) {
                if only.as_ref().is_none_or(|ids| ids.contains(&doc.id)) {
                    doc.edit.finish_all();
                }
            }
            next = self.next_to_ask(only.as_deref(), asked);
        }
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
            Then::CloseWindows(ids) => self.close_windows(ctx, &ids),
            Then::Restart(exe) => self.restart_now(ctx, &exe),
        }
        ctx.request_repaint();
    }
}
