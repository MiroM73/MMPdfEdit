//! Tests of `editing.rs`, with a real edit session in the place of the worker.

use std::sync::Arc;

use eframe::egui::FontDefinitions;

use super::textbox::MIN_WIDTH;
use super::*;
use crate::editing::clipboard;
use crate::pdf::PageSize;
use crate::pdf::appearance::Font;
use crate::pdf::edit::{EditSession, Listed};
use crate::pdf::shape::{ShapeKind, ShapeStyle};
use crate::pdf::text::TextRect;

const PAGE: PageSize = PageSize {
    width: 300.0,
    height: 200.0,
};
const REACH: f32 = 3.0;

fn font() -> Font {
    let fonts = FontDefinitions::default();
    let bytes = fonts.font_data["Ubuntu-Light"]
        .font
        .as_ref()
        .as_ref()
        .to_vec();
    Font::new(Arc::new(bytes), 0).unwrap()
}

fn style() -> Style {
    Style {
        font: font(),
        size: 12.0,
        color: [0; 3],
    }
}

fn session() -> EditSession {
    session_of(1)
}

/// A session of a file with `pages` pages of 300 x 200.
fn session_of(pages: usize) -> EditSession {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", 3 + i)).collect();
    let mut bodies = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
        format!("<</Type/Pages/Kids[{kids}]/Count {pages}>>"),
    ];
    bodies
        .extend((0..pages).map(|_| "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]>>".to_owned()));
    for (i, body) in bodies.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    let size = offsets.len() + 1;
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    let end = format!("trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n");
    out.extend_from_slice(end.as_bytes());
    let mut session = EditSession::load(out, None).unwrap();
    session.add_font(font());
    session
}

#[test]
fn only_a_new_change_is_a_new_request() {
    let mut session = session();
    let mut edit = DocEdit::default();
    let turn = || PageOp::Rotate {
        pages: vec![0],
        quarters: 1,
    };
    // Before the session is there; the last page operation takes the place of the one before.
    assert!(edit.settled() && !edit.unsaved());
    edit.queue(0, 10.0, 10.0);
    assert!(edit.settled() && !edit.unsaved(), "a click changes nothing");
    assert_eq!(edit.requests(), 0);
    edit.request_pages(turn());
    assert!(edit.unsaved() && !edit.settled() && edit.has_outbox());
    assert_eq!(edit.requests(), 1);
    edit.request_pages(turn());
    assert_eq!(edit.requests(), 2);
    // Two entries of a form are two changes.
    for key in [1, 2] {
        let op = FieldOp::Set {
            key,
            value: "x".into(),
            font: String::new(),
        };
        edit.request_field(op, Some(None));
    }
    assert_eq!(edit.requests(), 4);
    edit.queued.retain(|q| matches!(q, Queued::Pages(_)));

    // The session, sending and the answer are no changes.
    edit.ready(EditInfo {
        pages_allowed: true,
        ..EditInfo::default()
    });
    edit.run_queued_ops();
    assert_eq!((edit.requests(), edit.outbox.len()), (4, 1));
    run(&mut edit, &mut session);
    assert_eq!(edit.requests(), 4);
    assert!(edit.unsaved() && edit.settled());
    // Neither is a refusal; the same change asked for again is one.
    let info = crate::pdf::edit::InfoFields::default;
    assert!(edit.request_info(info()));
    edit.take_outbox(|_| None);
    edit.answered(&Err(EditError::PagesForbidden));
    assert_eq!(edit.requests(), 5);
    assert!(edit.request_info(info()));
    assert_eq!(edit.requests(), 6);
    // What waited and cannot be done is told.
    let mut edit = DocEdit::default();
    edit.queue(0, 10.0, 10.0);
    assert!(!edit.drop_queued());
    edit.request_pages(turn());
    assert!(edit.drop_queued() && !edit.unsaved());
}

