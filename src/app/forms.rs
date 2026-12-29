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
use crate::pageview::Turn;
use crate::panes::CommentList;
use crate::pdf::annot::{Access, Annot, Field, FieldKind};
use crate::pdf::edit::{AnnotKey, Stamp};
use crate::pdf::text::TextRect;

/// The outline of a required field (#123): red, inside the field, so it is not taken for the frame of
/// the focus (outside) and is never printed. 2 points: one point is lost in the border a field has.
const REQUIRED: egui::Color32 = egui::Color32::from_rgb(214, 40, 40);
/// The tint of a field when the fields are highlighted.
const HIGHLIGHT: egui::Color32 = egui::Color32::from_rgba_premultiplied(18, 28, 46, 46);
/// The size of the text of a field that says nothing about it, in points of the page.
const TEXT_SIZE: f32 = 12.0;

/// Where `layer` notes the pass in which a check box or radio button of a form had the keyboard
/// focus: Space belongs to it then, not to the page scroll of the viewer.
pub(in crate::app) fn button_focus_id(ctx: &egui::Context) -> egui::Id {
    window_state::window_id(ctx, "form-button-focus")
}

/// Whether a check box or radio button of a form has the keyboard focus (as of the last passes).
pub(in crate::app) fn button_has_focus(ctx: &egui::Context) -> bool {
    let id = button_focus_id(ctx);
    ctx.data(|d| d.get_temp::<u64>(id))
        .is_some_and(|pass| ctx.cumulative_pass_nr() <= pass + 2)
}

/// The drop-down button on the page-right end of a combo box (#75), on the screen through the
/// transform of the turned view (#163). Its size follows the field's height along the page, 10 to
/// 22 screen points, at most half of the field's length.
fn arrow_rect(page: &PageOnScreen, field: &TextRect) -> egui::Rect {
    let (left, right) = (field.x0.min(field.x1), field.x0.max(field.x1));
    let (top, bottom) = (field.y0.min(field.y1), field.y0.max(field.y1));
    let scale = page.scale.max(f32::MIN_POSITIVE);
    let width = ((bottom - top) * scale)
        .clamp(10.0, 22.0)
        .min((right - left) * scale / 2.0)
        / scale;
    page.to_screen(&TextRect {
        x0: right - width,
        y0: top,
        x1: right,
        y1: bottom,
    })
}

/// Paints the drop-down button: a light square with a dark triangle, readable on every page colour.
/// `turn`: the triangle points to the page-bottom, which is turned with the view.
fn paint_arrow(painter: &egui::Painter, arrow: egui::Rect, turn: Turn) {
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
        [
            egui::vec2(-r, -r * 0.5),
            egui::vec2(r, -r * 0.5),
            egui::vec2(0.0, r * 0.7),
        ]
        .map(|v| c + turn.rotate_vec(v))
        .to_vec(),
        egui::Color32::from_gray(50),
        egui::Stroke::NONE,
    ));
}

