//! Document tabs: the tab strip (click, middle click, close button, drag to reorder), closing,
//! switching, the recent files list and the session (written while the program runs, restored at
//! start, see `session.rs`).

use crate::app::document::{DocTab, lexical_key};
use crate::app::*;
use crate::session::{Session, SessionEntry};
use crate::view::{ViewMode, ZoomMode};

/// Whether `text` contains the typed `filter` (case-insensitive, surrounding blanks ignored; an
/// empty filter matches everything). Shared by the tab list and the Recent Files list.
fn text_matches(text: &str, filter: &str) -> bool {
    text.to_lowercase().contains(&filter.trim().to_lowercase())
}

/// The tabs whose name contains `filter`.
fn filter_tabs<'a>(sorted: &'a [(usize, String)], filter: &str) -> Vec<&'a (usize, String)> {
    sorted
        .iter()
        .filter(|(_, name)| text_matches(name, filter))
        .collect()
}

/// A tab being dragged in the strip (#86).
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

/// The index of the active tab after the tab `from` was moved to `to` (it stays the same document).
fn active_after_move(active: usize, from: usize, to: usize) -> usize {
    if active == from {
        to
    } else if from < active && to >= active {
        active - 1
    } else if from > active && to <= active {
        active + 1
    } else {
        active
    }
}

/// What a tab shows as its name (tab menu → Tab Title Style, #92).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum TitleStyle {
    File,
    Title,
    Both,
}

impl TitleStyle {
    pub const ALL: [TitleStyle; 3] = [TitleStyle::File, TitleStyle::Title, TitleStyle::Both];

    /// The value kept in `Config::tab_title` (unknown = the file name).
    pub fn from_id(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|s| s.id() == id)
            .unwrap_or(TitleStyle::File)
    }

    pub fn id(self) -> &'static str {
        match self {
            TitleStyle::File => "file",
            TitleStyle::Title => "title",
            TitleStyle::Both => "both",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TitleStyle::File => "tabmenu.style.file",
            TitleStyle::Title => "tabmenu.style.title",
            TitleStyle::Both => "tabmenu.style.both",
        }
    }
}

/// The name of a tab: the file name, the document title or both. A document without a title (or
/// not opened yet) shows the file name.
pub(in crate::app) fn tab_label(style: TitleStyle, file: &str, title: &str) -> String {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    match style {
        _ if title.is_empty() => file.to_owned(),
        TitleStyle::File => file.to_owned(),
        TitleStyle::Title => title,
        TitleStyle::Both => format!("{title} ({file})"),
    }
}

/// Which tabs a menu command closes, as indices of the strip order (not the sorted list).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum CloseSet {
    Others,
    Right,
}

pub(in crate::app) fn tabs_to_close(set: CloseSet, count: usize, clicked: usize) -> Vec<usize> {
    match set {
        CloseSet::Others => (0..count).filter(|&i| i != clicked).collect(),
        CloseSet::Right => (clicked + 1..count).collect(),
    }
}

impl App {
    /// The name the tab `index` shows in the strip and in the sorted list.
    pub(in crate::app) fn tab_label_of(&self, index: usize) -> String {
        let style = TitleStyle::from_id(&self.cfg.tab_title);
        let Some(tab) = self.tabs.get(index) else {
            return String::new();
        };
        let title = tab.doc.as_ref().map_or("", |d| d.title.as_str());
        tab_label(style, &tab.name(), title)
    }

    /// Shows the tab `index`; the tab left frees its textures.
    pub(in crate::app) fn activate_tab(&mut self, index: usize) {
        if index >= self.tabs.len() || index == self.active {
            return;
        }
        if let Some(old) = self.tabs.get_mut(self.active) {
            old.release_tiles();
        }
        self.active = index;
        self.scroll_to_active_tab = true;
    }

    /// Opens the document of the active tab when that has not happened yet (restored session).
    pub(in crate::app) fn open_active_tab(&mut self) {
        let index = self.active;
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if tab.doc.is_none()
            && tab.opening.is_none()
            && tab.error.is_none()
            && tab.password.is_none()
        {
            self.start_opening(index);
        }
    }

