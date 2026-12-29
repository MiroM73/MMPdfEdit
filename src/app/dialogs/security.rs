//! The Security Properties window (Protect → Security Properties…, #19): set, change or remove the
//! password that opens the document, the password that guards its permissions, and the
//! permissions. The result is a new file (`pdf/edit/security.rs`, written by the thread of a
//! cleaned copy): the document that is open is not changed. The passwords live only in this window
//! and in the thread; they are wiped when the window closes or the copy starts.

use lopdf::Permissions;

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::pdf::edit::{EditError, NewSecurity, Security, SecurityChange};

/// What the window asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    /// Passwords and / or permissions.
    #[default]
    Protect,
    /// No passwords, no restrictions.
    Remove,
}

/// The permissions as the window lists them: the flag, the label and whether it is allowed.
const PERMISSIONS: [(Permissions, &str); 7] = [
    (Permissions::PRINTABLE, "security.perm.print"),
    (
        Permissions::PRINTABLE_IN_HIGH_QUALITY,
        "security.perm.print_high",
    ),
    (Permissions::COPYABLE, "security.perm.copy"),
    (Permissions::MODIFIABLE, "security.perm.modify"),
    (Permissions::ANNOTABLE, "security.perm.annotate"),
    (Permissions::FILLABLE, "security.perm.fill"),
    (Permissions::ASSEMBLABLE, "security.perm.assemble"),
];

pub(in crate::app) struct SecurityDialog {
    mode: Mode,
    /// The permissions password of the file now (a protected file only).
    current: String,
    open: String,
    open_again: String,
    owner: String,
    owner_again: String,
    /// What readers may do.
    allowed: Permissions,
    error: Option<String>,
    /// Changes whenever the passwords are dropped: the fields get new ids, so the undo history of
    /// their text edits (which holds the old text) is not reachable.
    epoch: u32,
}

impl Default for SecurityDialog {
    fn default() -> Self {
        Self {
            mode: Mode::Protect,
            current: String::new(),
            open: String::new(),
            open_again: String::new(),
            owner: String::new(),
            owner_again: String::new(),
            allowed: Permissions::all(),
            error: None,
            epoch: 0,
        }
    }
}

impl SecurityDialog {
    /// Forgets every password.
    fn wipe(&mut self) {
        for text in [
            &mut self.current,
            &mut self.open,
            &mut self.open_again,
            &mut self.owner,
            &mut self.owner_again,
        ] {
            text.clear();
        }
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// What the window asks for, or why it cannot be done.
    fn security(&self) -> Result<Security, String> {
        let current = self.current.clone();
        if self.mode == Mode::Remove {
            return Ok(Security::Change(SecurityChange {
                current_owner: current,
                new: None,
            }));
        }
        if self.open != self.open_again || self.owner != self.owner_again {
            return Err(t!("security.err.mismatch"));
        }
        let new = NewSecurity {
            open: self.open.clone(),
            owner: self.owner.clone(),
            permissions: self.allowed,
        };
        if new.open.is_empty() && new.owner.is_empty() && self.allowed == Permissions::all() {
            return Err(t!("security.err.nothing"));
        }
        new.check().map_err(|e| message(&e))?;
        Ok(Security::Change(SecurityChange {
            current_owner: current,
            new: Some(new),
        }))
    }
}

fn message(error: &EditError) -> String {
    match error {
        EditError::OwnerRequired => t!("security.err.owner_required"),
        EditError::OwnerPassword => t!("security.err.owner_password"),
        other => t!("copy.error", error = other),
    }
}

enum Request {
    Apply,
    Close,
}

impl App {
    /// Protect → Security Properties…
    pub(in crate::app) fn open_security_dialog(&mut self) {
        self.security_dlg.error = None;
        self.security_win.open_for(self.here(), false);
    }

    /// The copy could not be made because of the owner password: the window is shown again.
    pub(in crate::app) fn security_failed(&mut self, error: &EditError) {
        if self.security_win.owner().is_none() {
            // Its main window was closed meanwhile (#130).
            self.info(message(error));
            return;
        }
        self.security_dlg.error = Some(message(error));
        self.security_win.open();
    }

