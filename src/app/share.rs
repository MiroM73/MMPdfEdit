//! The Share tab (#118): the file of the document by e-mail, on the clipboard, in the program
//! Windows uses for it, in Explorer. The copy and the folder are the commands of the tab menu
//! (`tabmenu.rs`); the mail and the "Open with" dialog may block, so they run on a thread that
//! reports back through a channel.

use crate::app::tabmenu::TabCmd;
use crate::app::*;
use crate::mail::{self, MailError};
use std::sync::mpsc::{Receiver, Sender, channel};

/// What a thread of the Share tab tells the UI: the text for the status bar.
pub(in crate::app) struct ShareState {
    tx: Sender<String>,
    rx: Receiver<String>,
    ctx: egui::Context,
    /// Makes the folders of the temporary copies of this run differ.
    counter: u32,
}

impl ShareState {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, rx) = channel();
        ShareState {
            tx,
            rx,
            ctx: ctx.clone(),
            counter: 0,
        }
    }
}

/// What the question about unsaved changes of Send by E-mail was answered.
enum Send {
    Saved,
    WithChanges,
    Cancel,
}

/// The status text for a mail that could not be started (`None`: the user cancelled it).
fn mail_failure(error: MailError) -> Option<String> {
    match error {
        MailError::Cancelled => None,
        MailError::NoClient(code) => Some(t!("share.mail.no_client", code = code)),
        MailError::Failed(e) => Some(t!("share.mail.failed", error = e)),
    }
}

impl App {
    /// Whether the active document has a file the Share commands can use.
    pub(in crate::app) fn has_shareable_file(&self) -> bool {
        self.tabs
            .get(self.active)
            .is_some_and(|t| t.doc.is_some() && t.read_from.is_none())
    }

    /// Removes the temporary copies of earlier runs that are over a day old (at start-up).
    pub(in crate::app) fn clean_mail_folders(&self) {
        std::thread::spawn(|| {
            mail::remove_stale(&mail::temp_root(), std::time::SystemTime::now());
        });
    }

    /// Takes over what the threads of the Share tab reported.
    pub(in crate::app) fn poll_share(&mut self) {
        while let Ok(text) = self.share.rx.try_recv() {
            self.info(text);
        }
    }

    /// Runs a command of the tab menu for the active tab.
    pub(in crate::app) fn share_tab_command(&mut self, ctx: &egui::Context, cmd: TabCmd) {
        if self.has_shareable_file() {
            self.run_tab_command(ctx, self.active, cmd);
        }
    }

    /// Share → Open in Default Program: the saved file, in the program Windows has for it.
    pub(in crate::app) fn share_open_default(&mut self) {
        let Some(tab) = self
            .tabs
            .get(self.active)
            .filter(|_| self.has_shareable_file())
        else {
            return;
        };
        if let Err(e) = open::that_detached(&tab.path) {
            self.info(t!("share.open_failed", error = e));
        }
    }

    /// Share → Open With…: the "Open with" dialog for the saved file.
    pub(in crate::app) fn share_open_with(&mut self) {
        let Some(tab) = self
            .tabs
            .get(self.active)
            .filter(|_| self.has_shareable_file())
        else {
            return;
        };
        let path = tab.path.clone();
        let (tx, ctx) = (self.share.tx.clone(), self.share.ctx.clone());
        std::thread::spawn(move || {
            if let Err(e) = crate::shellfile::open_with(&path) {
                let _ = tx.send(t!("share.open_failed", error = e));
                ctx.request_repaint();
            }
        });
    }

    /// Share → Send by E-mail…: with unsaved changes the user chooses between the saved file and
    /// a temporary copy with the changes.
    pub(in crate::app) fn share_email(&mut self) {
        let Some(tab) = self
            .tabs
            .get(self.active)
            .filter(|_| self.has_shareable_file())
        else {
            return;
        };
        let unsaved = tab.doc.as_ref().is_some_and(|d| d.edit.unsaved());
        let path = tab.path.clone();
        let name = tab.name();
        let choice = if unsaved {
            self.ask_what_to_send(&name)
        } else {
            Send::Saved
        };
        match choice {
            Send::Cancel => {}
            Send::Saved => self.mail_file(path),
            Send::WithChanges => {
                let Some(file) = path.file_name() else {
                    return;
                };
                self.share.counter += 1;
                let target = mail::new_folder(&mail::temp_root(), self.share.counter)
                    .map(|dir| dir.join(file));
                match target {
                    Ok(target) => {
                        self.start_mail_copy(target);
                    }
                    Err(e) => self.info(t!("share.mail.failed", error = e)),
                }
            }
        }
    }

    fn ask_what_to_send(&self, name: &str) -> Send {
        let (saved, changes, cancel) = (
            t!("share.mail.send_saved"),
            t!("share.mail.send_changes"),
            t!("share.mail.cancel"),
        );
        let answer = crate::modal::message(
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Info)
                .set_title(t!("share.mail.title"))
                .set_description(t!("share.mail.unsaved", file = name))
                .set_buttons(rfd::MessageButtons::YesNoCancelCustom(
                    saved.clone(),
                    changes.clone(),
                    cancel,
                )),
        );
        match answer {
            rfd::MessageDialogResult::Custom(c) if c == saved => Send::Saved,
            rfd::MessageDialogResult::Custom(c) if c == changes => Send::WithChanges,
            rfd::MessageDialogResult::Yes => Send::Saved,
            rfd::MessageDialogResult::No => Send::WithChanges,
            _ => Send::Cancel,
        }
    }

    /// Opens a new message with the file attached, on a thread (some mail programs return only
    /// when the window is closed).
    pub(in crate::app) fn mail_file(&mut self, path: PathBuf) {
        self.info(t!("share.mail.starting"));
        let (tx, ctx) = (self.share.tx.clone(), self.share.ctx.clone());
        std::thread::spawn(move || {
            let subject = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let text = match mail::send(&path, &subject) {
                Ok(()) => t!("share.mail.done"),
                Err(e) => mail_failure(e).unwrap_or_else(|| t!("share.mail.cancelled")),
            };
            let _ = tx.send(text);
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancelled_mail_is_no_error_and_a_missing_client_names_the_code() {
        assert!(mail_failure(MailError::Cancelled).is_none());
        assert!(mail_failure(MailError::NoClient(3)).unwrap().contains('3'));
    }
}
