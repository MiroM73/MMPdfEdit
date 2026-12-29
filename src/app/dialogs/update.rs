//! New versions (#42, taken from MM PortLens / RusTrace): the check in the background, the Updates
//! window (Help -> Check for Updates), download + install and the restart. A tool window, see
//! `native_window.rs`; the logic is in `update.rs`.

use std::sync::atomic::Ordering;
use std::sync::mpsc;

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::config::UpdateCheck;
use crate::update::{self, CheckError, Progress, Release, Updates};

/// Where the check / installation is.
#[derive(Default)]
pub(in crate::app) enum UpdateState {
    #[default]
    Idle,
    Checking {
        rx: mpsc::Receiver<Result<Option<Updates>, CheckError>>,
        /// The automatic check at start: says nothing unless there is a newer version.
        silent: bool,
    },
    /// Nothing was released yet.
    NoRelease,
    Checked(Updates),
    Failed(CheckError),
    Installing {
        rx: mpsc::Receiver<Result<Vec<String>, String>>,
        progress: Arc<Progress>,
        release: Release,
        exe: PathBuf,
    },
    InstallFailed {
        error: String,
        release: Release,
    },
}

/// A button pressed in the window.
enum UpdateAction {
    Install(Release),
    Check,
    Skip(String),
    Close,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl App {
    /// The check at start-up, when the settings ask for one.
    pub(in crate::app) fn auto_update_check(&mut self, ctx: &egui::Context) {
        if self.cfg.update_when.due(self.cfg.update_last_check, now()) {
            self.start_update_check(ctx, true);
        }
    }

    /// Asks GitHub for the releases in a background thread.
    pub(in crate::app) fn start_update_check(&mut self, ctx: &egui::Context, silent: bool) {
        match &mut self.update {
            // The user asks while the silent check still runs: show its result.
            UpdateState::Checking { silent: s, .. } => {
                *s &= silent;
                return;
            }
            UpdateState::Installing { .. } => return,
            _ => {}
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("mmpdfedit-update".into())
            .spawn(move || {
                let _ = tx.send(update::fetch_updates());
                ctx.request_repaint();
            });
        self.update = match spawned {
            Ok(_) => UpdateState::Checking { rx, silent },
            Err(e) => UpdateState::Failed(e.to_string().into()),
        };
    }

    /// Help -> Check for Updates.
    pub(in crate::app) fn show_updates(&mut self, ctx: &egui::Context) {
        self.update_win.open();
        self.start_update_check(ctx, false);
    }

    /// Takes over the results of the check / installation.
    pub(in crate::app) fn poll_update(&mut self, ctx: &egui::Context) {
        match &self.update {
            UpdateState::Checking { rx, silent } => {
                let silent = *silent;
                let res = match rx.try_recv() {
                    Ok(res) => res,
                    Err(mpsc::TryRecvError::Empty) => return,
                    Err(mpsc::TryRecvError::Disconnected) => Err(t!("error.internal").into()),
                };
                // A passing problem of GitHub / the network does not count as a check: the daily
                // check is tried again at the next start.
                if let Err(e) = &res {
                    crate::diag::warn("update", format!("check failed: {}", e.message));
                }
                if !matches!(&res, Err(e) if e.transient) {
                    self.cfg.update_last_check = now();
                    self.cfg_dirty = true;
                }
                self.update = match res {
                    Ok(Some(u)) => {
                        let newer = u.is_newer();
                        self.update_available = newer.then(|| u.latest.version.clone());
                        // A skipped version opens no window at start-up, a newer one does.
                        let tell = newer && u.latest.version != self.cfg.update_skipped;
                        if silent && tell {
                            self.update_win.open();
                        }
                        UpdateState::Checked(u)
                    }
                    Ok(None) => UpdateState::NoRelease,
                    // A failed automatic check (e.g. offline) is not reported.
                    Err(_) if silent => UpdateState::Idle,
                    Err(e) => UpdateState::Failed(e),
                };
            }
            UpdateState::Installing {
                rx, release, exe, ..
            } => {
                let res = match rx.try_recv() {
                    Ok(res) => res,
                    Err(mpsc::TryRecvError::Empty) => {
                        // The progress bar moves.
                        ctx.request_repaint_after(Duration::from_millis(100));
                        return;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => Err(t!("error.internal")),
                };
                let (release, exe) = (release.clone(), exe.clone());
                match res {
                    Ok(warnings) => {
                        for w in warnings {
                            eprintln!("update: {w}");
                        }
                        self.update = UpdateState::Idle;
                        self.restart_when_saved(ctx, exe);
                    }
                    Err(error) => self.update = UpdateState::InstallFailed { error, release },
                }
            }
            _ => {}
        }
    }

    /// Starts the installed version; the caller then closes the window.
    pub(in crate::app) fn restart_after_update(
        &mut self,
        exe: &std::path::Path,
    ) -> Result<(), String> {
        // The settings first, the new program reads them.
        self.save_config(true);
        // The owner of the session gets its tabs back from it, another window passes its files.
        let files: Vec<PathBuf> = if self.owns_session {
            Vec::new()
        } else {
            self.tabs
                .iter()
                .filter(|t| t.signed.is_none() && !t.parked)
                .map(|t| t.path.clone())
                .collect()
        };
        update::restart(exe, &files).map_err(|e| t!("update.restart_failed", error = e))
    }

    /// Downloads and installs the release in a background thread.
    fn start_install(&mut self, ctx: &egui::Context, release: Release) {
        let progress = Arc::new(Progress::default());
        let (tx, rx) = mpsc::channel();
        let exe = std::env::current_exe();
        let spawned = exe.and_then(|exe| {
            let (prog, rel, path, ctx) =
                (progress.clone(), release.clone(), exe.clone(), ctx.clone());
            std::thread::Builder::new()
                .name("mmpdfedit-update".into())
                .spawn(move || {
                    let _ = tx.send(update::download_and_install(&rel, &path, &prog));
                    ctx.request_repaint();
                })
                .map(|_| exe)
        });
        self.update = match spawned {
            Ok(exe) => UpdateState::Installing {
                rx,
                progress,
                release,
                exe,
            },
            Err(e) => UpdateState::InstallFailed {
                error: e.to_string(),
                release,
            },
        };
    }

    pub(in crate::app) fn update_window(&mut self, ctx: &egui::Context) {
        if !self.update_win.is_open() {
            return;
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("update.title"),
            default_size: [580.0, 460.0],
            min_size: [420.0, 260.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.update_win, ToolWindow::new("update"));
        let mut state = std::mem::take(&mut self.cfg.update_window);
        let before = state.clone();
        let mut action = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            action = self.update_ui(ui);
        });
        // The window stays while the update is being installed (its Cancel button is there).
        if matches!(self.update, UpdateState::Installing { .. }) && !window.is_open() {
            window.open();
        }
        self.update_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.update_window = state;
        match action {
            Some(UpdateAction::Install(r)) => self.start_install(ctx, r),
            Some(UpdateAction::Check) => self.start_update_check(ctx, false),
            Some(UpdateAction::Skip(v)) => {
                self.cfg.update_skipped = v;
                self.cfg_dirty = true;
                self.update_available = None;
                self.update_win.close();
            }
            Some(UpdateAction::Close) => self.update_win.close(),
            None => {}
        }
    }

    fn update_ui(&mut self, ui: &mut egui::Ui) -> Option<UpdateAction> {
        let mut action = None;
        let error_color = ui.visuals().error_fg_color;
        let warn_color = ui.visuals().warn_fg_color;
        // A restart would cut a print job short.
        let printing = self.print_job.is_some();
        ui.label(t!("update.current", version = update::current_version()));
        ui.add_space(6.0);
        match &self.update {
            UpdateState::Idle => {}
            UpdateState::Checking { .. } => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t!("update.checking"));
                });
            }
            UpdateState::NoRelease => {
                ui.label(t!("update.no_release"));
            }
            UpdateState::Failed(e) => {
                ui.colored_label(error_color, t!("update.check_failed", error = e));
                if e.server {
                    ui.hyperlink_to(t!("update.github_status"), update::GITHUB_STATUS_URL);
                }
            }
            UpdateState::Checked(u) if u.is_newer() => {
                let r = &u.latest;
                ui.strong(t!("update.new_version", version = r.version));
                if u.missed.len() > 1 {
                    ui.label(t!("update.behind", count = u.missed.len()));
                }
                ui.add_space(4.0);
                // The notes take what the buttons below leave free.
                let height = (ui.available_height() - 150.0).max(80.0);
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| match u.missed.as_slice() {
                        [only] => notes_ui(ui, &only.notes),
                        // One section per missed version, the newest one open.
                        missed => {
                            for (i, m) in missed.iter().enumerate() {
                                let title = if m.date.is_empty() {
                                    m.version.clone()
                                } else {
                                    format!("{} – {}", m.version, m.date)
                                };
                                egui::CollapsingHeader::new(egui::RichText::new(title).strong())
                                    .id_salt(("update_notes", &m.version))
                                    .default_open(i == 0)
                                    .show(ui, |ui| notes_ui(ui, &m.notes));
                            }
                        }
                    });
                ui.add_space(6.0);
                let package = cfg!(windows) && r.zip.is_some() && r.sha256.is_some();
                if !package {
                    ui.colored_label(warn_color, t!("update.no_package"));
                } else if printing {
                    ui.colored_label(warn_color, t!("update.printing"));
                } else {
                    let dir = std::env::current_exe()
                        .ok()
                        .and_then(|p| p.parent().map(|d| d.display().to_string()))
                        .unwrap_or_default();
                    ui.add(egui::Label::new(t!("update.install_hint", dir = dir)).wrap());
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let install = egui::Button::new(t!("update.install"));
                    if ui.add_enabled(package && !printing, install).clicked() {
                        action = Some(UpdateAction::Install(r.clone()));
                    }
                    if ui.button(t!("update.release_page")).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&r.page));
                    }
                    if ui.button(t!("update.skip")).clicked() {
                        action = Some(UpdateAction::Skip(r.version.clone()));
                    }
                    if ui.button(t!("update.later")).clicked() {
                        action = Some(UpdateAction::Close);
                    }
                });
            }
            UpdateState::Checked(Updates { latest: r, .. }) => {
                ui.label(t!("update.up_to_date", version = r.version));
                ui.hyperlink_to(t!("update.release_page"), &r.page);
            }
            UpdateState::Installing {
                progress, release, ..
            } => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t!("update.downloading", version = release.version));
                });
                let received = progress.received.load(Ordering::Relaxed);
                let total = progress.total.load(Ordering::Relaxed);
                let (fraction, text) = if total > 0 {
                    let text = format!("{} / {}", format_size(received), format_size(total));
                    (received as f32 / total as f32, text)
                } else {
                    (0.0, format_size(received))
                };
                ui.add(egui::ProgressBar::new(fraction).text(text));
                if ui.button(t!("update.cancel")).clicked() {
                    progress.cancel.store(true, Ordering::Relaxed);
                }
            }
            UpdateState::InstallFailed { error, release } => {
                ui.colored_label(error_color, t!("update.install_failed", error = error));
                ui.add(egui::Label::new(t!("update.install_failed_hint")).wrap());
                ui.hyperlink_to(t!("update.release_page"), &release.page);
            }
        }
        ui.add_space(6.0);
        let busy = matches!(
            self.update,
            UpdateState::Checking { .. } | UpdateState::Installing { .. }
        );
        let again = egui::Button::new(t!("update.check_again"));
        if ui.add_enabled(!busy, again).clicked() {
            action = Some(UpdateAction::Check);
        }
        ui.separator();
        self.update_when_ui(ui);
        action
    }

    /// When to look for a new version (the Updates window and Preferences).
    pub(in crate::app) fn update_when_ui(&mut self, ui: &mut egui::Ui) {
        self.cfg_dirty |= update_when_row(ui, &mut self.cfg);
    }
}

