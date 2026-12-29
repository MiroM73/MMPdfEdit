//! The window of Protect → Search and Mark… (#108): the hits of a search in the whole document with
//! their page and the text around them; the checked ones are marked for redaction. The search is the
//! one of the find bar (`FindState`), with a state of its own so that both can be used.

use std::collections::{BTreeMap, HashSet};

use crate::app::dialogs::find_results::snippet_job;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::redact::Ranges;
use crate::app::search::{FindState, Reveal};
use crate::app::*;
use crate::pdf::text::{Hit, PageFound};
use crate::tools::{Selection, TextPos};

/// A hit: its page and its place in the list of the page.
type At = (usize, usize);

#[derive(Default)]
pub(in crate::app) struct RedactSearch {
    doc: Option<DocId>,
    query: String,
    options: SearchOptions,
    find: FindState,
    /// The hits that are not checked (new ones are).
    off: HashSet<At>,
    /// The pages were changed since: the numbers of the hits mean others now.
    stale: bool,
    error: Option<String>,
    /// The box of the query gets the focus.
    focus: bool,
}

enum Request {
    Search,
    Show(At),
    Mark,
    Close,
}

impl RedactSearch {
    fn forget(&mut self) {
        self.find.cancel();
        self.find = FindState::default();
        self.off.clear();
        self.error = None;
    }

    fn rows(&self) -> Vec<At> {
        let pages = self.find.hits.iter();
        pages
            .flat_map(|(&page, hits)| (0..hits.len()).map(move |i| (page, i)))
            .collect()
    }

    fn hit(&self, (page, i): At) -> Option<Hit> {
        self.find.hits.get(&page)?.get(i).copied()
    }

    /// The characters of the checked hits.
    fn checked(&self) -> Ranges {
        let mut ranges: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
        for at in self.rows() {
            if let Some(hit) = self.hit(at).filter(|h| h.len > 0)
                && !self.off.contains(&at)
            {
                let last = hit.start + hit.len - 1;
                ranges.entry(at.0).or_default().push((hit.start, last));
            }
        }
        ranges.into_iter().collect()
    }
}

impl App {
    pub(in crate::app) fn open_redact_search(&mut self) {
        let fresh = self.redact_search.find.matcher.is_none();
        if fresh {
            self.redact_search.options = self.find_options();
        }
        self.redact_search.focus = true;
        self.redact_search_win.open_from(self.win.id, false);
    }

    /// The pages of a document were changed: hits name pages by number.
    pub(in crate::app) fn redact_search_pages_changed(&mut self, id: DocId) {
        let search = &mut self.redact_search;
        if search.doc == Some(id) && search.find.matcher.is_some() {
            search.forget();
            search.stale = true;
        }
    }

    /// An answer of a search; `false`: it is not one of this window.
    pub(in crate::app) fn redact_search_found(
        &mut self,
        doc: DocId,
        page: usize,
        search: u64,
        result: &Result<PageFound, PdfError>,
    ) -> bool {
        let state = &mut self.redact_search;
        if state.doc != Some(doc) || state.find.search != search {
            return false;
        }
        let Some(pages) = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .find(|d| d.id == doc)
            .map(|d| d.pages.len())
        else {
            state.forget();
            return true;
        };
        let found = result.clone().unwrap_or_default();
        state.find.answer(doc, pages, page, found, &self.pdf);
        true
    }

    fn start_redact_search(&mut self) {
        self.next_search += 1;
        let number = self.next_search;
        let Some((id, pages)) = self.doc().map(|d| (d.id, d.pages.len())) else {
            return;
        };
        let search = &mut self.redact_search;
        search.forget();
        search.stale = false;
        search.doc = Some(id);
        let query = if search.options.regex {
            search.query.as_str()
        } else {
            search.query.trim()
        };
        if query.is_empty() || pages == 0 {
            return;
        }
        match Matcher::new(query, search.options) {
            Ok(matcher) => {
                search.find = FindState::new(number, Arc::new(matcher), 0, 0);
                search.find.fill_window(id, pages, &self.pdf);
            }
            Err(e) => search.error = Some(e.to_string()),
        }
    }

