//! The Delete Pages window (Organize → Delete Pages…, #252): a page range typed and a preview of
//! exactly those pages. Nothing changes until Delete; that is one `PageOp::Delete`, one undo step.

use crate::app::dialogs::print::range_error;
use crate::app::document::DocView;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::page_preview::{PagePreview, PreviewSource};
use crate::app::*;
use crate::editing::Phase;
use crate::pdf::PageSize;
use crate::pdf::edit::PageOp;
use crate::print::{RangeError, parse_range};

/// Why nothing can be deleted with what is typed.
#[derive(Debug, PartialEq)]
enum Problem {
    Range(RangeError),
    AllPages,
}

/// The pages (0-based, ascending, each once) that `text` deletes from a document of `count` pages.
fn pages_to_delete(text: &str, count: usize) -> Result<Vec<usize>, Problem> {
    let mut pages = parse_range(text, count).map_err(Problem::Range)?;
    pages.sort_unstable();
    pages.dedup();
    if pages.len() >= count {
        return Err(Problem::AllPages);
    }
    Ok(pages)
}

/// The shortest range text for the pages (0-based), "1-3, 7": what `parse_range` reads back.
fn format_range(pages: &[usize]) -> String {
    let mut pages = pages.to_vec();
    pages.sort_unstable();
    pages.dedup();
    let parts = pages.chunk_by(|a, b| a + 1 == *b).map(|run| {
        let (first, last) = (run[0] + 1, run[run.len() - 1] + 1);
        if first == last {
            first.to_string()
        } else {
            format!("{first}-{last}")
        }
    });
    parts.collect::<Vec<_>>().join(", ")
}

#[derive(Default)]
pub(in crate::app) struct DeleteDialog {
    pub(in crate::app) text: String,
    /// The pages the numbers were typed for (their slots in view order).
    order: Vec<usize>,
    /// They changed since: said in the window.
    changed: bool,
    /// And the new preview has not been on the screen yet: Delete waits for it.
    unseen: bool,
    focus: bool,
    pub preview: PagePreview,
}

/// The slots of the pages in view order; the session that is not there yet has them as the file.
fn order_of(doc: &DocView) -> impl Iterator<Item = usize> + '_ {
    (0..doc.pages.len()).map(|page| doc.edit.slot_of(page))
}

enum Request {
    Delete(Vec<usize>),
    Close,
}

/// The picture of a page is on the screen: an empty preview (a wrong range) shows nothing.
fn seen(preview: &PagePreview) -> bool {
    preview.is_ready() && preview.page().is_some()
}

/// What the window shows of the document.
struct Shown<'a> {
    /// `None`: another document is shown than the one of the window.
    doc: Option<&'a DocView>,
    /// Why Delete cannot work at all.
    blocked: Option<String>,
}

impl App {
    /// The Delete Pages window for the active document, filled in with `pages` (0-based).
    pub(in crate::app) fn open_delete_dialog(&mut self, pages: Vec<usize>) {
        let Some(doc) = self.doc() else {
            return;
        };
        let id = doc.id;
        self.delete_dlg = DeleteDialog {
            text: format_range(&pages),
            order: order_of(doc).collect(),
            focus: true,
            ..DeleteDialog::default()
        };
        self.prepare_session(id);
        self.delete_win.open_for(self.here(), false);
    }

    pub(in crate::app) fn delete_window(&mut self, ctx: &egui::Context) {
        if !self.delete_win.is_open() {
            // Also closed by Esc, its cross or with its main window.
            self.delete_dlg.preview.release();
            return;
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("delete.title"),
            default_size: [420.0, 540.0],
            min_size: [340.0, 400.0],
            on_top: false,
        };
        let moved = self.other_document(&self.delete_win);
        let printing = self.printing_active();
        let mut dlg = std::mem::take(&mut self.delete_dlg);
        let mut window = std::mem::replace(&mut self.delete_win, ToolWindow::new("delete_pages"));
        let mut state = std::mem::take(&mut self.cfg.delete_pages_window);
        let before = state.clone();
        let mut shown = Shown {
            doc: None,
            blocked: moved,
        };
        if shown.blocked.is_none()
            && let Some(doc) = self.doc()
        {
            shown.doc = Some(doc);
            shown.blocked = if let Some(error) = doc.edit.failure.as_ref() {
                Some(edits::message(error))
            } else if doc.edit.phase == Phase::Ready && !doc.edit.pages_allowed {
                Some(t!("edit.error.pages_forbidden"))
            } else {
                printing.then(|| t!("edit.error.printing"))
            };
            if !order_of(doc).eq(dlg.order.iter().copied()) {
                dlg.order = order_of(doc).collect();
                (dlg.changed, dlg.unseen) = (true, true);
            } else if seen(&dlg.preview) {
                dlg.unseen = false;
            }
        } else {
            dlg.preview.release();
        }
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = delete_ui(ui, &mut dlg, &shown);
        });
        dlg.preview.ask(|spec| self.pdf.thumbnail(spec));
        self.delete_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.delete_pages_window = state;
        self.delete_dlg = dlg;
        match request {
            Some(Request::Delete(pages)) => {
                if self.pages_may_change() && self.request_pages(PageOp::Delete { pages }) {
                    self.delete_win.close();
                }
            }
            Some(Request::Close) => self.delete_win.close(),
            None => {}
        }
    }
}

