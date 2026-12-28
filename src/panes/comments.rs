//! The Comments pane (#13): every comment of the document, grouped by page, replies under their
//! parent. A click jumps to the comment; the picked one shows its comment text to write, its
//! colours and Delete.
//!
//! The list comes from the edit session when the document has one, otherwise from a list read from
//! the file (`PaneState::comments`, asked for by the shell): looking at the comments does not cost
//! the memory of editing. An action on a listed comment waits for the session (see
//! `DocEdit::request`).

use std::collections::{HashMap, HashSet};

use eframe::egui;

use super::comment_filter::{self, Filter, Sort};
use super::{CommentList, PaneAction, PaneContext, SidePane};
use crate::editing::{COLORS, CommentOp, CommentRef, Phase, commentable, recolorable};
use crate::pdf::annot::{Access, Annot, MarkupKind, REVIEW_STATES};
use crate::pdf::edit::{AnnotKey, EditError};
use crate::pdf::shape::ShapeKind;
use crate::t;

/// Indent of a reply (points).
const INDENT: f32 = 14.0;

/// `v` points at the zoom of the pane.
fn uizoom_px(ui: &egui::Ui, v: f32) -> f32 {
    v * crate::app::zoom_of_pane(ui.ctx())
}

pub struct Comments {
    /// The comment field of this annotation was asked for (Edit): focus it once it is shown.
    focus: Option<AnnotKey>,
    /// The comment picked in the last frame: a new one is scrolled into view.
    last_picked: Option<AnnotKey>,
    filter: Filter,
    sort: Sort,
}

impl Comments {
    pub fn new() -> Self {
        Self {
            focus: None,
            last_picked: None,
            filter: Filter::default(),
            sort: Sort::default(),
        }
    }
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: AnnotKey,
    pub page: usize,
    pub depth: usize,
    pub annot: Annot,
    pub access: Access,
    pub author: String,
    pub modified: String,
    /// The review state of its last reply that sets one (empty: none).
    pub review: String,
}

