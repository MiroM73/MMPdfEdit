//! Remembering the open tabs: the Recent Files list and the session (written while the program
//! runs, restored at start, see `session.rs`).

use super::*;

/// The index of the active tab among those the session remembers, which has no signed versions
/// (#173); for one of these the tab of its original.
pub(in crate::app) fn remembered_active(tabs: &[DocTab], active: usize) -> usize {
    let kept = |t: &&DocTab| t.signed.is_none();
    if let Some(signed) = tabs.get(active).and_then(|t| t.signed.as_ref())
        && let Some(original) = tabs
            .iter()
            .filter(kept)
            .position(|t| t.matches(&signed.original_key))
    {
        return original;
    }
    let before = tabs.iter().take(active).filter(kept).count();
    let all = tabs.iter().filter(kept).count();
    before.min(all.saturating_sub(1))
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
        Session {
            tabs: self
                .tabs
                .iter()
                .filter(|t| t.signed.is_none())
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
            active: remembered_active(&self.tabs, self.active().unwrap_or(0)),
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
            tab.from_session = true;
            self.push_tab(tab);
        }
        let wanted = last
            .tabs
            .get(last.active)
            .map(|e| lexical_key(&PathBuf::from(&e.path)));
        self.win.active = wanted
            .and_then(|k| self.tabs.iter().find(|t| t.matches(&k)))
            .or(self.tabs.first())
            .map(|t| t.key);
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
        if crashed && let Some(tab) = self.win.tab_mut(&mut self.tabs) {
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
