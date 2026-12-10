//! "Save the changes?" before a tab or the window with unsaved changes is closed (#14).

use crate::app::native_window::ToolSpec;
use crate::app::*;

#[derive(Clone, Copy)]
enum Answer {
    Save,
    Discard,
    Cancel,
}

impl App {
    pub(in crate::app) fn unsaved_window(&mut self, ctx: &egui::Context) {
        let Some(id) = self.saving.closing.as_ref().and_then(|c| c.asking) else {
            return;
        };
        if !self.unsaved_win.is_open() {
            return;
        }
        let name = self
            .tabs
            .iter()
            .find(|t| t.doc.as_ref().is_some_and(|d| d.id == id))
            .map(DocTab::name)
            .unwrap_or_default();
        let spec = ToolSpec {
            title: t!("unsaved.title"),
            default_size: [420.0, 130.0],
            min_size: [360.0, 110.0],
            on_top: true,
        };
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let mut state = self.cfg.unsaved_window.clone();
        let before = state.clone();
        let mut window = std::mem::replace(
            &mut self.unsaved_win,
            native_window::ToolWindow::new("unsaved"),
        );
        let mut answer = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            ui.label(t!("unsaved.question", file = name));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button(t!("unsaved.save")).clicked() {
                    answer = Some(Answer::Save);
                }
                if ui.button(t!("unsaved.discard")).clicked() {
                    answer = Some(Answer::Discard);
                }
                if ui.button(t!("unsaved.cancel")).clicked() {
                    answer = Some(Answer::Cancel);
                }
            });
        });
        // × and Esc mean Cancel.
        if !window.is_open() {
            answer = answer.or(Some(Answer::Cancel));
        }
        self.unsaved_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.unsaved_window = state;
        match answer {
            Some(Answer::Save) => self.save(id),
            Some(Answer::Discard) => {
                if let Some(closing) = &mut self.saving.closing {
                    closing.discarded.insert(id);
                }
                self.recovery_discarded(id);
            }
            Some(Answer::Cancel) => self.cancel_closing(),
            None => return,
        }
        ctx.request_repaint();
    }
}