/// Sends the outbox to the session and answers, as the worker would.
fn run(edit: &mut DocEdit, session: &mut EditSession) {
    for one in edit.take_outbox(|_| None) {
        let result = match one {
            Out::Apply { changes } => session.apply_group(&changes).map(|applied| {
                let meta = applied
                    .iter()
                    .filter(|a| a.after.is_some())
                    .filter_map(|a| Some((a.key, session.meta_of(a.key)?)))
                    .collect();
                Edited {
                    imported: None,
                    applied,
                    reorganised: None,
                    pages: vec![0],
                    meta,
                    info: None,
                    outline: None,
                }
            }),
            Out::Hide(key) => {
                session.hide(key);
                Ok(Edited {
                    imported: None,
                    applied: Vec::new(),
                    reorganised: None,
                    pages: vec![0],
                    meta: Vec::new(),
                    info: None,
                    outline: None,
                })
            }
            Out::Pages(op) => session.apply_pages(&op).map(|change| Edited {
                imported: None,
                applied: Vec::new(),
                reorganised: Some(Box::new(session.reorganised(change))),
                pages: Vec::new(),
                meta: Vec::new(),
                info: None,
                outline: None,
            }),
            Out::Import(items) => {
                let (applied, imported) = session.import(&items, "");
                let meta = applied
                    .iter()
                    .filter_map(|a| Some((a.key, session.meta_of(a.key)?)))
                    .collect();
                Ok(Edited {
                    applied,
                    imported: Some(imported),
                    meta,
                    ..Edited::default()
                })
            }
            Out::Info(fields) => Ok(Edited {
                imported: None,
                info: Some(Box::new(session.apply_info(&fields))),
                ..Edited::default()
            }),
            Out::Outline(tree) => session.apply_outline(&tree).map(|change| Edited {
                imported: None,
                outline: Some(Box::new(change)),
                ..Edited::default()
            }),
        };
        edit.answered(&result);
    }
}

/// Takes the requests that change nothing and answers them.
fn hides(edit: &mut DocEdit) -> Vec<Out> {
    let out = edit.take_outbox(|_| None);
    for _ in &out {
        edit.answered(&Ok(Edited {
            imported: None,
            applied: Vec::new(),
            reorganised: None,
            pages: vec![0],
            meta: Vec::new(),
            info: None,
            outline: None,
        }));
    }
    out
}

fn texts(session: &EditSession) -> Vec<String> {
    session
        .annotations()
        .into_iter()
        .map(|a| a.annot.as_text().unwrap().text.clone())
        .collect()
}

fn click(edit: &mut DocEdit, x: f32, y: f32) {
    edit.press(0, x, y, REACH);
    edit.click(0, x, y, &style(), PAGE);
}

fn type_text(edit: &mut DocEdit, text: &str) {
    let Active::Typing(draft) = &mut edit.active else {
        panic!("not typing: {:?}", edit.active);
    };
    draft.note.text = text.into();
}

fn ready() -> (DocEdit, EditSession) {
    let session = session();
    let mut edit = DocEdit::default();
    edit.ready(EditInfo::default());
    (edit, session)
}

#[test]
fn click_type_and_click_elsewhere_adds_a_box_cut_to_its_text() {
    let (mut edit, mut session) = ready();
    click(&mut edit, 50.0, 60.0);
    type_text(&mut edit, "Ahoj");
    // A press outside finishes; its click makes no second box.
    click(&mut edit, 50.0, 150.0);
    assert!(matches!(edit.active, Active::Idle));
    run(&mut edit, &mut session);
    assert_eq!(texts(&session), ["Ahoj"]);
    let listed = session.annotations();
    let note = listed[0].annot.as_text().unwrap();
    assert!(note.rect.x1 - note.rect.x0 < 60.0, "{:?}", note.rect);
    assert!(note.rect.y0 < 60.0 && note.rect.y1 > 60.0);
    assert!(edit.unsaved() && edit.can_undo());
}

#[test]
fn an_empty_new_box_is_dropped() {
    let (mut edit, _) = ready();
    click(&mut edit, 50.0, 60.0);
    type_text(&mut edit, "  \n ");
    edit.finish_typing();
    assert!(edit.take_outbox(|_| None).is_empty());
}

/// A document with one box, selected.
fn one_box() -> (DocEdit, EditSession, AnnotKey) {
    let (mut edit, mut session) = ready();
    click(&mut edit, 50.0, 60.0);
    type_text(&mut edit, "one");
    edit.finish_typing();
    run(&mut edit, &mut session);
    let Active::Selected(key) = edit.active else {
        panic!("{:?}", edit.active);
    };
    (edit, session, key)
}

