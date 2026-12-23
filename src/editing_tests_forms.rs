//! Tests of arranging, copying and numbering form fields in `DocEdit` (#122, step 3), with a real
//! edit session in the place of the worker.

use super::*;
use crate::pdf::annot::{Field, FieldKind};

fn draw(edit: &mut DocEdit, session: &mut EditSession, kind: NewField, r: [f32; 4]) -> AnnotKey {
    draw_on(edit, session, 0, kind, r)
}

fn draw_on(
    edit: &mut DocEdit,
    session: &mut EditSession,
    page: usize,
    kind: NewField,
    r: [f32; 4],
) -> AnnotKey {
    edit.set_form_font(font().name());
    edit.form_create_press(kind, page, r[0], r[1], PAGE);
    edit.form_drag(page, r[2], r[3]);
    edit.form_release();
    run(edit, session);
    *edit
        .form_selection()
        .iter()
        .next()
        .expect("the new field is selected")
}

fn fields(edit: &DocEdit) -> Vec<(AnnotKey, Field)> {
    edit.form_all()
}

fn field(edit: &DocEdit, key: AnnotKey) -> Field {
    fields(edit).into_iter().find(|(k, _)| *k == key).unwrap().1
}

fn named(edit: &DocEdit, name: &str) -> Vec<(AnnotKey, Field)> {
    fields(edit)
        .into_iter()
        .filter(|(_, f)| f.name == name)
        .collect()
}

/// Clicks the fields one after the other, the last one is the primary one.
fn click_fields(edit: &mut DocEdit, at: &[(f32, f32)]) {
    for (n, &(x, y)) in at.iter().enumerate() {
        edit.form_edit_press(0, x, y, PAGE, 3.0, n > 0);
        edit.form_release();
    }
}

fn three_texts(edit: &mut DocEdit, session: &mut EditSession) -> [AnnotKey; 3] {
    [
        draw(edit, session, NewField::Text, [10.0, 10.0, 60.0, 30.0]),
        draw(edit, session, NewField::Text, [100.0, 50.0, 180.0, 90.0]),
        draw(edit, session, NewField::Text, [200.0, 100.0, 230.0, 120.0]),
    ]
}

#[test]
fn arranging_is_one_step_that_one_undo_takes_back() {
    let (mut edit, mut session) = ready();
    let [a, b, c] = three_texts(&mut edit, &mut session);
    let before: Vec<_> = [a, b, c].map(|k| field(&edit, k).rect).to_vec();
    // Click a, then b, then c: c is the one the others follow.
    click_fields(&mut edit, &[(20.0, 20.0), (120.0, 70.0), (210.0, 110.0)]);
    assert_eq!(edit.form_selection().len(), 3);
    assert_eq!(edit.form_primary(), Some(c));
    assert_eq!(edit.arrangeable(), 3);
    assert!(edit.arrange_form(Arrange::AlignLeft, PAGE));
    run(&mut edit, &mut session);
    for key in [a, b, c] {
        assert_eq!(field(&edit, key).rect.x0, 200.0);
    }
    // The width stays.
    assert_eq!(field(&edit, a).rect.x1, 250.0);
    // Nothing more to do: no step.
    assert!(!edit.arrange_form(Arrange::AlignLeft, PAGE));
    edit.undo();
    run(&mut edit, &mut session);
    let after: Vec<_> = [a, b, c].map(|k| field(&edit, k).rect).to_vec();
    assert_eq!(after, before);
    edit.redo();
    run(&mut edit, &mut session);
    assert_eq!(field(&edit, b).rect.x0, 200.0);
}

#[test]
fn only_the_fields_on_the_page_of_the_primary_one_are_arranged() {
    let (mut edit, mut session) = ready_of_two();
    let a = draw(
        &mut edit,
        &mut session,
        NewField::Text,
        [10.0, 10.0, 60.0, 30.0],
    );
    let b = draw(
        &mut edit,
        &mut session,
        NewField::Text,
        [100.0, 50.0, 180.0, 90.0],
    );
    let other = draw_on(
        &mut edit,
        &mut session,
        1,
        NewField::Text,
        [10.0, 100.0, 60.0, 120.0],
    );
    edit.form_select([a, b, other]);
    assert_eq!(
        edit.arrangeable(),
        2,
        "the field of the other page is not counted"
    );
    assert!(edit.arrange_form(Arrange::SameSize, PAGE));
    run(&mut edit, &mut session);
    assert_eq!(
        field(&edit, other).rect,
        TextRect {
            x0: 10.0,
            y0: 100.0,
            x1: 60.0,
            y1: 120.0
        }
    );
    assert_eq!(field(&edit, b).rect.x1 - field(&edit, b).rect.x0, 50.0);
    // One selected field is nothing to line up.
    edit.form_select([a]);
    assert_eq!(edit.arrangeable(), 1);
    assert!(!edit.arrange_form(Arrange::SameSize, PAGE));
}

