//! The zoom and the view mode of the active document (with the accessors a presentation, #116,
//! overrides), night reading and the page navigation commands.

use crate::app::*;
use crate::presentation::{ViewCommand, view_command_applies};
use crate::view::{self, ViewMode, ZoomMode};

impl App {
    /// The zoom mode of the active document (the default for a new one when there is none).
    pub(in crate::app) fn zoom_mode(&self) -> ZoomMode {
        // A presentation shows the whole page; the tab keeps its own zoom (#116).
        if self.presenting() {
            return ZoomMode::FitPage;
        }
        self.active_tab().map_or_else(
            || ZoomMode::from_config(&self.cfg.zoom_mode, self.cfg.zoom_percent),
            |t| t.zoom(),
        )
    }

    /// The view mode of the active document (the default for a new one when there is none).
    pub(in crate::app) fn view_mode(&self) -> ViewMode {
        // A presentation shows one page at a time; the tab keeps its own mode (#116).
        if self.presenting() {
            return ViewMode::Single;
        }
        self.active_tab()
            .map_or_else(|| self.default_view_mode(), |t| t.view)
    }

    /// The view mode a new document starts with: the last one chosen.
    pub(in crate::app) fn default_view_mode(&self) -> ViewMode {
        ViewMode::from_flags(self.cfg.view_continuous, self.cfg.view_two_pages)
    }

    /// Whether a zoom / view command takes effect now: not in a presentation (#164), which shows
    /// one fitted page and leaves the settings and the tab alone. Every route (shortcut, ribbon,
    /// Ctrl + wheel, the Zoom tool, the status bar) ends in a function below that asks this.
    pub(in crate::app) fn view_command_allowed(&self, command: ViewCommand) -> bool {
        view_command_applies(self.presenting(), command)
    }

    /// Sets the zoom of the active document; it is also the zoom the next new document starts with.
    pub(in crate::app) fn set_zoom_mode(&mut self, mode: ZoomMode) {
        if !self.view_command_allowed(ViewCommand::PointerZoom) {
            return;
        }
        let (name, percent) = mode.to_config();
        self.cfg.zoom_mode = name.to_owned();
        self.cfg.zoom_percent = percent;
        self.cfg_dirty = true;
        if let Some(tab) = self.win.tab_mut(&mut self.tabs) {
            tab.set_zoom(mode);
        }
    }

    /// A zoom command of the menu / shortcut with its own `command` for the decision.
    pub(in crate::app) fn set_zoom_command(&mut self, command: ViewCommand, mode: ZoomMode) {
        if self.view_command_allowed(command) {
            self.set_zoom_mode(mode);
        }
    }

    /// Zoom In / Zoom Out: from the zoom shown now to the next step.
    pub(in crate::app) fn step_zoom(&mut self, up: bool) {
        let command = if up {
            ViewCommand::ZoomIn
        } else {
            ViewCommand::ZoomOut
        };
        if !self.view_command_allowed(command) {
            return;
        }
        let Some(doc) = self.doc() else { return };
        let target = view::step_zoom(doc.view.percent, up);
        self.set_zoom_mode(ZoomMode::Percent(target));
    }

    /// Sets the view mode of the active document; it is also the mode the next new document
    /// starts with.
    pub(in crate::app) fn set_view_mode(&mut self, mode: ViewMode) {
        if self.view_command_allowed(ViewCommand::ViewMode) {
            self.set_view_mode_chosen(mode);
        }
    }

    /// The view mode chosen explicitly in Preferences (a window, so it can be open over a
    /// presentation): saved and set on the tab even then (the presentation shows `Single`
    /// anyway, `view_mode()`).
    pub(in crate::app) fn set_view_mode_chosen(&mut self, mode: ViewMode) {
        if (self.cfg.view_continuous, self.cfg.view_two_pages) != (mode.scrolls(), mode.two_pages())
        {
            self.cfg.view_continuous = mode.scrolls();
            self.cfg.view_two_pages = mode.two_pages();
            self.cfg_dirty = true;
        }
        let Some(tab) = self.win.tab_mut(&mut self.tabs) else {
            return;
        };
        if tab.view == mode {
            return;
        }
        tab.view = mode;
        if let Some(doc) = tab.doc.as_mut() {
            // Stay on the page that is shown.
            doc.stay_on_shown_pages();
        }
    }

