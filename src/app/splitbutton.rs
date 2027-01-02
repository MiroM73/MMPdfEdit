//! Split buttons (#256): an arrow of its own next to a button of the ribbon or the quick access
//! toolbar opens a menu with related commands. Which buttons have one is data ([`menu_of`]); a
//! click on the button itself stays the command's.

use crate::app::*;
use crate::commands::{COMMANDS, Command};

/// Width of the arrow part next to a large ribbon button and a toolbar button (points).
pub(in crate::app) const RIBBON_ARROW: f32 = 14.0;
pub(in crate::app) const TOOLBAR_ARROW: f32 = 11.0;

/// The commands in the menu of the button of command `id`; empty for a plain button.
pub(in crate::app) fn menu_of(id: &str) -> &'static [Action] {
    match id {
        "file.save" => &[Action::Save, Action::SaveAs],
        _ => &[],
    }
}

fn command_of(action: Action) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.action == action)
}

/// A menu entry of the command of `action`, with its label, state and shortcut; whether it was
/// chosen.
pub(in crate::app) fn command_entry(
    ui: &mut egui::Ui,
    action: Action,
    state: &commands::CommandState,
) -> bool {
    let Some(c) = command_of(action) else {
        return false;
    };
    let mut button = egui::Button::new(t!(c.label)).selected(c.checked.is_some_and(|f| f(state)));
    if let Some(s) = crate::shortcuts::of(c) {
        button = button.shortcut_text(crate::shortcuts::shown(ui.ctx(), &s));
    }
    let chosen = ui.add_enabled(c.is_enabled(state), button).clicked();
    if chosen {
        ui.close();
    }
    chosen
}

/// The arrow of the button of `c`, right of it, and its menu. `None` for a plain button, else the
/// command chosen in the menu and the arrow's response.
pub(in crate::app) fn menu_arrow(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    c: &Command,
    state: &commands::CommandState,
) -> Option<(Option<Action>, egui::Response)> {
    let menu = menu_of(c.id);
    if menu.is_empty() {
        return None;
    }
    let enabled = menu
        .iter()
        .any(|a| command_of(*a).is_some_and(|c| c.is_enabled(state)));
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let name = t!("button.more_choices", name = t!(c.label));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &name));
    let response = response.on_hover_text(name);
    // The context menu of the button has the default id of the response.
    let popup = response.id.with("split_menu");
    let open = egui::Popup::is_id_open(ui.ctx(), popup);
    if enabled && (open || response.hovered() || response.has_focus()) {
        let visuals = ui.style().interact(&response);
        ui.painter().rect(
            rect,
            uizoom::px(ui.ctx(), 4.0),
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
    let [w, h] = [3.5, 2.0].map(|v| uizoom::px(ui.ctx(), v));
    let mid = rect.center();
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            mid + egui::vec2(-w, -h),
            mid + egui::vec2(w, -h),
            mid + egui::vec2(0.0, h),
        ],
        tint,
        egui::Stroke::NONE,
    ));
    let mut chosen = None;
    // A disabled arrow senses clicks too (tooltip, context menu), so its menu is not even built.
    if enabled {
        egui::Popup::menu(&response).id(popup).show(|ui| {
            for action in menu {
                if command_entry(ui, *action, state) {
                    chosen = Some(*action);
                }
            }
        });
    }
    Some((chosen, response))
}

#[cfg(test)]
#[path = "splitbutton_tests.rs"]
mod tests;