    pub(in crate::app) fn redact_search_window(&mut self, ctx: &egui::Context) {
        if !self.redact_search_win.is_open() {
            if self.redact_search.doc.is_some() {
                self.redact_search.forget();
                self.redact_search.doc = None;
            }
            return;
        }
        let active = self.doc().map(|d| d.id);
        // The hits are of one document; another tab starts anew.
        if self.redact_search.doc.is_some() && self.redact_search.doc != active {
            self.redact_search.forget();
            self.redact_search.stale = false;
            self.redact_search.doc = None;
        }
        let blocked = if active.is_none() {
            Some(t!("command.no_document"))
        } else {
            self.redact_denied().then(|| t!("redact.err.denied"))
        };
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("redact.search.title"),
            default_size: [580.0, 460.0],
            min_size: [420.0, 280.0],
            on_top: false,
        };
        let mut window = std::mem::replace(
            &mut self.redact_search_win,
            ToolWindow::new("redact_search"),
        );
        let mut state = std::mem::take(&mut self.cfg.redact_search_window);
        let before = state.clone();
        let mut search = std::mem::take(&mut self.redact_search);
        let marking = self.redact.running();
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = search_ui(ui, &mut search, blocked.as_deref(), marking);
        });
        self.redact_search_win = window;
        self.redact_search = search;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.redact_search_window = state;
        match request {
            Some(Request::Search) => self.start_redact_search(),
            Some(Request::Show(at)) => self.show_redact_hit(at),
            Some(Request::Mark) => {
                let ranges = self.redact_search.checked();
                if self.mark_ranges(ctx, ranges) {
                    // Marked once: a second press must not mark them again.
                    let rows = self.redact_search.rows();
                    self.redact_search.off.extend(rows);
                }
            }
            Some(Request::Close) => self.redact_search_win.close(),
            None => {}
        }
    }

    /// Goes to a hit and selects it, so that it is seen on the page.
    fn show_redact_hit(&mut self, at: At) {
        let Some(hit) = self.redact_search.hit(at) else {
            return;
        };
        if let Some(doc) = self.doc_mut() {
            let pos = |index| TextPos { page: at.0, index };
            doc.reveal = Some(Reveal {
                page: at.0,
                start: hit.start,
            });
            doc.selection = Some(Selection {
                anchor: pos(hit.start),
                head: pos(hit.start + hit.len.saturating_sub(1)),
            });
        }
    }
}

fn search_ui(
    ui: &mut egui::Ui,
    search: &mut RedactSearch,
    blocked: Option<&str>,
    marking: bool,
) -> Option<Request> {
    let mut request = None;
    ui.horizontal(|ui| {
        let field = egui::TextEdit::singleline(&mut search.query)
            .hint_text(t!("find.placeholder"))
            .desired_width(uizoom::px(ui.ctx(), 320.0));
        let response = ui.add(field);
        if std::mem::take(&mut search.focus) {
            response.request_focus();
        }
        let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let button = ui.add_enabled(blocked.is_none(), egui::Button::new(t!("find.search")));
        if blocked.is_none() && (enter || button.clicked()) {
            request = Some(Request::Search);
        }
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut search.options.match_case, t!("find.match_case"));
        ui.checkbox(&mut search.options.whole_words, t!("find.whole_words"));
        ui.checkbox(&mut search.options.regex, t!("find.regex"));
    });
    let rows = search.rows();
    let error = ui.visuals().error_fg_color;
    if let Some(text) = blocked {
        ui.colored_label(error, text);
    } else if let Some(e) = &search.error {
        ui.colored_label(error, t!("find.bad_regex"))
            .on_hover_text(e);
    } else if search.stale {
        ui.colored_label(ui.visuals().warn_fg_color, t!("redact.search.stale"));
    } else if search.find.matcher.is_some() {
        ui.horizontal(|ui| {
            let count = if rows.is_empty() && !search.find.running {
                t!("find.none")
            } else {
                t!("redact.search.count", count = rows.len())
            };
            ui.label(count + &limit_notes(search.find.limited, search.find.cut_pages));
            if search.find.running {
                ui.spinner();
            }
        });
    } else {
        ui.weak(t!("redact.search.hint"));
    }
    ui.separator();
    let height = (ui.available_height() - uizoom::px(ui.ctx(), 58.0)).max(60.0);
    if let Some(at) = hit_list(ui, search, &rows, height) {
        request = Some(Request::Show(at));
    }
    ui.separator();
    ui.colored_label(ui.visuals().warn_fg_color, t!("redact.only_marks"));
    ui.horizontal(|ui| {
        let some = !rows.is_empty();
        let checked = rows.iter().filter(|at| !search.off.contains(at)).count();
        if ui
            .add_enabled(some, egui::Button::new(t!("redact.search.all")))
            .clicked()
        {
            search.off.clear();
        }
        if ui
            .add_enabled(some, egui::Button::new(t!("redact.search.none")))
            .clicked()
        {
            search.off.extend(rows.iter().copied());
        }
        let mark = egui::Button::new(t!("redact.search.mark", count = checked));
        if ui
            .add_enabled(checked > 0 && blocked.is_none() && !marking, mark)
            .clicked()
        {
            request = Some(Request::Mark);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(t!("insert.close")).clicked() {
                request = Some(Request::Close);
            }
        });
    });
    request
}

