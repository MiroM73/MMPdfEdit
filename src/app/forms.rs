//! Filling forms on the page (#15): the fields lie over the pages as areas the pointer can use.
//! A click on a check box or radio button switches it, a click on a text field opens an editor
//! over it, a combo or list box opens its choices. What the pointer does is a [`FieldOp`] of the
//! document's `DocEdit`; the value is written by the edit session (see `docs/forms.md`).
//!
//! The fields come from the edit session once it is there and from the list the Comments pane
//! reads from the file before that, so the first click starts the session (the click waits for it,
//! as the clicks of the typewriter do). They work with the Hand tool: the other tools use the
//! pointer for themselves.

use crate::app::document::DocView;
use crate::app::search::PageOnScreen;
use crate::app::*;
use crate::editing::{FieldOp, Phase};
use crate::panes::CommentList;
use crate::pdf::annot::{Access, Annot, Field, FieldKind};
use crate::pdf::edit::{AnnotKey, Stamp};

/// The tint of a field when the fields are highlighted.
const HIGHLIGHT: egui::Color32 = egui::Color32::from_rgba_premultiplied(18, 28, 46, 46);
/// The size of the text of a field that says nothing about it, in points of the page.
const TEXT_SIZE: f32 = 12.0;

/// Where `layer` notes the pass in which a check box or radio button of a form had the keyboard
/// focus: Space belongs to it then, not to the page scroll of the viewer.
pub(in crate::app) fn button_focus_id() -> egui::Id {
    egui::Id::unique("form-button-focus")
}

/// Whether a check box or radio button of a form has the keyboard focus (as of the last passes).
pub(in crate::app) fn button_has_focus(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<u64>(button_focus_id()))
        .is_some_and(|pass| ctx.cumulative_pass_nr() <= pass + 2)
}

/// The drop-down button on the right end of a combo box (#75).
fn arrow_rect(screen: egui::Rect) -> egui::Rect {
    let width = screen.height().clamp(10.0, 22.0).min(screen.width() / 2.0);
    egui::Rect::from_min_max(egui::pos2(screen.right() - width, screen.top()), screen.max)
}

/// Paints the drop-down button: a light square with a dark triangle, readable on every page colour.
fn paint_arrow(painter: &egui::Painter, arrow: egui::Rect) {
    painter.rect_filled(arrow, 0.0, egui::Color32::from_gray(228));
    painter.rect_stroke(
        arrow,
        0.0,
        egui::Stroke::new(1.0, egui::Color32::from_gray(120)),
        egui::StrokeKind::Inside,
    );
    let c = arrow.center();
    let r = (arrow.width().min(arrow.height()) * 0.22).max(2.0);
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(c.x - r, c.y - r * 0.5),
            egui::pos2(c.x + r, c.y - r * 0.5),
            egui::pos2(c.x, c.y + r * 0.7),
        ],
        egui::Color32::from_gray(50),
        egui::Stroke::NONE,
    ));
}

/// What the layer needs to know besides the document.
pub(in crate::app) struct FormLook {
    pub highlight: bool,
    /// The font new values are drawn with (the typewriter's font of Preferences).
    pub font: String,
    /// The colour of the page, to cover what is under the editor.
    pub paper: egui::Color32,
    /// The tool and the state of the document let the fields be used.
    pub enabled: bool,
}

type Fields = Vec<(AnnotKey, Field, Access)>;

/// The fields of a document as far as they are known, and the file they were listed from.
fn known(doc: &DocView) -> (Fields, Option<Stamp>) {
    if doc.edit.phase == Phase::Ready {
        return (doc.edit.all_fields(), None);
    }
    match &doc.pane.comments {
        CommentList::Loaded(listing) => {
            let fields = listing
                .annots
                .iter()
                .filter_map(|l| match &l.annot {
                    Annot::Field(field) => Some((l.key, field.clone(), l.access)),
                    _ => None,
                })
                .collect();
            (fields, Some(listing.stamp))
        }
        _ => (Vec::new(), None),
    }
}

