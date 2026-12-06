//! The PDF engine (worker thread) and the command registry as seen from the UI: polling the
//! answers of the worker, running commands, keyboard shortcuts and the generated menu items.

use crate::app::*;
use crate::commands::Menu;

impl App {
    /// Takes the answers the PDF worker has queued (called every frame, cheap when there are none).
    pub(in crate::app) fn poll_pdf(&mut self) {
        while let Some(response) = self.pdf.poll() {
            match response {
                Response::Ready { engine } => {
                    self.info(t!("status.pdf_engine", engine = engine));
                }
                Response::Unavailable(e) => {
                    self.info(t!("error.pdf_engine", error = e));
                }
                // Opened documents and rendered pages are handled by the document view (#3).
                Response::Opened { .. } | Response::Rendered { .. } => {}
            }
        }
    }

    /// What the enabled predicates of the commands may look at.
    fn command_state(&self) -> CommandState {
        CommandState::default()
    }

    /// Executes what a command stands for.
    pub(in crate::app) fn run_action(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Exit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Action::About => self.show_about = true,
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
            let mut button = egui::Button::new(t!(c.label));
            if let Some(shortcut) = c.shortcut {
                button = button.shortcut_text(ui.ctx().format_shortcut(&shortcut));
            }
            if ui.add_enabled((c.enabled)(&state), button).clicked() {
                ui.close();
                self.run_action(ui.ctx(), c.action);
            }
        }
    }
}
