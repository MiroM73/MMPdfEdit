//! The Number Pages window (Organize → Number Pages…, #107): the ranges of the page labels
//! ("i, ii, iii", then "1, 2, 3", "A-1" …). Applying them is one `PageOp::SetLabels`, one undo
//! step; the labels are written with Save like every change of the pages.

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::editing::Phase;
use crate::pdf::edit::{LabelRange, LabelStyle, PageOp, PageState, format_label};
use crate::pdf::edit::{label_text, label_text_bytes};

/// One range as the window edits it.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    /// The first page of the range, counted from 1.
    page: usize,
    style: Option<LabelStyle>,
    prefix: String,
    /// The prefix as the file has it and what it read as: an untouched one keeps its bytes.
    original: (Vec<u8>, String),
    first: i64,
}

impl Row {
    fn new(page: usize) -> Self {
        Self {
            page,
            style: Some(LabelStyle::Decimal),
            prefix: String::new(),
            original: (Vec::new(), String::new()),
            first: 1,
        }
    }

    fn of(range: &LabelRange) -> Self {
        let prefix = label_text(&range.prefix);
        Self {
            page: range.start + 1,
            style: range.style,
            original: (range.prefix.clone(), prefix.clone()),
            prefix,
            first: range.first,
        }
    }

    fn range(&self) -> LabelRange {
        let prefix = if self.prefix == self.original.1 {
            self.original.0.clone()
        } else {
            label_text_bytes(&self.prefix)
        };
        LabelRange {
            start: self.page.saturating_sub(1),
            style: self.style,
            prefix,
            first: self.first,
        }
    }
}

/// The rows for the ranges of a document; one for a document that has none.
fn rows_of(ranges: &[LabelRange]) -> Vec<Row> {
    let mut rows: Vec<Row> = ranges.iter().map(Row::of).collect();
    if rows.first().is_none_or(|row| row.page != 1) {
        rows.insert(0, Row::new(1));
    }
    rows
}

/// The ranges of the rows, in page order; `Err` names a first page that two rows have or that the
/// document does not have.
fn ranges_of(rows: &[Row], pages: usize) -> Result<Vec<LabelRange>, usize> {
    let mut ranges: Vec<LabelRange> = rows.iter().map(Row::range).collect();
    ranges.sort_by_key(|range| range.start);
    if let Some(range) = ranges.iter().find(|range| range.start >= pages) {
        return Err(range.start + 1);
    }
    match ranges
        .windows(2)
        .find(|pair| pair[0].start == pair[1].start)
    {
        Some(pair) => Err(pair[0].start + 1),
        None => Ok(ranges),
    }
}

#[derive(Default)]
pub(in crate::app) struct NumberDialog {
    doc: Option<DocId>,
    /// `None` while the file is read for editing.
    rows: Option<Vec<Row>>,
    /// The rows as they were filled in: nothing to apply while they are the same.
    loaded: Vec<Row>,
    /// The pages the rows were filled in for; other pages fill them in again.
    seen: PageState,
}

enum Request {
    Apply(Vec<LabelRange>),
    Close,
}

impl App {
    /// Organize → Number Pages….
    pub(in crate::app) fn open_number_dialog(&mut self) {
        let Some(id) = self.doc().map(|d| d.id) else {
            return;
        };
        self.number_dlg = NumberDialog {
            doc: Some(id),
            ..NumberDialog::default()
        };
        self.prepare_session(id);
        self.number_win.open_from(self.win.id, false);
    }

    pub(in crate::app) fn number_window(&mut self, ctx: &egui::Context) {
        if !self.number_win.is_open() {
            return;
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("number.title"),
            default_size: [620.0, 460.0],
            min_size: [560.0, 340.0],
            on_top: false,
        };
        let mut dlg = std::mem::take(&mut self.number_dlg);
        let mut failure = None;
        let mut current = 0;
        let mut pages = 0;
        let active = self.doc().map(|d| d.id);
        if let Some(doc) = self.doc()
            && Some(doc.id) == dlg.doc
        {
            current = doc.view.current;
            pages = doc.pages.len();
            if let Some(error) = doc.edit.failure.as_ref() {
                failure = Some(edits::message(error));
            } else if doc.edit.phase == Phase::Ready {
                if !doc.edit.pages_allowed {
                    failure = Some(t!("edit.error.pages_forbidden"));
                } else if dlg.rows.is_none() || dlg.seen != doc.edit.pages {
                    let rows = rows_of(&doc.edit.label_ranges);
                    dlg.loaded.clone_from(&rows);
                    dlg.rows = Some(rows);
                    dlg.seen.clone_from(&doc.edit.pages);
                }
            }
        } else if active != dlg.doc {
            failure = Some(t!("insert.err.moved"));
        }
        let mut window = std::mem::replace(&mut self.number_win, ToolWindow::new("number"));
        let mut state = std::mem::take(&mut self.cfg.number_window);
        let before = state.clone();
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = number_ui(ui, &mut dlg, failure.as_deref(), current, pages);
        });
        self.number_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.number_window = state;
        self.number_dlg = dlg;
        match request {
            Some(Request::Apply(ranges)) => {
                if self.pages_may_change() && self.request_pages(PageOp::SetLabels(ranges)) {
                    self.number_win.close();
                }
            }
            Some(Request::Close) => self.number_win.close(),
            None => {}
        }
    }
}

