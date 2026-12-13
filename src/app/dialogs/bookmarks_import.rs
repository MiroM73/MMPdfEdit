//! Bookmarks → Import Bookmarks… (#95): text with one bookmark per line (`Title<TAB>page`, the
//! level as the indentation), typed, pasted or loaded from a file, with a preview of what is
//! taken and the lines that are not, before it is applied (one Undo step).

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::outline_text::{self, Parsed, Problem};
use crate::panes::bookmarks_edit::BookmarkRequest;

/// The state of the window while it is open.
pub(in crate::app) struct ImportDialog {
    pub doc: DocId,
    pub text: String,
    /// The bookmarks come after the ones the document has, instead of replacing them.
    pub append: bool,
    /// What `text` gives (worked out again when it changes).
    parsed: Parsed,
    parsed_for: String,
    pages: usize,
}

impl ImportDialog {
    pub fn new(doc: DocId, pages: usize) -> Self {
        Self {
            doc,
            text: String::new(),
            append: false,
            parsed: Parsed::default(),
            parsed_for: String::new(),
            pages,
        }
    }

    fn parsed(&mut self) -> &Parsed {
        if self.parsed_for != self.text {
            self.parsed = outline_text::parse(&self.text, self.pages);
            self.parsed_for.clone_from(&self.text);
        }
        &self.parsed
    }
}

/// A line that was not taken, for the list under the preview.
fn problem_text(line: usize, problem: &Problem) -> String {
    match problem {
        Problem::NotANumber(text) => t!("bookmarks.import_not_number", line = line, text = text),
        Problem::NoSuchPage { page, pages } => {
            t!(
                "bookmarks.import_no_page",
                line = line,
                page = page,
                pages = pages
            )
        }
    }
}

impl App {
    /// Opens the window for the active document.
    pub(in crate::app) fn open_bookmark_import(&mut self) {
        let Some(doc) = self.doc() else { return };
        self.bookmark_import = Some(ImportDialog::new(doc.id, doc.pages.len()));
        self.bookmark_import_win.open();
    }

    pub(in crate::app) fn bookmark_import_window(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.bookmark_import.take() else {
            return;
        };
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("bookmarks.import_title"),
            default_size: [560.0, 520.0],
            min_size: [380.0, 320.0],
            on_top: false,
        };
        let mut window = std::mem::replace(
            &mut self.bookmark_import_win,
            ToolWindow::new("bookmarks_import"),
        );
        let mut geometry = std::mem::take(&mut self.cfg.bookmark_import_window);
        let before = geometry.clone();
        let (mut apply, mut cancel, mut load) = (false, false, false);
        window.show(ctx, native, &spec, &mut geometry, |ui| {
            ui.label(t!("bookmarks.import_hint"));
            ui.horizontal(|ui| {
                load = ui.button(t!("bookmarks.import_load")).clicked();
                ui.checkbox(&mut state.append, t!("bookmarks.import_append"));
            });
            let parsed = state.parsed().clone();
            let footer = 96.0 + 18.0 * parsed.problems.len().min(4) as f32;
            egui::ScrollArea::vertical()
                .id_salt("bookmarks_import_text")
                .max_height((ui.available_height() - footer).max(80.0))
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut state.text)
                            .code_editor()
                            .desired_rows(12)
                            .desired_width(f32::INFINITY),
                    );
                });
            ui.separator();
            ui.label(t!("bookmarks.import_count", count = parsed.count()));
            if !parsed.problems.is_empty() {
                let warn = egui::Color32::from_rgb(230, 150, 40);
                ui.colored_label(
                    warn,
                    t!("bookmarks.import_skipped", count = parsed.problems.len()),
                );
                egui::ScrollArea::vertical()
                    .id_salt("bookmarks_import_problems")
                    .max_height(72.0)
                    .show(ui, |ui| {
                        for (line, problem) in &parsed.problems {
                            ui.label(problem_text(*line, problem));
                        }
                    });
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                apply = ui
                    .add_enabled(
                        parsed.count() > 0,
                        egui::Button::new(t!("bookmarks.import_apply")),
                    )
                    .clicked();
                cancel = ui.button(t!("bookmarks.cancel")).clicked();
            });
        });
        if load
            && let Some(path) = rfd::FileDialog::new()
                .set_title(t!("bookmarks.import_title"))
                .add_filter(t!("filter.txt"), &["txt"])
                .pick_file()
        {
            match std::fs::read(&path) {
                // A file in another encoding than UTF-8 is read as well as it goes.
                Ok(bytes) => state.text = String::from_utf8_lossy(&bytes).into_owned(),
                Err(e) => self.info(t!("bookmarks.file_error", error = e)),
            }
        }
        if apply {
            let bookmarks = state.parsed().bookmarks.clone();
            let target = state.doc;
            if self.doc().is_some_and(|d| d.id == target) {
                self.bookmark_request(
                    ctx,
                    BookmarkRequest::Import {
                        bookmarks,
                        append: state.append,
                    },
                );
                cancel = true;
            } else {
                self.info(t!("bookmarks.import_other_tab"));
            }
        }
        // The document is gone: nothing to import into.
        if cancel
            || !self
                .tabs
                .iter()
                .any(|t| t.doc.as_ref().is_some_and(|d| d.id == state.doc))
        {
            window.close();
        }
        if geometry != before {
            self.cfg_dirty = true;
        }
        self.cfg.bookmark_import_window = geometry;
        self.bookmark_import = window.is_open().then_some(state);
        self.bookmark_import_win = window;
    }
}