#[test]
fn a_drag_moves_the_box_and_a_handle_resizes_it() {
    let (mut edit, mut session, key) = one_box();
    let start = edit.note(key).unwrap().rect;
    edit.press(0, start.x0 + 5.0, start.y0 + 5.0, REACH);
    edit.drag(0, start.x0 + 35.0, start.y0 + 25.0, PAGE);
    edit.release();
    run(&mut edit, &mut session);
    let moved = edit.note(key).unwrap().rect;
    assert_eq!((moved.x0, moved.y0), (start.x0 + 30.0, start.y0 + 20.0));

    edit.press(0, moved.x1, moved.y1, REACH);
    edit.drag(0, moved.x1 + 40.0, moved.y1 + 10.0, PAGE);
    edit.release();
    run(&mut edit, &mut session);
    let resized = edit.note(key).unwrap().rect;
    assert_eq!((resized.x0, resized.x1), (moved.x0, moved.x1 + 40.0));

    // Two steps back.
    for _ in 0..2 {
        edit.undo();
        run(&mut edit, &mut session);
    }
    assert_eq!(edit.note(key).unwrap().rect, start);
}

#[test]
fn a_box_stays_on_the_page() {
    let r = TextRect {
        x0: 10.0,
        y0: 10.0,
        x1: 60.0,
        y1: 30.0,
    };
    let far = Handle::MOVE.drag(r, 1000.0, -1000.0, PAGE);
    assert_eq!((far.x1, far.y0), (300.0, 0.0));
    let thin = Handle { x: -1, y: 0 }.drag(r, 1000.0, 0.0, PAGE);
    assert_eq!(thin.x1 - thin.x0, MIN_WIDTH);
    let tall = Handle { x: 0, y: 1 }.drag(r, 0.0, 1000.0, PAGE);
    assert_eq!(tall.y1, 200.0);
}

#[test]
fn double_click_edits_and_undo_redo_follow() {
    let (mut edit, mut session, key) = one_box();
    let at = edit.note(key).unwrap().rect;
    edit.double_click(0, at.x0 + 2.0, at.y0 + 2.0);
    assert_eq!(hides(&mut edit), [Out::Hide(Some(key))]);
    type_text(&mut edit, "two");
    edit.finish_typing();
    run(&mut edit, &mut session);
    assert_eq!(texts(&session), ["two"]);

    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(texts(&session), ["one"]);
    edit.undo();
    run(&mut edit, &mut session);
    assert!(texts(&session).is_empty() && !edit.unsaved() && !edit.can_undo());
    edit.redo();
    run(&mut edit, &mut session);
    edit.redo();
    run(&mut edit, &mut session);
    assert_eq!(texts(&session), ["two"]);
    assert!(!edit.can_redo());
}

#[test]
fn unchanged_text_makes_no_step_and_delete_can_be_undone() {
    let (mut edit, mut session, key) = one_box();
    edit.start_typing(key);
    edit.finish_typing();
    assert_eq!(hides(&mut edit), [Out::Hide(Some(key)), Out::Hide(None)]);
    edit.delete_selected();
    run(&mut edit, &mut session);
    assert!(texts(&session).is_empty() && edit.note(key).is_none());
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(texts(&session), ["one"]);
}

#[test]
fn restyling_changes_the_selected_box() {
    let (mut edit, mut session, key) = one_box();
    edit.restyle(&Restyle::Color([255, 0, 0]));
    run(&mut edit, &mut session);
    assert_eq!(edit.note(key).unwrap().color, [255, 0, 0]);
    // The same colour again is no change.
    edit.restyle(&Restyle::Color([255, 0, 0]));
    assert!(edit.take_outbox(|_| None).is_empty());
}

#[test]
fn a_failed_undo_stays_in_the_history() {
    let (mut edit, _, _) = one_box();
    edit.undo();
    assert_eq!(edit.take_outbox(|_| None).len(), 1);
    assert_eq!(edit.answered(&Err(EditError::Printing)), None);
    assert!(edit.can_undo() && !edit.can_redo());
}

