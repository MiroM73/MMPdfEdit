//! The ribbon: tabs (Home, View, ...) and, under them, the groups of buttons of the selected tab,
//! built from the command registry (`commands.rs`). Double click on a tab (or the arrow at the right)
//! collapses the ribbon to the tab row. A tab without commands shows a short note: the commands
//! come with their features.

use crate::app::*;
use crate::commands::{Command, Tab};

/// Size of the icon of a large ribbon button (points) and of the whole button.
const ICON: f32 = 26.0;
const BUTTON: egui::Vec2 = egui::vec2(66.0, 68.0);
/// A label takes this many lines at most; more would run into the group name (#142).
const LABEL_ROWS: usize = 2;
/// A button grows up to this many times its normal width to keep a long label on two lines.
const MAX_GROW: f32 = 1.5;

impl App {
    pub(in crate::app) fn ribbon(&mut self, ui: &mut egui::Ui) {
        let current = Tab::from_id(&self.cfg.ribbon_tab);
        ui.horizontal(|ui| {
            for tab in Tab::ALL {
                let r = ui.selectable_label(tab == current, t!(tab.label()));
                if r.double_clicked() {
                    self.cfg.ribbon_collapsed = !self.cfg.ribbon_collapsed;
                    self.cfg_dirty = true;
                } else if r.clicked() {
                    self.cfg.ribbon_tab = tab.id().to_owned();
                    // Choosing a tab of a collapsed ribbon shows it again.
                    self.cfg.ribbon_collapsed = false;
                    self.cfg_dirty = true;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (icon, hint) = if self.cfg.ribbon_collapsed {
                    ("next_page", t!("ribbon.expand"))
                } else {
                    ("prev_page", t!("ribbon.collapse"))
                };
                let tint = ui.visuals().text_color();
                if let Some(img) = crate::icons::image(icon, 14.0, tint)
                    && ui
                        .add(egui::Button::image(img).frame(false))
                        .on_hover_text(hint)
                        .clicked()
                {
                    self.cfg.ribbon_collapsed = !self.cfg.ribbon_collapsed;
                    self.cfg_dirty = true;
                }
            });
        });
        if self.cfg.ribbon_collapsed {
            return;
        }
        ui.separator();
        let commands: Vec<&'static Command> = commands::COMMANDS
            .iter()
            .filter(|c| c.tab == current)
            .collect();
        if commands.is_empty() {
            ui.allocate_ui(egui::vec2(ui.available_width(), BUTTON.y + 18.0), |ui| {
                ui.centered_and_justified(|ui| ui.weak(t!("ribbon.empty")));
            });
            return;
        }
        // Groups in the order of their first command.
        let mut groups: Vec<&'static str> = Vec::new();
        for c in &commands {
            if !groups.contains(&c.group) {
                groups.push(c.group);
            }
        }
        let state = self.command_state();
        let mut run = None;
        ui.scope(|ui| {
            // The wheel scrolls it too (read from the `Ui` around the scroll area).
            ui.style_mut().always_scroll_the_only_direction = true;
            // A bar of its own space, so that it does not cover the group names.
            ui.style_mut().spacing.scroll = egui::style::ScrollStyle::thin();
            // A window narrower than the groups scrolls them instead of cutting them off.
            egui::ScrollArea::horizontal()
                .id_salt("ribbon-groups")
                .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        for (n, group) in groups.iter().enumerate() {
                            if n > 0 {
                                ui.separator();
                            }
                            ui.vertical(|ui| {
                                let row = ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    for c in commands.iter().filter(|c| c.group == *group) {
                                        let (clicked, response) = large_button(ui, c, &state);
                                        if c.action == Action::RecentFiles {
                                            let list = egui::Popup::menu(&response)
                                                // A click into the filter field must not close the list.
                                                .close_behavior(
                                                    egui::PopupCloseBehavior::CloseOnClickOutside,
                                                )
                                                .show(|ui| self.recent_list(ui));
                                            if list.is_none() {
                                                self.recent_filter.clear();
                                            }
                                        } else if clicked {
                                            run = Some(c.action);
                                        }
                                    }
                                });
                                // The group name, centred under the buttons (not across the whole ribbon).
                                ui.allocate_ui_with_layout(
                                    egui::vec2(row.response.rect.width(), 14.0),
                                    egui::Layout::top_down(egui::Align::Center),
                                    |ui| ui.label(egui::RichText::new(t!(group)).small().weak()),
                                );
                            });
                        }
                    });
                });
        });
        if let Some(action) = run {
            self.run_action(ui.ctx(), action);
        }
    }
}