/// The list: a check box and the text of every hit; returns the one that was clicked.
fn hit_list(
    ui: &mut egui::Ui,
    search: &mut RedactSearch,
    rows: &[At],
    max_height: f32,
) -> Option<At> {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let spacing = ui.spacing();
    let row = spacing
        .interact_size
        .y
        .max(ui.text_style_height(&egui::TextStyle::Body) + 2.0 * spacing.button_padding.y);
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .max_height(max_height)
        .auto_shrink(false)
        .show_rows(ui, row, rows.len(), |ui, range| {
            for &(page, i) in &rows[range] {
                let Some(snippet) = search.find.snippets.get(&page).and_then(|s| s.get(i)) else {
                    continue;
                };
                let job = snippet_job(ui, &font, page, snippet);
                let mut on = !search.off.contains(&(page, i));
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut on, "").changed() {
                        if on {
                            search.off.remove(&(page, i));
                        } else {
                            search.off.insert((page, i));
                        }
                    }
                    let size = egui::vec2(ui.available_width(), row);
                    let button = egui::Button::selectable(false, job).min_size(size);
                    if ui.add(button).clicked() {
                        clicked = Some((page, i));
                    }
                });
            }
        });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::text::{SNIPPET_CONTEXT, find, sample, snippet};

    /// A state with the hits of `query` in these pages.
    fn searched(pages: &[&str], query: &str) -> RedactSearch {
        let mut state = RedactSearch::default();
        for (page, text) in pages.iter().enumerate() {
            let text = sample(text);
            let hits = find(&text, query, SearchOptions::default());
            let snippets = hits.iter().map(|h| snippet(&text, *h, SNIPPET_CONTEXT));
            state.find.snippets.insert(page, snippets.collect());
            state.find.hits.insert(page, hits);
        }
        state
    }

    #[test]
    fn the_checked_hits_are_marked() {
        let mut state = searched(&["ann and ann", "nobody", "hannah"], "ann");
        assert_eq!(state.rows(), [(0, 0), (0, 1), (2, 0)]);
        state.off.insert((0, 1));
        assert_eq!(state.checked(), [(0, vec![(0, 2)]), (2, vec![(1, 3)])]);
        let rows = state.rows();
        state.off.extend(rows);
        assert!(state.checked().is_empty());
        state.forget();
        assert!(state.rows().is_empty() && state.off.is_empty());
    }

    #[test]
    fn the_window_is_drawn_with_and_without_hits() {
        for mut state in [searched(&["ann and ann"], "ann"), RedactSearch::default()] {
            let ctx = egui::Context::default();
            let mut out = ctx.run_ui(Default::default(), |ui| {
                assert!(search_ui(ui, &mut state, None, false).is_none());
                assert!(search_ui(ui, &mut state, Some("no"), true).is_none());
            });
            out.textures_delta.clear();
        }
    }
}
