//! The Find results window: the hits of the search grouped by document, each with the page and
//! the text around it. A click shows the hit (activates its tab, goes to the page, highlights it).
//! A tool window (see `native_window.rs`).

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;

/// A line of the list.
#[derive(Clone, Copy)]
enum Row {
    /// Header of a document with hits: tab and the number of hits.
    Document(usize, usize),
    /// A hit: tab, page, index in the page's list.
    Hit(usize, usize, usize),
    /// A tab whose document failed to open (shown with the reason).
    NotSearched(usize),
    /// The number of tabs whose document is not open yet (restored session).
    NotOpened(usize),
    /// Folder search: a file with hits (index in the results, number of hits).
    File(usize, usize),
    /// Folder search: a hit (file, page, index in the page's list).
    FileHit(usize, usize, usize),
    /// Folder search: a file that was not searched, with the reason.
    FileSkipped(usize),
}

/// What a click in the list asks for.
enum Clicked {
    /// A hit in an open tab: tab, (page, index).
    Tab(usize, (usize, usize)),
    /// A hit in a file of the folder search: file, page, index.
    File(usize, usize, usize),
    /// *Skip this file* of the folder search: the document of the file.
    Skip(DocId),
}

impl App {
    /// The lines of the list: documents with hits (in tab order), then the tabs not searched.
    fn result_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        if self.cfg.find_scope == FindScope::Folder {
            if !self.finds_in_folder() {
                return rows;
            }
            for (i, r) in self.folder_find.results.iter().enumerate() {
                if r.skipped.is_some() {
                    rows.push(Row::FileSkipped(i));
                    continue;
                }
                rows.push(Row::File(i, r.total()));
                for (page, hits) in &r.hits {
                    rows.extend((0..hits.len()).map(|n| Row::FileHit(i, *page, n)));
                }
            }
            return rows;
        }
        let all = self.finds_in_all();
        for (tab, t) in self.tabs.iter().enumerate() {
            let Some(doc) = &t.doc else { continue };
            // Without a search in all documents those of the window: another one has its own (#130).
            let listed = if all {
                self.found_by_all(doc)
            } else {
                t.window == self.win.id && doc.find.total() > 0
            };
            if !listed {
                continue;
            }
            rows.push(Row::Document(tab, doc.find.total()));
            for (page, hits) in &doc.find.hits {
                rows.extend((0..hits.len()).map(|i| Row::Hit(tab, *page, i)));
            }
        }
        if all {
            let closed = || {
                (0..self.tabs.len())
                    .filter(|i| self.tabs[*i].doc.is_none() && !self.tabs[*i].parked)
            };
            let failed = |i: &usize| self.tabs[*i].error.is_some();
            rows.extend(closed().filter(failed).map(Row::NotSearched));
            let waiting = closed().filter(|i| !failed(i)).count();
            if waiting > 0 {
                rows.push(Row::NotOpened(waiting));
            }
        }
        rows
    }

    pub(in crate::app) fn find_results_window(&mut self, ctx: &egui::Context) {
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("results.title"),
            default_size: [560.0, 420.0],
            min_size: [320.0, 200.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.find_results, ToolWindow::new("find_results"));
        let mut state = std::mem::take(&mut self.cfg.find_results_window);
        let before = state.clone();
        let mut clicked: Option<Clicked> = None;
        if window.is_open() {
            let rows = self.result_rows();
            let summary = if self.find_query().is_empty() {
                t!("results.empty")
            } else if self.find_matcher().is_err() {
                t!("find.bad_regex")
            } else if self.finds_in_all() {
                self.find_all_summary()
            } else if self.cfg.find_scope == FindScope::Folder {
                if self.finds_in_folder() {
                    self.folder_summary()
                } else {
                    t!("results.folder_idle")
                }
            } else if let Some(doc) = self.doc() {
                let count = if doc.find.total() == 0 && !doc.find.running {
                    t!("find.none")
                } else {
                    t!("find.all_count", total = doc.find.total(), docs = 1)
                };
                count + &limit_notes(doc.find.limited, doc.find.cut_pages)
            } else {
                String::new()
            };
            let this = &*self;
            window.show(ctx, native, &spec, &mut state, |ui| {
                ui.label(summary);
                let skip = this.folder_slow_line(ui);
                ui.separator();
                clicked = this.results_list(ui, &rows);
                if let Some(doc) = skip {
                    clicked = Some(Clicked::Skip(doc));
                }
            });
        }
        self.find_results = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.find_results_window = state;
        match clicked {
            Some(Clicked::Tab(tab, at)) => self.show_result(tab, at),
            Some(Clicked::File(file, page, i)) => self.open_folder_hit(file, page, i),
            Some(Clicked::Skip(doc)) => {
                self.skip_folder_file(doc);
                // No answer may follow (the last file): show the new state.
                ctx.request_repaint();
            }
            None => {}
        }
    }

    /// The scrolling list (only the visible lines are built); returns the clicked hit.
    fn results_list(&self, ui: &mut egui::Ui, rows: &[Row]) -> Option<Clicked> {
        let mut clicked = None;
        let font = egui::TextStyle::Body.resolve(ui.style());
        // Every line has exactly this height (`show_rows` needs equal rows; it adds the spacing).
        let spacing = ui.spacing();
        let height = spacing
            .interact_size
            .y
            .max(ui.text_style_height(&egui::TextStyle::Body) + 2.0 * spacing.button_padding.y);
        let width = ui.available_width();
        let fixed = |ui: &mut egui::Ui, text: egui::RichText| {
            ui.allocate_ui_with_layout(
                egui::vec2(width, height),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| ui.add(egui::Label::new(text).truncate()),
            );
        };
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            height,
            rows.len(),
            |ui, range| {
                for row in &rows[range] {
                    match *row {
                        Row::Document(tab, count) => {
                            let name = self.tab_name(tab);
                            let text = t!("results.document", name = name, count = count);
                            fixed(ui, egui::RichText::new(text).strong());
                        }
                        Row::NotSearched(tab) => {
                            let reason = self.tabs[tab].error.clone().unwrap_or_default();
                            let text = t!(
                                "results.not_searched",
                                name = self.tab_name(tab),
                                reason = reason
                            );
                            fixed(ui, egui::RichText::new(text).weak());
                        }
                        Row::NotOpened(count) => {
                            let text = t!("results.not_opened", count = count);
                            fixed(ui, egui::RichText::new(text).weak());
                        }
                        Row::Hit(tab, page, i) => {
                            let Some(doc) = self.tabs[tab].doc.as_ref() else {
                                continue;
                            };
                            let Some(snippet) = doc.find.snippets.get(&page).and_then(|v| v.get(i))
                            else {
                                continue;
                            };
                            let job = snippet_job(ui, &font, page, snippet);
                            let current =
                                Some(tab) == self.active() && doc.find.current == Some((page, i));
                            let button = egui::Button::selectable(current, job)
                                .min_size(egui::vec2(width, height));
                            if ui.add(button).clicked() {
                                clicked = Some(Clicked::Tab(tab, (page, i)));
                            }
                        }
                        Row::File(file, count) => {
                            let path = self.folder_find.results[file].path.as_path();
                            let name = self.folder_find.relative(path).display().to_string();
                            let text = t!("results.file", path = name, count = count);
                            fixed(ui, egui::RichText::new(text).strong());
                        }
                        Row::FileSkipped(file) => {
                            let r = &self.folder_find.results[file];
                            let name = self.folder_find.relative(&r.path).display().to_string();
                            let text = t!(
                                "results.skipped",
                                path = name,
                                reason = r.skipped.clone().unwrap_or_default()
                            );
                            fixed(ui, egui::RichText::new(text).weak());
                        }
                        Row::FileHit(file, page, i) => {
                            let r = &self.folder_find.results[file];
                            let Some(snippet) = r.snippets.get(&page).and_then(|v| v.get(i)) else {
                                continue;
                            };
                            let job = snippet_job(ui, &font, page, snippet);
                            let button = egui::Button::selectable(false, job)
                                .min_size(egui::vec2(width, height));
                            if ui.add(button).clicked() {
                                clicked = Some(Clicked::File(file, page, i));
                            }
                        }
                    }
                }
            },
        );
        clicked
    }

    fn tab_name(&self, tab: usize) -> String {
        self.tabs[tab]
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// "p. 3   …text before HIT text after…" with the hit highlighted.
pub(in crate::app) fn snippet_job(
    ui: &egui::Ui,
    font: &egui::FontId,
    page: usize,
    s: &crate::pdf::text::Snippet,
) -> egui::text::LayoutJob {
    let text = ui.visuals().text_color();
    let format = |color: egui::Color32, background: egui::Color32| egui::TextFormat {
        font_id: font.clone(),
        color,
        background,
        ..Default::default()
    };
    let none = egui::Color32::TRANSPARENT;
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.append(
        &t!("results.page", page = page + 1),
        0.0,
        format(ui.visuals().weak_text_color(), none),
    );
    job.append("  ", 0.0, format(text, none));
    job.append(&s.before, 0.0, format(text, none));
    job.append(
        &s.hit,
        0.0,
        format(
            egui::Color32::BLACK,
            egui::Color32::from_rgba_unmultiplied(255, 200, 0, 200),
        ),
    );
    job.append(&s.after, 0.0, format(text, none));
    job
}