fn delete_ui(ui: &mut egui::Ui, dlg: &mut DeleteDialog, shown: &Shown) -> Option<Request> {
    let mut request = None;
    let error = ui.visuals().error_fg_color;
    let Some(doc) = shown.doc else {
        if let Some(text) = &shown.blocked {
            ui.colored_label(error, text);
        }
        if ui.button(t!("delete.cancel")).clicked() {
            request = Some(Request::Close);
        }
        return request;
    };
    let field = ui
        .horizontal(|ui| {
            let label = ui.label(t!("delete.pages"));
            let edit = egui::TextEdit::singleline(&mut dlg.text).desired_width(f32::INFINITY);
            ui.add(edit).labelled_by(label.id)
        })
        .inner;
    if std::mem::take(&mut dlg.focus) {
        field.request_focus();
    }
    ui.weak(t!("delete.hint"));
    // After the field: what is typed in this frame counts.
    let plan = pages_to_delete(&dlg.text, doc.pages.len());
    match &plan {
        Ok(pages) => ui.label(t!("delete.count", count = pages.len())),
        Err(problem) => {
            let text = match problem {
                Problem::Range(RangeError::Empty) => t!("delete.err.empty"),
                Problem::Range(e) => range_error(e),
                Problem::AllPages => t!("delete.err.all"),
            };
            ui.colored_label(error, text)
        }
    };
    if dlg.changed {
        ui.colored_label(ui.visuals().warn_fg_color, t!("delete.changed"));
    }
    if let Some(text) = &shown.blocked {
        ui.colored_label(error, text);
    }
    let pages = plan.unwrap_or_default();
    let allowed = !pages.is_empty() && shown.blocked.is_none() && !dlg.unseen;
    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let mut confirmed = enter;
    egui::Panel::bottom("delete_buttons")
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(t!("delete.cancel")).clicked() {
                    request = Some(Request::Close);
                }
                let button = egui::Button::new(t!("delete.delete"));
                confirmed |= ui.add_enabled(allowed, button).clicked();
            });
        });
    ui.separator();
    let size = |page: usize| {
        let missing = PageSize {
            width: 1.0,
            height: 1.0,
        };
        doc.pages.get(page).copied().unwrap_or(missing)
    };
    let revision = |page| doc.revision(page);
    let source = PreviewSource {
        doc: doc.id,
        pages: &pages,
        size: &size,
        revision: &revision,
    };
    dlg.preview.ui(ui, &source);
    // The button opens in the next frame.
    if dlg.unseen && seen(&dlg.preview) {
        ui.ctx().request_repaint();
    }
    if confirmed && allowed {
        request = Some(Request::Delete(pages));
    }
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_are_sorted_and_counted_once() {
        assert_eq!(pages_to_delete("3,3", 5), Ok(vec![2]));
        assert_eq!(pages_to_delete("5,1-2", 5), Ok(vec![0, 1, 4]));
        // Five numbers, two pages: not all of them.
        assert_eq!(pages_to_delete("1,1,1,2,2", 3), Ok(vec![0, 1]));
        assert_eq!(pages_to_delete("2-3,1,2", 3), Err(Problem::AllPages));
        assert_eq!(pages_to_delete("1", 1), Err(Problem::AllPages));
        let empty = Err(Problem::Range(RangeError::Empty));
        assert_eq!(pages_to_delete(" , ", 3), empty);
    }

    #[test]
    fn a_range_is_written_as_it_is_read() {
        assert_eq!(format_range(&[0, 1, 2, 6]), "1-3, 7");
        assert_eq!(format_range(&[4, 3, 3]), "4-5");
        assert_eq!(format_range(&[2]), "3");
        assert_eq!(format_range(&[]), "");
        let pages = vec![0, 2, 3, 4, 8, 10, 11];
        assert_eq!(parse_range(&format_range(&pages), 12), Ok(pages));
    }
}
