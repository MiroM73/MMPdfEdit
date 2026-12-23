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
        default: Vec::new(),
        required: false,
        export: None,
        design: Default::default(),
        tab: None,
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

#[test]
fn tab_follows_the_numbers_of_a_page_that_has_them() {
    let mut first = text(0, 10.0, 10.0);
    first.tab = Some(2);
    let mut second = text(0, 50.0, 10.0);
    second.tab = Some(0);
    // No number: after the numbered ones. A read-only field is no stop but its number counts.
    let unnumbered = text(0, 90.0, 10.0);
    let mut looked_at = text(0, 130.0, 10.0);
    looked_at.tab = Some(1);
    let other_page = text(1, 10.0, 10.0);
    let fields = vec![
        (1, first, Access::Full),
        (2, second, Access::Full),
        (3, unnumbered, Access::Full),
        (4, looked_at, Access::View),
        (5, other_page, Access::Full),
    ];
    assert_eq!(tab_order(&fields), vec![2, 1, 3, 5]);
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
            required: false,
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
                        required: false,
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

/// Tab in the only field that takes typing (the others may be locked by a signature) comes back to
/// it: the text just typed is still there.
#[test]
fn tab_back_to_the_same_field_keeps_what_was_typed() {
    let mut rig = Rig::new();
    if let CommentList::Loaded(list) = &mut rig.doc.pane.comments {
        list.annots.retain(|a| a.key == 1);
    }
    rig.doc.edit.begin_field(1, String::new(), "", None);
    rig.frame(Vec::new(), true);
    rig.frame(vec![egui::Event::Text("new".into())], true);
    let tab = egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: Some(egui::Key::Tab),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    rig.frame(vec![tab], true);
    rig.frame(Vec::new(), true);
    assert!(rig.doc.edit.has_queued(), "Tab sent the text");
    let draft = rig.doc.edit.field_draft().map(|d| d.text.clone());
    assert_eq!(draft.as_deref(), Some("new"));
}
