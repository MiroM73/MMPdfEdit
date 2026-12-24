//! Edit Form mode (#122) against a real edit session: what the pointer does to the fields (drawing,
//! clicking, selecting, moving, resizing, deleting), one step of the history for each gesture, the
//! automatic names, radio buttons that join a group, what may be filled after an answer, and a form
//! made this way written, read again and drawn by PDFium.

use lopdf::dictionary;

use super::design_tests::foreign;
use super::formdata_tests::editing;
use super::tests::{document, font, look, saved, session, whole};
use super::*;
use crate::editing::{
    DocEdit, FieldOp, NewField, Out, Phase, Props, form_font_name, props_changes,
};
use crate::pdf::PageSize;
use crate::pdf::annot::{Annot, Field, FieldKind};
use crate::pdf::field_design::FormFont;

const PAGE: PageSize = PageSize {
    width: 300.0,
    height: 200.0,
};

/// Sends what the document asks for to the session as the worker does and gives the answers back.
fn cycle(edit: &mut DocEdit, s: &mut EditSession) -> Vec<Result<Vec<Applied>, EditError>> {
    let mut all = Vec::new();
    for out in edit.take_outbox(known) {
        let Out::Apply { changes } = out else {
            panic!("not a group of changes: {out:?}");
        };
        let result = s.apply_group(&changes);
        let answer = result.clone().map(|applied| Edited {
            applied,
            ..Edited::default()
        });
        edit.answered(&answer);
        all.push(result);
    }
    all
}

/// A blank page with the document ready for editing its form.
fn start() -> (DocEdit, EditSession) {
    let s = session(&saved(document(1, 0)), None);
    let mut edit = editing(&s);
    edit.set_form_font(font().name());
    (edit, s)
}

/// Draws a field of `kind` from one corner to the other with its tool.
fn draw(edit: &mut DocEdit, kind: NewField, a: (f32, f32), b: (f32, f32)) {
    edit.form_create_press(kind, 0, a.0, a.1, PAGE);
    edit.form_drag(0, b.0, b.1);
    assert!(edit.form_release());
}

/// A click of a creation tool.
fn click(edit: &mut DocEdit, kind: NewField, at: (f32, f32)) {
    edit.form_create_press(kind, 0, at.0, at.1, PAGE);
    assert!(edit.form_release());
}

fn fields(edit: &DocEdit) -> Vec<(AnnotKey, Field)> {
    edit.form_all()
}

fn named(edit: &DocEdit, name: &str) -> Vec<(AnnotKey, Field)> {
    fields(edit)
        .into_iter()
        .filter(|(_, f)| f.name == name)
        .collect()
}

/// A press and release of the select tool on a point, as a click.
fn pick(edit: &mut DocEdit, at: (f32, f32), ctrl: bool) {
    edit.form_edit_press(0, at.0, at.1, PAGE, 3.0, ctrl);
    edit.form_click();
}

fn drag_select(edit: &mut DocEdit, from: (f32, f32), to: (f32, f32), ctrl: bool) {
    edit.form_edit_press(0, from.0, from.1, PAGE, 3.0, ctrl);
    edit.form_drag(0, to.0, to.1);
    edit.form_release();
}