/// The comments in the order of the pane: by page, top to bottom, each followed by its replies
/// (oldest first). A reply whose parent is not listed stands on its own.
pub fn rows<'a>(comments: impl Iterator<Item = CommentRef<'a>>) -> Vec<Row> {
    let all: Vec<CommentRef<'a>> = comments.collect();
    let keys: HashSet<AnnotKey> = all.iter().map(|c| c.key).collect();
    let mut children: HashMap<AnnotKey, Vec<&CommentRef<'a>>> = HashMap::new();
    let mut roots = Vec::new();
    for c in &all {
        match c.meta.parent.filter(|p| keys.contains(p) && *p != c.key) {
            Some(parent) => children.entry(parent).or_default().push(c),
            None => roots.push(c),
        }
    }
    let place = |c: &CommentRef| {
        let b = c.annot.bounds();
        (c.annot.page(), b.y0, b.x0, c.key)
    };
    roots.sort_by(|a, b| {
        place(a)
            .partial_cmp(&place(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for list in children.values_mut() {
        list.sort_by(|a, b| (&a.meta.modified, a.key).cmp(&(&b.meta.modified, b.key)));
    }
    let mut out = Vec::with_capacity(all.len());
    let mut seen = HashSet::new();
    let mut walk = |starts: Vec<&CommentRef<'a>>, out: &mut Vec<Row>| {
        let mut stack: Vec<(&CommentRef, usize)> =
            starts.into_iter().rev().map(|c| (c, 0)).collect();
        while let Some((c, depth)) = stack.pop() {
            if !seen.insert(c.key) {
                continue;
            }
            out.push(Row {
                key: c.key,
                page: c.annot.page(),
                depth,
                annot: c.annot.clone(),
                access: c.access,
                author: c.meta.author.clone(),
                modified: c.meta.modified.clone(),
                review: children
                    .get(&c.key)
                    .and_then(|list| {
                        list.iter().rev().find_map(|r| match r.annot {
                            Annot::Note(n) if !n.state.is_empty() => Some(n.state.clone()),
                            _ => None,
                        })
                    })
                    .unwrap_or_default(),
            });
            if let Some(list) = children.get(&c.key) {
                stack.extend(list.iter().rev().map(|r| (*r, depth + 1)));
            }
        }
    };
    walk(roots, &mut out);
    // Replies in a cycle have no root: they are not lost.
    if out.len() < all.len() {
        let listed: HashSet<AnnotKey> = out.iter().map(|r| r.key).collect();
        let mut rest: Vec<&CommentRef> = all.iter().filter(|c| !listed.contains(&c.key)).collect();
        rest.sort_by(|a, b| {
            place(a)
                .partial_cmp(&place(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        walk(rest, &mut out);
    }
    out
}

/// A PDF date (`D:20261209143005+01'00'`) as "2026-12-09 14:30" in local time (a date without
/// a time zone is shown as written); what cannot be read is shown as it is.
pub fn format_date(date: &str) -> String {
    format_date_in(date, &chrono::Local)
}

fn format_date_in<Tz: chrono::TimeZone>(date: &str, zone: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    match parse_date(date) {
        Some(Date::Day(day)) => day.format("%Y-%m-%d").to_string(),
        Some(Date::Time(time, offset)) => offset
            .and_then(chrono::FixedOffset::east_opt)
            .and_then(|o| time.and_local_timezone(o).single())
            .map_or(time, |t| t.with_timezone(zone).naive_local())
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        None => date.to_owned(),
    }
}

enum Date {
    Day(chrono::NaiveDate),
    /// With the seconds of the offset from UTC, when the date says one.
    Time(chrono::NaiveDateTime, Option<i32>),
}

/// When a PDF date was, in UTC (one without a time zone as written); what orders comments by time.
pub fn pdf_date(date: &str) -> Option<chrono::NaiveDateTime> {
    Some(match parse_date(date)? {
        Date::Day(day) => day.and_hms_opt(0, 0, 0)?,
        Date::Time(time, offset) => {
            time - chrono::TimeDelta::seconds(i64::from(offset.unwrap_or(0)))
        }
    })
}

fn parse_date(date: &str) -> Option<Date> {
    let digits = date.strip_prefix("D:").unwrap_or(date);
    let number = |range: std::ops::Range<usize>| -> Option<u32> {
        let s = digits.get(range)?;
        s.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    let (Some(y), Some(m), Some(d)) = (number(0..4), number(4..6), number(6..8)) else {
        return None;
    };
    let day = chrono::NaiveDate::from_ymd_opt(y as i32, m, d)?;
    let (Some(h), Some(min)) = (number(8..10), number(10..12)) else {
        return Some(Date::Day(day));
    };
    let time = day.and_hms_opt(h, min, number(12..14).unwrap_or(0))?;
    let zone_part = digits.get(14..).unwrap_or("");
    let offset = match zone_part.as_bytes().first() {
        Some(b'Z') => Some(0),
        Some(&sign @ (b'+' | b'-')) => {
            let rest: String = zone_part[1..]
                .chars()
                .filter(char::is_ascii_digit)
                .collect();
            let hours: i32 = rest.get(0..2).and_then(|s| s.parse().ok()).unwrap_or(0);
            let minutes: i32 = rest.get(2..4).and_then(|s| s.parse().ok()).unwrap_or(0);
            let seconds = (hours * 60 + minutes) * 60;
            Some(if sign == b'-' { -seconds } else { seconds })
        }
        _ => None,
    };
    Some(Date::Time(time, offset))
}

/// The name of the kind of a comment.
fn kind(row: &Row) -> String {
    match &row.annot {
        Annot::Text(note) if note.callout.is_some() => t!("comments.kind.callout"),
        Annot::Text(_) => t!("comments.kind.text"),
        Annot::Markup(m) => match m.kind {
            MarkupKind::Highlight => t!("comments.kind.highlight"),
            MarkupKind::Underline => t!("comments.kind.underline"),
            MarkupKind::StrikeOut => t!("comments.kind.strikeout"),
        },
        Annot::Note(n) if !n.state.is_empty() => state_name(&n.state),
        Annot::Note(_) if row.depth > 0 => t!("comments.kind.reply"),
        Annot::Note(_) => t!("comments.kind.note"),
        Annot::Stamp(s) => match s.look {
            crate::pdf::stamp::StampLook::Image(_) => t!("comments.kind.image"),
            _ => t!("comments.kind.stamp"),
        },
        Annot::Attachment(a) => {
            let mut text = t!("comments.kind.attachment", name = a.file.name());
            if let Some(bytes) = a.file.size() {
                text.push_str(&format!(" ({} kB)", bytes.div_ceil(1024)));
            }
            text
        }
        Annot::Shape(s) => match s.kind() {
            ShapeKind::Rectangle => t!("comments.kind.rectangle"),
            ShapeKind::Oval => t!("comments.kind.oval"),
            ShapeKind::Line => t!("comments.kind.line"),
            ShapeKind::Arrow => t!("comments.kind.arrow"),
            ShapeKind::Pencil => t!("comments.kind.pencil"),
            ShapeKind::Distance => t!("comments.kind.distance"),
            ShapeKind::Perimeter => t!("comments.kind.perimeter"),
            ShapeKind::Area => t!("comments.kind.area"),
        },
        Annot::Redact(_) => t!("comments.kind.redact"),
        Annot::Other(o) => o.subtype.clone(),
        Annot::Field(f) => f.name.clone(),
        Annot::Link(_) | Annot::EmptySignature(_) => String::new(),
    }
}

/// The name of a review state.
pub(super) fn state_name(state: &str) -> String {
    match state {
        "Accepted" => t!("comments.state.accepted"),
        "Rejected" => t!("comments.state.rejected"),
        "Cancelled" => t!("comments.state.cancelled"),
        "Completed" => t!("comments.state.completed"),
        other => other.to_owned(),
    }
}

fn color32([r, g, b]: [u8; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(r, g, b)
}

/// Why there is no list.
fn failure(error: &EditError) -> String {
    match error {
        EditError::Changed => t!("comments.changed_on_disk"),
        EditError::Encrypted => t!("comments.encrypted"),
        EditError::Undecrypted => t!("edit.error.undecrypted"),
        _ => t!("comments.failed"),
    }
}

impl SidePane for Comments {
    fn id(&self) -> &'static str {
        "comments"
    }

    fn title(&self) -> &'static str {
        "pane.comments"
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut PaneContext<'_>) -> Option<PaneAction> {
        let ready = ctx.edit.phase == Phase::Ready;
        // `Some(stamp)`: the list read from the file, its keys are good for that file only.
        let (rows, stamp) = if ready {
            (rows(ctx.edit.comments()), None)
        } else {
            match &ctx.state.comments {
                CommentList::Loaded(listing) => {
                    let refs = listing
                        .annots
                        .iter()
                        .filter(|l| l.annot.is_comment())
                        .map(|l| CommentRef {
                            key: l.key,
                            annot: &l.annot,
                            access: l.access,
                            meta: &l.meta,
                        });
                    (rows(refs), Some(listing.stamp))
                }
                CommentList::Failed(error) => {
                    ui.weak(failure(error));
                    return None;
                }
                CommentList::Unknown | CommentList::Loading => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak(t!("pane.loading"));
                    });
                    return None;
                }
            }
        };
        if rows.is_empty() {
            ui.weak(t!("comments.none"));
            return None;
        }
        // Read only while the file could not be prepared for editing or is being printed.
        let locked = ctx.printing || (!ready && ctx.edit.failure.is_some());
        let waiting = !ready && ctx.edit.has_queued_op();
        // A note placed on the page, or Edit comment in its menu.
        if let Some(key) = ctx.edit.focus_comment.take() {
            self.focus = Some(key);
        }
        comment_filter::bar(ui, &rows, &mut self.filter, &mut self.sort);
        let picked_now = ctx.edit.picked();
        let keep: Vec<AnnotKey> = picked_now.into_iter().chain(self.focus).collect();
        let rows = comment_filter::apply(rows, &self.filter, self.sort, &keep);
        if rows.is_empty() {
            ui.weak(t!("filter.comments.nothing"));
        }
        let scroll = (picked_now != self.last_picked)
            .then_some(picked_now)
            .flatten();
        self.last_picked = picked_now;
        // An Edit that waited was dropped (another file): no field to focus.
        if ready && self.focus.is_some_and(|k| !has_draft(ctx, k)) {
            self.focus = None;
        }
        let mut action = None;
        let mut op = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut page = None;
                for row in &rows {
                    if page != Some(row.page) {
                        page = Some(row.page);
                        ui.add_space(uizoom_px(ui, 4.0));
                        ui.strong(t!("comments.page", page = row.page + 1));
                    }
                    let picked = ctx.edit.picked() == Some(row.key);
                    let (clicked, response) =
                        ui.push_id(row.key, |ui| self.row_ui(ui, row, picked)).inner;
                    if scroll == Some(row.key) {
                        response.scroll_to_me(None);
                    }
                    if clicked {
                        ctx.edit.pick(Some(row.key));
                        let b = row.annot.bounds();
                        action = Some(PaneAction::GoToPoint {
                            page: row.page,
                            x: b.x0,
                            y: b.y0,
                        });
                    }
                    if picked {
                        ui.push_id(("tools", row.key), |ui| {
                            ui.indent("picked", |ui| {
                                ui.add_enabled_ui(!locked && !waiting, |ui| {
                                    let (a, o) = self.picked_ui(ui, ctx, row, stamp);
                                    action = action.or(a);
                                    op = op.or(o);
                                });
                            });
                        });
                    }
                }
            });
        if waiting {
            ui.weak(t!("edit.preparing"));
        }
        if let Some(op) = op {
            ctx.edit.request(op, stamp);
        }
        action
    }
}

impl Comments {
    /// One comment; `true` when it was clicked.
    fn row_ui(&mut self, ui: &mut egui::Ui, row: &Row, picked: bool) -> (bool, egui::Response) {
        let visuals = ui.visuals().clone();
        let fill = if picked {
            visuals.selection.bg_fill.gamma_multiply(0.5)
        } else {
            egui::Color32::TRANSPARENT
        };
        let frame = egui::Frame::new()
            .fill(fill)
            .inner_margin(egui::Margin::symmetric(
                uizoom_px(ui, 4.0).round() as i8,
                uizoom_px(ui, 2.0).round() as i8,
            ))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.add_space(row.depth as f32 * INDENT * crate::app::zoom_of_pane(ui.ctx()));
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(uizoom_px(ui, 10.0), uizoom_px(ui, 10.0)),
                        egui::Sense::hover(),
                    );
                    match row.annot.color() {
                        Some(c) => ui.painter().rect_filled(rect, 2.0, color32(c)),
                        None => ui.painter().rect_stroke(
                            rect,
                            2.0,
                            egui::Stroke::new(1.0, visuals.weak_text_color()),
                            egui::StrokeKind::Inside,
                        ),
                    };
                    ui.strong(kind(row));
                    if !row.review.is_empty() {
                        ui.label(
                            egui::RichText::new(format!("[{}]", state_name(&row.review)))
                                .color(visuals.hyperlink_color),
                        );
                    }
                    if !row.author.is_empty() {
                        ui.label(&row.author);
                    }
                    ui.weak(format_date(&row.modified));
                });
                let comment = row.annot.comment();
                if !picked && !comment.trim().is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(
                            (row.depth as f32 * INDENT + 14.0) * crate::app::zoom_of_pane(ui.ctx()),
                        );
                        ui.add(egui::Label::new(comment).wrap().truncate());
                    });
                }
            });
        let response = ui.interact(
            frame.response.rect,
            ui.scope_id().with("row"),
            egui::Sense::click(),
        );
        (response.clicked(), response)
    }

    /// What the picked comment offers: its text, colours, Delete.
    fn picked_ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut PaneContext<'_>,
        row: &Row,
        stamp: Option<crate::pdf::edit::Stamp>,
    ) -> (Option<PaneAction>, Option<CommentOp>) {
        let (mut action, mut op) = (None, None);
        let ready = ctx.edit.phase == Phase::Ready;
        let field = egui::Id::unique(("comment-field", ctx.doc, row.key));
        if commentable(&row.annot, row.access) && ready {
            let mut shown = row.annot.comment().to_owned();
            let draft = ctx.edit.comment_draft().filter(|d| d.key == row.key);
            let text = match draft {
                Some(draft) => &mut draft.text,
                None => &mut shown,
            };
            let response = ui.add(
                egui::TextEdit::multiline(text)
                    .id(field)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text(t!("comments.hint")),
            );
            if self.focus == Some(row.key) {
                self.focus = None;
                response.request_focus();
            }
            if response.gained_focus() || (response.has_focus() && !has_draft(ctx, row.key)) {
                ctx.edit.begin_comment(row.key);
            }
            if response.lost_focus() {
                ctx.edit.finish_comment();
            }
        } else {
            let comment = row.annot.comment();
            if !comment.trim().is_empty() {
                ui.add(egui::Label::new(comment).wrap());
            }
        }
        ui.horizontal_wrapped(|ui| {
            if matches!(row.annot, Annot::Attachment(_)) {
                if ui.button(t!("attach.save_as")).clicked() {
                    action = Some(PaneAction::SaveAttachment(row.key));
                }
                if ui.button(t!("attach.open")).clicked() {
                    action = Some(PaneAction::OpenAttachment(row.key));
                }
            }
            if commentable(&row.annot, row.access)
                && !ready
                && ui.button(t!("comments.edit")).clicked()
            {
                self.focus = Some(row.key);
                op = Some(CommentOp::Edit(row.key));
            }
            if matches!(row.annot, Annot::Text(_))
                && row.access == Access::Full
                && ui.button(t!("comments.edit_text")).clicked()
            {
                action = Some(PaneAction::TypeInto(row.key, stamp));
            }
            if recolorable(&row.annot, row.access) {
                for color in COLORS {
                    let current = row.annot.color() == Some(color);
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(uizoom_px(ui, 14.0), uizoom_px(ui, 14.0)),
                        egui::Sense::click(),
                    );
                    ui.painter().rect_filled(rect, 2.0, color32(color));
                    if current {
                        let stroke = egui::Stroke::new(2.0, ui.visuals().strong_text_color());
                        ui.painter()
                            .rect_stroke(rect, 2.0, stroke, egui::StrokeKind::Outside);
                    }
                    if response.on_hover_text(t!("comments.color")).clicked() && !current {
                        op = Some(CommentOp::Recolor(row.key, color));
                    }
                }
            }
            if ready && ui.button(t!("comments.reply")).clicked() {
                op = Some(CommentOp::Reply(row.key));
            }
            if ready {
                ui.menu_button(t!("comments.state"), |ui| {
                    for state in REVIEW_STATES {
                        if ui.button(state_name(state)).clicked() {
                            op = Some(CommentOp::SetState(row.key, state));
                            ui.close();
                        }
                    }
                });
            }
            match row.access {
                Access::View => {
                    ui.weak(t!("comments.read_only"));
                }
                _ => {
                    if ui.button(t!("comments.delete")).clicked() {
                        op = Some(CommentOp::Delete(row.key));
                    }
                }
            }
        });
        (action, op)
    }
}