    /// View -> Show Cover Page in Two-Page View.
    pub(in crate::app) fn toggle_two_page_cover(&mut self) {
        if self.view_command_allowed(ViewCommand::CoverPage) {
            self.toggle_two_page_cover_chosen();
        }
    }

    /// The cover page setting of Preferences: saved even over a presentation.
    pub(in crate::app) fn toggle_two_page_cover_chosen(&mut self) {
        self.cfg.two_page_cover = !self.cfg.two_page_cover;
        self.cfg_dirty = true;
        if !self.view_mode().two_pages() {
            return;
        }
        if let Some(doc) = self.doc_mut() {
            // The pairs change: show the spread of the page shown.
            doc.stay_on_shown_pages();
        }
    }

    /// Whether the two-page modes of the active document read right to left (#158): the choice
    /// of the user or what the document asks for.
    pub(in crate::app) fn right_to_left(&self) -> bool {
        self.active_tab()
            .is_some_and(|t| t.rtl.unwrap_or(t.doc_right_to_left))
    }

    /// View -> Right-to-Left Spreads.
    pub(in crate::app) fn toggle_right_to_left(&mut self) {
        if !self.view_command_allowed(ViewCommand::RightToLeft) {
            return;
        }
        let now = self.right_to_left();
        let Some(tab) = self.win.tab_mut(&mut self.tabs) else {
            return;
        };
        tab.rtl = Some(!now);
        if let Some(doc) = tab.doc.as_mut() {
            doc.stay_on_shown_pages();
        }
    }

    /// View -> Dark Pages: night reading of the active document on / off.
    pub(in crate::app) fn toggle_dark_pages(&mut self) {
        if let Some(tab) = self.active_tab() {
            self.set_dark(tab.dark.toggled(self.cfg.dark_keep_images));
        }
    }

    /// View -> Keep Pictures: with night reading on, the pictures keep their colours.
    pub(in crate::app) fn toggle_dark_keep_images(&mut self) {
        if let Some(tab) = self.active_tab() {
            self.set_dark(tab.dark.toggled_images());
        }
    }

    /// Sets the night reading of the active document and remembers it (on / off and the picture
    /// choice) for the next ones. The tiles are rendered again (they are cached per mode, so the
    /// old ones would only wait for the cache to drop them).
    fn set_dark(&mut self, dark: Dark) {
        self.cfg.dark_start = dark.is_on();
        if dark.is_on() {
            self.cfg.dark_keep_images = dark == Dark::KeepImages;
        }
        self.cfg_dirty = true;
        if let Some(tab) = self.win.tab_mut(&mut self.tabs) {
            tab.dark = dark;
            // Another window goes on with its own (#130).
            if tab.doc.as_ref().is_some_and(|d| d.seats.is_empty()) {
                tab.release_tiles();
            }
        }
    }

    /// Shows the page `index` (clamped); resolved by the viewer once the layout is known.
    pub(in crate::app) fn go_to_page(&mut self, index: usize) {
        if let Some(doc) = self.doc_mut() {
            doc.view.goto = Some(index.min(doc.pages.len().saturating_sub(1)));
        }
    }

    /// First / Last Page and a typed page number (#175): a jump, so the place left is remembered
    /// for Previous View (not in a presentation, and not when the page is the one shown).
    pub(in crate::app) fn jump_to_page(&mut self, index: usize) {
        let presenting = self.presenting();
        if !presenting && let Some(doc) = self.doc_mut() {
            let target = index.min(doc.pages.len().saturating_sub(1));
            if target != doc.view.current {
                doc.record_jump();
            }
        }
        self.go_to_page(index);
    }

    /// Next / Previous Page: by a page, in the two-page modes by a spread (#112).
    pub(in crate::app) fn go_relative(&mut self, delta: isize) {
        let two = self.view_mode().two_pages();
        let cover = self.cfg.two_page_cover;
        if let Some(doc) = self.doc() {
            let from = doc.view.goto.unwrap_or(doc.view.current);
            let target = view::step_spread(from, delta, doc.pages.len(), two, cover);
            // No further page / spread: no jump (it would scroll back to the top of the row).
            if target != from {
                self.go_to_page(target);
            }
        }
    }
}
