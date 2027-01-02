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
        let page_state = self
            .doc()
            .map(|d| (d.view.current, d.pages.len(), d.view.percent));
        let print_progress = self
            .print_job
            .as_ref()
            .map(|j| (j.progress(), j.counts_sides()));
        // The controls on the right are laid out first; the messages get the width that is left.
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some((page, pages, percent)) = page_state {
                    self.status_controls(ui, page, pages, percent);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    // In a very narrow window even the buttons must not reach into the controls.
                    ui.shrink_clip_rect(ui.max_rect());
                    self.status_messages(ui, print_progress);
                });
            });
        });
    }

    /// Print progress, update button, info message and warnings. Long texts end with "…" and
    /// show the whole text in a tooltip.
    fn status_messages(
        &mut self,
        ui: &mut egui::Ui,
        print_progress: Option<((usize, usize), bool)>,
    ) {
        if let Some(((done, total), sides)) = print_progress {
            // The button comes first, so a narrow window cuts the text and not the button.
            if ui.small_button(t!("print.cancel_job")).clicked() {
                self.cancel_print();
            }
            let text = if sides {
                t!("print.progress.sides", done = done, total = total)
            } else {
                t!("print.progress", done = done, total = total)
            };
            ui.add(egui::Label::new(text).truncate());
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
        // A form with scripts the program does not run (#76): marked as long as it is shown.
        if self.doc().is_some_and(|d| d.scripts) {
            ui.add(egui::Label::new(t!("status.scripts_short")).truncate())
                .on_hover_text(t!("status.form_scripts"));
            ui.separator();
        }
        // An XFA form (#79): the program shows its AcroForm fallback.
        if self.doc().is_some_and(|d| d.xfa) {
            ui.add(egui::Label::new(t!("status.xfa_short")).truncate())
                .on_hover_text(t!("status.form_xfa"));
            ui.separator();
        }
        // A signed document (#109): says only that there are signatures, never that they are fine;
        // the Signatures window verifies.
        if self.doc().is_some_and(|d| d.signatures > 0) {
            let signed = ui
                .add(
                    egui::Label::new(t!("status.signed_short"))
                        .truncate()
                        .sense(egui::Sense::click()),
                )
                .on_hover_text(t!("status.signed"))
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if signed.clicked() {
                self.open_signatures_dialog();
            }
            ui.separator();
        }
        // Signatures the document has lost (#230).
        let lost = self.doc().map_or(0, |d| d.lost_signatures);
        if lost > 0 {
            let text = egui::RichText::new(t!("status.lost_short"));
            let warning = ui
                .add(
                    egui::Label::new(text.color(ui.visuals().warn_fg_color))
                        .truncate()
                        .sense(egui::Sense::click()),
                )
                .on_hover_text(t!("status.lost", count = lost))
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if warning.clicked() {
                self.open_signatures_dialog();
            }
            ui.separator();
        }
        let message = self.status_info.as_ref().map(|(s, _)| s.as_str());
        let warning = self.elevated.then(|| t!("warn.elevated"));
        // A message and the warning that do not fit side by side: the warning becomes an icon.
        let compact = match (message, &warning) {
            (Some(message), Some(warning)) => {
                text_width(ui, message) + ui.spacing().item_spacing.x + text_width(ui, warning)
                    > ui.available_width()
            }
            _ => false,
        };
        let color = ui.visuals().warn_fg_color;
        if compact && let Some(warning) = &warning {
            ui.colored_label(color, "⚠")
                .on_hover_text(format!("{warning}\n{}", t!("warn.elevated.hint")));
        }
        if let Some(message) = message {
            ui.add(egui::Label::new(message).truncate());
        }
        if !compact && let Some(warning) = warning {
            let text = egui::RichText::new(warning).color(color);
            ui.add(egui::Label::new(text).truncate())
                .on_hover_text(t!("warn.elevated.hint"));
        }
    }

    /// The right part of the status bar, for a right-to-left `ui`.
    fn status_controls(&mut self, ui: &mut egui::Ui, page: usize, pages: usize, percent: f32) {
        // Added from the right: shown as  first prev [n] of N next last | - slider + 100 %
        ui.label(format!("{} %", percent.round() as i32));
        if icon_button(ui, "zoom_in", true, "menu.view.zoom_in") {
            self.step_zoom(true);
        }
        let mut value = percent;
        let slider = egui::Slider::new(&mut value, view::ZOOM_MIN..=view::ZOOM_MAX)
            .logarithmic(true)
            .show_value(false);
        if ui
            .add_sized(
                [uizoom::px(ui.ctx(), 110.0), uizoom::px(ui.ctx(), 18.0)],
                slider,
            )
            .changed()
        {
            self.set_zoom_mode(ZoomMode::Percent(value));
        }
        if icon_button(ui, "zoom_out", true, "menu.view.zoom_out") {
            self.step_zoom(false);
        }
        ui.separator();
        self.view_mode_button(ui);
        ui.separator();
        // By a page, in the two-page modes by a spread (#112).
        let (two, cover) = (self.view_mode().two_pages(), self.cfg.two_page_cover);
        let can_step = |delta| view::step_spread(page, delta, pages, two, cover) != page;
        let (has_next, has_prev) = (can_step(1), can_step(-1));
        if icon_button(ui, "last_page", has_next, "menu.view.last_page") {
            self.jump_to_page(usize::MAX);
        }
        if icon_button(ui, "next_page", has_next, "menu.view.next_page") {
            self.go_relative(1);
        }
        let labelled = self.doc().is_some_and(|d| !d.pane.labels.is_empty());
        if labelled {
            // The box shows the label of the page; the number is beside it (#80).
            ui.label(t!(
                "status.page_of_labelled",
                page = page + 1,
                pages = pages
            ));
        } else {
            ui.label(t!("status.page_of", pages = pages));
        }
        self.page_box(ui, page, labelled);
        if icon_button(ui, "prev_page", has_prev, "menu.view.prev_page") {
            self.go_relative(-1);
        }
        if icon_button(ui, "first_page", has_prev, "menu.view.first_page") {
            self.jump_to_page(0);
        }
        // Previous / Next View (#175), always in reach: the same commands as in View → Navigate.
        ui.separator();
        let (can_back, can_forward) = self.doc().map_or((false, false), |d| {
            (
                d.view.history.can_go_back(),
                d.view.history.can_go_forward(),
            )
        });
        if self.nav_button(ui, "nav.forward", can_forward) {
            self.nav_forward();
        }
        if self.nav_button(ui, "nav.back", can_back) {
            self.nav_back();
        }
    }

    /// The icon button of a registry command with its shortcut in the tooltip.
    fn nav_button(&self, ui: &mut egui::Ui, id: &str, enabled: bool) -> bool {
        let Some(c) = crate::commands::COMMANDS.iter().find(|c| c.id == id) else {
            return false;
        };
        let tip = match crate::shortcuts::of(c) {
            Some(s) => format!(
                "{} ({})",
                t!(c.label),
                crate::shortcuts::shown(ui.ctx(), &s)
            ),
            None => t!(c.label),
        };
        icon_button_with(ui, c.icon, enabled, &tip)
    }

    /// The page display button (#157): its face is the icon of the current mode, its menu lists the
    /// registry commands of the modes and of the cover page option.
    fn view_mode_button(&mut self, ui: &mut egui::Ui) {
        let state = self.command_state();
        let current = mode_command_id(state.view);
        let find = |id: &str| crate::commands::COMMANDS.iter().find(|c| c.id == id);
        let icon = find(current).map_or("", |c| c.icon);
        let name = find(current).map_or_else(String::new, |c| t!(c.label));
        let Some(img) = crate::icons::image(icon, ICON, ui.visuals().text_color()) else {
            return;
        };
        let mut chosen = None;
        let button = egui::Button::image(img).frame(false);
        let response = ui
            .add_enabled_ui(state.has_document, |ui| {
                egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
                    for item in STATUS_MENU {
                        let Some(c) = item.and_then(find) else {
                            ui.separator();
                            continue;
                        };
                        let mut entry = egui::Button::new(t!(c.label))
                            .selected(c.checked.is_some_and(|f| f(&state)));
                        if let Some(s) = crate::shortcuts::of(c) {
                            entry = entry.shortcut_text(crate::shortcuts::shown(ui.ctx(), &s));
                        }
                        if ui.add_enabled(c.is_enabled(&state), entry).clicked() {
                            chosen = Some(c.action);
                            ui.close();
                        }
                    }
                })
            })
            .inner;
        response
            .0
            .on_hover_text(t!("status.page_display", mode = name));
        if let Some(action) = chosen {
            let ctx = ui.ctx().clone();
            self.run_action(&ctx, action);
        }
    }

    /// The box with the page number: type a number and press Enter to go there.
    fn page_box(&mut self, ui: &mut egui::Ui, page: usize, labelled: bool) {
        let id = window_state::window_id(ui.ctx(), "page_box");
        let editing = ui.memory(|m| m.has_focus(id));
        if !editing {
            self.win.page_input = match self.doc() {
                Some(doc) => crate::pagelabels::label(&doc.pane.labels, page),
                None => (page + 1).to_string(),
            };
        }
        let edit = egui::TextEdit::singleline(&mut self.win.page_input)
            .id(id)
            .desired_width(uizoom::px(ui.ctx(), if labelled { 64.0 } else { 44.0 }))
            .align(egui::Align2::CENTER_CENTER);
        let response = ui.add(edit);
        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let target = self
                .doc()
                .and_then(|d| crate::pagelabels::resolve(&d.pane.labels, &self.win.page_input));
            if let Some(target) = target {
                self.jump_to_page(target);
            }
        }
        if labelled {
            response.on_hover_text(t!("status.page_label_hint"));
        }
    }
}