/// One large button (icon above the label): whether it was clicked, and its response.
fn large_button(
    ui: &mut egui::Ui,
    c: &Command,
    state: &commands::CommandState,
) -> (bool, egui::Response) {
    let enabled = (c.enabled)(state);
    let checked = c.checked.is_some_and(|f| f(state));
    let label = t!(c.label);
    // The label first: its width decides the width of the button (#142).
    let font = egui::FontId::proportional(11.0);
    let layout = |text_width: f32, max_rows: usize| {
        let mut job = egui::text::LayoutJob::simple(
            label.clone(),
            font.clone(),
            egui::Color32::PLACEHOLDER,
            text_width,
        );
        job.wrap = egui::text::TextWrapping {
            max_width: text_width,
            max_rows,
            break_anywhere: false,
            overflow_character: Some('\u{2026}'),
        };
        ui.painter().layout_job(job)
    };
    let text_width = fit_label_width(|w| layout(w, usize::MAX).rows.len());
    let galley = layout(text_width, LABEL_ROWS);
    let size = egui::vec2(BUTTON.x.max(text_width + 4.0), BUTTON.y);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let mut tip = match c.shortcut {
        Some(s) => format!("{} ({})", label, ui.ctx().format_shortcut(&s)),
        None => label.clone(),
    };
    if galley.elided {
        // The label had to be cut: the tooltip shows it whole.
        tip = format!("{label}\n{tip}");
    }
    let response = response.on_hover_text(tip);
    let visuals = ui.style().interact(&response);
    if checked {
        ui.painter()
            .rect_filled(rect, 4.0, ui.visuals().selection.bg_fill);
    } else if enabled && (response.hovered() || response.has_focus()) {
        ui.painter().rect(
            rect,
            4.0,
            visuals.bg_fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    let tint = if !enabled {
        ui.visuals().weak_text_color().gamma_multiply(0.6)
    } else if checked {
        ui.visuals().selection.stroke.color
    } else {
        ui.visuals().text_color()
    };
    if let Some(img) = crate::icons::image(c.icon, ICON, tint) {
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(rect.center().x, rect.min.y + 6.0 + ICON / 2.0),
            egui::vec2(ICON, ICON),
        );
        img.paint_at(ui, icon_rect);
    }
    // The label under the icon, on two lines at most.
    let pos = egui::pos2(
        rect.center().x - galley.size().x / 2.0,
        rect.min.y + 6.0 + ICON + 3.0,
    );
    ui.painter().galley(pos, galley, tint);
    (enabled && response.clicked(), response)
}

/// The text width for a label: the normal one when the label fits on [`LABEL_ROWS`] lines, else
/// the narrowest wider one (up to [`MAX_GROW`] times) that does, else the widest. `rows_at`
/// gives the number of lines the whole label takes at a width.
fn fit_label_width(mut rows_at: impl FnMut(f32) -> usize) -> f32 {
    let base = BUTTON.x - 4.0;
    let max = base * MAX_GROW;
    let mut width = base;
    while width < max {
        if rows_at(width) <= LABEL_ROWS {
            return width;
        }
        width += 4.0;
    }
    max
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_label_keeps_the_normal_width() {
        assert_eq!(fit_label_width(|_| 2), BUTTON.x - 4.0);
    }

    #[test]
    fn a_long_label_grows_the_button_to_two_lines() {
        // Three lines below 80 pixels, two from there on.
        let w = fit_label_width(|w| if w < 80.0 { 3 } else { 2 });
        assert!((80.0..84.0).contains(&w), "{w}");
    }

    #[test]
    fn the_growth_is_capped() {
        let w = fit_label_width(|_| 3);
        assert_eq!(w, (BUTTON.x - 4.0) * MAX_GROW);
    }
}