fn ready_of_two() -> (DocEdit, EditSession) {
    let session = session_of(2);
    let mut edit = DocEdit::default();
    edit.ready(EditInfo::default());
    (edit, session)
}

#[test]
fn a_duplicate_is_selected_ten_points_away_with_the_next_name() {
    let (mut edit, mut session) = ready();
    let a = draw(
        &mut edit,
        &mut session,
        NewField::Text,
        [20.0, 20.0, 120.0, 40.0],
    );
    assert!(edit.duplicate_form_fields(PAGE));
    run(&mut edit, &mut session);
    assert_eq!(fields(&edit).len(), 2);
    let (key, copy) = named(&edit, "Text2").remove(0);
    assert_eq!(
        copy.rect,
        TextRect {
            x0: 30.0,
            y0: 30.0,
            x1: 130.0,
            y1: 50.0
        }
    );
    assert_eq!(
        edit.form_selection().iter().copied().collect::<Vec<_>>(),
        vec![key]
    );
    // One step.
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(
        fields(&edit).iter().map(|(k, _)| *k).collect::<Vec<_>>(),
        vec![a]
    );
}

#[test]
fn a_paste_goes_where_the_field_was_and_moves_while_the_place_is_taken() {
    let (mut edit, mut session) = ready();
    draw(
        &mut edit,
        &mut session,
        NewField::Text,
        [20.0, 20.0, 120.0, 40.0],
    );
    let clip = edit.copy_form_fields().unwrap();
    for (name, at) in [("Text2", 30.0), ("Text3", 40.0)] {
        assert!(edit.paste_form_fields(&clip, 0, PAGE, None, false));
        run(&mut edit, &mut session);
        let copy = named(&edit, name).remove(0).1;
        assert_eq!((copy.rect.x0, copy.rect.y0), (at, at), "{name}");
    }
}

#[test]
fn a_copy_is_empty_and_not_checked() {
    let (mut edit, mut session) = ready();
    let text = draw(
        &mut edit,
        &mut session,
        NewField::Text,
        [20.0, 20.0, 120.0, 40.0],
    );
    let check = draw(
        &mut edit,
        &mut session,
        NewField::Check,
        [20.0, 60.0, 34.0, 74.0],
    );
    let mut t = field(&edit, text);
    t.default = vec!["standard".into()];
    t.value = "typed".into();
    t.required = true;
    let mut c = field(&edit, check);
    c.checked = true;
    let changes = [(text, t), (check, c)]
        .into_iter()
        .map(|(key, f)| Change {
            key: Some(key),
            after: Some(Annot::Field(f)),
        })
        .collect();
    edit.apply_form_changes(changes);
    run(&mut edit, &mut session);
    edit.form_select([text, check]);
    assert!(edit.duplicate_form_fields(PAGE));
    run(&mut edit, &mut session);
    let t = named(&edit, "Text2").remove(0).1;
    assert_eq!(t.value, "standard");
    assert!(t.required);
    let c = named(&edit, "Check2").remove(0).1;
    assert!(!c.checked);
    assert_ne!(c.group, field(&edit, check).group, "a field of its own");
}