fn has_draft(ctx: &mut PaneContext<'_>, key: AnnotKey) -> bool {
    ctx.edit.comment_draft().is_some_and(|d| d.key == key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::annot::{Markup, StickyNote};
    use crate::pdf::edit::Meta;
    use crate::pdf::text::TextRect;

    fn rect(y: f32) -> TextRect {
        TextRect {
            x0: 10.0,
            y0: y,
            x1: 30.0,
            y1: y + 10.0,
        }
    }

    fn note(page: usize, y: f32) -> Annot {
        Annot::Note(StickyNote {
            page,
            rect: rect(y),
            color: [255, 255, 0],
            comment: String::new(),
            state: String::new(),
            parent: None,
        })
    }

    fn meta(parent: Option<AnnotKey>, modified: &str) -> Meta {
        Meta {
            author: String::new(),
            modified: modified.into(),
            parent,
            subject: String::new(),
        }
    }

    #[test]
    fn a_comment_shows_the_last_review_state_of_its_replies() {
        let state = |name: &str| match note(0, 5.0) {
            Annot::Note(n) => Annot::Note(StickyNote {
                state: name.into(),
                ..n
            }),
            other => other,
        };
        let annots = [
            (1, note(0, 5.0), meta(None, "")),
            (2, state("Accepted"), meta(Some(1), "D:2025")),
            (3, state("Completed"), meta(Some(1), "D:2026")),
            (4, note(0, 5.0), meta(Some(1), "D:2027")),
        ];
        let refs = annots.iter().map(|(key, annot, meta)| CommentRef {
            key: *key,
            annot,
            access: Access::Full,
            meta,
        });
        let rows = rows(refs);
        assert_eq!(rows[0].review, "Completed");
        assert!(rows[1..].iter().all(|r| r.review.is_empty()));
    }

    #[test]
    fn rows_go_by_page_and_place_with_the_replies_under_their_parent() {
        let annots = [
            (1, note(1, 50.0), meta(None, "")),
            (2, note(0, 80.0), meta(None, "")),
            (3, note(0, 20.0), meta(None, "")),
            // Replies to 2: the older one first, a reply to a reply under it.
            (4, note(0, 80.0), meta(Some(2), "D:2026")),
            (5, note(0, 80.0), meta(Some(2), "D:2025")),
            (6, note(0, 80.0), meta(Some(5), "")),
            // Its parent is not listed: on its own.
            (7, note(1, 10.0), meta(Some(99), "")),
            // A cycle is not followed for ever.
            (8, note(1, 90.0), meta(Some(9), "")),
            (9, note(1, 95.0), meta(Some(8), "")),
        ];
        let refs = annots.iter().map(|(key, annot, meta)| CommentRef {
            key: *key,
            annot,
            access: Access::Full,
            meta,
        });
        let rows = rows(refs);
        let order: Vec<(AnnotKey, usize)> = rows.iter().map(|r| (r.key, r.depth)).collect();
        assert_eq!(
            order,
            [
                (3, 0),
                (2, 0),
                (5, 1),
                (6, 2),
                (4, 1),
                (7, 0),
                (1, 0),
                (8, 0),
                (9, 1)
            ]
        );
    }

    #[test]
    fn marked_text_is_placed_by_its_first_line() {
        let markup = Annot::Markup(Markup {
            page: 0,
            kind: MarkupKind::Highlight,
            quads: vec![rect(40.0).into(), rect(5.0).into()],
            color: [0; 3],
            comment: String::new(),
        });
        assert_eq!(markup.bounds().y0, 5.0);
        assert_eq!(markup.bounds().y1, 50.0);
    }

    #[test]
    fn dates_are_shown_shortly_in_local_time() {
        let prague = chrono::FixedOffset::east_opt(3600).unwrap();
        let show = |date| format_date_in(date, &prague);
        assert_eq!(show("D:20261209143005+01'00'"), "2026-12-09 14:30");
        assert_eq!(show("D:20261209133005Z"), "2026-12-09 14:30");
        assert_eq!(show("D:20261209083005-05'00'"), "2026-12-09 14:30");
        // No zone: as written.
        assert_eq!(show("D:202612091430"), "2026-12-09 14:30");
        assert_eq!(show("20261209"), "2026-12-09");
        assert_eq!(show("D:2026"), "D:2026");
        assert_eq!(show(""), "");
        assert_eq!(show("D:2026ab09"), "D:2026ab09");
        assert_eq!(show("D:20261349"), "D:20261349");
    }
}
