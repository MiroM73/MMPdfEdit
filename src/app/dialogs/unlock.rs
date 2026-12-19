//! The Enter Owner Password window (Protect → Enter Owner Password…, #172): a document that opens
//! without a password but has restrictions (printing, copying, changing, assembling) is opened
//! again, in place, with its owner password (`PdfService::unlock`). The edit session, the unsaved
//! changes, the undo history and the view stay as they are; the file is not changed, and a Save
//! keeps its encryption and its restrictions. The window belongs to the document it was opened
//! for. The password lives only in the field: it is wiped when the window closes or the question
//! is sent, and it is never saved or logged.

use crate::app::document::file_name;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::editing::Phase;
use crate::pdf::{Rights, UnlockError};

impl crate::app::document::DocView {
    /// The document is allowed `rights` from now on (the owner password was entered).
    fn take_rights(&mut self, rights: Rights) {
        self.rights = rights;
        self.print_denied = !rights.may_print;
        self.copy_denied = !rights.may_copy;
        self.edit.pages_allowed = rights.may_assemble;
        // A session that was refused for the permissions starts again at the next change; the
        // comments listed as read-only are listed again.
        if self.edit.phase == Phase::Off {
            self.edit.failure = None;
            self.pane.comments = crate::panes::CommentList::Unknown;
        }
    }
}

#[derive(Default)]
pub(in crate::app) struct UnlockDialog {
    /// The document the window was opened for.
    doc: Option<DocId>,
    password: String,
    error: Option<String>,
    /// The document whose question the worker has not answered yet.
    asked: Option<DocId>,
    /// The field gets the focus in the next frame.
    focus: bool,
    /// Changes whenever the password is dropped: the field gets a new id, so the undo history of
    /// its text edits (which holds the old text) is not reachable.
    epoch: u32,
}

impl UnlockDialog {
    /// Forgets the password.
    fn wipe(&mut self) {
        self.password.clear();
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn busy(&self) -> bool {
        self.asked.is_some() && self.asked == self.doc
    }
}

/// Why the password was not accepted.
fn unlock_message(error: &UnlockError) -> String {
    match error {
        UnlockError::Password => t!("unlock.err.password"),
        UnlockError::Changed => t!("unlock.err.changed"),
        UnlockError::Printing => t!("unlock.err.printing"),
        UnlockError::Other(e) => t!("unlock.err.other", error = e),
    }
}

enum Request {
    Apply,
    Close,
}

impl App {
    /// Protect → Enter Owner Password…
    pub(in crate::app) fn open_unlock_dialog(&mut self) {
        let Some(doc) = self.doc() else {
            return;
        };
        if doc.rights.all() {
            self.info(t!("unlock.none"));
            return;
        }
        let id = doc.id;
        let dlg = &mut self.unlock_dlg;
        if dlg.doc != Some(id) || !self.unlock_win.is_open() {
            dlg.wipe();
            dlg.error = None;
        }
        dlg.doc = Some(id);
        dlg.focus = true;
        self.unlock_win.open();
    }

    /// Sends the password; the field is emptied at once.
    fn ask_owner_password(&mut self, id: DocId) {
        let dlg = &mut self.unlock_dlg;
        let password = std::mem::take(&mut dlg.password);
        dlg.wipe();
        dlg.error = None;
        dlg.asked = Some(id);
        self.pdf.unlock(id, password);
    }

    /// The worker answered. The answer for a tab that was closed meanwhile is ignored.
    pub(in crate::app) fn unlocked(&mut self, id: DocId, result: Result<Rights, UnlockError>) {
        if self.unlock_dlg.asked == Some(id) {
            self.unlock_dlg.asked = None;
        }
        let Some(tab) = self
            .tabs
            .iter()
            .position(|t| t.doc.as_ref().is_some_and(|d| d.id == id))
        else {
            return;
        };
        let name = file_name(&self.tabs[tab].path);
        let Some(doc) = self.tabs[tab].doc.as_mut() else {
            return;
        };
        match result {
            Ok(rights) => {
                doc.take_rights(rights);
                if self.unlock_dlg.doc == Some(id) {
                    self.unlock_dlg.wipe();
                    self.unlock_dlg.error = None;
                    self.unlock_win.close();
                }
                self.info(t!("unlock.done", file = name));
            }
            Err(error) => {
                let text = unlock_message(&error);
                if self.unlock_dlg.doc == Some(id) && self.unlock_win.is_open() {
                    self.unlock_dlg.error = Some(text);
                    self.unlock_dlg.focus = true;
                } else {
                    self.info(text);
                }
            }
        }
    }

