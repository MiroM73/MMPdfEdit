//! Filter and sort of the Comments pane (#102). Pure, apart from the bar. A comment and its replies
//! stay together: the thread is kept or left out by its first comment. The choice lasts as long as
//! the program runs.

use eframe::egui;

use super::comments::{Row, state_name};
use crate::pdf::annot::{Annot, MarkupKind, REVIEW_STATES};
use crate::pdf::edit::AnnotKey;
use crate::pdf::shape::ShapeKind;
use crate::t;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    /// By page, top to bottom: the order the rows come in.
    #[default]
    Page,
    /// Oldest first; without a date last.
    Date,
    Author,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub author: Option<String>,
    /// A translation key of [`kind_key`].
    pub kind: Option<&'static str>,
    /// One of `REVIEW_STATES`.
    pub state: Option<&'static str>,
    pub color: Option<[u8; 3]>,
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn matches(&self, row: &Row) -> bool {
        self.author.as_ref().is_none_or(|a| *a == row.author)
            && self.kind.is_none_or(|k| k == kind_key(&row.annot))
            && self.state.is_none_or(|s| s == row.review)
            && self.color.is_none_or(|c| row.annot.color() == Some(c))
    }
}

/// The kind of a comment, as a translation key.
pub fn kind_key(annot: &Annot) -> &'static str {
    match annot {
        Annot::Text(note) if note.callout.is_some() => "comments.kind.callout",
        Annot::Text(_) => "comments.kind.text",
        Annot::Markup(m) => match m.kind {
            MarkupKind::Highlight => "comments.kind.highlight",
            MarkupKind::Underline => "comments.kind.underline",
            MarkupKind::StrikeOut => "comments.kind.strikeout",
        },
        Annot::Note(_) => "comments.kind.note",
        Annot::Stamp(_) => "comments.kind.stamp",
        Annot::Attachment(_) => "comments.kind.attached",
        Annot::Redact(_) => "comments.kind.redact",
        Annot::Shape(s) => match s.kind() {
            ShapeKind::Rectangle => "comments.kind.rectangle",
            ShapeKind::Oval => "comments.kind.oval",
            ShapeKind::Line => "comments.kind.line",
            ShapeKind::Arrow => "comments.kind.arrow",
            ShapeKind::Pencil => "comments.kind.pencil",
            ShapeKind::Distance => "comments.kind.distance",
            ShapeKind::Perimeter => "comments.kind.perimeter",
            ShapeKind::Area => "comments.kind.area",
        },
        Annot::Other(_) | Annot::Field(_) | Annot::Link(_) | Annot::EmptySignature(_) => {
            "comments.kind.other"
        }
    }
}

/// The rows to show. A thread with one of `keep` (the picked comment) is always shown.
pub fn apply(rows: Vec<Row>, filter: &Filter, sort: Sort, keep: &[AnnotKey]) -> Vec<Row> {
    let mut threads: Vec<Vec<Row>> = Vec::new();
    for row in rows {
        match threads.last_mut() {
            Some(thread) if row.depth > 0 => thread.push(row),
            _ => threads.push(vec![row]),
        }
    }
    threads.retain(|t| filter.matches(&t[0]) || t.iter().any(|r| keep.contains(&r.key)));
    match sort {
        Sort::Page => {}
        Sort::Date => threads.sort_by_cached_key(|t| {
            let date = super::comments::pdf_date(&t[0].modified);
            (date.is_none(), date)
        }),
        Sort::Author => threads.sort_by_cached_key(|t| t[0].author.to_lowercase()),
    }
    threads.into_iter().flatten().collect()
}

fn choice<T: Clone + PartialEq>(
    ui: &mut egui::Ui,
    label: String,
    value: &mut Option<T>,
    offered: &[T],
    name: impl Fn(&T) -> String,
) {
    let selected = value.as_ref().map(&name).unwrap_or_else(|| label.clone());
    egui::ComboBox::from_id_salt(&label)
        .selected_text(selected)
        .width(80.0 * crate::app::zoom_of_pane(ui.ctx()))
        .show_ui(ui, |ui| {
            ui.selectable_value(value, None, t!("filter.comments.all"));
            for one in offered {
                ui.selectable_value(value, Some(one.clone()), name(one));
            }
        });
}

