//! The ribbon: tabs (Home, View, ...) and, under them, the groups of buttons of the selected tab,
//! built from the command registry (`commands/`). Double click on a tab (or the arrow at the right,
//! or Ctrl+F1) minimises the ribbon to the tab row; a click on a tab then shows its content over the
//! document until a command is run (#117). Above the tabs: the quick access toolbar (`quickaccess.rs`). A tab without commands shows a short note: the commands
//! come with their features.

use crate::app::splitbutton;
use crate::app::*;
use crate::commands::{Command, Tab};

/// Size of the icon of a large ribbon button (points) and of the whole button.
const ICON: f32 = 26.0;
const BUTTON: egui::Vec2 = egui::vec2(66.0, 68.0);
/// A small icon button (#137): two of them with the gap between fill the height of a large one.
const SMALL: egui::Vec2 = egui::vec2(32.0, 32.0);
const SMALL_ICON: f32 = 20.0;
/// The space between the columns of small buttons, and between their two rows.
const SMALL_GAP: egui::Vec2 = egui::vec2(2.0, BUTTON.y - 2.0 * SMALL.y);
/// A label takes this many lines at most; more would run into the group name (#142).
const LABEL_ROWS: usize = 2;
/// A button grows up to this many times its normal width to keep a long label on two lines.
const MAX_GROW: f32 = 1.5;

/// The id of the area with the content of a minimised ribbon.
pub(in crate::app) fn popup_id() -> egui::Id {
    egui::Id::unique("ribbon_popup")
}