/// The choice of when to look for a new version; true when it changed.
pub(in crate::app) fn update_when_row(ui: &mut egui::Ui, cfg: &mut Config) -> bool {
    ui.horizontal_wrapped(|ui| {
        let mut changed = false;
        ui.label(t!("update.when"));
        for when in UpdateCheck::ALL {
            changed |= ui
                .radio_value(&mut cfg.update_when, when, t!(when.label_key()))
                .changed();
        }
        changed
    })
    .inner
}

/// Release notes as plain lines (headings bold).
fn notes_ui(ui: &mut egui::Ui, notes: &str) {
    for (heading, line) in update::plain_notes(notes) {
        if heading {
            ui.add_space(4.0);
            ui.strong(line);
        } else {
            ui.add(egui::Label::new(line).wrap());
        }
    }
}

/// "1.4 MB" / "830 KB" for the download progress.
fn format_size(bytes: u64) -> String {
    if bytes >= 1 << 20 {
        format!("{:.1} MB", bytes as f64 / (1u64 << 20) as f64)
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

#[cfg(test)]
mod tests {
    use super::format_size;

    #[test]
    fn sizes() {
        assert_eq!(format_size(0), "0 KB");
        assert_eq!(format_size(1500), "2 KB");
        assert_eq!(format_size(3 << 20), "3.0 MB");
    }
}