/// What occurs in the rows, each once, in the order of first occurrence.
fn offered<T: PartialEq>(values: impl Iterator<Item = T>) -> Vec<T> {
    let mut out = Vec::new();
    for value in values {
        if !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

/// The bar above the list.
pub fn bar(ui: &mut egui::Ui, rows: &[Row], filter: &mut Filter, sort: &mut Sort) {
    let roots = || rows.iter().filter(|r| r.depth == 0);
    let sorted = |s: Sort| match s {
        Sort::Page => t!("filter.comments.by_page"),
        Sort::Date => t!("filter.comments.by_date"),
        Sort::Author => t!("filter.comments.by_author"),
    };
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("comment-sort")
            .selected_text(sorted(*sort))
            .width(80.0 * crate::app::zoom_of_pane(ui.ctx()))
            .show_ui(ui, |ui| {
                for one in [Sort::Page, Sort::Date, Sort::Author] {
                    ui.selectable_value(sort, one, sorted(one));
                }
            });
        let authors = offered(roots().map(|r| r.author.clone()));
        choice(
            ui,
            t!("filter.comments.author"),
            &mut filter.author,
            &authors,
            |a| {
                if a.is_empty() {
                    t!("filter.comments.nobody")
                } else {
                    a.clone()
                }
            },
        );
        let kinds = offered(roots().map(|r| kind_key(&r.annot)));
        choice(
            ui,
            t!("filter.comments.kind"),
            &mut filter.kind,
            &kinds,
            |k| crate::i18n::tr(k),
        );
        choice(
            ui,
            t!("filter.comments.state"),
            &mut filter.state,
            &REVIEW_STATES,
            |s| state_name(s),
        );
        ui.menu_button(t!("filter.comments.color"), |ui| {
            if ui.button(t!("filter.comments.all")).clicked() {
                filter.color = None;
                ui.close();
            }
            ui.horizontal(|ui| {
                for color in offered(roots().filter_map(|r| r.annot.color())) {
                    let [r, g, b] = color;
                    let button = egui::Button::new("")
                        .fill(egui::Color32::from_rgb(r, g, b))
                        .selected(filter.color == Some(color))
                        .min_size(egui::Vec2::splat(18.0 * crate::app::zoom_of_pane(ui.ctx())));
                    if ui.add(button).clicked() {
                        filter.color = Some(color);
                        ui.close();
                    }
                }
            });
        });
        if !filter.is_empty() && ui.button(t!("filter.comments.clear")).clicked() {
            *filter = Filter::default();
        }
    });
    ui.separator();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::annot::{Access, StickyNote};
    use crate::pdf::text::TextRect;

    fn row(key: u64, depth: usize, author: &str, date: &str, review: &str) -> Row {
        Row {
            key,
            page: 0,
            depth,
            annot: Annot::Note(StickyNote {
                page: 0,
                rect: TextRect {
                    x0: 0.0,
                    y0: 0.0,
                    x1: 1.0,
                    y1: 1.0,
                },
                color: [255, 0, 0],
                comment: String::new(),
                state: String::new(),
                parent: None,
            }),
            access: Access::Full,
            author: author.into(),
            modified: date.into(),
            review: review.into(),
        }
    }

    fn keys(rows: &[Row]) -> Vec<u64> {
        rows.iter().map(|r| r.key).collect()
    }

    #[test]
    fn threads_are_filtered_and_sorted_by_their_first_comment() {
        // 12:00 at +02:00 is earlier than 11:00 UTC: a sort of the strings would be wrong.
        let rows = || {
            vec![
                row(1, 0, "bob", "D:20260101110000Z", ""),
                row(2, 1, "alice", "D:20260101130000Z", "Accepted"),
                row(3, 0, "Alice", "D:20260101120000+02'00'", "Accepted"),
                row(4, 0, "carol", "", ""),
            ]
        };
        let all = Filter::default();
        assert_eq!(keys(&apply(rows(), &all, Sort::Page, &[])), [1, 2, 3, 4]);
        assert_eq!(keys(&apply(rows(), &all, Sort::Date, &[])), [3, 1, 2, 4]);
        assert_eq!(keys(&apply(rows(), &all, Sort::Author, &[])), [3, 1, 2, 4]);
        let by = Filter {
            author: Some("bob".into()),
            ..Filter::default()
        };
        assert_eq!(keys(&apply(rows(), &by, Sort::Page, &[])), [1, 2]);
        let accepted = Filter {
            state: Some("Accepted"),
            ..Filter::default()
        };
        assert_eq!(keys(&apply(rows(), &accepted, Sort::Page, &[])), [3]);
        // The picked reply keeps its thread.
        assert_eq!(keys(&apply(rows(), &accepted, Sort::Page, &[2])), [1, 2, 3]);
        let none = Filter {
            kind: Some("comments.kind.text"),
            ..Filter::default()
        };
        assert!(apply(rows(), &none, Sort::Page, &[]).is_empty());
    }
}