impl App {
    pub(in crate::app) fn ribbon(&mut self, ui: &mut egui::Ui) {
        let state = self.command_state();
        let mut run = self.quick_access_bar(ui, &state);
        let minimized = self.cfg.ribbon_collapsed;
        let current = Tab::from_id(&self.cfg.ribbon_tab);
        let mut tab_clicked = false;
        let tab_row = ui.horizontal(|ui| {
            for tab in Tab::ALL {
                // A minimised ribbon marks the tab whose content is shown over the document.
                let selected = if minimized {
                    self.win.ribbon_popup == Some(tab)
                } else {
                    tab == current
                };
                let r = ui.selectable_label(selected, t!(tab.label()));
                if r.double_clicked() {
                    // Double click on a tab: minimise the ribbon / bring it back (#117).
                    self.toggle_ribbon();
                    tab_clicked = true;
                } else if r.clicked() {
                    tab_clicked = true;
                    self.cfg.ribbon_tab = tab.id().to_owned();
                    self.cfg_dirty = true;
                    if minimized {
                        // One click shows the tab over the document; the next one hides it.
                        self.win.ribbon_popup = (self.win.ribbon_popup != Some(tab)).then_some(tab);
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (icon, hint) = if minimized {
                    ("next_page", t!("ribbon.expand"))
                } else {
                    ("prev_page", t!("ribbon.collapse"))
                };
                let tint = ui.visuals().text_color();
                if let Some(img) = crate::icons::image(icon, uizoom::px(ui.ctx(), 14.0), tint)
                    && ui
                        .add(egui::Button::image(img).frame(false))
                        .on_hover_text(hint)
                        .clicked()
                {
                    self.toggle_ribbon();
                }
            });
        });
        if minimized {
            if let Some(tab) = self.win.ribbon_popup {
                let action =
                    self.ribbon_overlay(ui, tab, &state, tab_row.response.rect, tab_clicked);
                run = run.or(action);
            }
        } else {
            self.win.ribbon_popup = None;
            ui.separator();
            run = run.or(self.ribbon_content(ui, current, &state));
        }
        if let Some(action) = run {
            self.win.ribbon_popup = None;
            self.run_action(ui.ctx(), action);
        }
    }

    /// Minimise the ribbon to the tab names, or show it whole again.
    pub(in crate::app) fn toggle_ribbon(&mut self) {
        self.cfg.ribbon_collapsed = !self.cfg.ribbon_collapsed;
        self.win.ribbon_popup = None;
        self.cfg_dirty = true;
    }

    /// The content of a tab of a minimised ribbon, over the document (it does not push it down).
    /// It goes away with Esc, a click outside it and when a command was run. Returns that command.
    fn ribbon_overlay(
        &mut self,
        ui: &mut egui::Ui,
        tab: Tab,
        state: &commands::CommandState,
        tab_row: egui::Rect,
        tab_clicked: bool,
    ) -> Option<Action> {
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let pos = egui::pos2(screen.min.x, ui.min_rect().bottom() + uizoom::px(&ctx, 4.0));
        let area = egui::Area::new(popup_id())
            .order(egui::Order::Middle)
            .fixed_pos(pos)
            .show(&ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| {
                        ui.set_width(screen.width() - uizoom::px(&ctx, 24.0));
                        self.ribbon_content(ui, tab, state)
                    })
                    .inner
            });
        let escape = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        // A click on something else closes it; menus opened from it (Foreground) and the tab row
        // (it decides itself) do not count.
        let outside = ctx.input(|i| i.pointer.any_pressed())
            && !tab_clicked
            && ctx.pointer_interact_pos().is_some_and(|p| {
                !area.response.rect.contains(p)
                    && !tab_row.contains(p)
                    && ctx
                        .layer_id_at(p)
                        .is_none_or(|l| l.order <= egui::Order::Middle)
            });
        if escape || outside {
            self.win.ribbon_popup = None;
        }
        area.inner
    }

    /// The groups of buttons of a tab. Returns the command whose button was clicked.
    fn ribbon_content(
        &mut self,
        ui: &mut egui::Ui,
        tab: Tab,
        state: &commands::CommandState,
    ) -> Option<Action> {
        let ctx = &ui.ctx().clone();
        let commands: Vec<&'static Command> =
            commands::COMMANDS.iter().filter(|c| c.tab == tab).collect();
        if commands.is_empty() {
            let z = uizoom::factor(ui.ctx());
            ui.allocate_ui(
                egui::vec2(ui.available_width(), (BUTTON.y + 18.0) * z),
                |ui| {
                    ui.centered_and_justified(|ui| ui.weak(t!("ribbon.empty")));
                },
            );
            return None;
        }
        // Groups in the order of their first command.
        let mut groups: Vec<&'static str> = Vec::new();
        for c in &commands {
            if !groups.contains(&c.group) {
                groups.push(c.group);
            }
        }
        let mut run = None;
        let mut quick = None;
        ui.scope(|ui| {
            // The wheel scrolls it too (read from the `Ui` around the scroll area).
            ui.style_mut().always_scroll_the_only_direction = true;
            // A bar of its own space, so that it does not cover the group names.
            let mut thin = egui::style::ScrollStyle::thin();
            uizoom::scale_scroll(&mut thin, uizoom::factor(ui.ctx()));
            ui.style_mut().spacing.scroll = thin;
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
                                let in_group: Vec<&'static Command> = commands
                                    .iter()
                                    .copied()
                                    .filter(|c| c.group == *group)
                                    .collect();
                                let mut drawn = Vec::new();
                                let row = ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = uizoom::px(ctx, 2.0);
                                    let small = commands::small_group(tab, group);
                                    drawn = group_buttons(ui, &in_group, small, state);
                                });
                                for Drawn {
                                    command: c,
                                    action,
                                    response,
                                    arrow,
                                } in drawn
                                {
                                    for part in std::iter::once(&response).chain(&arrow) {
                                        quick = quickaccess::ribbon_button_menu(
                                            part,
                                            &self.cfg.quick_access,
                                            c,
                                        )
                                        .or(quick);
                                    }
                                    if c.action == Action::RecentFiles {
                                        let list = egui::Popup::menu(&response)
                                            // A click into the filter field must not close the list.
                                            .close_behavior(
                                                egui::PopupCloseBehavior::CloseOnClickOutside,
                                            )
                                            .show(|ui| self.recent_list(ui));
                                        if list.is_none() {
                                            self.win.recent_filter.clear();
                                        }
                                    } else {
                                        run = action.or(run);
                                    }
                                }
                                // The group name, centred under the buttons (not across the whole ribbon).
                                ui.allocate_ui_with_layout(
                                    egui::vec2(row.response.rect.width(), uizoom::px(ctx, 14.0)),
                                    egui::Layout::top_down(egui::Align::Center),
                                    |ui| ui.label(egui::RichText::new(t!(group)).small().weak()),
                                );
                            });
                        }
                    });
                });
        });
        if let Some(id) = quick {
            self.toggle_quick_access(id);
        }
        run
    }
}