#[test]
fn a_drag_and_a_click_make_fields_with_their_names_and_the_new_one_is_selected() {
    let (mut edit, mut s) = start();
    draw(&mut edit, NewField::Text, (20.0, 20.0), (120.0, 50.0));
    assert!(cycle(&mut edit, &mut s)[0].is_ok());
    let text = named(&edit, "Text1");
    assert_eq!(text.len(), 1);
    let r = text[0].1.rect;
    assert_eq!((r.x0, r.y0, r.x1, r.y1), (20.0, 20.0, 120.0, 50.0));
    assert_eq!(
        edit.form_selection().iter().copied().collect::<Vec<_>>(),
        vec![text[0].0]
    );
    // The usual look: a thin black border, a white background.
    let design = &text[0].1.design;
    assert_eq!(design.border, Some([0, 0, 0]));
    assert_eq!(design.border_width, 1.0);
    assert_eq!(design.background, Some([255; 3]));
    // Names are given in order per kind, also for quick creations that are not answered yet.
    click(&mut edit, NewField::Text, (20.0, 80.0));
    click(&mut edit, NewField::Text, (20.0, 110.0));
    click(&mut edit, NewField::Check, (200.0, 20.0));
    click(&mut edit, NewField::Combo, (20.0, 140.0));
    click(&mut edit, NewField::List, (160.0, 100.0));
    click(&mut edit, NewField::Button, (200.0, 170.0));
    click(&mut edit, NewField::Radio, (250.0, 20.0));
    for result in cycle(&mut edit, &mut s) {
        result.unwrap();
    }
    for name in [
        "Text2", "Text3", "Check1", "Combo1", "List1", "Button1", "Group1",
    ] {
        assert_eq!(named(&edit, name).len(), 1, "{name}");
    }
    // A click gives the usual size, on the page.
    let size = |edit: &DocEdit, name: &str| {
        let r = named(edit, name)[0].1.rect;
        (r.x1 - r.x0, r.y1 - r.y0)
    };
    assert_eq!(size(&edit, "Text2"), (150.0, 20.0));
    assert_eq!(size(&edit, "List1"), (150.0, 60.0));
    assert_eq!(size(&edit, "Button1"), (80.0, 24.0));
    assert_eq!(size(&edit, "Check1"), (14.0, 14.0));
    let r = named(&edit, "List1")[0].1.rect;
    assert!(r.x1 <= PAGE.width, "kept on the page");
    // A drag of less than 4 points is a click too.
    edit.form_create_press(NewField::Check, 0, 100.0, 100.0, PAGE);
    edit.form_drag(0, 102.0, 101.0);
    edit.form_release();
    cycle(&mut edit, &mut s)[0].as_ref().unwrap();
    assert_eq!(size(&edit, "Check2"), (14.0, 14.0));
    // Each was one step: undo takes the last field back, the selection forgets it.
    let last = named(&edit, "Check2")[0].0;
    edit.form_select([last]);
    edit.undo();
    cycle(&mut edit, &mut s)[0].as_ref().unwrap();
    assert!(named(&edit, "Check2").is_empty());
    assert!(edit.form_selection().is_empty());
    // The name that was given up is free again.
    assert_eq!(edit.next_name(NewField::Check), "Check2");
}

#[test]
fn a_new_radio_button_joins_the_group_of_the_selected_one() {
    let (mut edit, mut s) = start();
    click(&mut edit, NewField::Radio, (20.0, 20.0));
    cycle(&mut edit, &mut s)[0].as_ref().unwrap();
    // Selected after the answer: the next one joins it with the next free on-state.
    click(&mut edit, NewField::Radio, (60.0, 20.0));
    cycle(&mut edit, &mut s)[0].as_ref().unwrap();
    let group = named(&edit, "Group1");
    assert_eq!(group.len(), 2);
    assert_eq!(group[0].1.group, group[1].1.group);
    let on = |f: &Field| match &f.kind {
        FieldKind::Radio { on, .. } => on.clone(),
        _ => panic!("a radio button"),
    };
    assert_eq!(
        (on(&group[0].1).as_str(), on(&group[1].1).as_str()),
        ("1", "2")
    );
    // Nothing selected: a group of its own.
    edit.form_clear();
    click(&mut edit, NewField::Radio, (100.0, 20.0));
    cycle(&mut edit, &mut s)[0].as_ref().unwrap();
    assert_eq!(named(&edit, "Group2").len(), 1);
    // A text field is selected: a radio button does not join it.
    click(&mut edit, NewField::Text, (20.0, 100.0));
    cycle(&mut edit, &mut s)[0].as_ref().unwrap();
    click(&mut edit, NewField::Radio, (150.0, 20.0));
    cycle(&mut edit, &mut s)[0].as_ref().unwrap();
    assert_eq!(named(&edit, "Group3").len(), 1);
}