#[test]
fn a_single_radio_button_joins_its_group_and_a_group_copied_whole_is_a_new_one() {
    let (mut edit, mut session) = ready();
    let first = draw(
        &mut edit,
        &mut session,
        NewField::Radio,
        [10.0, 10.0, 24.0, 24.0],
    );
    let second = draw(
        &mut edit,
        &mut session,
        NewField::Radio,
        [40.0, 10.0, 54.0, 24.0],
    );
    assert_eq!(named(&edit, "Group1").len(), 2);
    // Duplicating one: the same group, the next free state.
    edit.form_select([first]);
    assert!(edit.duplicate_form_fields(PAGE));
    run(&mut edit, &mut session);
    let group = named(&edit, "Group1");
    assert_eq!(group.len(), 3);
    assert!(group.iter().all(|(_, f)| f.group == group[0].1.group));
    let ons: Vec<String> = group
        .iter()
        .filter_map(|(_, f)| match &f.kind {
            FieldKind::Radio { on, .. } => Some(on.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(ons, ["1", "2", "3"]);
    // The whole group pasted: a group of its own that keeps the states.
    edit.form_select([first, second]);
    let clip = edit.copy_form_fields().unwrap();
    assert!(edit.paste_form_fields(&clip, 0, PAGE, None, false));
    run(&mut edit, &mut session);
    let copies = named(&edit, "Group2");
    assert_eq!(copies.len(), 2);
    assert_eq!(copies[0].1.group, copies[1].1.group);
    assert_ne!(copies[0].1.group, group[0].1.group);
    assert!(copies.iter().all(|(_, f)| !f.checked));
    // One radio button pasted (not duplicated) is a group by itself.
    edit.form_select([first]);
    let one = edit.copy_form_fields().unwrap();
    assert!(edit.paste_form_fields(&one, 0, PAGE, None, false));
    run(&mut edit, &mut session);
    assert_eq!(named(&edit, "Group3").len(), 1);
}

#[test]
fn fields_are_pasted_into_another_document_and_page() {
    let (mut edit, mut session) = ready();
    let a = draw(
        &mut edit,
        &mut session,
        NewField::Combo,
        [20.0, 20.0, 120.0, 40.0],
    );
    edit.form_select([a]);
    let clip = edit.copy_form_fields().unwrap();
    let (mut other, mut other_session) = ready_of_two();
    other.set_form_font(font().name());
    assert!(other.paste_form_fields(&clip, 1, PAGE, None, false));
    run(&mut other, &mut other_session);
    let copies = fields(&other);
    assert_eq!(copies.len(), 1);
    let copy = &copies[0].1;
    assert_eq!(copy.page, 1);
    assert_eq!(copy.rect, field(&edit, a).rect);
    assert_eq!(copy.name, "Combo2");
    assert!(matches!(copy.kind, FieldKind::Combo { .. }));
    assert!(other.can_undo());
}

#[test]
fn the_tab_order_is_numbered_by_clicking_one_step_per_click() {
    let (mut edit, mut session) = ready();
    let [a, b, c] = three_texts(&mut edit, &mut session);
    let numbers = |edit: &DocEdit| [a, b, c].map(|k| edit.form_tab_numbers(0)[&k]);
    // Without numbers: from top to bottom.
    assert_eq!(numbers(&edit), [1, 2, 3]);
    assert!(field(&edit, a).tab.is_none());
    // Click c, then b: c is 1, b is 2, a stays behind them.
    assert!(edit.form_order_click(0, 210.0, 110.0, false));
    run(&mut edit, &mut session);
    assert_eq!(numbers(&edit), [2, 3, 1]);
    assert_eq!(edit.form_order_placed_on(0), 1);
    assert!(edit.form_order_click(0, 120.0, 70.0, false));
    run(&mut edit, &mut session);
    assert_eq!(numbers(&edit), [3, 2, 1]);
    assert_eq!(edit.form_order_placed_on(0), 2);
    // Every click is one step.
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(numbers(&edit), [2, 3, 1]);
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(numbers(&edit), [1, 2, 3]);
    assert!(fields(&edit).iter().all(|(_, f)| f.tab.is_none()));
    // A field clicked again moves behind the last one placed; start again begins at 1.
    edit.form_order_restart();
    assert_eq!(edit.form_order_placed_on(0), 0);
    assert!(edit.form_order_click(0, 120.0, 70.0, false));
    run(&mut edit, &mut session);
    assert_eq!(numbers(&edit), [2, 1, 3]);
    // Shift continues after a field without moving it.
    assert!(edit.form_order_click(0, 210.0, 110.0, true));
    assert_eq!(edit.form_order_placed_on(0), 3);
    assert!(
        !edit.form_order_click(0, 5.0, 195.0, false),
        "no field there"
    );
}

#[test]
fn a_page_is_numbered_by_rows_or_columns_and_a_new_field_gets_the_next_number() {
    let (mut edit, mut session) = ready();
    let [a, b, c] = three_texts(&mut edit, &mut session);
    edit.form_order_by(0, crate::pdf::field_order::Sweep::Columns);
    run(&mut edit, &mut session);
    assert_eq!(
        [a, b, c].map(|k| field(&edit, k).tab),
        [Some(0), Some(1), Some(2)]
    );
    let d = draw(
        &mut edit,
        &mut session,
        NewField::Text,
        [10.0, 150.0, 60.0, 170.0],
    );
    assert_eq!(field(&edit, d).tab, Some(3));
    // A page without numbers gives a new field none.
    let (mut plain, mut plain_session) = ready();
    let e = draw(
        &mut plain,
        &mut plain_session,
        NewField::Text,
        [10.0, 10.0, 60.0, 30.0],
    );
    assert_eq!(field(&plain, e).tab, None);
}

#[test]
fn a_cut_deletes_what_it_kept_and_nothing_else() {
    let (mut edit, mut session) = ready_of_two();
    let a = draw(
        &mut edit,
        &mut session,
        NewField::Text,
        [10.0, 10.0, 60.0, 30.0],
    );
    let b = draw(
        &mut edit,
        &mut session,
        NewField::Text,
        [100.0, 50.0, 180.0, 90.0],
    );
    let other = draw_on(
        &mut edit,
        &mut session,
        1,
        NewField::Text,
        [10.0, 100.0, 60.0, 120.0],
    );
    // The primary one is on page 0: the field of page 1 is neither kept nor deleted.
    edit.form_select([a, b, other]);
    let clip = edit.cut_form_fields().unwrap();
    run(&mut edit, &mut session);
    let left: Vec<AnnotKey> = fields(&edit).iter().map(|(k, _)| *k).collect();
    assert_eq!(left, vec![other]);
    // What was kept is both fields of page 0: pasted they are two again.
    assert!(edit.paste_form_fields(&clip, 0, PAGE, None, false));
    run(&mut edit, &mut session);
    assert_eq!(fields(&edit).len(), 3);
    edit.undo();
    run(&mut edit, &mut session);
    // One step brings both back.
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(fields(&edit).len(), 3);
    // Nothing selected: nothing cut.
    edit.form_clear();
    assert!(edit.cut_form_fields().is_none());
}

const PAGES: [PageSize; 2] = [PAGE, PAGE];

/// One field at 20, 20 to 120, 40, selected.
fn one_text() -> (DocEdit, EditSession, AnnotKey) {
    let (mut edit, mut session) = ready();
    let a = draw(
        &mut edit,
        &mut session,
        NewField::Text,
        [20.0, 20.0, 120.0, 40.0],
    );
    (edit, session, a)
}

fn corner(edit: &DocEdit, key: AnnotKey) -> (f32, f32) {
    let r = field(edit, key).rect;
    (r.x0, r.y0)
}

#[test]
fn a_held_arrow_is_shown_live_and_is_one_step_when_let_go() {
    let (mut edit, mut session, a) = one_text();
    for _ in 0..3 {
        edit.form_nudge((1.0, 0.0), true, &PAGES);
        // The typewriter ends the typing in every frame; the move goes on.
        edit.end_typing();
    }
    // Held without a repeat in the frame: nothing happens.
    edit.form_nudge((0.0, 0.0), true, &PAGES);
    assert!(!edit.has_outbox());
    assert_eq!(edit.form_gesture().unwrap().rects[0].x0, 23.0);
    edit.form_nudge((0.0, 10.0), true, &PAGES);
    edit.form_nudge((0.0, 0.0), false, &PAGES);
    assert!(edit.form_gesture().is_none());
    run(&mut edit, &mut session);
    assert_eq!(corner(&edit, a), (23.0, 30.0));
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(corner(&edit, a), (20.0, 20.0), "one step");
    // A tap within one frame is a step of its own.
    edit.form_select([a]);
    edit.form_nudge((-1.0, 0.0), false, &PAGES);
    run(&mut edit, &mut session);
    assert_eq!(corner(&edit, a), (19.0, 20.0));
}

#[test]
fn the_arrows_stop_at_the_edge_and_there_and_back_is_no_step() {
    let (mut edit, mut session, a) = one_text();
    edit.form_nudge((-500.0, 500.0), true, &PAGES);
    let r = edit.form_gesture().unwrap().rects[0];
    assert_eq!((r.x0, r.y1), (0.0, 200.0));
    // Back from the edge at once, nothing was stored up beyond it.
    edit.form_nudge((1.0, 0.0), true, &PAGES);
    assert_eq!(edit.form_gesture().unwrap().rects[0].x0, 1.0);
    edit.form_nudge((0.0, 0.0), false, &PAGES);
    run(&mut edit, &mut session);
    assert_eq!(corner(&edit, a), (1.0, 180.0));
    edit.form_nudge((5.0, 0.0), true, &PAGES);
    edit.form_nudge((-5.0, 0.0), false, &PAGES);
    assert!(!edit.has_outbox());
}

#[test]
fn the_arrows_move_the_fields_on_the_page_of_the_primary_one() {
    let (mut edit, mut session) = ready_of_two();
    let a = draw(
        &mut edit,
        &mut session,
        NewField::Text,
        [10.0, 10.0, 60.0, 30.0],
    );
    let other = draw_on(
        &mut edit,
        &mut session,
        1,
        NewField::Text,
        [10.0, 100.0, 60.0, 120.0],
    );
    edit.form_select([a, other]);
    edit.form_nudge((10.0, 0.0), false, &PAGES);
    run(&mut edit, &mut session);
    assert_eq!(corner(&edit, a), (20.0, 10.0));
    assert_eq!(corner(&edit, other), (10.0, 100.0));
}

#[test]
fn a_move_still_shown_is_made_before_anything_else() {
    let (mut edit, mut session, a) = one_text();
    // Duplicate: the copy is of the field where it is shown.
    edit.form_nudge((5.0, 0.0), true, &PAGES);
    assert!(edit.duplicate_form_fields(PAGE));
    run(&mut edit, &mut session);
    assert_eq!(corner(&edit, a), (25.0, 20.0));
    assert_eq!(named(&edit, "Text2")[0].1.rect.x0, 35.0);
    // Selecting another field, letting the selection go, another change, typing to finish.
    let finishers: [fn(&mut DocEdit); 4] = [
        |e| e.form_select([]),
        DocEdit::form_clear,
        DocEdit::finish_all,
        |e| {
            e.copy_form_fields();
        },
    ];
    let mut x = 25.0;
    for finish in finishers {
        edit.form_select([a]);
        edit.form_nudge((1.0, 0.0), true, &PAGES);
        finish(&mut edit);
        run(&mut edit, &mut session);
        x += 1.0;
        assert_eq!(corner(&edit, a).0, x);
    }
    // Delete: the move and the deletion are two steps.
    edit.form_select([a]);
    edit.form_nudge((1.0, 0.0), true, &PAGES);
    edit.delete_form_selection();
    run(&mut edit, &mut session);
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(corner(&edit, a).0, x + 1.0);
    // Undo while the key is held makes the move; the next one takes it back.
    edit.form_select([a]);
    edit.form_nudge((1.0, 0.0), true, &PAGES);
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(corner(&edit, a).0, x + 2.0);
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(corner(&edit, a).0, x + 1.0);
}

#[test]
fn escape_drops_the_move_and_the_key_still_held_does_nothing() {
    let (mut edit, mut session, a) = one_text();
    edit.form_nudge((5.0, 0.0), true, &PAGES);
    assert!(edit.cancel_form_gesture());
    edit.form_nudge((1.0, 0.0), true, &PAGES);
    assert!(edit.form_gesture().is_none());
    edit.form_nudge((0.0, 0.0), false, &PAGES);
    assert!(!edit.has_outbox());
    // Pressed again it works.
    edit.form_nudge((1.0, 0.0), false, &PAGES);
    run(&mut edit, &mut session);
    assert_eq!(corner(&edit, a).0, 21.0);
}

#[test]
fn a_paste_from_the_menu_puts_the_block_at_the_click_on_that_page() {
    let (mut edit, mut session) = ready_of_two();
    let a = draw(
        &mut edit,
        &mut session,
        NewField::Text,
        [10.0, 10.0, 60.0, 30.0],
    );
    let b = draw(
        &mut edit,
        &mut session,
        NewField::Text,
        [70.0, 40.0, 110.0, 50.0],
    );
    edit.form_select([a, b]);
    let clip = edit.copy_form_fields().unwrap();
    assert!(edit.paste_form_fields(&clip, 1, PAGE, Some((150.0, 100.0)), true));
    run(&mut edit, &mut session);
    let at = |edit: &DocEdit, name: &str| {
        let f = named(edit, name).remove(0).1;
        (f.page, f.rect.x0, f.rect.y0)
    };
    // The block is 100 by 40; the copies keep their places in it.
    assert_eq!(at(&edit, "Text3"), (1, 100.0, 80.0));
    assert_eq!(at(&edit, "Text4"), (1, 160.0, 110.0));
    // In a corner of a smaller page the block is kept on it.
    let small = PageSize {
        width: 200.0,
        height: 100.0,
    };
    assert!(edit.paste_form_fields(&clip, 1, small, Some((199.0, 99.0)), true));
    run(&mut edit, &mut session);
    assert_eq!(at(&edit, "Text5"), (1, 100.0, 60.0));
}