/// A button of a group as drawn this frame.
pub(in crate::app) struct Drawn<'a> {
    pub command: &'a Command,
    /// What was asked for: by a click on the button, or in the menu of its arrow.
    pub action: Option<Action>,
    pub response: egui::Response,
    /// The arrow of a split button (#256).
    pub arrow: Option<egui::Response>,
}

/// The buttons of one group: small ones in two rows, or large ones side by side.
pub(in crate::app) fn group_buttons<'a>(
    ui: &mut egui::Ui,
    commands: &[&'a Command],
    small: bool,
    state: &commands::CommandState,
) -> Vec<Drawn<'a>> {
    if small {
        let z = uizoom::factor(ui.ctx());
        let (area, _) =
            ui.allocate_exact_size(small_group_size(commands.len(), z), egui::Sense::hover());
        commands
            .iter()
            .enumerate()
            .map(|(n, c)| {
                let (clicked, response) =
                    small_button(ui, small_cell_rect(area.min, n, z), c, state);
                Drawn {
                    command: c,
                    action: clicked.then_some(c.action),
                    response,
                    arrow: None,
                }
            })
            .collect()
    } else {
        commands
            .iter()
            .map(|c| {
                // The arrow of a split button follows it without a gap.
                let gap = ui.spacing().item_spacing.x;
                if !splitbutton::menu_of(c.id).is_empty() {
                    ui.spacing_mut().item_spacing.x = 0.0;
                }
                let (clicked, response) = large_button(ui, c, state);
                ui.spacing_mut().item_spacing.x = gap;
                let size =
                    egui::vec2(splitbutton::RIBBON_ARROW, BUTTON.y) * uizoom::factor(ui.ctx());
                let (chosen, arrow) = splitbutton::menu_arrow(ui, size, c, state).unzip();
                Drawn {
                    command: c,
                    action: chosen.flatten().or(clicked.then_some(c.action)),
                    response,
                    arrow,
                }
            })
            .collect()
    }
}

/// The column and the row (0 or 1) of the `n`-th small button: the columns are filled one after
/// the other, the first command on top.
fn small_cell(n: usize) -> (usize, usize) {
    (n / 2, n % 2)
}

/// The size of a group of `count` small buttons: as high as a large button.
fn small_group_size(count: usize, z: f32) -> egui::Vec2 {
    let columns = count.div_ceil(2).max(1) as f32;
    egui::vec2(columns * SMALL.x + (columns - 1.0) * SMALL_GAP.x, BUTTON.y) * z
}

/// The place of the `n`-th small button in a group whose top left corner is `origin`.
fn small_cell_rect(origin: egui::Pos2, n: usize, z: f32) -> egui::Rect {
    let (column, row) = small_cell(n);
    egui::Rect::from_min_size(
        origin
            + egui::vec2(
                column as f32 * (SMALL.x + SMALL_GAP.x),
                row as f32 * (SMALL.y + SMALL_GAP.y),
            ) * z,
        SMALL * z,
    )
}

/// The button for screen readers: a toggle button only when the command is a state (a tool, a view
/// mode), a plain button otherwise.
fn button_info(c: &Command, state: &commands::CommandState) -> egui::WidgetInfo {
    let enabled = c.is_enabled(state);
    let label = t!(c.label);
    match c.checked {
        Some(checked) => {
            egui::WidgetInfo::selected(egui::Role::Button, enabled, checked(state), label)
        }
        None => egui::WidgetInfo::labeled(egui::Role::Button, enabled, label),
    }
}

