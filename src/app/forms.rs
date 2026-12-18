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
                    choices_menu(doc, &button, key, field, stamp, &look.font);
                    if button.hovered() || button.clicked() {
                        continue;
                    }
                }
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(field_cursor(&field.kind));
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
            let id = field_id(ui, doc.id, look.slot, next);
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

    /// The arrow is at the page-right end of the field at every turn: on the screen it lies inside
    /// the field, touches the screen edge the page-right end went to, and has the field's extent
    /// across (#163).
    #[test]
    fn the_combo_arrow_sits_at_the_page_right_end_at_every_turn() {
        let size = crate::pdf::PageSize {
            width: 600.0,
            height: 800.0,
        };
        let field = TextRect {
            x0: 100.0,
            y0: 200.0,
            x1: 300.0,
            y1: 220.0,
        };
        for turn in Turn::ALL {
            let b = turn.turned(size);
            let rect = egui::Rect::from_min_size(
                egui::pos2(10.0, 10.0),
                egui::vec2(b.width * 2.0, b.height * 2.0),
            );
            let page = PageOnScreen::new(0, rect, size, turn);
            let (whole, arrow) = (page.to_screen(&field), arrow_rect(&page, &field));
            assert!(whole.expand(0.01).contains_rect(arrow), "{turn:?}");
            // 20 points high on the page = 40 screen points: the arrow is 22 wide, 200 x 2 long.
            let (along, across) = if turn.swaps() {
                (arrow.height(), arrow.width())
            } else {
                (arrow.width(), arrow.height())
            };
            assert!((along - 22.0).abs() < 0.01, "{turn:?}: {along}");
            assert!((across - 40.0).abs() < 0.01, "{turn:?}: {across}");
            // The page-right end of the field: the arrow's centre is on the page at x > centre.
            let (cx, cy) = page.to_page(arrow.center());
            assert!(cx > 290.0 - 12.0 && cx < 300.0, "{turn:?}: {cx}");
            assert!((cy - 210.0).abs() < 0.01, "{turn:?}: {cy}");
        }
    }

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

    /// Headless frames of the layer over one page of 200 x 200 points at scale 1: a text field at
    /// (20, 20), a check box at (20, 60), a combo box at (20, 100).
    struct Rig {
        ctx: egui::Context,
        doc: DocView,
        page: PageOnScreen,
        time: f64,
    }

    impl Rig {
        fn new() -> Self {
            let mut doc = DocView::for_test();
            let mut check = text(0, 60.0, 20.0);
            check.kind = FieldKind::Check { on: "Yes".into() };
            let mut combo = text(0, 100.0, 20.0);
            combo.kind = FieldKind::Combo {
                choices: vec![crate::pdf::annot::Choice {
                    export: "a".into(),
                    label: "A".into(),
                }],
                editable: false,
            };
            let annots = [(1, text(0, 20.0, 20.0)), (2, check), (3, combo)]
                .into_iter()
                .map(|(key, field)| crate::pdf::edit::Listed {
                    key,
                    annot: Annot::Field(field),
                    access: Access::Full,
                    meta: Default::default(),
                })
                .collect();
            doc.pane.comments = CommentList::Loaded(crate::pdf::edit::Listing {
                annots,
                pages: 1,
                scripts: false,
                stamp: Some((1, std::time::SystemTime::UNIX_EPOCH)),
            });
            let size = crate::pdf::PageSize {
                width: 200.0,
                height: 200.0,
            };
            let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
            Rig {
                ctx: egui::Context::default(),
                doc,
                page: PageOnScreen::new(0, rect, size, Turn::R0),
                time: 0.0,
            }
        }

        fn centre(&self, y: f32) -> egui::Pos2 {
            self.page.to_screen(&text(0, y, 20.0).rect).center()
        }

        fn frame(&mut self, events: Vec<egui::Event>, focused: bool) {
            self.time += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(300.0, 300.0),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let look = FormLook {
                highlight: false,
                font: String::new(),
                paper: egui::Color32::WHITE,
                enabled: true,
                focused,
                slot: 0,
            };
            let (doc, page) = (&mut self.doc, &self.page);
            let mut out = self.ctx.run_ui(input, |ui| {
                layer(ui, doc, std::slice::from_ref(page), &look);
            });
            out.textures_delta.clear();
        }

        fn press(at: egui::Pos2, pressed: bool) -> egui::Event {
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }
        }

        /// The view is passive for a frame (the pointer arrives), the press moves the focus there
        /// (so the next frames are focused), and the release ends the click.
        fn click_into_other_half(&mut self, at: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(at)], false);
            self.frame(vec![Self::press(at, true)], true);
            self.frame(vec![Self::press(at, false)], true);
        }
    }

    #[test]
    fn one_click_into_a_text_field_of_the_other_half_opens_it() {
        let mut rig = Rig::new();
        rig.click_into_other_half(rig.centre(20.0));
        assert_eq!(rig.doc.edit.field_draft().map(|d| d.key), Some(1));
    }

    #[test]
    fn one_click_into_a_check_box_of_the_other_half_toggles_it_once() {
        let mut rig = Rig::new();
        rig.click_into_other_half(rig.centre(60.0));
        assert!(rig.doc.edit.has_queued());
        assert!(rig.doc.edit.field_draft().is_none());
    }

    #[test]
    fn one_click_into_a_combo_box_of_the_other_half_opens_its_choices() {
        let mut rig = Rig::new();
        rig.click_into_other_half(rig.centre(100.0));
        assert!(egui::Popup::is_any_open(&rig.ctx));
    }

    /// Both halves of a split show the same fields in one frame: the widgets of one must not take
    /// the place of those of the other (they shared their ids, and no field reacted any more).
    #[test]
    fn a_field_shown_in_both_halves_reacts_in_each_of_them() {
        for (clicked, before) in [(0, 0), (1, 1), (0, 1), (1, 0)] {
            let mut rig = Rig::new();
            let size = crate::pdf::PageSize {
                width: 200.0,
                height: 200.0,
            };
            let pages = [0.0, 250.0].map(|x| {
                let rect = egui::Rect::from_min_size(egui::pos2(x, 0.0), egui::vec2(200.0, 200.0));
                PageOnScreen::new(0, rect, size, Turn::R0)
            });
            let at = pages[clicked].to_screen(&text(0, 20.0, 20.0).rect).center();
            let steps = [
                (vec![egui::Event::PointerMoved(at)], before),
                (vec![Rig::press(at, true)], clicked),
                (vec![Rig::press(at, false)], clicked),
            ];
            for (events, focus) in steps {
                rig.time += 0.1;
                let input = egui::RawInput {
                    time: Some(rig.time),
                    events,
                    ..Default::default()
                };
                let doc = &mut rig.doc;
                let mut out = rig.ctx.run_ui(input, |ui| {
                    for (slot, page) in pages.iter().enumerate() {
                        let look = FormLook {
                            highlight: false,
                            font: String::new(),
                            paper: egui::Color32::WHITE,
                            enabled: true,
                            focused: slot == focus,
                            slot,
                        };
                        layer(ui, doc, std::slice::from_ref(page), &look);
                    }
                });
                out.textures_delta.clear();
            }
            let open = rig.doc.edit.field_draft().map(|d| d.key);
            assert_eq!(open, Some(1), "half {clicked}, focus before in {before}");
        }
    }

    #[test]
    fn a_click_beside_the_fields_does_nothing_to_them() {
        let mut rig = Rig::new();
        rig.click_into_other_half(egui::pos2(150.0, 150.0));
        assert!(rig.doc.edit.field_draft().is_none());
        assert!(!rig.doc.edit.has_queued());
        assert!(!egui::Popup::is_any_open(&rig.ctx));
    }

    #[test]
    fn a_passive_field_never_acts_by_itself() {
        let mut rig = Rig::new();
        let at = rig.centre(60.0);
        rig.frame(vec![egui::Event::PointerMoved(at)], false);
        for key in [egui::Key::Tab, egui::Key::Space, egui::Key::Enter] {
            for pressed in [true, false] {
                let event = egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                };
                rig.frame(vec![event], false);
            }
        }
        assert!(rig.doc.edit.field_draft().is_none());
        assert!(!rig.doc.edit.has_queued());
        assert!(rig.ctx.memory(|m| m.focused().is_none()));
    }

    #[test]
    fn the_editor_takes_the_keyboard_focus_again_after_the_view_was_passive() {
        let mut rig = Rig::new();
        rig.doc.edit.begin_field(1, String::new(), "", None);
        rig.frame(Vec::new(), true);
        rig.frame(Vec::new(), true);
        assert!(rig.ctx.memory(|m| m.focused().is_some()));
        // The view loses the focus: the typing ends, and the field forgets its editor.
        rig.doc.edit.finish_field();
        rig.frame(Vec::new(), false);
        rig.frame(Vec::new(), false);
        assert!(rig.ctx.memory(|m| m.focused().is_none()));
        rig.doc.edit.begin_field(1, String::new(), "", None);
        rig.frame(Vec::new(), true);
        rig.frame(Vec::new(), true);
        assert!(rig.ctx.memory(|m| m.focused().is_some()));
    }
}
