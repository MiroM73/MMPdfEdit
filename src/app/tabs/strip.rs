//! The tab strip: drawing the tabs, the sorted tab list, moving a tab and dragging it to a new place.

use super::drag::{Spot, drag_target, shut_gaps};
use super::*;
use crate::app::window_state::{WinId, tabs_of};

/// The tabs whose name contains `filter`.
fn filter_tabs<'a>(sorted: &'a [(usize, String)], filter: &str) -> Vec<&'a (usize, String)> {
    sorted
        .iter()
        .filter(|(_, name)| text_matches(name, filter))
        .collect()
}

/// Where in the list of all tabs one has to be put to become the tab `place` of the window.
pub(in crate::app) fn index_of_place(tabs: &[DocTab], window: WinId, place: usize) -> usize {
    let own = tabs_of(tabs, window);
    // Before the tab that has the place now, at the end after the last one.
    match own.get(place) {
        Some(&next) => next,
        None => own.last().map_or(0, |last| last + 1),
    }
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
    let at = index_of_place(tabs, window, to);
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
        // Where the dragged tab of this window would go now (#86, #130).
        let spot = self.follow_drag(ui, &own);
        let row = ui.horizontal(|ui| {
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
                        let animate =
                            self.cfg.animations && !crate::motion::system_reduces_motion();
                        let window = self.win.id;
                        let gap_of = |ui: &egui::Ui, k: usize, open: f32| {
                            let id = drag::gap_id(window, k);
                            let time = if animate { 0.12 } else { 0.0 };
                            ui.ctx().animate_value_with_time(id, open, time)
                        };
                        let pointer = ui.input(|i| i.pointer.interact_pos());
                        // Its place among the tabs of this window, and where the gap opens: the
                        // number of the tab it stands before (`own.len()`: at the end).
                        let mut target = None;
                        let mut gap = self.gap_for_carried();
                        if let (Some(Spot::Home), Some(d), Some(p)) =
                            (spot, &self.win.tab_drag, pointer)
                        {
                            let to = drag_target(&d.edges, d.from, p.x);
                            target = Some(to);
                            let slot = if to < d.from { to } else { to + 1 };
                            gap = Some((slot, d.width()));
                        }
                        let show_gaps = gap.is_some() || self.win.gap_open;
                        self.win.gap_open = gap.is_some();
                        let mut shift = 0.0;
                        let mut stopped = false;
                        for (k, &i) in own.iter().enumerate() {
                            // What is known of the file is where the document is (#130).
                            let tab = &self.tabs[self.holder(i)];
                            if show_gaps {
                                let open = gap.filter(|g| g.0 == k).map_or(0.0, |g| g.1);
                                let w = gap_of(ui, k, open);
                                self.win.gap_open |= w > 0.0;
                                if w > 0.5 {
                                    ui.add_space(w);
                                    shift += w;
                                }
                            }
                            let mut name = self.plain_label_of(i);
                            name = signed_tab::short_label(&name, tab.signed.is_some(), 28);
                            name = self.numbered(i, name);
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
                            // Away from the strip a small window follows it, if there can be one.
                            let home = spot == Some(Spot::Home);
                            if held
                                && (home || !drag_native::GHOST)
                                && let Some(pos) = pointer
                            {
                                let y = if home { r.rect.center().y } else { pos.y };
                                let ghost = egui::Rect::from_center_size(
                                    egui::pos2(pos.x, y),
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
                                self.start_drag(ui, &own, k, &name);
                            }
                            if r.dragged() && spot != Some(Spot::Nowhere) {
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
                                stopped = true;
                            }
                            rects.push(r.rect.translate(egui::vec2(-shift, 0.0)));
                            let x = ui
                                .add(egui::Button::new("×").small().frame(false))
                                .on_hover_text(t!("tab.close"));
                            if x.clicked() {
                                close = Some(i);
                            }
                            ui.add_space(uizoom::px(ui.ctx(), 4.0));
                        }
                        if show_gaps {
                            let open = gap.filter(|g| g.0 == own.len()).map_or(0.0, |g| g.1);
                            let w = gap_of(ui, own.len(), open);
                            self.win.gap_open |= w > 0.0;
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
                        // Something else than letting the button go may end the drag of egui (another
                        // button, Esc read by something else): that is no drop.
                        let dropped = !ui.input(|i| i.pointer.primary_down());
                        if stopped
                            && let Some(d) = self.win.tab_drag.take()
                            && dropped
                            && !d.cancelled
                        {
                            match (spot, target) {
                                (Some(Spot::Home), Some(to)) => moved = Some((d.from, to)),
                                (Some(spot), _) => self.drop_carried(d.key, spot),
                                _ => {}
                            }
                        }
                        if stopped {
                            // No gap is left behind for the next drag.
                            shut_gaps(ui.ctx(), window, own.len());
                            self.win.gap_open = false;
                        }
                        self.win.tab_rects = rects;
                    });
                });
        });
        self.win.strip_rect = Some(row.response.rect);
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
