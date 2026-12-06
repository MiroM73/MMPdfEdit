//! The command registry as seen from the UI: running commands, keyboard shortcuts and the
//! generated menu items (the answers of the PDF worker are handled in `document.rs`).

use crate::app::*;
use crate::commands::Menu;
use crate::view::ZoomMode;

impl App {
    /// What the enabled predicates of the commands may look at.
    pub(in crate::app) fn command_state(&self) -> CommandState {
        CommandState {
            has_document: self.doc().is_some(),
            continuous: self.cfg.view_continuous,
            page: self.doc().map_or(0, |d| d.current),
            page_count: self.doc().map_or(0, |d| d.pages.len()),
            tab_count: self.tabs.len(),
        }
    }

    /// Executes what a command stands for.
    pub(in crate::app) fn run_action(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Open => self.open_dialog(),
            Action::CloseTab => self.close_tab(self.active),
            Action::Exit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Action::About => self.show_about = true,
            Action::ZoomIn => self.step_zoom(true),
            Action::ZoomOut => self.step_zoom(false),
            Action::ActualSize => self.set_zoom_mode(ZoomMode::Percent(100.0)),
            Action::FitPage => self.set_zoom_mode(ZoomMode::FitPage),
            Action::FitWidth => self.set_zoom_mode(ZoomMode::FitWidth),
            Action::SinglePage => self.set_continuous(false),
            Action::ContinuousScroll => self.set_continuous(true),
            Action::NextPage => self.go_relative(1),
            Action::PrevPage => self.go_relative(-1),
            Action::FirstPage => self.go_to_page(0),
            Action::LastPage => self.go_to_page(usize::MAX),
            Action::NextTab => self.switch_tab(true),
            Action::PrevTab => self.switch_tab(false),
        }
    }

    /// Runs the command whose keyboard shortcut was pressed.
    pub(in crate::app) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let state = self.command_state();
        for c in commands::COMMANDS {
            let Some(shortcut) = c.shortcut else { continue };
            if (c.enabled)(&state) && ctx.input_mut(|i| i.consume_shortcut(&shortcut)) {
                self.run_action(ctx, c.action);
            }
        }
    }

    /// The items of a menu bar menu, generated from the registry.
    pub(in crate::app) fn command_items(&mut self, ui: &mut egui::Ui, menu: Menu) {
        let state = self.command_state();
        for c in commands::menu_commands(menu) {
            let checked = c.checked.is_some_and(|f| f(&state));
            let mut button = egui::Button::new(t!(c.label)).selected(checked);
            if let Some(shortcut) = c.shortcut {
                button = button.shortcut_text(ui.ctx().format_shortcut(&shortcut));
            }
            if ui.add_enabled((c.enabled)(&state), button).clicked() {
                ui.close();
                self.run_action(ui.ctx(), c.action);
            }
            if c.action == Action::Open {
                self.recent_menu(ui);
            }
        }
    }
}
