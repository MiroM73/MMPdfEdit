//! Remembering the open tabs: the Recent Files list and the session (written while the program
//! runs, restored at start, see `session.rs`).

use std::path::Path;

use super::*;
use crate::app::second_view::{holder_of, is_remembered};

/// The index the tab `active` has among those the session remembers, which has no signed versions
/// (#173) and a document in several windows once; for one of these the tab of its original in the same window, else a neighbour there.
pub(in crate::app) fn remembered_active(tabs: &[DocTab], active: usize) -> usize {
    let Some(shown) = tabs.get(active) else {
        return 0;
    };
    // The remembered tabs of the window: their index in the list of all remembered ones.
    let kept = tabs.iter().enumerate();
    let kept = kept.filter(|(i, _)| is_remembered(tabs, *i));
    let own: Vec<(usize, usize, &DocTab)> = kept
        .enumerate()
        .filter(|(_, (_, t))| t.window == shown.window)
        .map(|(place, (index, t))| (place, index, t))
        .collect();
    let signed = tabs[holder_of(tabs, active)].signed.as_ref();
    if let Some(signed) = signed
        && let Some((place, ..)) = own
            .iter()
            .find(|(_, i, _)| tabs[holder_of(tabs, *i)].matches(&signed.original_key))
    {
        return *place;
    }
    let after = own.iter().find(|(_, index, _)| *index >= active);
    after.or(own.last()).map_or(0, |(place, ..)| *place)
}

impl App {
    /// The drop-down list of the Recent Files button of the ribbon: a filter field (like the one of
    /// the sorted tab list) above the entries; matches the file name or the path.
    pub(in crate::app) fn recent_list(&mut self, ui: &mut egui::Ui) {
        if self.cfg.recent_files.is_empty() {
            ui.add_enabled(false, egui::Button::new(t!("menu.file.recent_empty")));
            return;
        }
        // Ask which files are gone when the list opens (not in every frame, never on this thread).
        let frame = ui.ctx().cumulative_frame_nr();
        if self.cfg.recent_hide_missing && frame > self.win.recent_shown + 1 {
            let ctx = ui.ctx().clone();
            self.recent_check
                .start(&self.cfg.recent_files, move || ctx.request_repaint());
        }
        self.win.recent_shown = frame;
        self.recent_check.poll();
        ui.set_min_width(uizoom::px(ui.ctx(), 320.0));
        let edit = ui.add(
            egui::TextEdit::singleline(&mut self.win.recent_filter)
                .hint_text(t!("tab.filter"))
                .desired_width(uizoom::px(ui.ctx(), 220.0)),
        );
        if !edit.has_focus() && self.win.recent_filter.is_empty() {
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
            .filter(|p| text_matches(p, &self.win.recent_filter))
            .collect();
        if existing.is_empty() {
            ui.weak(t!("menu.file.recent_all_missing"));
        } else if shown.is_empty() {
            ui.weak(t!("menu.file.recent_none"));
        }
        // The height comes from the whole list: a popup that shrank for a short result would stay
        // small when the filter is cleared.
        let row = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let height = (existing.len() as f32 * row).min(uizoom::px(ui.ctx(), 400.0));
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
            self.clear_places();
            self.cfg_dirty = true;
            ui.close();
        }
        if let Some(path) = open {
            self.open_file(path, true);
        }
    }

    // ---- session ---------------------------------------------------------------------------

    pub(in crate::app) fn current_session(&self, running: bool) -> Session {
        let ids = self.remembered_windows();
        let window_of = |t: &DocTab| ids.iter().position(|id| *id == t.window).unwrap_or(0);
        let windows: Vec<_> = ids.iter().map(|id| self.session_window(*id)).collect();
        Session {
            tabs: (0..self.tabs.len())
                .filter(|&i| is_remembered(&self.tabs, i))
                .map(|i| {
                    let t = &self.tabs[i];
                    let (page, zoom) = self.place_of(i);
                    let (zoom_mode, zoom_percent) = zoom.to_config();
                    let path = &self.tabs[self.holder(i)].path;
                    SessionEntry {
                        path: path.to_string_lossy().into_owned(),
                        page,
                        zoom_mode: zoom_mode.to_owned(),
                        zoom_percent,
                        dark: t.dark.to_config().to_owned(),
                        view_mode: t.view.to_config().to_owned(),
                        view_turn: t.turn.to_config(),
                        rtl: t.rtl,
                        window: window_of(t),
                    }
                })
                .collect(),
            active: windows.first().map_or(0, |w| w.active),
            windows,
            last_window: self.last_used_of(&ids),
            running,
        }
    }