/// The entries of the page display menu: command ids, `None` is a separator.
const STATUS_MENU: &[Option<&str>] = &[
    Some("view.single_page"),
    Some("view.continuous"),
    Some("view.two_pages"),
    Some("view.two_pages_continuous"),
    None,
    Some("view.cover_page"),
    Some("view.right_to_left"),
];

/// The registry command that stands for a view mode.
fn mode_command_id(mode: view::ViewMode) -> &'static str {
    match mode {
        view::ViewMode::Single => "view.single_page",
        view::ViewMode::Continuous => "view.continuous",
        view::ViewMode::TwoPages => "view.two_pages",
        view::ViewMode::TwoPagesContinuous => "view.two_pages_continuous",
    }
}

/// Width of `text` on one line in the body font (points).
fn text_width(ui: &egui::Ui, text: &str) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER)
        .size()
        .x
}

/// A small icon button without a frame; `true` when clicked (never when disabled).
fn icon_button(ui: &mut egui::Ui, icon: &str, enabled: bool, hint_key: &str) -> bool {
    icon_button_with(ui, icon, enabled, &t!(hint_key))
}

/// Like `icon_button` with the tooltip text itself.
fn icon_button_with(ui: &mut egui::Ui, icon: &str, enabled: bool, hint: &str) -> bool {
    let tint = if enabled {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color().gamma_multiply(0.6)
    };
    let Some(img) = crate::icons::image(icon, uizoom::px(ui.ctx(), ICON), tint) else {
        return false;
    };
    ui.add_enabled(enabled, egui::Button::image(img).frame(false))
        .on_hover_text(hint)
        .clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_of_the_status_menu_is_a_command() {
        for id in STATUS_MENU.iter().flatten() {
            assert!(
                crate::commands::COMMANDS.iter().any(|c| c.id == *id),
                "{id} has no command"
            );
        }
    }

    #[test]
    fn every_mode_has_a_menu_entry() {
        use view::ViewMode::*;
        for mode in [Single, Continuous, TwoPages, TwoPagesContinuous] {
            assert!(STATUS_MENU.contains(&Some(mode_command_id(mode))));
        }
    }
}
