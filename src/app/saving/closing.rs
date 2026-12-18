//! Closing tabs and the window: the question about unsaved changes, and the waiting until every
//! document is saved or given up.

use super::*;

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
        } else if !self.closing_window() {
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

    fn closing_window(&self) -> bool {
        let then = self.saving.closing.as_ref().map(|c| &c.then);
        matches!(then, Some(Then::CloseWindow | Then::Restart(_)))
    }

    fn start_closing(&mut self, then: Then) {
        self.saving.closing = Some(Closing {
            then,
            discarded: HashSet::new(),
            asking: None,
        });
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

    /// The window is asked to close (×, Alt+F4, Exit): held back while something is unsaved.
    pub(in crate::app) fn guard_window_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested())
            || self.saving.allow_close
            || !self.anything_unsaved()
        {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // No focus for the main window: it would cover the question.
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        if self.closing_window() {
            self.unsaved_win.open();
        } else {
            self.start_closing(Then::CloseWindow);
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
            Ok(()) => {
                self.saving.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(error) => self.info(error),
        }
    }

    pub(in crate::app) fn cancel_closing(&mut self) {
        if let Some(closing) = self.saving.closing.take() {
            self.unsaved_win.close();
            if matches!(closing.then, Then::Restart(_)) {
                self.info(t!("update.installed_later"));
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
            Then::CloseWindow | Then::Restart(_) => None,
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
                if let Some(index) = self.tab_of(id) {
                    self.activate_tab(index);
                }
                if let Some(closing) = &mut self.saving.closing {
                    closing.asking = Some(id);
                }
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
            Then::CloseWindow => {
                self.saving.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Then::Restart(exe) => self.restart_now(ctx, &exe),
        }
        ctx.request_repaint();
    }
}