#[test]
fn a_box_that_can_only_be_deleted_is_not_moved_or_typed_in() {
    let mut edit = DocEdit::default();
    let note = FreeText {
        page: 0,
        rect: TextRect {
            x0: 10.0,
            y0: 10.0,
            x1: 90.0,
            y1: 40.0,
        },
        text: "callout".into(),
        font: String::new(),
        size: 12.0,
        color: [0; 3],
        fill: None,
        border: None,
        callout: None,
    };
    edit.ready(EditInfo {
        annots: vec![Listed {
            key: 1,
            annot: note.into(),
            access: Access::Delete,
            meta: Default::default(),
        }],
        certified: false,
        stamp: None,
        ..EditInfo::default()
    });
    edit.press(0, 20.0, 20.0, REACH);
    edit.drag(0, 60.0, 60.0, PAGE);
    edit.release();
    edit.double_click(0, 20.0, 20.0);
    edit.restyle(&Restyle::Size(20.0));
    assert!(edit.take_outbox(|_| None).is_empty());
    assert!(matches!(edit.active, Active::Selected(1)));
    edit.delete_selected();
    assert_eq!(
        edit.take_outbox(|_| None),
        [Out::Apply {
            changes: vec![Change {
                key: Some(1),
                after: None
            }]
        }]
    );
}

#[test]
fn a_refused_new_box_gives_its_text_back() {
    let (mut edit, _) = ready();
    click(&mut edit, 50.0, 60.0);
    type_text(&mut edit, "precious");
    edit.finish_typing();
    edit.take_outbox(|_| None);
    let lost = edit.answered(&Err(EditError::Mismatch));
    assert_eq!(lost.as_deref(), Some("precious"));
}

/// A box of another program has no font of ours: the first change gives it one, going back does not.
#[test]
fn a_missing_font_is_replaced_in_new_changes_only() {
    let (mut edit, mut session, key) = one_box();
    edit.restyle(&Restyle::Size(20.0));
    let replace = |_: &str| Some("Other".to_owned());
    let out = edit.take_outbox(replace);
    let font = only(&out).after.as_ref().and_then(Annot::as_text);
    assert_eq!(font.map(|t| t.font.as_str()), Some("Other"));
    edit.answered(&Err(EditError::Printing));
    edit.undo();
    let out = edit.take_outbox(replace);
    assert_eq!(only(&out).after, None);
    assert!(session.apply(Some(key), None).is_ok());
}

/// The fonts asked about before sending are the ones the changes are sent with, and asking takes
/// nothing out of the outbox.
#[test]
fn the_fonts_of_the_outbox_are_known_before_it_is_sent() {
    let (mut edit, _, _) = one_box();
    let boxes = edit.current();
    let own = boxes
        .notes
        .values()
        .next()
        .unwrap()
        .as_text()
        .unwrap()
        .font
        .clone();
    edit.restyle(&Restyle::Size(20.0));
    assert_eq!(edit.outbox_fonts(|_| None), [own]);
    let replace = |_: &str| Some("Other".to_owned());
    assert_eq!(edit.outbox_fonts(replace), ["Other"]);
    assert!(edit.has_outbox() && edit.unsaved());
    edit.take_outbox(replace);
    edit.answered(&Err(EditError::Printing));
    edit.delete_selected();
    assert!(edit.outbox_fonts(replace).is_empty(), "nothing to draw");
}

#[test]
fn a_read_only_box_is_left_alone() {
    let (mut edit, _) = ready();
    let Some(Annot::Text(fixed)) = word("fixed", 20.0).after else {
        panic!("not a text box");
    };
    edit.ready(EditInfo {
        annots: vec![Listed {
            key: 1,
            annot: fixed.into(),
            access: Access::View,
            meta: Default::default(),
        }],
        certified: false,
        stamp: None,
        ..EditInfo::default()
    });
    assert_eq!(edit.hit(0, 20.0, 30.0), None);
    // Even if it got selected, it is not deleted.
    edit.active = Active::Selected(1);
    edit.delete_selected();
    assert!(edit.take_outbox(|_| None).is_empty());
    // A click on it starts a new box.
    edit.active = Active::Idle;
    click(&mut edit, 20.0, 30.0);
    assert!(matches!(edit.active, Active::Typing(_)));
}