    pub(in crate::app) fn security_window(&mut self, ctx: &egui::Context) {
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("security.title"),
            default_size: [520.0, 560.0],
            min_size: [440.0, 460.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.security_win, ToolWindow::new("security"));
        let mut state = std::mem::take(&mut self.cfg.security_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.security_dlg);
        let mut request = None;
        let has_document = self.doc().is_some();
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = security_ui(ui, &mut dlg, has_document);
        });
        self.security_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.security_window = state;
        match request {
            Some(Request::Apply) if self.other_document(&self.security_win).is_some() => {
                dlg.error = self.other_document(&self.security_win);
            }
            Some(Request::Apply) => match dlg.security() {
                Err(error) => dlg.error = Some(error),
                Ok(security) => {
                    let (title, name) = match dlg.mode {
                        Mode::Protect => ("security.pick", "security.name_protected"),
                        Mode::Remove => ("security.pick_removed", "security.name_removed"),
                    };
                    // The file dialog is modal; the copy starts when a file is chosen.
                    if self.start_copy_of(None, security, title, name) {
                        dlg.error = None;
                        dlg.wipe();
                        self.security_win.close();
                    }
                }
            },
            Some(Request::Close) => {
                dlg.error = None;
                dlg.wipe();
                self.security_win.close();
            }
            None => {}
        }
        self.security_dlg = dlg;
    }
}

/// A password field: hidden, with an id that changes when the passwords are wiped.
fn password_row(ui: &mut egui::Ui, label: String, text: &mut String, epoch: u32, id: &str) {
    ui.label(label);
    ui.add(
        egui::TextEdit::singleline(text)
            .id_salt((id, epoch))
            .password(true)
            .desired_width(uizoom::px(ui.ctx(), 240.0)),
    );
    ui.end_row();
}

fn security_ui(ui: &mut egui::Ui, dlg: &mut SecurityDialog, has_document: bool) -> Option<Request> {
    let mut request = None;
    ui.label(t!("security.intro"));
    ui.add_space(6.0);
    ui.radio_value(&mut dlg.mode, Mode::Protect, t!("security.mode.protect"));
    ui.radio_value(&mut dlg.mode, Mode::Remove, t!("security.mode.remove"));
    ui.add_space(8.0);
    let epoch = dlg.epoch;
    egui::Grid::new("security_grid")
        .num_columns(2)
        .spacing([14.0, 8.0])
        .show(ui, |ui| {
            password_row(
                ui,
                t!("security.current"),
                &mut dlg.current,
                epoch,
                "security_current",
            );
            if dlg.mode == Mode::Protect {
                password_row(
                    ui,
                    t!("security.open"),
                    &mut dlg.open,
                    epoch,
                    "security_open",
                );
                password_row(
                    ui,
                    t!("security.open_again"),
                    &mut dlg.open_again,
                    epoch,
                    "security_open_again",
                );
                password_row(
                    ui,
                    t!("security.owner"),
                    &mut dlg.owner,
                    epoch,
                    "security_owner",
                );
                password_row(
                    ui,
                    t!("security.owner_again"),
                    &mut dlg.owner_again,
                    epoch,
                    "security_owner_again",
                );
            }
        });
    ui.label(egui::RichText::new(t!("security.current.hint")).weak());
    if dlg.mode == Mode::Protect {
        ui.add_space(8.0);
        ui.label(t!("security.permissions"));
        for (flag, label) in PERMISSIONS {
            let mut allowed = dlg.allowed.contains(flag);
            if ui.checkbox(&mut allowed, t!(label)).changed() {
                dlg.allowed.set(flag, allowed);
            }
        }
        ui.add_space(4.0);
        ui.label(egui::RichText::new(t!("security.note")).weak());
    }
    ui.add_space(8.0);
    if let Some(error) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(has_document, egui::Button::new(t!("security.apply")))
                .clicked()
            {
                request = Some(Request::Apply);
            }
            if ui.button(t!("security.close")).clicked() {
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
    fn the_window_checks_what_the_file_needs() {
        let mut dlg = SecurityDialog::default();
        // Nothing asked for.
        assert!(dlg.security().is_err());
        // Two different spellings of the password.
        dlg.open = "a".into();
        dlg.open_again = "b".into();
        assert!(dlg.security().is_err());
        // A password to open is enough when nothing is forbidden ...
        dlg.open_again = "a".into();
        assert!(dlg.security().is_ok());
        // ... but a restriction needs an owner password.
        dlg.allowed.remove(Permissions::PRINTABLE);
        assert!(dlg.security().is_err());
        dlg.owner = "o".into();
        dlg.owner_again = "o".into();
        assert!(dlg.security().is_ok());
        // Remove needs nothing but the current password.
        dlg.mode = Mode::Remove;
        assert!(matches!(
            dlg.security(),
            Ok(Security::Change(SecurityChange { new: None, .. }))
        ));
        dlg.current = "x".into();
        dlg.wipe();
        assert!(dlg.current.is_empty() && dlg.open.is_empty());
    }
}