    pub(in crate::app) fn unlock_window(&mut self, ctx: &egui::Context) {
        if !self.unlock_win.is_open() {
            // Closed with the × or Esc: nothing of the password stays.
            if !self.unlock_dlg.password.is_empty() {
                self.unlock_dlg.wipe();
            }
            self.unlock_dlg.error = None;
            return;
        }
        // The window belongs to its document: another tab, a closed one or an unlocked one ends it.
        let shown = self.tabs.get(self.active).and_then(|t| {
            let doc = t.doc.as_ref()?;
            (Some(doc.id) == self.unlock_dlg.doc && !doc.rights.all())
                .then(|| (doc.id, file_name(&t.path), doc.rights.denied()))
        });
        let Some((id, name, denied)) = shown else {
            self.unlock_dlg.wipe();
            self.unlock_dlg.error = None;
            self.unlock_win.close();
            return;
        };
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("unlock.title"),
            default_size: [460.0, 340.0],
            min_size: [380.0, 260.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.unlock_win, ToolWindow::new("unlock"));
        let mut state = std::mem::take(&mut self.cfg.unlock_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.unlock_dlg);
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = unlock_ui(ui, &mut dlg, &name, &denied);
        });
        self.unlock_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.unlock_window = state;
        self.unlock_dlg = dlg;
        match request {
            Some(Request::Apply) => self.ask_owner_password(id),
            Some(Request::Close) => {
                self.unlock_dlg.wipe();
                self.unlock_dlg.error = None;
                self.unlock_win.close();
            }
            None => {}
        }
    }
}

fn unlock_ui(
    ui: &mut egui::Ui,
    dlg: &mut UnlockDialog,
    name: &str,
    denied: &[&'static str],
) -> Option<Request> {
    let mut request = None;
    let busy = dlg.busy();
    ui.label(t!("unlock.intro", file = name));
    ui.add_space(6.0);
    ui.label(t!("unlock.denied"));
    for key in denied {
        ui.label(format!("  \u{2022} {}", t!(key)));
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(t!("unlock.password"));
        let field = ui.add_enabled(
            !busy,
            egui::TextEdit::singleline(&mut dlg.password)
                .id_salt(("unlock_password", dlg.epoch))
                .password(true)
                .desired_width(uizoom::px(ui.ctx(), 220.0)),
        );
        if dlg.focus && !busy {
            dlg.focus = false;
            field.request_focus();
        }
        if field.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
            && !dlg.password.is_empty()
        {
            request = Some(Request::Apply);
        }
    });
    ui.add_space(6.0);
    if busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(t!("unlock.checking"));
        });
    } else if let Some(error) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    ui.add_space(6.0);
    ui.label(egui::RichText::new(t!("unlock.note")).weak());
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
        ui.horizontal(|ui| {
            let ready = !busy && !dlg.password.is_empty();
            if ui
                .add_enabled(ready, egui::Button::new(t!("unlock.ok")))
                .clicked()
            {
                request = Some(Request::Apply);
            }
            if ui.button(t!("unlock.close")).clicked() {
                request = Some(Request::Close);
            }
        });
    });
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rights_open_what_a_refused_session_blocked() {
        use crate::app::document::DocView;
        use crate::pdf::edit::EditError;
        let mut doc = DocView::for_test();
        doc.rights = Rights {
            may_print: false,
            may_copy: false,
            may_annotate: false,
            may_assemble: false,
            ..Rights::ALL
        };
        doc.print_denied = true;
        doc.copy_denied = true;
        doc.edit.pages_allowed = false;
        doc.edit.failure = Some(EditError::Forbidden);
        doc.pane.comments = crate::panes::CommentList::Failed(EditError::Forbidden);
        doc.take_rights(Rights::ALL);
        assert!(doc.rights.all() && !doc.print_denied && !doc.copy_denied);
        assert!(doc.edit.pages_allowed && doc.edit.failure.is_none());
        assert_eq!(doc.pane.comments, crate::panes::CommentList::Unknown);
        // A session that is there keeps its list.
        doc.edit.phase = Phase::Ready;
        doc.edit.failure = Some(EditError::Changed);
        doc.pane.comments = crate::panes::CommentList::Failed(EditError::Changed);
        doc.take_rights(Rights::ALL);
        assert!(doc.edit.failure.is_some());
        assert_eq!(
            doc.pane.comments,
            crate::panes::CommentList::Failed(EditError::Changed)
        );
    }

    #[test]
    fn wiping_forgets_the_password_and_changes_the_field() {
        let mut dlg = UnlockDialog {
            password: "owner".into(),
            ..UnlockDialog::default()
        };
        let epoch = dlg.epoch;
        dlg.wipe();
        assert!(dlg.password.is_empty());
        assert_ne!(dlg.epoch, epoch);
    }

    #[test]
    fn busy_only_for_the_document_of_the_window() {
        let mut dlg = UnlockDialog {
            doc: Some(2),
            ..UnlockDialog::default()
        };
        assert!(!dlg.busy());
        dlg.asked = Some(1);
        assert!(!dlg.busy());
        dlg.asked = Some(2);
        assert!(dlg.busy());
    }
}
