//! The quick access toolbar (#117): a thin row of small icon buttons above the ribbon with the
//! commands the user picked (`Config::quick_access`, command ids). Right click on a ribbon button adds
//! it, right click on a button of the toolbar removes it.

use crate::app::splitbutton;
use crate::app::*;
use crate::commands::{COMMANDS, Command};

/// Size of the icon of a toolbar button and of the button (points).
const ICON: f32 = 16.0;
const BUTTON: f32 = 24.0;

/// The commands of the toolbar in the order of `ids`; an id that no command has is skipped.
pub(in crate::app) fn commands_of(ids: &[String]) -> Vec<&'static Command> {
    ids.iter()
        .filter_map(|id| COMMANDS.iter().find(|c| c.id == id))
        .collect()
}

/// Puts `id` at the end of the list, or takes it out when it is there. Whether it is in the list
/// afterwards.
pub(in crate::app) fn toggle(ids: &mut Vec<String>, id: &str) -> bool {
    if let Some(at) = ids.iter().position(|i| i == id) {
        ids.remove(at);
        false
    } else {
        ids.push(id.to_owned());
        true
    }
}

/// The text of a button's tooltip: the label and its shortcut, and, on a line of its own, why
/// the command is disabled when it is (#160). Used by the ribbon and the toolbar.
pub(in crate::app) fn tooltip(
    ctx: &egui::Context,
    c: &Command,
    state: &commands::CommandState,
) -> String {
    let mut tip = match crate::shortcuts::of(c) {
        Some(s) => format!("{} ({})", t!(c.label), crate::shortcuts::shown(ctx, &s)),
        None => t!(c.label),
    };
    if let Some(why) = commands::disabled_reason(c, state) {
        tip.push('\n');
        tip.push_str(&t!(why));
    }
    tip
}

/// The context menu of a ribbon button: add it to the quick access toolbar or take it out.
/// Returns the id to toggle when the entry was chosen.
pub(in crate::app) fn ribbon_button_menu(
    response: &egui::Response,
    ids: &[String],
    c: &Command,
) -> Option<&'static str> {
    let mut chosen = None;
    response.context_menu(|ui| {
        let label = if ids.iter().any(|i| i == c.id) {
            t!("quick.remove")
        } else {
            t!("quick.add")
        };
        if ui.button(label).clicked() {
            chosen = Some(c.id);
            ui.close();
        }
    });
    chosen
}

/// One button of the toolbar, with the arrow of a split button (#256): what was asked for, the
/// response of the button and that of the arrow.
pub(in crate::app) fn toolbar_button(
    ui: &mut egui::Ui,
    c: &Command,
    state: &commands::CommandState,
) -> (Option<Action>, egui::Response, Option<egui::Response>) {
    let z = uizoom::factor(ui.ctx());
    let enabled = c.is_enabled(state);
    let gap = ui.spacing().item_spacing.x;
    if !splitbutton::menu_of(c.id).is_empty() {
        ui.spacing_mut().item_spacing.x = 0.0;
    }
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(BUTTON * z, BUTTON * z), egui::Sense::click());
    ui.spacing_mut().item_spacing.x = gap;
    let tip = tooltip(ui.ctx(), c, state);
    let response = response
        .on_hover_text(tip.clone())
        .on_disabled_hover_text(tip);
    if enabled && response.hovered() {
        let visuals = ui.style().interact(&response);
        ui.painter().rect(
            rect,
            4.0 * z,
            visuals.bg_fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    let tint = if enabled {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color().gamma_multiply(0.6)
    };
    if let Some(img) = crate::icons::image(c.icon, ICON * z, tint) {
        img.paint_at(
            ui,
            egui::Rect::from_center_size(rect.center(), egui::vec2(ICON * z, ICON * z)),
        );
    }
    let size = egui::vec2(splitbutton::TOOLBAR_ARROW, BUTTON) * z;
    let (chosen, arrow) = splitbutton::menu_arrow(ui, size, c, state).unzip();
    let clicked = (enabled && response.clicked()).then_some(c.action);
    (chosen.flatten().or(clicked), response, arrow)
}

impl App {
    /// Adds the command to the toolbar or takes it out, and keeps the choice.
    pub(in crate::app) fn toggle_quick_access(&mut self, id: &str) {
        toggle(&mut self.cfg.quick_access, id);
        self.cfg_dirty = true;
    }

    /// The row of buttons and the Quick Launch box after them (there also when the toolbar is
    /// empty); returns the command to run.
    pub(in crate::app) fn quick_access_bar(
        &mut self,
        ui: &mut egui::Ui,
        state: &commands::CommandState,
    ) -> Option<Action> {
        let list = commands_of(&self.cfg.quick_access);
        let (mut run, mut remove) = (None, None);
        let z = uizoom::factor(ui.ctx());
        ui.horizontal(|ui| {
            // As high as a button also when there is none.
            ui.set_min_height(BUTTON * z);
            ui.spacing_mut().item_spacing.x = 2.0 * z;
            for c in list {
                let (action, response, arrow) = toolbar_button(ui, c, state);
                run = action.or(run);
                for part in std::iter::once(&response).chain(&arrow) {
                    part.context_menu(|ui| {
                        if ui.button(t!("quick.remove")).clicked() {
                            remove = Some(c.id);
                            ui.close();
                        }
                    });
                }
            }
            run = run.or(self.win.quick.show(ui, state));
        });
        if let Some(id) = remove {
            self.toggle_quick_access(id);
        }
        run
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn unknown_ids_are_skipped_and_the_order_is_kept() {
        let list = commands_of(&ids(&["file.save", "no.such", "file.open"]));
        let got: Vec<_> = list.iter().map(|c| c.id).collect();
        assert_eq!(got, ["file.save", "file.open"]);
    }

    #[test]
    fn the_default_toolbar_has_real_commands() {
        let defaults = ids(&crate::config::DEFAULT_QUICK_ACCESS);
        assert_eq!(commands_of(&defaults).len(), defaults.len());
    }

    #[test]
    fn toggle_adds_then_removes() {
        let mut list = ids(&["file.open"]);
        assert!(toggle(&mut list, "file.save"));
        assert_eq!(list, ids(&["file.open", "file.save"]));
        assert!(!toggle(&mut list, "file.open"));
        assert_eq!(list, ids(&["file.save"]));
    }
}