/// What the layer needs to know besides the document.
pub(in crate::app) struct FormLook {
    pub highlight: bool,
    /// Required fields get a red outline (#123).
    pub required: bool,
    /// The font new values are drawn with (the typewriter's font of Preferences).
    pub font: String,
    /// The colour of the page, to cover what is under the editor.
    pub paper: egui::Color32,
    /// The tool and the state of the document let the fields be used.
    pub enabled: bool,
    /// This is the focused view (#114). The other one only holds the same widgets, so that the
    /// first click into it already hits a field (egui hit-tests against the widgets of the frame
    /// before), see [`passive`] (#170).
    pub focused: bool,
    /// Which half of a split document this is. Part of the ids of the fields: both halves have the
    /// same scope in egui, and the same field may be in both at once.
    pub slot: usize,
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

/// The editable fields Tab goes through, in the order: by page, then the numbers of the page where
/// the file gives them (`/Tabs /W`, set with Edit Form, #122), else from top to bottom and left to
/// right. Fields that take typing and buttons (check boxes, radio buttons; Space toggles the one that
/// has the focus, #75).
fn tab_order(fields: &Fields) -> Vec<AnnotKey> {
    // The numbers of a page count all its fields, also those that are only looked at.
    let editable = |access: Access, f: &Field| {
        access == Access::Full
            && matches!(
                f.kind,
                FieldKind::Text { .. }
                    | FieldKind::Combo { editable: true, .. }
                    | FieldKind::Check { .. }
                    | FieldKind::Radio { .. }
            )
    };
    let by_key: std::collections::HashMap<AnnotKey, bool> = fields
        .iter()
        .map(|(key, f, access)| (*key, editable(*access, f)))
        .collect();
    crate::pdf::field_order::tab_order(fields.iter().map(|(key, f, _)| (*key, f)))
        .into_iter()
        .filter(|key| by_key.get(key).copied().unwrap_or(false))
        .collect()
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

/// Whether a widget says the field is not empty (a value, a choice, a button that is on).
fn has_value(field: &Field) -> bool {
    field.checked || !field.value.is_empty() || !field.selected.is_empty()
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

/// The widgets of a field in the view without the focus (#170): the same ids as in the focused
/// view, so a press that moves the focus there hits the field, and the click it ends in acts on
/// it from that frame on (the view is focused then). Nothing is done here: no editor, no menu,
/// no keys. The sense takes clicks but not the keyboard focus, so Tab and Space never reach it.
fn passive(ui: &mut egui::Ui, page: &PageOnScreen, field: &Field, id: egui::Id) {
    // The editor of the field starts anew when the view gets the focus back.
    ui.data_mut(|d| d.remove_temp::<bool>(id.with("edit")));
    let sense = egui::Sense::CLICK;
    let response = ui.interact(screen_rect(page, field), id, sense);
    if matches!(field.kind, FieldKind::Combo { .. }) {
        let arrow = arrow_rect(page, &field.rect);
        paint_arrow(ui.painter(), arrow, page.turn());
        if matches!(field.kind, FieldKind::Combo { editable: true, .. }) {
            let button = ui.interact(arrow, id.with("arrow"), sense);
            if button.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                return;
            }
        }
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(field_cursor(&field.kind));
    }
}

/// The id of the widget of a field in the half `slot` (#170).
fn field_id(ui: &egui::Ui, doc: u64, slot: usize, key: AnnotKey) -> egui::Id {
    ui.scope_id().with(("form-field", doc, slot, key))
}

/// The mouse cursor over a field: the I-beam where a click types.
fn field_cursor(kind: &FieldKind) -> egui::CursorIcon {
    if matches!(
        kind,
        FieldKind::Text { .. } | FieldKind::Combo { editable: true, .. }
    ) {
        egui::CursorIcon::Text
    } else {
        egui::CursorIcon::PointingHand
    }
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
    // The field (its group) whose typing ended in this frame, and its text: `fields` has the old one.
    let mut typed: Option<(u64, String)> = None;
    for page in pages {
        for (key, field, access) in fields.iter().filter(|(_, f, _)| f.page == page.page) {
            let (key, access) = (*key, *access);
            let screen = screen_rect(page, field);
            if screen.width() < 1.0 || !screen.intersects(ui.clip_rect()) {
                continue;
            }
            if look.highlight && !matches!(field.kind, FieldKind::Button) {
                ui.painter().rect_filled(screen, 0.0, HIGHLIGHT);
            }
            if look.required && field.required {
                ui.painter().rect_stroke(
                    screen,
                    0.0,
                    egui::Stroke::new(2.0, REQUIRED),
                    egui::StrokeKind::Inside,
                );
            }
            if look.enabled && matches!(field.kind, FieldKind::Button) {
                // A push button has nothing to fill, but it can be clicked (#122).
                let id = field_id(ui, doc.id, look.slot, key);
                let response = ui.interact(screen, id, egui::Sense::click());
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    if !field.design.tooltip.is_empty() {
                        response.clone().on_hover_text(&field.design.tooltip);
                    }
                }
                if look.focused && response.clicked() {
                    doc.pressed_button = Some(field.design.action.clone());
                }
                continue;
            }
            if look.enabled
                && let Some(blocked) = &field.design.locked
            {
                // Locked by a signature (#188): the reason as a tip, and in the status line on a click.
                let id = field_id(ui, doc.id, look.slot, key);
                let response = ui.interact(screen, id, egui::Sense::CLICK);
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
                }
                let text = || crate::app::lock_text::blocked_text(blocked);
                if look.focused && response.clicked() {
                    doc.locked_field = Some(blocked.clone());
                }
                response.on_hover_ui(|ui| {
                    ui.label(text());
                });
                continue;
            }
            if !look.enabled || access != Access::Full {
                continue;
            }
            // The font the value is drawn with: that of the family of the field (#122).
            let font = crate::editing::form_font_name(&field.design, &look.font);
            let id = field_id(ui, doc.id, look.slot, key);
            let drafted = doc.edit.field_draft().is_some_and(|d| d.key == key);
            if drafted && page.turned() {
                // egui cannot type turned text: the viewer drops the draft and says so (#113).
                continue;
            }
            if !look.focused {
                passive(ui, page, field, id);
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
                            typed = Some((field.group, text.clone()));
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
                let arrow = arrow_rect(page, &field.rect);
                paint_arrow(ui.painter(), arrow, page.turn());
                if matches!(field.kind, FieldKind::Combo { editable: true, .. }) {
                    let button = ui.interact(arrow, id.with("arrow"), egui::Sense::click());
                    if button.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    choices_menu(doc, &button, key, field, stamp, &font);
                    if button.hovered() || button.clicked() {
                        continue;
                    }
                }
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(field_cursor(&field.kind));
            }
            match &field.kind {
                // Never `Full`: nothing to fill.
                FieldKind::Button => {}
                FieldKind::Check { .. } | FieldKind::Radio { .. } => {
                    if response.clicked() {
                        doc.edit.request_field(FieldOp::Toggle(key), stamp);
                    }
                    if response.has_focus() {
                        let pass = ui.ctx().cumulative_pass_nr();
                        let id = button_focus_id(ui.ctx());
                        ui.data_mut(|d| d.insert_temp(id, pass));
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
                        let value = value_now(doc, &fields, field, typed.as_ref());
                        doc.edit.begin_field(key, value, &font, stamp);
                    }
                }
                FieldKind::Combo { .. } | FieldKind::List { .. } => {
                    choices_menu(doc, &response, key, field, stamp, &font);
                }
            }
            // Right click: the choices of an editable combo box, and Clear Field (#123).
            let filled = fields
                .iter()
                .any(|(_, f, _)| f.group == field.group && has_value(f));
            // Its own popup id: the choices of a combo or list box are the popup of the click.
            egui::Popup::context_menu(&response)
                .id(id.with("menu"))
                .show(|ui| {
                    if let FieldKind::Combo {
                        choices,
                        editable: true,
                    } = &field.kind
                    {
                        for choice in choices {
                            if ui.button(&choice.label).clicked() {
                                let op = FieldOp::Set {
                                    key,
                                    value: choice.export.clone(),
                                    font: font.clone(),
                                };
                                doc.edit.request_field(op, stamp);
                                ui.close();
                            }
                        }
                        ui.separator();
                    }
                    if ui
                        .add_enabled(filled, egui::Button::new(t!("form.clear_field")))
                        .clicked()
                    {
                        let font = font.clone();
                        doc.edit.request_field(FieldOp::Clear { key, font }, stamp);
                        ui.close();
                    }
                });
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
            let id = field_id(ui, doc.id, look.slot, next);
            doc.edit.finish_field();
            ui.memory_mut(|m| m.request_focus(id));
        } else {
            let value = value_now(doc, &fields, field, typed.as_ref());
            doc.edit.begin_field(
                next,
                value,
                &crate::editing::form_font_name(&field.design, &look.font),
                stamp,
            );
        }
        ui.ctx().request_repaint();
    }
}

/// The text the typing into `field` begins with. What was just typed into the same field (Tab came back
/// to it, or another of its widgets follows) is not in `fields` yet: beginning with the old value would
/// write that one back at the end and lose the new one.
fn value_now(
    doc: &mut DocView,
    fields: &Fields,
    field: &Field,
    typed: Option<&(u64, String)>,
) -> String {
    let going = doc.edit.field_draft().filter(|d| {
        let mut same = fields.iter().filter(|(_, f, _)| f.group == field.group);
        same.any(|(key, ..)| *key == d.key)
    });
    match (going, typed) {
        (Some(draft), _) => draft.text.clone(),
        (None, Some((group, text))) if *group == field.group => text.clone(),
        _ => field.value.clone(),
    }
}

#[cfg(test)]
#[path = "forms_tests.rs"]
mod tests;