#[test]
fn selecting_moving_resizing_and_deleting_are_one_step_each() {
    let (mut edit, mut s) = start();
    for (at, size) in [((20.0, 20.0), (80.0, 40.0)), ((20.0, 100.0), (60.0, 30.0))] {
        draw(
            &mut edit,
            NewField::Text,
            at,
            (at.0 + size.0, at.1 + size.1),
        );
    }
    cycle(&mut edit, &mut s);
    let keys: Vec<AnnotKey> = fields(&edit).iter().map(|(k, _)| *k).collect();
    let rect_of = |edit: &DocEdit, key: AnnotKey| {
        fields(edit)
            .into_iter()
            .find(|(k, _)| *k == key)
            .unwrap()
            .1
            .rect
    };
    // A click selects the one under the pointer, a click on nothing lets go.
    pick(&mut edit, (30.0, 30.0), false);
    assert_eq!(
        edit.form_selection().iter().copied().collect::<Vec<_>>(),
        vec![keys[0]]
    );
    pick(&mut edit, (250.0, 180.0), false);
    assert!(edit.form_selection().is_empty());
    // Ctrl adds, Ctrl again takes out.
    pick(&mut edit, (30.0, 30.0), false);
    pick(&mut edit, (30.0, 110.0), true);
    assert_eq!(edit.form_selection().len(), 2);
    pick(&mut edit, (30.0, 110.0), true);
    assert_eq!(edit.form_selection().len(), 1);
    // A rubber band selects what it touches.
    edit.form_clear();
    drag_select(&mut edit, (5.0, 5.0), (90.0, 120.0), false);
    assert_eq!(edit.form_selection().len(), 2);
    // Moving the selected ones: both, as one step, kept on the page.
    let before: Vec<TextRect> = keys.iter().map(|k| rect_of(&edit, *k)).collect();
    edit.form_edit_press(0, 30.0, 30.0, PAGE, 3.0, false);
    edit.form_drag(0, 50.0, 40.0);
    assert_eq!(edit.form_gesture().unwrap().rects.len(), 2);
    edit.form_release();
    assert_eq!(cycle(&mut edit, &mut s).len(), 1);
    for (key, was) in keys.iter().zip(&before) {
        let now = rect_of(&edit, *key);
        assert_eq!((now.x0 - was.x0, now.y0 - was.y0), (20.0, 10.0));
    }
    // Dragged far away: the block stops at the page.
    let mid: Vec<TextRect> = keys.iter().map(|k| rect_of(&edit, *k)).collect();
    edit.form_edit_press(0, 50.0, 40.0, PAGE, 3.0, false);
    edit.form_drag(0, 900.0, 900.0);
    edit.form_release();
    cycle(&mut edit, &mut s);
    let far: Vec<TextRect> = keys.iter().map(|k| rect_of(&edit, *k)).collect();
    assert!(
        far.iter()
            .all(|r| r.x1 <= PAGE.width && r.y1 <= PAGE.height)
    );
    // One undo takes the whole move back.
    edit.undo();
    cycle(&mut edit, &mut s);
    let back: Vec<TextRect> = keys.iter().map(|k| rect_of(&edit, *k)).collect();
    assert_eq!(back, mid);
    // A click on one of several selected ones narrows the selection to it.
    edit.form_select(keys.clone());
    let at = rect_of(&edit, keys[1]);
    pick(&mut edit, (at.x0 + 3.0, at.y0 + 3.0), false);
    assert_eq!(
        edit.form_selection().iter().copied().collect::<Vec<_>>(),
        vec![keys[1]]
    );
    assert!(edit.take_outbox(|_| None).is_empty(), "no change");
    // With one selected the handles resize it: the right edge.
    let r = rect_of(&edit, keys[1]);
    let (hx, hy) = (r.x1, (r.y0 + r.y1) / 2.0);
    edit.form_edit_press(0, hx, hy, PAGE, 3.0, false);
    edit.form_drag(0, hx + 25.0, hy);
    assert_eq!(edit.form_gesture().unwrap().rects[0].x1, r.x1 + 25.0);
    edit.form_release();
    assert_eq!(cycle(&mut edit, &mut s).len(), 1);
    assert_eq!(rect_of(&edit, keys[1]).x1, r.x1 + 25.0);
    // Delete: both selected, one step; undo brings both back.
    edit.form_select(keys.clone());
    assert!(edit.delete_form_selection());
    cycle(&mut edit, &mut s)[0].as_ref().unwrap();
    assert!(fields(&edit).is_empty() && edit.form_selection().is_empty());
    edit.undo();
    cycle(&mut edit, &mut s)[0].as_ref().unwrap();
    assert_eq!(fields(&edit).len(), 2);
}