    /// Builds the windows and tabs of the last session (none of them is opened yet; the active one
    /// of each window is opened by `open_active_tab`). Returns `true` when the last run ended
    /// abnormally.
    ///
    /// The file system is not asked here (a tab on a share that does not answer would hold up the
    /// start for about 20 s, #57): whether the files still exist is found out in the background
    /// (`session_check`), and the tabs of files that are gone are closed when the answer arrives.
    pub(in crate::app) fn restore_session(&mut self, ctx: &egui::Context) -> bool {
        self.restore_from(ctx, &Session::load(), monitor::nearest)
    }

    /// `restore_session` with the session and the monitors (`monitor::nearest`) given.
    pub(in crate::app) fn restore_from(
        &mut self,
        ctx: &egui::Context,
        last: &Session,
        monitor: impl Fn(egui::Rect) -> Option<monitor::Monitor>,
    ) -> bool {
        let mut windows = last.layout(|path| lexical_key(Path::new(path)));
        // A document that crashed the program is not opened again by itself (a crash loop), and
        // which of those that were shown did is not known.
        let crashed: Vec<usize> = match last.running {
            true => windows.iter().map(|w| w.active).collect(),
            false => Vec::new(),
        };
        if ctx.embed_viewports() {
            windows = crate::session::in_one_window(&windows);
        }
        let ids = self.restored_windows(last, &windows, monitor);
        for (i, entry) in last.tabs.iter().enumerate() {
            let Some(at) = windows.iter().position(|w| w.tabs.contains(&i)) else {
                continue;
            };
            let mut tab = self.tab_of_entry(entry);
            tab.window = ids[at];
            if crashed.contains(&i) {
                tab.error = Some(t!("tab.crashed"));
            }
            if windows[at].active == i {
                self.in_window(ids[at], |app| app.win.active = Some(tab.key));
            }
            self.tabs.push(tab);
        }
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
        last.running
    }

    fn tab_of_entry(&self, e: &SessionEntry) -> DocTab {
        let zoom = ZoomMode::from_config(&e.zoom_mode, e.zoom_percent);
        let view = ViewMode::from_config(&e.view_mode).unwrap_or(self.default_view_mode());
        let mut tab = DocTab::new(PathBuf::from(&e.path), zoom, view, e.page);
        tab.dark = Dark::from_config(&e.dark);
        tab.turn = Turn::from_config(e.view_turn);
        tab.rtl = e.rtl;
        tab.from_session = true;
        tab
    }

    /// Closes the restored tabs whose files are gone, once the background check answered. A tab
    /// that has its document (or is opening it) stays; a file on a drive or share that does not
    /// answer is not "gone" (`recent::ExistCheck`), its tab stays too.
    pub(in crate::app) fn close_missing_session_tabs(&mut self) {
        let Some(check) = self.session_check.as_mut() else {
            return;
        };
        check.poll();
        let gone = |t: &DocTab| {
            t.doc.is_none() && !t.parked && check.is_missing(&t.path.to_string_lossy())
        };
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

    /// Writes the session when it changed: at once when tabs were opened, closed or moved
    /// (also to another window), otherwise (page, zoom, place of a window) at most every `SAVE_INTERVAL`. `true` = a write is still pending.
    pub(in crate::app) fn sync_session(&mut self) -> bool {
        if !self.owns_session {
            return false;
        }
        let now = self.current_session(true);
        if now == self.session_saved {
            return false;
        }
        let moved = now.moved_since(&self.session_saved) || self.session_structure_changed;
        if !moved && self.session_written.elapsed() < SAVE_INTERVAL {
            return true;
        }
        self.write_session(now);
        false
    }

    pub(in crate::app) fn write_session(&mut self, session: Session) {
        if let Err(e) = (self.session_store)(&session) {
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
