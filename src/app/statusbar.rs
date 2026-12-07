//! The status bar: messages and warnings on the left; on the right the page navigation (first /
//! previous / page number box / next / last) and the zoom (minus, slider, plus, percent).

use crate::app::*;
use crate::view::{self, ZoomMode};

/// Size of the little icons of the status bar (points).
const ICON: f32 = 14.0;

impl App {
    pub(in crate::app) fn status_bar(&mut self, ui: &mut egui::Ui) {
        if let Some((_, at)) = &self.status_info
            && at.elapsed() > Duration::from_secs(8)
        {
            self.status_info = None;
        }
        let page_state = self.doc().map(|d| (d.current, d.pages.len(), d.percent));
        let print_progress = self.print_job.as_ref().map(|j| j.progress());
        ui.horizontal(|ui| {
            if let Some((done, total)) = print_progress {
                ui.label(t!("print.progress", done = done, total = total));
                if ui.small_button(t!("print.cancel_job")).clicked() {
                    self.cancel_print();
                }
                ui.separator();
            }
            if let Some(version) = &self.update_available
                && ui
                    .small_button(format!("⬆ {version}"))
                    .on_hover_text(t!("update.available", version = version))
                    .clicked()
            {
                self.update_win.open();
            }
            ui.label(self.status_info.as_ref().map_or("", |(s, _)| s.as_str()));
            if self.elevated {
                ui.colored_label(ui.visuals().warn_fg_color, t!("warn.elevated"))
                    .on_hover_text(t!("warn.elevated.hint"));
            }
            let Some((page, pages, percent)) = page_state else {
                return;
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Added from the right: shown as  first prev [n] of N next last | - slider + 100 %
                ui.label(format!("{} %", percent.round() as i32));
                if icon_button(ui, "zoom_in", true, "menu.view.zoom_in") {
                    self.step_zoom(true);
                }
                let mut value = percent;
                let slider = egui::Slider::new(&mut value, view::ZOOM_MIN..=view::ZOOM_MAX)
                    .logarithmic(true)
                    .show_value(false);
                if ui.add_sized([110.0, 18.0], slider).changed() {
                    self.set_zoom_mode(ZoomMode::Percent(value));
                }
                if icon_button(ui, "zoom_out", true, "menu.view.zoom_out") {
                    self.step_zoom(false);
                }
                ui.separator();
                if icon_button(ui, "last_page", page + 1 < pages, "menu.view.last_page") {
                    self.go_to_page(usize::MAX);
                }
                if icon_button(ui, "next_page", page + 1 < pages, "menu.view.next_page") {
                    self.go_relative(1);
                }
                ui.label(t!("status.page_of", pages = pages));
                self.page_box(ui, page);
                if icon_button(ui, "prev_page", page > 0, "menu.view.prev_page") {
                    self.go_relative(-1);
                }
                if icon_button(ui, "first_page", page > 0, "menu.view.first_page") {
                    self.go_to_page(0);
                }
            });
        });
    }

    /// The box with the page number: type a number and press Enter to go there.
    fn page_box(&mut self, ui: &mut egui::Ui, page: usize) {
        let id = egui::Id::unique("page_box");
        let editing = ui.memory(|m| m.has_focus(id));
        if !editing {
            self.page_input = (page + 1).to_string();
        }
        let edit = egui::TextEdit::singleline(&mut self.page_input)
            .id(id)
            .desired_width(44.0)
            .align(egui::Align2::CENTER_CENTER);
        let response = ui.add(edit);
        if response.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
            && let Ok(n) = self.page_input.trim().parse::<usize>()
        {
            self.go_to_page(n.saturating_sub(1));
        }
    }
}

/// A small icon button without a frame; `true` when clicked (never when disabled).
fn icon_button(ui: &mut egui::Ui, icon: &str, enabled: bool, hint_key: &str) -> bool {
    let tint = if enabled {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color().gamma_multiply(0.6)
    };
    let Some(img) = crate::icons::image(icon, ICON, tint) else {
        return false;
    };
    ui.add_enabled(enabled, egui::Button::image(img).frame(false))
        .on_hover_text(t!(hint_key))
        .clicked()
}