/// What the two kinds of buttons share once they have their place: the tooltip (label, shortcut,
/// why it is disabled), the accessible name, the frame (checked fill, hover, focus). Returns the
/// response and the colour of the icon and the text.
fn button_look(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: egui::Response,
    c: &Command,
    state: &commands::CommandState,
    tip: String,
) -> (egui::Response, egui::Color32) {
    let enabled = c.is_enabled(state);
    let checked = c.checked.is_some_and(|f| f(state));
    // The button is drawn by hand, so egui does not know it is a button: tell it (screen readers).
    response.widget_info(|| button_info(c, state));
    let response = response.on_hover_text(tip);
    let visuals = ui.style().interact(&response);
    if checked {
        ui.painter().rect_filled(
            rect,
            uizoom::px(ui.ctx(), 4.0),
            ui.visuals().selection.bg_fill,
        );
    } else if enabled && (response.hovered() || response.has_focus()) {
        ui.painter().rect(
            rect,
            uizoom::px(ui.ctx(), 4.0),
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
    (response, tint)
}

/// One small button (an icon, the label only in the tooltip) at `rect`: whether it was clicked,
/// and its response.
fn small_button(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    c: &Command,
    state: &commands::CommandState,
) -> (bool, egui::Response) {
    let response = ui.interact(
        rect,
        ui.scope_id().with(("ribbon-small", c.id)),
        egui::Sense::click(),
    );
    let tip = quickaccess::tooltip(ui.ctx(), c, state);
    let (response, tint) = button_look(ui, rect, response, c, state, tip);
    let icon = uizoom::px(ui.ctx(), SMALL_ICON);
    if let Some(img) = crate::icons::image(c.icon, icon, tint) {
        img.paint_at(
            ui,
            egui::Rect::from_center_size(rect.center(), egui::vec2(icon, icon)),
        );
    }
    (c.is_enabled(state) && response.clicked(), response)
}

/// One large button (icon above the label): whether it was clicked, and its response.
fn large_button(
    ui: &mut egui::Ui,
    c: &Command,
    state: &commands::CommandState,
) -> (bool, egui::Response) {
    let enabled = c.is_enabled(state);
    let label = t!(c.label);
    // The label first: its width decides the width of the button (#142).
    let z = uizoom::factor(ui.ctx());
    let font = egui::FontId::proportional(11.0 * z);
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
    let text_width = fit_label_width(|w| layout(w, usize::MAX).rows.len(), z);
    let galley = layout(text_width, LABEL_ROWS);
    let size = egui::vec2((BUTTON.x * z).max(text_width + 4.0 * z), BUTTON.y * z);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let mut tip = quickaccess::tooltip(ui.ctx(), c, state);
    if galley.elided {
        // The label had to be cut: the tooltip shows it whole.
        tip = format!("{label}\n{tip}");
    }
    let (response, tint) = button_look(ui, rect, response, c, state, tip);
    let icon = ICON * z;
    if let Some(img) = crate::icons::image(c.icon, icon, tint) {
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(rect.center().x, rect.min.y + 6.0 * z + icon / 2.0),
            egui::vec2(icon, icon),
        );
        img.paint_at(ui, icon_rect);
    }
    // The label under the icon, on two lines at most.
    let pos = egui::pos2(
        rect.center().x - galley.size().x / 2.0,
        rect.min.y + (6.0 + ICON + 3.0) * z,
    );
    ui.painter().galley(pos, galley, tint);
    (enabled && response.clicked(), response)
}

/// The text width for a label: the normal one when the label fits on [`LABEL_ROWS`] lines, else
/// the narrowest wider one (up to [`MAX_GROW`] times) that does, else the widest. `rows_at`
/// gives the number of lines the whole label takes at a width.
fn fit_label_width(mut rows_at: impl FnMut(f32) -> usize, z: f32) -> f32 {
    let base = (BUTTON.x - 4.0) * z;
    let max = base * MAX_GROW;
    let mut width = base;
    while width < max {
        if rows_at(width) <= LABEL_ROWS {
            return width;
        }
        width += 4.0 * z;
    }
    max
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_command_with_a_state_is_a_toggle_button() {
        let state = commands::CommandState::default();
        for c in commands::COMMANDS {
            let info = button_info(c, &state);
            assert_eq!(info.selected.is_some(), c.checked.is_some(), "{}", c.id);
            assert_eq!(info.label, Some(t!(c.label)), "{}", c.id);
        }
    }

    #[test]
    fn a_short_label_keeps_the_normal_width() {
        assert_eq!(fit_label_width(|_| 2, 1.0), BUTTON.x - 4.0);
    }

    #[test]
    fn a_long_label_grows_the_button_to_two_lines() {
        // Three lines below 80 pixels, two from there on.
        let w = fit_label_width(|w| if w < 80.0 { 3 } else { 2 }, 1.0);
        assert!((80.0..84.0).contains(&w), "{w}");
    }

    #[test]
    fn small_buttons_fill_column_by_column() {
        assert_eq!(small_cell(0), (0, 0));
        assert_eq!(small_cell(1), (0, 1));
        assert_eq!(small_cell(2), (1, 0));
        assert_eq!(small_cell(4), (2, 0));
        let origin = egui::pos2(10.0, 20.0);
        let first = small_cell_rect(origin, 0, 1.0);
        let second = small_cell_rect(origin, 1, 1.0);
        let third = small_cell_rect(origin, 2, 1.0);
        assert_eq!(first.min, origin);
        assert_eq!(second.min.x, first.min.x);
        assert_eq!(second.min.y, first.max.y + SMALL_GAP.y);
        assert_eq!(third.min.y, first.min.y);
        assert_eq!(third.min.x, first.max.x + SMALL_GAP.x);
        // Two buttons and the gap are as high as a large button.
        assert_eq!(second.max.y - first.min.y, BUTTON.y);
    }

    #[test]
    fn the_size_of_a_small_group_follows_the_columns() {
        for count in 1..=8 {
            let size = small_group_size(count, 1.0);
            assert_eq!(size.y, BUTTON.y);
            let columns = count.div_ceil(2) as f32;
            assert_eq!(size.x, columns * SMALL.x + (columns - 1.0) * SMALL_GAP.x);
            // The last button lies inside the group.
            let last = small_cell_rect(egui::Pos2::ZERO, count - 1, 1.0);
            assert!(last.max.x <= size.x && last.max.y <= size.y);
        }
        // An odd number leaves the last column with one button.
        assert_eq!(small_group_size(5, 1.0), small_group_size(6, 1.0));
    }

    /// Draws the commands of a group in a headless context: the area they take.
    fn group_area(tab: Tab, group: &str, small: bool) -> egui::Rect {
        let cmds: Vec<&'static Command> = commands::COMMANDS
            .iter()
            .filter(|c| c.tab == tab && c.group == group)
            .collect();
        assert!(!cmds.is_empty());
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 600.0),
            )),
            ..Default::default()
        };
        let mut area = egui::Rect::NOTHING;
        let mut out = ctx.run_ui(input, |ui| {
            let state = commands::CommandState::default();
            let row = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let drawn = group_buttons(ui, &cmds, small, &state);
                assert_eq!(drawn.len(), cmds.len());
            });
            area = row.response.rect;
        });
        out.textures_delta.clear();
        area
    }

    #[test]
    fn a_small_group_is_as_high_as_a_large_button_and_narrower() {
        for (tab, group) in commands::SMALL_GROUPS {
            let small = group_area(*tab, group, true);
            let large = group_area(*tab, group, false);
            assert_eq!(small.height(), BUTTON.y, "{group}");
            assert!(small.height() >= large.height(), "{group}");
            assert!(small.width() < large.width(), "{group}");
        }
    }

    #[test]
    fn the_growth_is_capped() {
        let w = fit_label_width(|_| 3, 1.0);
        assert_eq!(w, (BUTTON.x - 4.0) * MAX_GROW);
    }
}