/// The one change of the one request in an outbox.
fn only(out: &[Out]) -> &Change {
    match out {
        [Out::Apply { changes }] if changes.len() == 1 => &changes[0],
        other => panic!("not one change: {other:?}"),
    }
}

fn word(text: &str, y: f32) -> Change {
    let note = FreeText {
        page: 0,
        rect: TextRect {
            x0: 10.0,
            y0: y,
            x1: 100.0,
            y1: y + 20.0,
        },
        text: text.into(),
        font: font().name().into(),
        size: 12.0,
        color: [0; 3],
        fill: None,
        border: None,
        callout: None,
    };
    Change {
        key: None,
        after: Some(note.into()),
    }
}

#[test]
fn a_group_of_changes_is_one_step() {
    let (mut edit, mut session) = ready();
    edit.change_group(vec![word("a", 20.0), word("b", 60.0)]);
    run(&mut edit, &mut session);
    assert_eq!(texts(&session), ["a", "b"]);
    assert!(
        matches!(edit.active, Active::Idle),
        "nothing to select in a group"
    );

    edit.undo();
    run(&mut edit, &mut session);
    assert!(texts(&session).is_empty() && !edit.unsaved() && !edit.can_undo());
    edit.redo();
    run(&mut edit, &mut session);
    assert_eq!(texts(&session), ["a", "b"]);

    edit.change_group(vec![word("c", 100.0), word("d", 140.0)]);
    edit.take_outbox(|_| None);
    let lost = edit.answered(&Err(EditError::Mismatch));
    assert_eq!(
        lost.as_deref(),
        Some(
            "c
d"
        )
    );
}

/// The answer to Save: the file has what the session has now.
fn save(edit: &mut DocEdit) {
    edit.mark_saved(edit.current(), None);
}

#[test]
fn saving_is_clean_and_undo_after_it_is_not() {
    let (mut edit, mut session) = ready();
    assert!(!edit.unsaved());
    click(&mut edit, 50.0, 60.0);
    assert!(!edit.unsaved(), "an empty box is nothing to lose");
    type_text(&mut edit, "Ahoj");
    assert!(edit.unsaved(), "typed text is");
    edit.finish_typing();
    assert!(edit.unsaved(), "also on its way to the worker");
    run(&mut edit, &mut session);
    save(&mut edit);
    assert!(!edit.unsaved());

    edit.undo();
    run(&mut edit, &mut session);
    assert!(
        edit.unsaved(),
        "the file has the box, the document does not"
    );
    edit.redo();
    run(&mut edit, &mut session);
    assert!(!edit.unsaved(), "back to what the file has");

    // Deleted, saved, and brought back.
    let key = session.annotations()[0].key;
    edit.active = Active::Selected(key);
    edit.delete_selected();
    run(&mut edit, &mut session);
    save(&mut edit);
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(texts(&session), ["Ahoj"]);
    assert!(edit.unsaved());
}

#[test]
fn looking_into_a_box_changes_nothing() {
    let (mut edit, mut session) = ready();
    click(&mut edit, 50.0, 60.0);
    type_text(&mut edit, "Ahoj");
    edit.finish_typing();
    run(&mut edit, &mut session);
    save(&mut edit);
    edit.start_typing(session.annotations()[0].key);
    assert!(!edit.unsaved());
    type_text(&mut edit, "Ahoj!");
    assert!(edit.unsaved());
}

#[path = "editing_tests_comments.rs"]
mod comment_tests;
#[path = "editing_tests_forms.rs"]
mod form_tests;
#[path = "editing_tests_measure.rs"]
mod measure_tests;
#[path = "editing_tests_pages.rs"]
mod page_tests;
#[path = "editing_tests_snap.rs"]
mod snap_tests;