#[test]
fn the_smallest_field_under_the_pointer_wins() {
    let (mut edit, mut s) = start();
    draw(&mut edit, NewField::List, (20.0, 20.0), (200.0, 150.0));
    draw(&mut edit, NewField::Text, (40.0, 40.0), (100.0, 60.0));
    cycle(&mut edit, &mut s);
    let small = named(&edit, "Text1")[0].0;
    assert_eq!(edit.form_hit(0, 50.0, 50.0), Some(small));
    assert_eq!(
        edit.form_hit(0, 150.0, 120.0),
        Some(named(&edit, "List1")[0].0)
    );
    assert_eq!(edit.form_hit(0, 250.0, 190.0), None);
}

#[test]
fn what_may_be_filled_follows_the_design_after_every_answer() {
    let (mut edit, mut s) = start();
    click(&mut edit, NewField::Text, (20.0, 20.0));
    click(&mut edit, NewField::Button, (20.0, 60.0));
    cycle(&mut edit, &mut s);
    let access = |edit: &DocEdit, name: &str| {
        let key = named(edit, name)[0].0;
        edit.field(key).unwrap().1
    };
    // A push button has nothing to fill.
    assert_eq!(access(&edit, "Button1"), Access::View);
    assert_eq!(access(&edit, "Text1"), Access::Full);
    // Read-only: no longer fillable; undo and redo follow.
    let (key, field) = named(&edit, "Text1").remove(0);
    let before = Props::of(&field);
    let mut now = before.clone();
    now.read_only = true;
    let changes = crate::editing::props_changes(
        &before,
        &now,
        &[(key, field)],
        &fields(&edit),
        font().name(),
    )
    .unwrap();
    edit.apply_form_changes(changes);
    cycle(&mut edit, &mut s)[0].as_ref().unwrap();
    assert_eq!(access(&edit, "Text1"), Access::View);
    edit.undo();
    cycle(&mut edit, &mut s);
    assert_eq!(access(&edit, "Text1"), Access::Full);
    edit.redo();
    cycle(&mut edit, &mut s);
    assert_eq!(access(&edit, "Text1"), Access::View);
    // Not read-only any more: fillable again.
    let (key, field) = named(&edit, "Text1").remove(0);
    let before = Props::of(&field);
    let mut now = before.clone();
    now.read_only = false;
    let changes = crate::editing::props_changes(
        &before,
        &now,
        &[(key, field)],
        &fields(&edit),
        font().name(),
    )
    .unwrap();
    edit.apply_form_changes(changes);
    cycle(&mut edit, &mut s)[0].as_ref().unwrap();
    assert_eq!(access(&edit, "Text1"), Access::Full);
    // A deleted button comes back by undo as it was.
    let key = named(&edit, "Button1")[0].0;
    edit.form_select([key]);
    edit.delete_form_selection();
    cycle(&mut edit, &mut s);
    edit.undo();
    cycle(&mut edit, &mut s);
    assert_eq!(access(&edit, "Button1"), Access::View);
}

#[test]
fn nothing_happens_before_the_session_is_there_and_a_refusal_changes_nothing() {
    let mut edit = DocEdit::default();
    assert_eq!(edit.phase, Phase::Off);
    edit.form_create_press(NewField::Text, 0, 10.0, 10.0, PAGE);
    assert!(!edit.form_release());
    assert!(!edit.delete_form_selection());
    assert!(!edit.has_outbox());
    // A refused field (the same name cannot be given twice): the selection and the names go on.
    let (mut edit, mut s) = start();
    click(&mut edit, NewField::Text, (20.0, 20.0));
    cycle(&mut edit, &mut s);
    let (key, mut field) = named(&edit, "Text1").remove(0);
    click(&mut edit, NewField::Text, (20.0, 60.0));
    cycle(&mut edit, &mut s);
    field.name = "Text2".into();
    edit.apply_form_changes(vec![Change {
        key: Some(key),
        after: Some(Annot::Field(field)),
    }]);
    assert!(cycle(&mut edit, &mut s)[0].is_err());
    assert_eq!(named(&edit, "Text1").len(), 1);
    assert_eq!(edit.next_name(NewField::Text), "Text3");
}

