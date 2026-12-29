//! The tab strip: drawing the tabs, the sorted tab list, moving a tab and dragging it to a new place.

use super::*;
use crate::app::window_state::{WinId, tabs_of};

/// The tabs whose name contains `filter`.
fn filter_tabs<'a>(sorted: &'a [(usize, String)], filter: &str) -> Vec<&'a (usize, String)> {
    sorted
        .iter()
        .filter(|(_, name)| text_matches(name, filter))
        .collect()
}

/// A tab being dragged in the strip (#86). Its places are counted among the tabs of the window.
pub(in crate::app) struct TabDrag {
    pub from: usize,
    /// Left and right edge of every tab when the drag began (nothing is shifted yet).
    edges: Vec<(f32, f32)>,
    /// Escape was pressed: the drop changes nothing.
    cancelled: bool,
}

/// Where the dragged tab `from` goes when released at `x`: its index among the tabs after the
/// move, i.e. the number of the other tabs whose middle is left of the pointer.
fn drag_target(edges: &[(f32, f32)], from: usize, x: f32) -> usize {
    edges
        .iter()
        .enumerate()
        .filter(|&(i, &(left, right))| i != from && (left + right) / 2.0 < x)
        .count()
}

/// Moves the tab `from` of a window so that it is the tab `to` of it; both count the tabs of the
/// window only, and the order of the others does not change. `false` when there is nothing to move.
fn reorder(tabs: &mut Vec<DocTab>, window: WinId, from: usize, to: usize) -> bool {
    let own = tabs_of(tabs, window);
    let (Some(&source), Some(_)) = (own.get(from), own.get(to)) else {
        return false;
    };
    if from == to {
        return false;
    }
    let tab = tabs.remove(source);
    let left = tabs_of(tabs, window);
    // Before the tab that has the place now, at the end after the last one.
    let at = match left.get(to) {
        Some(&next) => next,
        None => left.last().map_or(0, |last| last + 1),
    };
    tabs.insert(at, tab);
    true
}

impl App {
    fn move_tab(&mut self, from: usize, to: usize) {
        if !reorder(&mut self.tabs, self.win.id, from, to) {
            return;
        }
        self.win.scroll_to_active_tab = true;
        self.session_structure_changed = true;
    }

