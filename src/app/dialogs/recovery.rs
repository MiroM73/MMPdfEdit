//! "Recover unsaved changes?" at start, when the last run left recovery copies behind (#62).

use crate::app::native_window::ToolSpec;
use crate::app::recover::problem_text;
use crate::app::*;

impl App {
    pub(in crate::app) fn recovery_window(&mut self, ctx: &egui::Context) {
        if !self.recovery_win.is_open() {
            return;
        }
        let spec = ToolSpec {
            title: t!("recovery.title"),
            default_size: [560.0, 300.0],
            min_size: [420.0, 200.0],
            on_top: true,
        };
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let mut state = self.cfg.recovery_window.clone();
        let before = state.clone();
        let mut window = std::mem::replace(
            &mut self.recovery_win,
            native_window::ToolWindow::new("recovery"),
        );
        let mut offer = std::mem::take(&mut self.recovery.offer);
        let mut answer = None;
        let mut later = false;
        window.show(ctx, native, &spec, &mut state, |ui| {
            ui.label(t!("recovery.question"));
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(ui.available_height() - 40.0)
                .show(ui, |ui| {
                    for item in &mut offer {
                        let header = &item.found.header;
                        let path = header.path();
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut item.selected, "");
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new(name).strong());
                                ui.weak(path.display().to_string());
                                match &item.problem {
                                    Some(problem) => {
                                        ui.colored_label(
                                            ui.visuals().error_fg_color,
                                            problem_text(problem),
                                        );
                                    }
                                    None => {
                                        ui.weak(t!(
                                            "recovery.item",
                                            time = local_time(header.written),
                                            pages = header.pages
                                        ));
                                    }
                                }
                            });
                        });
                        ui.add_space(4.0);
                    }
                });
            ui.add_space(8.0);
            let any = offer.iter().any(|o| o.selected && o.problem.is_none());
            let chosen = offer.iter().any(|o| o.selected);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(any, egui::Button::new(t!("recovery.recover")))
                    .clicked()
                {
                    answer = Some(true);
                }
                if ui
                    .add_enabled(chosen, egui::Button::new(t!("recovery.discard")))
                    .clicked()
                {
                    answer = Some(false);
                }
                if ui.button(t!("recovery.later")).clicked() {
                    later = true;
                }
            });
        });
        self.recovery.offer = offer;
        if later {
            window.close();
        }
        let closed = !window.is_open();
        self.recovery_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.recovery_window = state;
        match answer {
            Some(true) => self.recover_chosen(ctx),
            Some(false) => self.discard_chosen(),
            None if closed => self.recovery.offer.clear(),
            None => return,
        }
        self.recovery_win.close();
        ctx.request_repaint();
    }
}

fn local_time(secs: u64) -> String {
    i64::try_from(secs)
        .ok()
        .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}