    pub(in crate::app) fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(index);
        Self::forget_restored(tab.restored);
        if let Some(mut doc) = tab.doc {
            for token in doc.pending.values() {
                token.cancel();
            }
            doc.previews.release();
            doc.pane.release_thumbs();
            doc.clear_find();
            self.pdf.close(doc.id);
            self.recovery_closed(doc.id);
            self.find_all_closed(doc.id);
            self.copy_closed(doc.id);
        }
        // A document that is being opened is closed when its answer arrives (`document_opened`).
        if index < self.active || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.session_structure_changed = true;
        self.scroll_to_active_tab = true;
    }

    pub(in crate::app) fn switch_tab(&mut self, forward: bool) {
        let n = self.tabs.len();
        if n > 1 {
            let next = if forward {
                (self.active + 1) % n
            } else {
                (self.active + n - 1) % n
            };
            self.activate_tab(next);
        }
    }

    fn move_tab(&mut self, from: usize, to: usize) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = active_after_move(self.active, from, to);
        self.scroll_to_active_tab = true;
        self.session_structure_changed = true;
    }

    /// The strip of tabs at the top (not shown without tabs).
    pub(in crate::app) fn tab_strip(&mut self, ui: &mut egui::Ui) {
        if self.tabs.is_empty() {
            return;
        }
        let mut select = None;
        let mut close = None;
        let mut moved = None;
        let mut menu = None;
        // All tabs in alphabetical order (the strip itself keeps the opening order).
        let mut sorted: Vec<(usize, String)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, _)| (i, self.tab_label_of(i)))
            .collect();
        sorted.sort_by_cached_key(|(_, name)| name.to_lowercase());
        // The scroll bar takes its own row instead of floating over the tab names.
        ui.style_mut().spacing.scroll = egui::style::ScrollStyle::solid();
        let to_active = std::mem::take(&mut self.scroll_to_active_tab);
        ui.horizontal(|ui| {
            let list = ui.menu_button("≡", |ui| {
                ui.set_min_width(320.0);
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.tab_filter)
                        .hint_text(t!("tab.filter"))
                        .desired_width(220.0),
                );
                if !edit.has_focus() && self.tab_filter.is_empty() {
                    edit.request_focus();
                }
                let shown = filter_tabs(&sorted, &self.tab_filter);
                if shown.is_empty() {
                    ui.weak(t!("tab.filter_none"));
                }
                // Enter chooses the first match.
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                // The size depends on all tabs, not on the filtered ones: a popup that shrank for a
                // short result would stay small when the filter is cleared.
                let row = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
                let height = (sorted.len() as f32 * row).min(400.0);
                egui::ScrollArea::vertical()
                    .min_scrolled_height(height)
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (n, (i, name)) in shown.iter().enumerate() {
                            let clicked = ui.selectable_label(*i == self.active, name).clicked();
                            if clicked || (enter && n == 0) {
                                select = Some(*i);
                                ui.close();
                            }
                        }
                    });
            });
            if list.inner.is_none() {
                // The list is closed: the next time it starts without a filter.
                self.tab_filter.clear();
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
                        let dragging = self.tab_drag.as_ref().filter(|d| !d.cancelled);
                        if let Some(d) = dragging
                            && let Some(x) = ui.input(|i| i.pointer.interact_pos()).map(|p| p.x)
                        {
                            target = Some(drag_target(&d.edges, d.from, x));
                        }
                        // The index of the tab the gap stands before (`tabs.len()`: at the end).
                        let slot = match (&self.tab_drag, target) {
                            (Some(d), Some(g)) => Some(if g < d.from { g } else { g + 1 }),
                            _ => None,
                        };
                        let gap_width = self
                            .tab_drag
                            .as_ref()
                            .and_then(|d| d.edges.get(d.from))
                            .map_or(0.0, |&(l, r)| r - l + 4.0);
                        let mut stopped = None;
                        for (i, tab) in self.tabs.iter().enumerate() {
                            if self.tab_drag.is_some() {
                                let open = if slot == Some(i) { gap_width } else { 0.0 };
                                let w = gap_of(ui, i, open);
                                if w > 0.5 {
                                    ui.add_space(w);
                                }
                            }
                            let mut name = self.tab_label_of(i);
                            if name.chars().count() > 28 {
                                name = name.chars().take(27).collect::<String>() + "…";
                            }
                            if tab.error.is_some() {
                                name = format!("⚠ {name}");
                            }
                            let held = self
                                .tab_drag
                                .as_ref()
                                .is_some_and(|d| d.from == i && !d.cancelled);
                            let label = egui::Button::new(tab.marked_name(name.clone()))
                                .selected(i == self.active)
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
                                .on_hover_text(tab.path.to_string_lossy().as_ref());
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
                                    .tab_rects
                                    .iter()
                                    .map(|r| (r.left(), r.right()))
                                    .collect::<Vec<_>>();
                                if edges.len() == self.tabs.len() {
                                    self.tab_drag = Some(TabDrag {
                                        from: i,
                                        edges,
                                        cancelled: false,
                                    });
                                }
                            }
                            if r.dragged() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                            }
                            if to_active && i == self.active {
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
                                stopped = Some(i);
                            }
                            rects.push(r.rect);
                            let x = ui
                                .add(egui::Button::new("×").small().frame(false))
                                .on_hover_text(t!("tab.close"));
                            if x.clicked() {
                                close = Some(i);
                            }
                            ui.add_space(4.0);
                        }
                        if self.tab_drag.is_some() && slot == Some(self.tabs.len()) {
                            let w = gap_of(ui, self.tabs.len(), gap_width);
                            ui.add_space(w);
                        }
                        // Escape takes the tab back to its place (only while one is held).
                        if let Some(d) = self.tab_drag.as_mut()
                            && !d.cancelled
                            && ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                            })
                        {
                            d.cancelled = true;
                        }
                        if let Some(from) = stopped {
                            let cancelled = self.tab_drag.as_ref().is_none_or(|d| d.cancelled);
                            if let (false, Some(to)) = (cancelled, target) {
                                moved = Some((from, to));
                            }
                            self.tab_drag = None;
                            // No gap is left behind for the next drag.
                            for k in 0..=self.tabs.len() {
                                let id = ui.scope_id().with(("tab_gap", k));
                                ui.ctx().animate_value_with_time(id, 0.0, 0.0);
                            }
                        }
                        self.tab_rects = rects;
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

    /// The drop-down list of the Recent Files button of the ribbon: a filter field (like the one of
    /// the sorted tab list) above the entries; matches the file name or the path.
    pub(in crate::app) fn recent_list(&mut self, ui: &mut egui::Ui) {
        if self.cfg.recent_files.is_empty() {
            ui.add_enabled(false, egui::Button::new(t!("menu.file.recent_empty")));
            return;
        }
        // Ask which files are gone when the list opens (not in every frame, never on this thread).
        let frame = ui.ctx().cumulative_frame_nr();
        if self.cfg.recent_hide_missing && frame > self.recent_shown + 1 {
            let ctx = ui.ctx().clone();
            self.recent_check
                .start(&self.cfg.recent_files, move || ctx.request_repaint());
        }
        self.recent_shown = frame;
        self.recent_check.poll();
        ui.set_min_width(320.0);
        let edit = ui.add(
            egui::TextEdit::singleline(&mut self.recent_filter)
                .hint_text(t!("tab.filter"))
                .desired_width(220.0),
        );
        if !edit.has_focus() && self.recent_filter.is_empty() {
            edit.request_focus();
        }
        // Enter opens the first match.
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let hide = self.cfg.recent_hide_missing;
        let existing: Vec<&String> = self
            .cfg
            .recent_files
            .iter()
            .filter(|p| !(hide && self.recent_check.is_missing(p)))
            .collect();
        let shown: Vec<&String> = existing
            .iter()
            .copied()
            .filter(|p| text_matches(p, &self.recent_filter))
            .collect();
        if existing.is_empty() {
            ui.weak(t!("menu.file.recent_all_missing"));
        } else if shown.is_empty() {
            ui.weak(t!("menu.file.recent_none"));
        }
        // The height comes from the whole list: a popup that shrank for a short result would stay
        // small when the filter is cleared.
        let row = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let height = (existing.len() as f32 * row).min(400.0);
        let mut open = None;
        egui::ScrollArea::vertical()
            .min_scrolled_height(height)
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (n, path) in shown.iter().enumerate() {
                    let name = document::file_name(std::path::Path::new(path.as_str()));
                    let (text, tip) = crate::recent::label(path, name, self.cfg.recent_full_path);
                    let button = egui::Button::new(text).wrap_mode(egui::TextWrapMode::Extend);
                    let clicked = ui.add(button).on_hover_text(tip).clicked();
                    if clicked || (enter && n == 0) {
                        open = Some(PathBuf::from(path.as_str()));
                        ui.close();
                    }
                }
            });
        ui.separator();
        if ui.button(t!("menu.file.recent_clear")).clicked() {
            self.cfg.recent_files.clear();
            self.cfg_dirty = true;
            ui.close();
        }
        if let Some(path) = open {
            self.open_file(path, true);
        }
    }

    // ---- session ---------------------------------------------------------------------------

    pub(in crate::app) fn current_session(&self, running: bool) -> Session {
        Session {
            tabs: self
                .tabs
                .iter()
                .map(|t| {
                    let (zoom_mode, zoom_percent) = t.zoom().to_config();
                    SessionEntry {
                        path: t.path.to_string_lossy().into_owned(),
                        page: t.page(),
                        zoom_mode: zoom_mode.to_owned(),
                        zoom_percent,
                        dark: t.dark.to_config().to_owned(),
                        view_mode: t.view.to_config().to_owned(),
                        view_turn: t.turn.to_config(),
                        rtl: t.rtl,
                    }
                })
                .collect(),
            active: self.active,
            running,
        }
    }

    /// Builds the tabs of the last session (none of them is opened yet; the active one is opened
    /// by `open_active_tab`). Returns `true` when the last run ended abnormally.
    ///
    /// The file system is not asked here (a tab on a share that does not answer would hold up the
    /// start for about 20 s, #57): whether the files still exist is found out in the background
    /// (`session_check`), and the tabs of files that are gone are closed when the answer arrives.
    pub(in crate::app) fn restore_session(&mut self, ctx: &egui::Context) -> bool {
        let last = Session::load();
        let crashed = last.running;
        for e in &last.tabs {
            let path = PathBuf::from(&e.path);
            let key = lexical_key(&path);
            if self.tabs.iter().any(|t| t.matches(&key)) {
                continue;
            }
            let zoom = ZoomMode::from_config(&e.zoom_mode, e.zoom_percent);
            let view = ViewMode::from_config(&e.view_mode).unwrap_or(self.default_view_mode());
            let mut tab = DocTab::new(path, zoom, view, e.page);
            tab.dark = Dark::from_config(&e.dark);
            tab.turn = Turn::from_config(e.view_turn);
            tab.rtl = e.rtl;
            self.tabs.push(tab);
        }
        let wanted = last
            .tabs
            .get(last.active)
            .map(|e| lexical_key(&PathBuf::from(&e.path)));
        self.active = wanted
            .and_then(|k| self.tabs.iter().position(|t| t.matches(&k)))
            .unwrap_or(0);
        if !self.tabs.is_empty() {
            let files: Vec<String> = self
                .tabs
                .iter()
                .map(|t| t.path.to_string_lossy().into_owned())
                .collect();
            let mut check = crate::recent::ExistCheck::default();
            let ctx = ctx.clone();
            check.start(&files, move || ctx.request_repaint());
            self.session_check = Some(check);
        }
        if crashed && let Some(tab) = self.tabs.get_mut(self.active) {
            // A document that crashed the program is not opened again by itself (a crash loop).
            tab.error = Some(t!("tab.crashed"));
        }
        crashed
    }

    /// Closes the restored tabs whose files are gone, once the background check answered. A tab
    /// that has its document (or is opening it) stays; a file on a drive or share that does not
    /// answer is not "gone" (`recent::ExistCheck`), its tab stays too.
    pub(in crate::app) fn close_missing_session_tabs(&mut self) {
        let Some(check) = self.session_check.as_mut() else {
            return;
        };
        check.poll();
        let gone = |t: &DocTab| t.doc.is_none() && check.is_missing(&t.path.to_string_lossy());
        // The tab of a missing file that is being opened (the active one) waits for its error.
        let close: Vec<usize> = (0..self.tabs.len())
            .filter(|&i| gone(&self.tabs[i]) && self.tabs[i].opening.is_none())
            .collect();
        let waiting = check.is_busy() || self.tabs.iter().any(|t| gone(t) && t.opening.is_some());
        for &i in close.iter().rev() {
            self.close_tab(i);
        }
        if !waiting {
            self.session_check = None;
        }
    }

    /// Writes the session when it changed: at once when tabs were opened, closed or moved,
    /// otherwise (page, zoom) at most every `SAVE_INTERVAL`. `true` = a write is still pending.
    pub(in crate::app) fn sync_session(&mut self) -> bool {
        if !self.owns_session {
            return false;
        }
        let now = self.current_session(true);
        if now == self.session_saved {
            return false;
        }
        let opened_or_closed = now.tabs.len() != self.session_saved.tabs.len()
            || now
                .tabs
                .iter()
                .zip(&self.session_saved.tabs)
                .any(|(a, b)| a.path != b.path)
            || self.session_structure_changed;
        if !opened_or_closed && self.session_written.elapsed() < SAVE_INTERVAL {
            return true;
        }
        self.write_session(now);
        false
    }

    pub(in crate::app) fn write_session(&mut self, session: Session) {
        if let Err(e) = session.save() {
            self.info(t!("error.session_save", error = e));
        }
        self.session_saved = session;
        self.session_written = Instant::now();
        self.session_structure_changed = false;
    }

    /// At a normal exit: the session without the "running" flag.
    pub(in crate::app) fn save_session_at_exit(&mut self) {
        if self.owns_session {
            let session = self.current_session(false);
            self.write_session(session);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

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
    fn a_tab_shows_the_file_name_the_title_or_both() {
        let name = "scan 3.pdf";
        assert_eq!(tab_label(TitleStyle::File, name, "Report"), name);
        assert_eq!(tab_label(TitleStyle::Title, name, "Report"), "Report");
        assert_eq!(
            tab_label(TitleStyle::Both, name, "Report"),
            "Report (scan 3.pdf)"
        );
        // No title (or only blanks): the file name; a title over several lines is one line.
        assert_eq!(tab_label(TitleStyle::Title, name, "  \n "), name);
        assert_eq!(tab_label(TitleStyle::Both, name, ""), name);
        assert_eq!(tab_label(TitleStyle::Title, name, "A\r\n  B\tC"), "A B C");
        for style in TitleStyle::ALL {
            assert_eq!(TitleStyle::from_id(style.id()), style);
        }
        assert_eq!(TitleStyle::from_id("nonsense"), TitleStyle::File);
    }

    #[test]
    fn the_menu_closes_tabs_by_strip_order() {
        assert_eq!(tabs_to_close(CloseSet::Others, 4, 1), [0, 2, 3]);
        assert_eq!(tabs_to_close(CloseSet::Right, 4, 1), [2, 3]);
        assert!(tabs_to_close(CloseSet::Right, 4, 3).is_empty());
        assert!(tabs_to_close(CloseSet::Others, 1, 0).is_empty());
    }

    #[test]
    fn the_active_tab_follows_its_document_when_tabs_move() {
        // Tabs a b c d, the active one is c (2).
        let order = |from: usize, to: usize| {
            let mut tabs = vec!['a', 'b', 'c', 'd'];
            let t = tabs.remove(from);
            tabs.insert(to, t);
            tabs
        };
        for from in 0..4 {
            for to in 0..4 {
                let moved = order(from, to);
                let now = active_after_move(2, from, to);
                assert_eq!(moved[now], 'c', "move {from} -> {to}");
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

    #[test]
    fn text_matches_ignores_case_and_surrounding_blanks() {
        assert!(text_matches(r"D:\Docs\Invoice.pdf", ""));
        assert!(text_matches(r"D:\Docs\Invoice.pdf", " invoice "));
        assert!(text_matches(r"D:\Docs\Invoice.pdf", r"docs\inv"));
        assert!(!text_matches(r"D:\Docs\Invoice.pdf", "report"));
    }

    #[test]
    fn lexical_key_needs_no_file_system() {
        if cfg!(windows) {
            let key = lexical_key(Path::new(r"C:\Docs\a\..\Invoice.pdf"));
            assert_eq!(key, r"c:\docs\invoice.pdf");
            assert_eq!(lexical_key(Path::new(r"\\?\c:\DOCS\.\Invoice.PDF")), key);
            // A server that does not answer is not asked (#57): it would take ~20 s.
            let start = std::time::Instant::now();
            let unc = lexical_key(Path::new(r"\\10.255.255.9\Share\x\..\Doc.pdf"));
            assert_eq!(unc, r"\\10.255.255.9\share\doc.pdf");
            assert!(start.elapsed() < std::time::Duration::from_secs(1));
        } else {
            assert_eq!(lexical_key(Path::new("/docs/./a.pdf")), "/docs/a.pdf");
        }
    }

    /// A tab whose canonical name is known is found under that name, also when it was opened under
    /// another one (8.3 short name, mapped drive) – the merge after the worker opened a file.
    #[test]
    fn another_name_of_an_open_file_is_a_duplicate() {
        use crate::app::document::duplicate_tab;
        let short = PathBuf::from("/docs/LONGNA~1/a.pdf");
        let long = PathBuf::from("/docs/Long name/a.pdf");
        let mut first = DocTab::new(short, ZoomMode::FitWidth, ViewMode::Continuous, 0);
        first.canonical = Some(lexical_key(&long));
        let second = DocTab::new(long.clone(), ZoomMode::FitWidth, ViewMode::Continuous, 0);
        let other = DocTab::new(
            PathBuf::from("/docs/b.pdf"),
            ZoomMode::FitWidth,
            ViewMode::Continuous,
            0,
        );
        let tabs = vec![first, other, second];
        assert_eq!(duplicate_tab(&tabs, 2, &lexical_key(&long)), Some(0));
        // A tab is not a duplicate of itself; an unknown file has none.
        assert_eq!(duplicate_tab(&tabs[..1], 0, &lexical_key(&long)), None);
        assert_eq!(
            duplicate_tab(&tabs, 1, &lexical_key(Path::new("/c.pdf"))),
            None
        );
        assert!(tabs[0].matches(&lexical_key(Path::new("/docs/LONGNA~1/./a.pdf"))));
    }

    #[test]
    fn one_file_has_one_key() {
        use crate::app::document::path_key;
        let dir = std::env::temp_dir().join(format!("mmpdfedit-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Doc.pdf");
        std::fs::write(&file, b"x").unwrap();
        let other = dir.join(".").join("Doc.pdf");
        assert_eq!(path_key(&file), path_key(&other));
        if cfg!(windows) {
            assert_eq!(path_key(&file), path_key(&dir.join("DOC.PDF")));
            assert!(!path_key(&file).starts_with(r"\\"), "{}", path_key(&file));
        }
        // A file that is gone (Recent Files, restored session) keeps the key it had.
        let existing = path_key(&file);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(path_key(&file), existing);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn verbatim_prefix_is_removed() {
        use crate::app::document::strip_verbatim;
        assert_eq!(strip_verbatim(r"\\?\C:\a\b.pdf"), r"C:\a\b.pdf");
        assert_eq!(
            strip_verbatim(r"\\?\UNC\server\share\b.pdf"),
            r"\\server\share\b.pdf"
        );
        assert_eq!(
            strip_verbatim(r"\\server\share\b.pdf"),
            r"\\server\share\b.pdf"
        );
        assert_eq!(strip_verbatim("/home/a.pdf"), "/home/a.pdf");
    }
}