#[test]
fn a_form_made_with_the_tools_is_written_read_again_and_drawn() {
    let (mut edit, mut s) = start();
    draw(&mut edit, NewField::Text, (20.0, 20.0), (140.0, 40.0));
    draw(&mut edit, NewField::Check, (20.0, 50.0), (36.0, 66.0));
    click(&mut edit, NewField::Radio, (60.0, 50.0));
    click(&mut edit, NewField::Combo, (20.0, 80.0));
    click(&mut edit, NewField::List, (160.0, 20.0));
    click(&mut edit, NewField::Button, (160.0, 100.0));
    for result in cycle(&mut edit, &mut s) {
        result.unwrap();
    }
    // The text field gets a look of its own and a value.
    let (key, field) = named(&edit, "Text1").remove(0);
    let before = Props::of(&field);
    let mut now = before.clone();
    now.tooltip = "Your name".into();
    now.font = FormFont::Times;
    now.required = true;
    let changes = crate::editing::props_changes(
        &before,
        &now,
        &[(key, field)],
        &fields(&edit),
        font().name(),
    )
    .unwrap();
    edit.apply_form_changes(changes);
    cycle(&mut edit, &mut s)[0].as_ref().unwrap();
    let bytes = whole(&mut s);
    let again = session(&bytes, None);
    let read = editing(&again);
    let names: Vec<String> = read.form_all().into_iter().map(|(_, f)| f.name).collect();
    for name in ["Text1", "Check1", "Group1", "Combo1", "List1", "Button1"] {
        assert!(names.contains(&name.to_owned()), "{name} in {names:?}");
    }
    let text = named(&read, "Text1").remove(0).1;
    assert_eq!(text.design.tooltip, "Your name");
    assert!(text.required);
    assert_eq!(text.design.font, FormFont::Times);
    let button = named(&read, "Button1").remove(0).1;
    assert_eq!(button.design.caption, "Button");
    // PDFium sees the seven... six widgets and draws them.
    let blank = saved(document(1, 0));
    if let (Some(before), Some(after)) = (look(&blank, None, 0), look(&bytes, None, 0)) {
        assert_eq!(after.annots, 6);
        assert!(after.drawn != before.drawn);
    }
}

/// What the program does with the font a change names: one that is not installed is replaced by
/// the typewriter font.
fn known(name: &str) -> Option<String> {
    (name != font().name()).then(|| font().name().to_owned())
}

/// A file of another program whose fields use `/F7`, with that font in the form's resources.
fn with_own_font() -> Vec<u8> {
    with_base_font("Courier")
}

fn with_base_font(base: &str) -> Vec<u8> {
    let mut doc = lopdf::Document::load_mem(&foreign()).unwrap();
    let font = doc.add_object(lopdf::dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => base,
    });
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let catalog = doc.get_dictionary_mut(root).unwrap();
    let form = catalog.get_mut(b"AcroForm").unwrap().as_dict_mut().unwrap();
    let fonts = lopdf::dictionary! { "F7" => font };
    form.set("DR", lopdf::dictionary! { "Font" => fonts });
    saved(doc)
}

/// Copies `person.name` of `base` as asked and saves: the font of the copy as read again, the
/// bytes.
fn copy_of_named(base: &[u8], how: fn(&mut DocEdit)) -> (FormFont, Vec<u8>) {
    let mut s = session(base, None);
    let mut edit = editing(&s);
    edit.set_form_font(font().name());
    let original = named(&edit, "person.name")[0].0;
    edit.form_select([original]);
    how(&mut edit);
    for result in cycle(&mut edit, &mut s) {
        result.unwrap();
    }
    let shown = named(&edit, "name2")[0].1.design.font.clone();
    let bytes = whole(&mut s);
    let read = editing(&session(&bytes, None));
    let written = named(&read, "name2")[0].1.design.font.clone();
    assert_eq!(shown, written);
    // Whatever the `/DA` of the copy names is in the form's resources.
    let doc = lopdf::Document::load_mem(&bytes).unwrap();
    assert!(crate::pdf::field_design::form_has_font(
        &doc,
        written.resource()
    ));
    (written, bytes)
}