/// #132: a stamp is turned by one change that can be undone and redone; the same angle is none.
#[test]
fn turning_the_picked_stamp_is_one_undoable_step() {
    use crate::pdf::picture::EncodedImage;
    use crate::pdf::stamp::StampLook;
    use crate::tools::stamps::StampChoice;
    let (mut edit, mut session) = ready();
    let pixels = vec![200u8, 0, 0, 255];
    let image = Arc::new(EncodedImage::from_pixels(1, 1, 4, pixels, 0).unwrap());
    let choice = StampChoice {
        look: StampLook::Image(image),
        natural: (60.0, 30.0),
        opacity: 1.0,
        angle: 0.0,
    };
    edit.place_stamp(0, (150.0, 100.0), PAGE, choice);
    run(&mut edit, &mut session);
    let key = edit.picked_stamp().expect("the new stamp stays picked").0;
    assert_eq!(edit.picked_stamp().unwrap().1.angle, 0.0);

    edit.turn_stamp(key, 0.0, PAGE);
    assert!(edit.take_outbox(|_| None).is_empty());
    edit.turn_stamp(key, 390.0, PAGE);
    run(&mut edit, &mut session);
    assert_eq!(edit.picked_stamp().unwrap().1.angle, 30.0);
    // Turned near the edge it is moved just so far that it stays on the page.
    edit.turn_stamp(key, 90.0, PAGE);
    run(&mut edit, &mut session);
    let b = edit.picked_stamp().unwrap().1.bounds();
    assert!(b.x0 >= 0.0 && b.y0 >= 0.0 && b.x1 <= PAGE.width && b.y1 <= PAGE.height);

    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(edit.picked_stamp().unwrap().1.angle, 30.0);
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(edit.picked_stamp().unwrap().1.angle, 0.0);
    edit.redo();
    run(&mut edit, &mut session);
    assert_eq!(edit.picked_stamp().unwrap().1.angle, 30.0);
}

/// #135: a stamp with the appearance it came with and an attached file are imported as one step.
#[test]
fn importing_a_stamp_and_a_file_is_one_undoable_step() {
    let (mut edit, mut session) = ready();
    let xml = r#"<DICT KEY="AP"><STREAM KEY="N"><NAME KEY="Subtype" VAL="Form"/>
        <ARRAY KEY="BBox"><INT VAL="0"/><INT VAL="0"/><INT VAL="40"/><INT VAL="30"/></ARRAY>
        <DATA MODE="FILTERED" ENCODING="HEX">71 51</DATA></STREAM></DICT>"#;
    let file = format!(
        r#"<xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
        <stamp page="0" rect="10,10,50,40" name="a"><appearance>{}</appearance></stamp>
        <fileattachment page="0" rect="60,10,80,30" name="b" file="x.txt"><data encoding="ascii">hello</data></fileattachment>
        </annots></xfdf>"#,
        crate::textflow_write_pictures::base64(xml.as_bytes())
    );
    edit.import(crate::pdf::xfdf::read(file.as_bytes()).unwrap().items);
    run(&mut edit, &mut session);
    assert_eq!(session.annotations().len(), 2);
    assert!(edit.unsaved());
    edit.undo();
    run(&mut edit, &mut session);
    assert!(session.annotations().is_empty() && !edit.can_undo());
    edit.redo();
    run(&mut edit, &mut session);
    assert_eq!(session.annotations().len(), 2);
}

/// A signed version (#173): no way in, whatever is asked for, and nothing lifts it.
#[test]
fn a_read_only_document_takes_no_change() {
    let mut edit = DocEdit::default();
    edit.make_read_only();
    let info = EditInfo {
        pages_allowed: true,
        ..EditInfo::default()
    };
    edit.ready(info);
    assert!(edit.phase == Phase::Off && !edit.pages_allowed);
    edit.rights_changed(true);
    assert_eq!(edit.failure, Some(EditError::SignedVersion));
    assert!(!edit.pages_allowed && edit.read_only());
    edit.change(None, None);
    edit.request_pages(PageOp::Rotate {
        pages: vec![0],
        quarters: 1,
    });
    edit.queue(0, 10.0, 10.0);
    edit.undo();
    assert!(!edit.has_outbox() && !edit.unsaved() && edit.has_queued());
    // An ordinary document gets its rights back (#172).
    let mut edit = DocEdit::default();
    edit.fail(EditError::Forbidden);
    edit.rights_changed(true);
    assert!(edit.failure.is_none() && edit.pages_allowed);
}
