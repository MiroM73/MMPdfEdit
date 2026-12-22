//! Help → Default app for PDF files (a tool window, Windows only): registers MM PdfEdit for
//! `.pdf` per user and shows which program opens PDFs now.

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::fileassoc::{self, ExtStatus};

const GREEN: egui::Color32 = egui::Color32::from_rgb(60, 170, 80);
const ORANGE: egui::Color32 = egui::Color32::from_rgb(230, 150, 40);

impl App {
    /// Help → Default app: opens the window with the current state of the registration.
    pub(in crate::app) fn open_assoc_dialog(&mut self) {
        self.assoc = Some(fileassoc::info());
        self.assoc_win.open();
    }

    pub(in crate::app) fn assoc_window(&mut self, ctx: &egui::Context) {
        let Some(info) = self.assoc.take() else {
            return;
        };
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("assoc.title"),
            default_size: [560.0, 330.0],
            min_size: [400.0, 220.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.assoc_win, ToolWindow::new("assoc"));
        let mut state = std::mem::take(&mut self.cfg.assoc_window);
        let before = state.clone();
        let mut action = None;
        let mut settings_err = None;
        let elevated = self.elevated;
        window.show(ctx, native, &spec, &mut state, |ui| {
            ui.add(egui::Label::new(t!("assoc.intro")).wrap());
            ui.add_space(6.0);
            egui::Grid::new("assoc_grid")
                .spacing([20.0, 4.0])
                .show(ui, |ui| {
                    for (ext, status) in &info.exts {
                        ui.monospace(*ext);
                        match status {
                            ExtStatus::Ours => {
                                ui.colored_label(GREEN, t!("assoc.ext.ours"));
                            }
                            ExtStatus::Other(prog) => {
                                ui.colored_label(ORANGE, t!("assoc.ext.other", prog = prog));
                            }
                            ExtStatus::OtherCopy(_) => {
                                // Short status in the grid cell (a wrapping label in a grid
                                // column gets no width); the path goes below the grid.
                                ui.colored_label(ORANGE, t!("assoc.ext.other_copy"));
                            }
                            ExtStatus::None => {
                                ui.label(t!("assoc.ext.none"));
                            }
                        }
                        ui.end_row();
                    }
                });
            for (_, status) in &info.exts {
                if let ExtStatus::OtherCopy(path) = status {
                    // Own line with the full window width: wraps between words / at the end of
                    // the line; the whole path is also in the tooltip.
                    ui.add(egui::Label::new(egui::RichText::new(path).color(ORANGE)).wrap())
                        .on_hover_text(path);
                }
            }
            if let Some(cmd) = &info.command
                && !info.this_exe
            {
                ui.add_space(4.0);
                ui.colored_label(ORANGE, t!("assoc.other_copy", command = cmd));
            }
            if crate::portable::is_on() {
                ui.add_space(4.0);
                let exe = std::env::current_exe()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                ui.add(egui::Label::new(t!("assoc.portable", path = exe)).wrap());
            }
            if elevated {
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(egui::RichText::new(t!("assoc.elevated")).color(ORANGE))
                        .wrap(),
                );
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button(format!("✔ {}", t!("assoc.register"))).clicked() {
                    action = Some(true);
                }
                if ui
                    .add_enabled(
                        info.command.is_some(),
                        egui::Button::new(t!("assoc.unregister")),
                    )
                    .clicked()
                {
                    action = Some(false);
                }
            });
            if info
                .exts
                .iter()
                .any(|(_, s)| matches!(s, ExtStatus::Other(_) | ExtStatus::OtherCopy(_)))
            {
                ui.add_space(6.0);
                ui.add(egui::Label::new(t!("assoc.choice_hint")).wrap());
                if ui
                    .button(format!("⚙ {}", t!("assoc.open_settings")))
                    .clicked()
                    && let Err(e) = fileassoc::open_default_apps_settings()
                {
                    settings_err = Some(e.to_string());
                }
            }
            ui.add_space(4.0);
            ui.weak(t!("assoc.move_hint"));
        });
        match action {
            Some(true) => {
                let res = fileassoc::register(&t!("assoc.type_name"));
                self.info(match res {
                    Ok(()) => match fileassoc::other_program(&fileassoc::info().exts) {
                        None => t!("assoc.registered"),
                        Some(other) => {
                            // Windows keeps the user's earlier choice: lead to the real switch.
                            if let Err(e) = fileassoc::open_default_apps_settings() {
                                settings_err = Some(e.to_string());
                            }
                            t!("assoc.registered_other", prog = other)
                        }
                    },
                    Err(e) => t!("assoc.failed", error = e),
                });
            }
            Some(false) => {
                let res = fileassoc::unregister();
                self.info(match res {
                    Ok(()) => t!("assoc.unregistered"),
                    Err(e) => t!("assoc.failed", error = e),
                });
            }
            None => {}
        }
        if let Some(e) = settings_err {
            self.info(e);
        }
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.assoc_window = state;
        // Keep the state while the window is open (refreshed after a change).
        let open = window.is_open();
        // The user switches the default in the Windows settings: re-read the state now and then.
        let stale = open && {
            thread_local!(static LAST: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) });
            let now = ctx.input(|i| i.time);
            ctx.request_repaint_after(Duration::from_secs(2));
            LAST.with(|last| {
                let stale = now - last.get() >= 2.0;
                if stale || action.is_some() {
                    last.set(now);
                }
                stale
            })
        };
        self.assoc = open.then(|| {
            if action.is_some() || stale {
                fileassoc::info()
            } else {
                info
            }
        });
        self.assoc_win = window;
    }
}