/// The editable fields Tab goes through, in the order: by page, then from top to bottom and left to
/// right. Fields that take typing and buttons (check boxes, radio buttons; Space toggles the one that
/// has the focus, #75).
fn tab_order(fields: &Fields) -> Vec<AnnotKey> {
    let mut typed: Vec<_> = fields
        .iter()
        .filter(|(_, f, access)| {
            *access == Access::Full
                && matches!(
                    f.kind,
                    FieldKind::Text { .. }
                        | FieldKind::Combo { editable: true, .. }
                        | FieldKind::Check { .. }
                        | FieldKind::Radio { .. }
                )
        })
        .collect();
    typed.sort_by(|a, b| {
        let key = |(_, f, _): &&(AnnotKey, Field, Access)| (f.page, f.rect.y0, f.rect.x0);
        key(a)
            .partial_cmp(&key(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    typed.into_iter().map(|(key, ..)| *key).collect()
}

/// The key after (`step` 1) or before (-1) `from` in the Tab order; wraps around.
fn neighbour(order: &[AnnotKey], from: AnnotKey, step: isize) -> Option<AnnotKey> {
    let at = order.iter().position(|&k| k == from)?;
    let next = (at as isize + step).rem_euclid(order.len() as isize);
    order.get(next as usize).copied()
}

fn screen_rect(page: &PageOnScreen, field: &Field) -> egui::Rect {
    page.to_screen(&field.rect)
}

/// What the editor over a field did this frame.
enum Typed {
    Going,
    /// Enter or a click elsewhere.
    Done,
    Cancelled,
    /// Tab (1) or Shift+Tab (-1).
    Tab(isize),
}

/// The editor of the text of a field, over it.
fn editor(
    ui: &mut egui::Ui,
    screen: egui::Rect,
    field: &Field,
    text: &mut String,
    scale: f32,
    look: &FormLook,
    id: egui::Id,
) -> Typed {
    let none = egui::Modifiers::NONE;
    let (escape, tab, back) = ui.input_mut(|i| {
        (
            i.consume_key(none, egui::Key::Escape),
            i.consume_key(none, egui::Key::Tab),
            i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab),
        )
    });
    let FieldKind::Text {
        multiline,
        password,
        max_len,
        ..
    } = field.kind
    else {
        // A combo box with a text of its own.
        return edit_line(
            ui,
            screen,
            text,
            None,
            false,
            scale,
            look,
            id,
            (escape, tab, back),
        );
    };
    if multiline {
        let size = TEXT_SIZE * scale;
        let color = text_color(look);
        let edit = egui::TextEdit::multiline(text)
            .font(egui::FontId::proportional(size))
            .text_color(color)
            .frame(egui::Frame::NONE)
            .desired_width(screen.width());
        let edit = match max_len {
            Some(n) => edit.char_limit(n),
            None => edit,
        };
        ui.painter().rect_filled(screen, 0.0, look.paper);
        let out = ui.put(screen, edit);
        start_focus(ui, &out, id);
        return if escape {
            Typed::Cancelled
        } else if tab || back {
            Typed::Tab(if back { -1 } else { 1 })
        } else if out.lost_focus() {
            Typed::Done
        } else {
            Typed::Going
        };
    }
    edit_line(
        ui,
        screen,
        text,
        max_len,
        password,
        scale,
        look,
        id,
        (escape, tab, back),
    )
}

fn text_color(look: &FormLook) -> egui::Color32 {
    // Dark pages: the paper is black.
    if look.paper == egui::Color32::BLACK {
        egui::Color32::WHITE
    } else {
        egui::Color32::BLACK
    }
}

/// The first frame of an editor takes the keyboard focus.
fn start_focus(ui: &egui::Ui, out: &egui::Response, id: egui::Id) {
    let started = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
    if !started {
        out.request_focus();
        ui.data_mut(|d| d.insert_temp(id, true));
    }
}

#[allow(clippy::too_many_arguments)]
fn edit_line(
    ui: &mut egui::Ui,
    screen: egui::Rect,
    text: &mut String,
    max_len: Option<usize>,
    password: bool,
    scale: f32,
    look: &FormLook,
    id: egui::Id,
    (escape, tab, back): (bool, bool, bool),
) -> Typed {
    let size = (screen.height() / scale * 0.7).clamp(6.0, 14.0) * scale;
    let edit = egui::TextEdit::singleline(text)
        .font(egui::FontId::proportional(size))
        .text_color(text_color(look))
        .frame(egui::Frame::NONE)
        .password(password)
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(screen.width());
    let edit = match max_len {
        Some(n) => edit.char_limit(n),
        None => edit,
    };
    ui.painter().rect_filled(screen, 0.0, look.paper);
    let out = ui.put(screen, edit);
    start_focus(ui, &out, id);
    if escape {
        Typed::Cancelled
    } else if tab || back {
        Typed::Tab(if back { -1 } else { 1 })
    } else if out.lost_focus() {
        Typed::Done
    } else {
        Typed::Going
    }
}

/// The choices of a combo box or list box, as a menu under the field.
fn choices_menu(
    doc: &mut DocView,
    response: &egui::Response,
    key: AnnotKey,
    field: &Field,
    stamp: Option<Stamp>,
    font: &str,
) {
    let (FieldKind::Combo { choices, .. } | FieldKind::List { choices, .. }) = &field.kind else {
        return;
    };
    let multi = matches!(field.kind, FieldKind::List { multi: true, .. });
    let mut popup = egui::Popup::menu(response);
    if multi {
        // Every click picks or lets go of one choice: the menu stays open until the user clicks away.
        popup = popup.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    }
    popup.show(|ui| {
        for (index, choice) in choices.iter().enumerate() {
            if multi {
                let on = field.selected.contains(&index);
                if ui.selectable_label(on, &choice.label).clicked() {
                    let op = FieldOp::Pick {
                        key,
                        index,
                        font: font.to_owned(),
                    };
                    doc.edit.request_field(op, stamp);
                }
                continue;
            }
            let on = choice.export == field.value;
            if ui.selectable_label(on, &choice.label).clicked() {
                let op = FieldOp::Set {
                    key,
                    value: choice.export.clone(),
                    font: font.to_owned(),
                };
                doc.edit.request_field(op, stamp);
                ui.close();
            }
        }
    });
}

/// Lays the fields of the pages in view over them, and handles what the pointer and the keys do
/// with them.
pub(in crate::app) fn layer(
    ui: &mut egui::Ui,
    doc: &mut DocView,
    pages: &[PageOnScreen],
    look: &FormLook,
) {
    let (fields, stamp) = known(doc);
    if fields.is_empty() {
        return;
    }
    let order = tab_order(&fields);
    let mut tabbed: Option<(AnnotKey, isize)> = None;
    for page in pages {
        for (key, field, access) in fields.iter().filter(|(_, f, _)| f.page == page.page) {
            let (key, access) = (*key, *access);
            let screen = screen_rect(page, field);
            if screen.width() < 1.0 || !screen.intersects(ui.clip_rect()) {
                continue;
            }
            if look.highlight {
                ui.painter().rect_filled(screen, 0.0, HIGHLIGHT);
            }
            if !look.enabled || access != Access::Full {
                continue;
            }
            let id = ui.scope_id().with(("form-field", doc.id, key));
            let drafted = doc.edit.field_draft().is_some_and(|d| d.key == key);
            if drafted && page.turned() {
                // egui cannot type turned text: the viewer drops the draft and says so (#113).
                continue;
            }
            if drafted {
                let mut text = doc.edit.field_draft().map(|d| d.text.clone());
                let Some(text) = text.as_mut() else {
                    continue;
                };
                let result = editor(ui, screen, field, text, page.scale, look, id.with("edit"));
                if let Some(draft) = doc.edit.field_draft() {
                    draft.text.clone_from(text);
                }
                match result {
                    Typed::Going => {}
                    Typed::Done | Typed::Tab(_) | Typed::Cancelled => {
                        ui.data_mut(|d| d.remove_temp::<bool>(id.with("edit")));
                        if matches!(result, Typed::Cancelled) {
                            doc.edit.cancel_field();
                        } else {
                            doc.edit.finish_field();
                        }
                        if let Typed::Tab(step) = result {
                            tabbed = Some((key, step));
                        }
                    }
                }
                continue;
            }
            let response = ui.interact(screen, id, egui::Sense::click());
            // A combo box shows its drop-down button; on an editable one it opens the choices (a click
            // elsewhere in the field types).
            if matches!(field.kind, FieldKind::Combo { .. }) {
                let arrow = arrow_rect(screen);
                paint_arrow(ui.painter(), arrow);
                if matches!(field.kind, FieldKind::Combo { editable: true, .. }) {
                    let button = ui.interact(arrow, id.with("arrow"), egui::Sense::click());
                    if button.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    choices_menu(doc, &button, key, field, stamp, &look.font);
                    if button.hovered() || button.clicked() {
                        continue;
                    }
                }
            }
            let typed = matches!(
                field.kind,
                FieldKind::Text { .. } | FieldKind::Combo { editable: true, .. }
            );
            if response.hovered() {
                let cursor = if typed {
                    egui::CursorIcon::Text
                } else {
                    egui::CursorIcon::PointingHand
                };
                ui.ctx().set_cursor_icon(cursor);
            }
            match &field.kind {
                FieldKind::Check { .. } | FieldKind::Radio { .. } => {
                    if response.clicked() {
                        doc.edit.request_field(FieldOp::Toggle(key), stamp);
                    }
                    if response.has_focus() {
                        let pass = ui.ctx().cumulative_pass_nr();
                        ui.data_mut(|d| d.insert_temp(button_focus_id(), pass));
                        // Space (or Enter) is a click for egui; Tab is ours, so it follows `tab_order`.
                        ui.memory_mut(|m| {
                            m.set_focus_lock_filter(
                                id,
                                egui::EventFilter {
                                    tab: true,
                                    ..Default::default()
                                },
                            );
                        });
                        let (next, back) = ui.input_mut(|i| {
                            (
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                                i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab),
                            )
                        });
                        if next || back {
                            tabbed = Some((key, if back { -1 } else { 1 }));
                        }
                        ui.painter().rect_stroke(
                            screen.expand(1.0),
                            0.0,
                            egui::Stroke::new(2.0, ui.visuals().selection.stroke.color),
                            egui::StrokeKind::Outside,
                        );
                    }
                }
                FieldKind::Text { .. } | FieldKind::Combo { editable: true, .. } => {
                    if response.clicked() {
                        doc.edit
                            .begin_field(key, field.value.clone(), &look.font, stamp);
                    }
                    if matches!(field.kind, FieldKind::Combo { .. }) {
                        // The choices of an editable combo box: right click.
                        response.context_menu(|ui| {
                            if let FieldKind::Combo { choices, .. } = &field.kind {
                                for choice in choices {
                                    if ui.button(&choice.label).clicked() {
                                        let op = FieldOp::Set {
                                            key,
                                            value: choice.export.clone(),
                                            font: look.font.clone(),
                                        };
                                        doc.edit.request_field(op, stamp);
                                        ui.close();
                                    }
                                }
                            }
                        });
                    }
                }
                FieldKind::Combo { .. } | FieldKind::List { .. } => {
                    choices_menu(doc, &response, key, field, stamp, &look.font);
                }
            }
        }
    }
    // Tab goes on to the next field that takes typing.
    if let Some((from, step)) = tabbed
        && let Some(next) = neighbour(&order, from, step)
        && let Some((_, field, _)) = fields.iter().find(|(k, ..)| *k == next)
    {
        if matches!(
            field.kind,
            FieldKind::Check { .. } | FieldKind::Radio { .. }
        ) {
            // The next stop is a button: it takes the keyboard focus (Space toggles it).
            let id = ui.scope_id().with(("form-field", doc.id, next));
            doc.edit.finish_field();
            ui.memory_mut(|m| m.request_focus(id));
        } else {
            doc.edit
                .begin_field(next, field.value.clone(), &look.font, stamp);
        }
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::text::TextRect;

    fn text(page: usize, y: f32, x: f32) -> Field {
        Field {
            page,
            rect: TextRect {
                x0: x,
                y0: y,
                x1: x + 50.0,
                y1: y + 10.0,
            },
            name: String::new(),
            group: 0,
            kind: FieldKind::Text {
                multiline: false,
                password: false,
                comb: false,
                max_len: None,
            },
            value: String::new(),
            selected: Vec::new(),
            checked: false,
            font: String::new(),
        }
    }

    #[test]
    fn tab_goes_by_page_then_top_to_bottom_then_left_to_right() {
        let fields = vec![
            (1, text(1, 10.0, 10.0), Access::Full),
            (2, text(0, 50.0, 10.0), Access::Full),
            (3, text(0, 10.0, 80.0), Access::Full),
            (4, text(0, 10.0, 10.0), Access::Full),
            (5, text(0, 90.0, 10.0), Access::View),
        ];
        let order = tab_order(&fields);
        assert_eq!(order, vec![4, 3, 2, 1]);
        // A check box is a stop too.
        let mut with_box = fields.clone();
        let mut check = text(0, 30.0, 10.0);
        check.kind = FieldKind::Check { on: "Yes".into() };
        with_box.push((6, check, Access::Full));
        assert_eq!(tab_order(&with_box), vec![4, 3, 6, 2, 1]);
        assert_eq!(neighbour(&order, 1, 1), Some(4));
        assert_eq!(neighbour(&order, 4, -1), Some(1));
        assert_eq!(neighbour(&order, 3, 1), Some(2));
        assert_eq!(neighbour(&order, 9, 1), None);
    }
}