fn style_name(style: Option<LabelStyle>) -> String {
    match style {
        Some(LabelStyle::Decimal) => "1, 2, 3".to_owned(),
        Some(LabelStyle::LowerRoman) => "i, ii, iii".to_owned(),
        Some(LabelStyle::UpperRoman) => "I, II, III".to_owned(),
        Some(LabelStyle::LowerLetters) => "a, b, c".to_owned(),
        Some(LabelStyle::UpperLetters) => "A, B, C".to_owned(),
        None => t!("number.style.none"),
    }
}

const STYLES: [Option<LabelStyle>; 6] = [
    Some(LabelStyle::Decimal),
    Some(LabelStyle::LowerRoman),
    Some(LabelStyle::UpperRoman),
    Some(LabelStyle::LowerLetters),
    Some(LabelStyle::UpperLetters),
    None,
];

fn number_ui(
    ui: &mut egui::Ui,
    dlg: &mut NumberDialog,
    failure: Option<&str>,
    current: usize,
    pages: usize,
) -> Option<Request> {
    let mut request = None;
    let Some(rows) = dlg.rows.as_mut().filter(|_| failure.is_none()) else {
        match failure {
            Some(text) => {
                ui.colored_label(ui.visuals().error_fg_color, text);
            }
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t!("insert.reading"));
                });
            }
        }
        if ui.button(t!("insert.close")).clicked() {
            request = Some(Request::Close);
        }
        return request;
    };
    let ranges = ranges_of(rows, pages);
    // The buttons first (at the bottom), the rest shares what is left.
    egui::Panel::bottom("number_buttons")
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(t!("insert.close")).clicked() {
                    request = Some(Request::Close);
                }
                let changed = *rows != dlg.loaded;
                let apply = egui::Button::new(t!("number.apply"));
                if ui.add_enabled(changed && ranges.is_ok(), apply).clicked()
                    && let Ok(ranges) = &ranges
                {
                    request = Some(Request::Apply(ranges.clone()));
                }
                if let Err(page) = &ranges {
                    let text = t!("number.err.page", page = page);
                    ui.colored_label(ui.visuals().error_fg_color, text);
                }
            });
        });
    let mut remove = None;
    egui::Grid::new("number_grid")
        .num_columns(5)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label(t!("number.page"));
            ui.label(t!("number.style"));
            ui.label(t!("number.prefix"));
            ui.label(t!("number.first"));
            ui.end_row();
            for (at, row) in rows.iter_mut().enumerate() {
                // The first range starts at the first page: every page has a label.
                ui.add_enabled(
                    at > 0,
                    egui::DragValue::new(&mut row.page).range(1..=pages.max(1)),
                );
                egui::ComboBox::from_id_salt(("number_style", at))
                    .selected_text(style_name(row.style))
                    .width(uizoom::px(ui.ctx(), 110.0))
                    .show_ui(ui, |ui| {
                        for style in STYLES {
                            ui.selectable_value(&mut row.style, style, style_name(style));
                        }
                    });
                ui.add_sized(
                    [140.0, ui.spacing().interact_size.y],
                    egui::TextEdit::singleline(&mut row.prefix),
                );
                ui.add_enabled(
                    row.style.is_some(),
                    egui::DragValue::new(&mut row.first).range(1..=1_000_000),
                );
                if at > 0 && ui.button(t!("number.remove")).clicked() {
                    remove = Some(at);
                }
                ui.end_row();
            }
        });
    if let Some(at) = remove {
        rows.remove(at);
    }
    ui.add_space(4.0);
    // A new range starts at the page in view, else after the last one.
    let free = |page: usize| page <= pages && rows.iter().all(|row| row.page != page);
    let next = Some(current + 1).filter(|&page| free(page)).or_else(|| {
        let last = rows.iter().map(|row| row.page).max().unwrap_or(0);
        Some(last + 1).filter(|&page| free(page))
    });
    let add = egui::Button::new(t!("number.add"));
    if ui.add_enabled(next.is_some(), add).clicked()
        && let Some(page) = next
    {
        rows.push(Row::new(page));
        rows.sort_by_key(|row| row.page);
    }
    ui.separator();
    ui.label(t!("number.preview"));
    let mut shown: Vec<LabelRange> = rows.iter().map(Row::range).collect();
    shown.sort_by_key(|range| range.start);
    let height = ui.text_style_height(&egui::TextStyle::Body);
    egui::ScrollArea::vertical()
        .id_salt("number_preview")
        .auto_shrink(false)
        .show_rows(ui, height, pages, |ui, visible| {
            for page in visible {
                let label = format_label(&shown, page);
                ui.label(t!("number.preview.row", page = page + 1, label = label));
            }
        });
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_give_back_the_ranges_they_were_made_of() {
        let ranges = vec![
            LabelRange {
                start: 0,
                style: Some(LabelStyle::LowerRoman),
                prefix: Vec::new(),
                first: 1,
            },
            LabelRange {
                start: 3,
                style: None,
                // PDFDocEncoding-like bytes that are not touched stay as they are.
                prefix: vec![0x41, 0x8D],
                first: 1,
            },
        ];
        assert_eq!(ranges_of(&rows_of(&ranges), 5), Ok(ranges));
    }

    #[test]
    fn a_document_without_labels_has_one_row() {
        assert_eq!(rows_of(&[]), vec![Row::new(1)]);
    }

    #[test]
    fn two_rows_at_one_page_and_a_page_too_far_are_refused() {
        assert_eq!(ranges_of(&[Row::new(1), Row::new(1)], 5), Err(1));
        assert_eq!(ranges_of(&[Row::new(1), Row::new(6)], 5), Err(6));
    }
}