    /// The strip of the tabs of the window at the top (not shown without tabs).
    pub(in crate::app) fn tab_strip(&mut self, ui: &mut egui::Ui) {
        // In the strip a tab has a place (`k`), in the list of all tabs an index (`i`).
        let own = self.own_tabs();
        if own.is_empty() {
            return;
        }
        let mut select = None;
        let mut close = None;
        let mut moved = None;
        let mut menu = None;
        // All tabs in alphabetical order (the strip itself keeps the opening order).
        let mut sorted: Vec<(usize, String)> =
            own.iter().map(|&i| (i, self.tab_label_of(i))).collect();
        sorted.sort_by_cached_key(|(_, name)| name.to_lowercase());
        // The scroll bar takes its own row instead of floating over the tab names.
        let mut solid = egui::style::ScrollStyle::solid();
        uizoom::scale_scroll(&mut solid, uizoom::factor(ui.ctx()));
        ui.style_mut().spacing.scroll = solid;
        let active = self.active();
        let to_active = std::mem::take(&mut self.win.scroll_to_active_tab);
        ui.horizontal(|ui| {
            let list = ui.menu_button("≡", |ui| {
                ui.set_min_width(uizoom::px(ui.ctx(), 320.0));
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.win.tab_filter)
                        .hint_text(t!("tab.filter"))
                        .desired_width(uizoom::px(ui.ctx(), 220.0)),
                );
                if !edit.has_focus() && self.win.tab_filter.is_empty() {
                    edit.request_focus();
                }
                let shown = filter_tabs(&sorted, &self.win.tab_filter);
                if shown.is_empty() {
                    ui.weak(t!("tab.filter_none"));
                }
                // Enter chooses the first match.
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                // The size depends on all tabs, not on the filtered ones: a popup that shrank for a
                // short result would stay small when the filter is cleared.
                let row = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
                let height = (sorted.len() as f32 * row).min(uizoom::px(ui.ctx(), 400.0));
                egui::ScrollArea::vertical()
                    .min_scrolled_height(height)
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (n, (i, name)) in shown.iter().enumerate() {
                            let clicked = ui.selectable_label(Some(*i) == active, name).clicked();
                            if clicked || (enter && n == 0) {
                                select = Some(*i);
                                ui.close();
                            }
                        }
                    });
            });
            if list.inner.is_none() {
                // The list is closed: the next time it starts without a filter.
                self.win.tab_filter.clear();
            }
            list.response.on_hover_text(t!("tab.sorted"));
            egui::ScrollArea::horizontal()
                .id_salt("tab_strip")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let mut rects = Vec::new();
                        // Where the dragged tab would go (the gap opens there), #86.
                        let mut target = None;
                        let animate =
                            self.cfg.animations && !crate::motion::system_reduces_motion();
                        let gap_of = |ui: &egui::Ui, k: usize, open: f32| {
                            let id = ui.scope_id().with(("tab_gap", k));
                            let time = if animate { 0.12 } else { 0.0 };
                            ui.ctx().animate_value_with_time(id, open, time)
                        };
                        let dragging = self.win.tab_drag.as_ref().filter(|d| !d.cancelled);
                        if let Some(d) = dragging
                            && let Some(x) = ui.input(|i| i.pointer.interact_pos()).map(|p| p.x)
                        {
                            target = Some(drag_target(&d.edges, d.from, x));
                        }
                        // The place of the tab the gap stands before (`own.len()`: at the end).
                        let slot = match (&self.win.tab_drag, target) {
                            (Some(d), Some(g)) => Some(if g < d.from { g } else { g + 1 }),
                            _ => None,
                        };
                        let gap_width = self
                            .win
                            .tab_drag
                            .as_ref()
                            .and_then(|d| d.edges.get(d.from))
                            .map_or(0.0, |&(l, r)| r - l + 4.0);
                        let mut stopped = None;
                        for (k, &i) in own.iter().enumerate() {
                            let tab = &self.tabs[i];
                            if self.win.tab_drag.is_some() {
                                let open = if slot == Some(k) { gap_width } else { 0.0 };
                                let w = gap_of(ui, k, open);
                                if w > 0.5 {
                                    ui.add_space(w);
                                }
                            }
                            let mut name = self.plain_label_of(i);
                            name = signed_tab::short_label(&name, tab.signed.is_some(), 28);
                            if tab.error.is_some() {
                                name = format!("⚠ {name}");
                            }
                            let held = self
                                .win
                                .tab_drag
                                .as_ref()
                                .is_some_and(|d| d.from == k && !d.cancelled);
                            let label = egui::Button::new(tab.marked_name(name.clone()))
                                .selected(Some(i) == active)
                                .sense(egui::Sense::click_and_drag());
                            // The tab that is held leaves a faint trace; the ghost follows the pointer.
                            let r = ui
                                .scope(|ui| {
                                    if held {
                                        ui.set_opacity(0.3);
                                    }
                                    ui.add(label)
                                })
                                .inner
                                .on_hover_text(tab.shown_path().to_string_lossy().as_ref());
                            if held && let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                                let ghost = egui::Rect::from_center_size(
                                    egui::pos2(pos.x, r.rect.center().y),
                                    r.rect.size(),
                                );
                                let painter = ui.ctx().layer_painter(egui::LayerId::new(
                                    egui::Order::Tooltip,
                                    ui.scope_id().with("tab_ghost"),
                                ));
                                let visuals = ui.visuals();
                                painter.rect(
                                    ghost.translate(egui::vec2(1.0, 2.0)),
                                    4.0,
                                    egui::Color32::from_black_alpha(70),
                                    egui::Stroke::NONE,
                                    egui::StrokeKind::Outside,
                                );
                                painter.rect(
                                    ghost,
                                    4.0,
                                    visuals.widgets.active.bg_fill.gamma_multiply(0.9),
                                    visuals.widgets.active.bg_stroke,
                                    egui::StrokeKind::Inside,
                                );
                                painter.text(
                                    ghost.center(),
                                    egui::Align2::CENTER_CENTER,
                                    &name,
                                    egui::TextStyle::Button.resolve(ui.style()),
                                    visuals.widgets.active.fg_stroke.color,
                                );
                            }
                            if r.drag_started() {
                                let edges = self
                                    .win
                                    .tab_rects
                                    .iter()
                                    .map(|r| (r.left(), r.right()))
                                    .collect::<Vec<_>>();
                                if edges.len() == own.len() {
                                    self.win.tab_drag = Some(TabDrag {
                                        from: k,
                                        edges,
                                        cancelled: false,
                                    });
                                }
                            }
                            if r.dragged() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                            }
                            if to_active && Some(i) == active {
                                // A new, switched or moved tab is brought into view.
                                r.scroll_to_me(Some(egui::Align::Center));
                            }
                            if r.clicked() {
                                select = Some(i);
                            }
                            if r.middle_clicked() {
                                close = Some(i);
                            }
                            r.context_menu(|ui| {
                                if let Some(cmd) = self.tab_menu(ui, i) {
                                    menu = Some((i, cmd));
                                }
                            });
                            if r.drag_stopped() {
                                stopped = Some(k);
                            }
                            rects.push(r.rect);
                            let x = ui
                                .add(egui::Button::new("×").small().frame(false))
                                .on_hover_text(t!("tab.close"));
                            if x.clicked() {
                                close = Some(i);
                            }
                            ui.add_space(uizoom::px(ui.ctx(), 4.0));
                        }
                        if self.win.tab_drag.is_some() && slot == Some(own.len()) {
                            let w = gap_of(ui, own.len(), gap_width);
                            ui.add_space(w);
                        }
                        // Escape takes the tab back to its place (only while one is held).
                        if let Some(d) = self.win.tab_drag.as_mut()
                            && !d.cancelled
                            && ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                            })
                        {
                            d.cancelled = true;
                        }
                        if let Some(from) = stopped {
                            let cancelled = self.win.tab_drag.as_ref().is_none_or(|d| d.cancelled);
                            if let (false, Some(to)) = (cancelled, target) {
                                moved = Some((from, to));
                            }
                            self.win.tab_drag = None;
                            // No gap is left behind for the next drag.
                            for k in 0..=own.len() {
                                let id = ui.scope_id().with(("tab_gap", k));
                                ui.ctx().animate_value_with_time(id, 0.0, 0.0);
                            }
                        }
                        self.win.tab_rects = rects;
                    });
                });
        });
        if let Some((i, cmd)) = menu {
            self.run_tab_command(ui.ctx(), i, cmd);
        } else if let Some(i) = close {
            self.request_close_tab(i);
        } else if let Some((from, to)) = moved {
            self.move_tab(from, to);
        } else if let Some(i) = select {
            self.activate_tab(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_tab_goes_before_the_first_tab_whose_middle_is_right_of_the_pointer() {
        let edges = [(0.0, 100.0), (104.0, 204.0), (208.0, 308.0), (312.0, 412.0)];
        // Tab 1 is held: the others are 0, 2, 3 and the result counts those left of the pointer.
        assert_eq!(drag_target(&edges, 1, 10.0), 0);
        assert_eq!(drag_target(&edges, 1, 40.0), 0);
        assert_eq!(drag_target(&edges, 1, 120.0), 1);
        assert_eq!(drag_target(&edges, 1, 300.0), 2);
        assert_eq!(drag_target(&edges, 1, 900.0), 3);
        // Over its own place: it stays.
        assert_eq!(drag_target(&edges, 0, 40.0), 0);
        assert_eq!(drag_target(&edges, 3, 400.0), 3);
    }

    #[test]
    fn the_active_tab_follows_its_document_when_tabs_move() {
        // Tabs a b c d, the active one is c (2).
        for from in 0..4 {
            for to in 0..4 {
                let mut tabs: Vec<DocTab> = ["a", "b", "c", "d"]
                    .into_iter()
                    .map(|n| DocTab::new(n.into(), ZoomMode::FitWidth, ViewMode::Single, 0))
                    .collect();
                let mut win = window_state::WindowState::new(window_state::WinId::ROOT);
                win.active = Some(tabs[2].key);
                let moved = tabs[from].name();
                assert_eq!(reorder(&mut tabs, WinId::ROOT, from, to), from != to);
                assert_eq!(tabs[to].name(), moved, "move {from} -> {to}");
                let shown = win.tab(&tabs).map(DocTab::name);
                assert_eq!(shown.as_deref(), Some("c"), "move {from} -> {to}");
            }
        }
        assert!(!reorder(&mut Vec::new(), WinId::ROOT, 0, 1));
    }

    #[test]
    fn moving_a_tab_keeps_the_order_in_the_other_windows() {
        let names = |tabs: &[DocTab], w| -> String {
            let own = tabs_of(tabs, WinId(w));
            own.into_iter().map(|i| tabs[i].name()).collect()
        };
        // The capitals are in window 1; mixed in all ways the list can have them.
        for list in ["aAbBcC", "ABCabc", "abcABC", "aABbCc", "AabBCc"] {
            for from in 0..3 {
                for to in 0..3 {
                    let mut tabs: Vec<DocTab> = list
                        .chars()
                        .map(|c| {
                            let name = c.to_string();
                            let mut t =
                                DocTab::new(name.into(), ZoomMode::FitWidth, ViewMode::Single, 0);
                            t.window = WinId(u32::from(c.is_uppercase()));
                            t
                        })
                        .collect();
                    let mut expected: Vec<char> = names(&tabs, 0).chars().collect();
                    let tab = expected.remove(from);
                    expected.insert(to, tab);
                    assert_eq!(reorder(&mut tabs, WinId::ROOT, from, to), from != to);
                    let expected: String = expected.into_iter().collect();
                    assert_eq!(names(&tabs, 0), expected, "{list}: {from} -> {to}");
                    assert_eq!(names(&tabs, 1), "ABC", "{list}: {from} -> {to}");
                }
            }
        }
    }

    #[test]
    fn the_tab_list_is_filtered_by_text() {
        let tabs = vec![
            (0, "Alpha.pdf".to_owned()),
            (1, "Kali Linux.pdf".to_owned()),
            (2, "kali notes.pdf".to_owned()),
        ];
        assert_eq!(filter_tabs(&tabs, "").len(), 3);
        assert_eq!(filter_tabs(&tabs, "  KALI ").len(), 2);
        assert_eq!(filter_tabs(&tabs, "pha")[0].0, 0);
        assert!(filter_tabs(&tabs, "zzz").is_empty());
    }
}