#[test]
fn a_copy_keeps_a_font_of_the_file_only_where_the_file_has_it() {
    let duplicate = |e: &mut DocEdit| {
        assert!(e.duplicate_form_fields(PAGE));
    };
    let cut_and_paste = |e: &mut DocEdit| {
        let clip = e.cut_form_fields().unwrap();
        assert!(e.paste_form_fields(&clip, 0, PAGE, Some((200.0, 40.0)), true));
    };
    let paste_elsewhere = |e: &mut DocEdit| {
        let clip = e.copy_form_fields().unwrap();
        assert!(e.paste_form_fields(&clip, 0, PAGE, None, false));
    };
    let base = with_own_font();
    let own = FormFont::Other("F7".into());
    let (font, bytes) = copy_of_named(&base, duplicate);
    assert_eq!(font, own);
    if let (Some(before), Some(after)) = (look(&base, None, 0), look(&bytes, None, 0)) {
        assert_eq!(after.annots, before.annots + 1);
        assert!(after.drawn != before.drawn);
    }
    assert_eq!(copy_of_named(&base, paste_elsewhere).0, FormFont::Helvetica);
    // A cut field is no `person.name` any more, its copy is named from it all the same.
    let mut s = session(&base, None);
    let mut edit = editing(&s);
    edit.set_form_font(super::tests::font().name());
    let original = named(&edit, "person.name")[0].0;
    edit.form_select([original]);
    cut_and_paste(&mut edit);
    for result in cycle(&mut edit, &mut s) {
        result.unwrap();
    }
    assert!(
        edit.form_all()
            .iter()
            .any(|(_, f)| f.design.font == own && f.name.starts_with("name")),
    );
    // The font is named by the field but the form's resources do not have it: a fallback.
    assert_eq!(copy_of_named(&foreign(), duplicate).0, FormFont::Helvetica);
}

/// The fonts the changes `edit` asks for are sent with.
fn sent_fonts(edit: &mut DocEdit) -> Vec<String> {
    let mut fonts = Vec::new();
    for out in edit.take_outbox(|_| None) {
        let Out::Apply { changes } = out else {
            panic!("not a group of changes: {out:?}");
        };
        let named = changes.iter().filter_map(|c| c.after.as_ref()?.font());
        fonts.extend(named.map(str::to_owned));
    }
    fonts
}

#[test]
fn filling_copying_and_reset_use_the_font_behind_the_name() {
    let base = with_base_font("ABCDEF+Times-Bold");
    let s = session(&base, None);
    let open = || {
        let mut edit = editing(&s);
        edit.set_form_font("Usual");
        let (key, field) = named(&edit, "person.name").remove(0);
        (edit, key, field)
    };
    let bold = "Times New Roman Bold";
    let (mut edit, key, field) = open();
    assert_eq!(field.design.font, FormFont::Other("F7".into()));
    assert_eq!(field.design.base_font.as_deref(), Some("ABCDEF+Times-Bold"));
    // Typed into, as the viewer does it.
    let font = form_font_name(&field.design, "Usual");
    let value = "typed".to_owned();
    edit.request_field(FieldOp::Set { key, value, font }, None);
    assert_eq!(sent_fonts(&mut edit), [bold]);
    // Copied.
    let (mut edit, key, _) = open();
    edit.form_select([key]);
    assert!(edit.duplicate_form_fields(PAGE));
    assert_eq!(sent_fonts(&mut edit), [bold]);
    // Reset, which is given the typewriter font only: no name as long as none was chosen.
    for typewriter in ["Usual", ""] {
        let (mut edit, key, _) = open();
        let value = "typed".to_owned();
        let font = "Usual".to_owned();
        edit.request_field(FieldOp::Set { key, value, font }, None);
        let _ = sent_fonts(&mut edit);
        edit.reset_form(typewriter);
        assert!(sent_fonts(&mut edit).iter().any(|f| f == bold));
    }
    // Another family picked in the properties: the old base font is gone.
    let (edit, key, _) = open();
    let all = named(&edit, "person.name");
    let before = Props::of(&all[0].1);
    let mut now = before.clone();
    now.font = FormFont::Helvetica;
    let changes = props_changes(&before, &now, &all[..1], &all, "Usual").unwrap();
    let Some(Annot::Field(changed)) = &changes[0].after else {
        panic!("not a field");
    };
    assert_eq!(changes[0].key, Some(key));
    assert_eq!(changed.design.base_font, None);
    assert_eq!(changed.font, "Usual");
    // Pasted into another document: Helvetica, without the base font.
    let (mut edit, key, _) = open();
    edit.form_select([key]);
    let clip = edit.copy_form_fields().unwrap();
    assert!(edit.paste_form_fields(&clip, 0, PAGE, None, false));
    assert_eq!(sent_fonts(&mut edit), ["Usual"]);
}
