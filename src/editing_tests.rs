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

/// A page with a highlight, a note with a reply and a reply to that, and a read-only drawing.
fn comments() -> EditSession {
    let bodies = [
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Kids[3 0 R]/Count 1>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]/Annots[4 0 R 5 0 R 6 0 R 7 0 R 8 0 R]>>",
        "<</Type/Annot/Subtype/Highlight/Rect[10 150 110 162]/QuadPoints[10 162 110 162 10 150 110 150]/C[1 1 0]/Contents(look)>>",
        "<</Type/Annot/Subtype/Text/Rect[200 160 220 180]/Contents(Note)>>",
        "<</Type/Annot/Subtype/Text/Rect[200 160 220 180]/Contents(Reply)/IRT 5 0 R>>",
        "<</Type/Annot/Subtype/Text/Rect[200 160 220 180]/Contents(Again)/IRT 6 0 R>>",
        "<</Type/Annot/Subtype/Polygon/Rect[200 20 260 60]/Vertices[200 20 260 60 200 60]/F 68>>",
    ];
    let mut out = b"%PDF-1.6\n".to_vec();
    let mut offsets = Vec::new();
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
    EditSession::load(out, None).unwrap()
}

/// The keys of the session: highlight, note, reply, reply to the reply, drawing.
fn ready_with_comments() -> (DocEdit, EditSession, [AnnotKey; 5]) {
    let session = comments();
    let listed = session.annotations();
    let keys: Vec<AnnotKey> = listed.iter().map(|l| l.key).collect();
    let mut edit = DocEdit::default();
    edit.ready(EditInfo {
        annots: listed,
        ..EditInfo::default()
    });
    (edit, session, keys.try_into().unwrap())
}

fn comment_of(session: &EditSession, key: AnnotKey) -> Option<String> {
    let listed = session.annotations();
    let found = listed.iter().find(|l| l.key == key)?;
    Some(found.annot.comment().to_owned())
}

/// #68: the Hand tool picks from the list the pane read from the file while there is no session
/// (a note before the others, never a reply), and from the session once it is ready; an action with
/// the session's keys is done at once, as for the markup tools.
#[test]
fn comments_are_hit_in_the_list_of_the_file_without_a_session() {
    let session = comments();
    let listing = crate::pdf::edit::Listing {
        annots: session.annotations(),
        pages: 1,
        scripts: false,
        stamp: None,
    };
    let keys: Vec<AnnotKey> = listing.annots.iter().map(|l| l.key).collect();
    let [highlight, note, _, _, ink] = keys.try_into().unwrap();
    let edit = DocEdit::default();
    let hit = |x, y| edit.hit_listed(Some(&listing), 0, x, y);
    // The page is 200 high: view coordinates run downwards.
    assert_eq!(hit(50.0, 45.0), Some(highlight));
    assert_eq!(hit(210.0, 30.0), Some(note), "the note, not its replies");
    assert_eq!(hit(230.0, 160.0), Some(ink));
    assert_eq!(hit(150.0, 100.0), None);
    assert_eq!(edit.hit_listed(None, 0, 50.0, 45.0), None, "nothing listed");
    assert_eq!(edit.hit_listed(Some(&listing), 1, 50.0, 45.0), None);
    let (_, _, stamp) = edit.access_listed(Some(&listing), highlight).unwrap();
    assert_eq!(
        stamp,
        Some(None),
        "an action waits for the session of that file"
    );

    let (mut edit, mut session, [highlight, ..]) = ready_with_comments();
    assert_eq!(edit.hit_listed(None, 0, 50.0, 45.0), Some(highlight));
    let (_, _, stamp) = edit.access_listed(None, highlight).unwrap();
    assert_eq!(stamp, None);
    edit.request(CommentOp::Delete(highlight), stamp);
    assert!(edit.has_outbox(), "done at once");
    run(&mut edit, &mut session);
    assert_eq!(session.annotations().len(), 4);
}

#[test]
fn a_comment_goes_with_its_replies_and_comes_back_with_them() {
    let (mut edit, mut session, [highlight, note, reply, again, ink]) = ready_with_comments();
    let parents: Vec<_> = edit.comments().map(|c| c.meta.parent).collect();
    assert_eq!(parents, [None, None, Some(note), Some(reply), None]);
    edit.delete_comment(note);
    run(&mut edit, &mut session);
    let left: Vec<AnnotKey> = session.annotations().iter().map(|l| l.key).collect();
    assert_eq!(left, [highlight, ink]);
    assert_eq!(edit.comments().count(), 2);
    // One step: one undo brings all three back, still replies.
    edit.undo();
    run(&mut edit, &mut session);
    let parents: Vec<_> = edit.comments().map(|c| (c.key, c.meta.parent)).collect();
    assert_eq!(
        parents,
        [
            (highlight, None),
            (note, None),
            (reply, Some(note)),
            (again, Some(reply)),
            (ink, None)
        ]
    );
    // Back as the file has them: with their own time.
    let times: Vec<_> = edit.comments().map(|c| c.meta.modified.clone()).collect();
    assert!(times.iter().all(String::is_empty), "{times:?}");
    // A read-only one stays.
    edit.delete_comment(ink);
    assert!(!edit.has_outbox());
}

#[test]
fn a_comment_is_written_as_one_change() {
    let (mut edit, mut session, [highlight, _, reply, _, ink]) = ready_with_comments();
    edit.pick(Some(highlight));
    edit.begin_comment(highlight);
    assert!(!edit.unsaved(), "only opened");
    edit.comment_draft().unwrap().text = "look here".into();
    assert!(edit.unsaved(), "written");
    // Picking another one finishes it.
    edit.pick(Some(reply));
    assert!(edit.comment_draft().is_none());
    run(&mut edit, &mut session);
    assert_eq!(
        comment_of(&session, highlight).as_deref(),
        Some("look here")
    );
    let time = edit.comments().find(|c| c.key == highlight).unwrap().meta;
    assert!(time.modified.starts_with("D:"), "{time:?}");
    assert!(edit.can_undo());
    // Read only: not opened. Unchanged: no change.
    edit.begin_comment(ink);
    assert!(edit.comment_draft().is_none());
    edit.begin_comment(reply);
    edit.finish_all();
    assert!(!edit.has_outbox());
}

#[test]
fn a_refused_comment_is_given_back() {
    let (mut edit, _, [highlight, ..]) = ready_with_comments();
    edit.begin_comment(highlight);
    edit.comment_draft().unwrap().text = "lost?".into();
    edit.finish_comment();
    edit.take_outbox(|_| None);
    let refused = edit.answered(&Err(EditError::Forbidden));
    assert_eq!(refused.as_deref(), Some("lost?"));
}

#[test]
fn marked_text_and_notes_get_another_colour() {
    let (mut edit, mut session, [highlight, note, _, _, ink]) = ready_with_comments();
    edit.recolor(highlight, [0, 255, 0]);
    edit.recolor(note, [0, 0, 255]);
    edit.recolor(ink, [0, 0, 255]);
    run(&mut edit, &mut session);
    let colors: Vec<_> = session
        .annotations()
        .iter()
        .map(|l| l.annot.color())
        .collect();
    assert_eq!(colors[0], Some([0, 255, 0]));
    assert_eq!(colors[1], Some([0, 0, 255]));
    assert_eq!(colors[4], None);
    // Two steps.
    edit.undo();
    run(&mut edit, &mut session);
    assert!(edit.can_undo());
}

#[test]
fn an_action_on_the_list_waits_for_a_session_of_the_same_file() {
    let session = comments();
    let listed = session.annotations();
    let note = listed[1].key;
    let stamp = Some((10, std::time::UNIX_EPOCH));
    let other = Some((11, std::time::UNIX_EPOCH));
    for (read, dropped) in [(stamp, 0), (other, 1)] {
        let mut edit = DocEdit::default();
        edit.request(CommentOp::Delete(note), Some(stamp));
        assert!(edit.has_queued() && edit.has_queued_op());
        assert!(!edit.has_outbox(), "nothing before the session");
        edit.ready(EditInfo {
            annots: listed.clone(),
            stamp: read,
            ..EditInfo::default()
        });
        assert_eq!(edit.run_queued_ops(), dropped);
        assert!(!edit.has_queued());
        assert_eq!(edit.has_outbox(), dropped == 0);
    }
    // A click and an action wait side by side; the last action wins.
    let mut edit = DocEdit::default();
    edit.queue(0, 1.0, 2.0);
    edit.request(CommentOp::Delete(note), Some(stamp));
    edit.request(CommentOp::Edit(note), Some(stamp));
    assert_eq!(edit.queued.len(), 2);
    assert_eq!(edit.take_click(), Some((0, 1.0, 2.0)));
    edit.drop_queued();
    assert!(!edit.has_queued());
}

/// Save while the comment field has the focus: the comment is sent and the field goes on with it.
#[test]
fn saving_sends_the_comment_and_keeps_it_open() {
    let (mut edit, mut session, [highlight, ..]) = ready_with_comments();
    edit.begin_comment(highlight);
    edit.comment_draft().unwrap().text = "saved".into();
    edit.finish_all();
    assert_eq!(edit.comment_draft().unwrap().text, "saved");
    assert!(edit.has_outbox());
    // Before the answer the field says nothing new.
    edit.finish_all();
    run(&mut edit, &mut session);
    assert!(!edit.has_outbox());
    assert_eq!(comment_of(&session, highlight).as_deref(), Some("saved"));
    save(&mut edit);
    assert!(!edit.unsaved());
    edit.finish_comment();
    assert!(!edit.has_outbox(), "nothing new when the field is left");
    assert!(edit.comment_draft().is_none());
}

/// An action of the pane ends the typing of a box first: the box stays deleted.
#[test]
fn deleting_a_box_being_typed_does_not_bring_it_back() {
    let (mut edit, mut session) = ready();
    click(&mut edit, 50.0, 60.0);
    type_text(&mut edit, "Ahoj");
    edit.finish_typing();
    run(&mut edit, &mut session);
    let key = session.annotations()[0].key;
    edit.start_typing(key);
    type_text(&mut edit, "Ahoj!");
    edit.run(CommentOp::Delete(key));
    edit.finish_typing();
    run(&mut edit, &mut session);
    assert!(session.annotations().is_empty());
    assert_eq!(edit.comments().count(), 0);
}

fn line(y: f32) -> crate::pdf::text::TextLine {
    TextRect {
        x0: 10.0,
        y0: y,
        x1: 100.0,
        y1: y + 12.0,
    }
    .into()
}

/// A selection over three pages whose middle one has no text: two marks, one step.
#[test]
fn marked_text_is_one_step_and_skips_pages_without_text() {
    let (mut edit, mut session) = ready();
    let marks = markups(
        vec![(0, vec![line(10.0), line(30.0)]), (1, Vec::new())],
        crate::pdf::annot::MarkupKind::Highlight,
        [255, 238, 88],
    );
    assert_eq!(marks.len(), 1);
    edit.mark(marks);
    run(&mut edit, &mut session);
    let listed = session.annotations();
    assert_eq!(listed.len(), 1);
    let crate::pdf::annot::Annot::Markup(m) = &listed[0].annot else {
        panic!("{listed:?}");
    };
    assert_eq!(m.quads.len(), 2);
    edit.undo();
    run(&mut edit, &mut session);
    assert!(session.annotations().is_empty());
}

/// Marks made before the session wait for it; a refused group puts nothing on the clipboard.
#[test]
fn marks_wait_for_the_session_and_a_refusal_copies_nothing() {
    let session = session();
    let mut edit = DocEdit::default();
    let marks = || {
        markups(
            vec![(0, vec![line(10.0)]), (0, vec![line(50.0)])],
            crate::pdf::annot::MarkupKind::Underline,
            [0; 3],
        )
    };
    edit.mark(marks());
    assert!(edit.has_queued() && !edit.has_outbox());
    assert!(!edit.has_queued_op(), "the pane is not held up");
    edit.ready(EditInfo::default());
    assert_eq!(edit.run_queued_ops(), 0);
    let sent = edit.take_outbox(|_| None);
    let [Out::Apply { changes }] = &sent[..] else {
        panic!("{sent:?}");
    };
    assert_eq!(changes.len(), 2);
    assert_eq!(edit.answered(&Err(EditError::Printing)), None);
    drop(session);
}

/// Marking while a box is typed: the box is sent first and stays.
#[test]
fn marking_while_typing_keeps_the_box() {
    let (mut edit, mut session) = ready();
    click(&mut edit, 50.0, 60.0);
    type_text(&mut edit, "Ahoj");
    edit.mark(markups(
        vec![(0, vec![line(10.0)])],
        crate::pdf::annot::MarkupKind::StrikeOut,
        [0; 3],
    ));
    assert!(matches!(edit.active, Active::Idle | Active::Selected(_)));
    run(&mut edit, &mut session);
    assert_eq!(session.annotations().len(), 2);
}

fn note_at(page: usize, x: f32, y: f32) -> NoteClick {
    NoteClick {
        page,
        x,
        y,
        size: PAGE,
        color: [255, 238, 88],
    }
}

/// In the file of `comments()`: the highlight spans y 38..50, the note and its replies sit at
/// x 200..220, y 20..40, the drawing at x 200..260, y 140..180 (view coordinates).
#[test]
fn a_click_finds_a_note_before_marked_text_and_never_a_reply() {
    let (edit, _, [highlight, note, ..]) = ready_with_comments();
    assert_eq!(edit.hit_comment(0, 50.0, 44.0), Some(highlight));
    // The note and its two replies share the place: the note is found.
    assert_eq!(edit.hit_comment(0, 210.0, 30.0), Some(note));
    assert_eq!(edit.hit_comment(0, 150.0, 100.0), None);
    assert_eq!(edit.hit_comment(1, 50.0, 44.0), None);
    let ink = edit.hit_comment(0, 230.0, 160.0).unwrap();
    assert!(matches!(
        edit.access_of(ink),
        Some((crate::pdf::annot::Annot::Other(_), Access::View))
    ));
}

/// A note placed with the tool opens its comment; one placed before the session waits for it, and
/// a click on a note there picks it instead of placing a second one.
#[test]
fn a_placed_note_opens_its_comment_and_redo_does_not() {
    let (mut edit, mut session, [.., note, _, _, _]) = {
        let (e, s, k) = ready_with_comments();
        (e, s, [0, k[0], k[1], k[2], k[3], k[4]])
    };
    edit.note_click(note_at(0, 100.0, 120.0));
    run(&mut edit, &mut session);
    let placed = edit.picked().unwrap();
    assert_eq!(edit.focus_comment, Some(placed));
    assert_eq!(edit.comment_draft().unwrap().key, placed);
    let (_, rect) = edit.bounds_of(placed).unwrap();
    assert_eq!(
        (rect.x0, rect.y0, rect.x1, rect.y1),
        (100.0, 120.0, 120.0, 138.0)
    );
    // Undo, redo: the note comes back without taking the focus.
    edit.focus_comment = None;
    edit.pick(None);
    edit.undo();
    run(&mut edit, &mut session);
    edit.redo();
    run(&mut edit, &mut session);
    assert_eq!(edit.focus_comment, None);
    assert_eq!(session.annotations().len(), 6);
    // While a comment is written, a click only ends it.
    edit.begin_comment(placed);
    edit.comment_draft().unwrap().text = "written".into();
    edit.note_press(0, 150.0, 150.0);
    edit.note_click(note_at(0, 150.0, 150.0));
    assert!(edit.comment_draft().is_none());
    run(&mut edit, &mut session);
    assert_eq!(session.annotations().len(), 6, "no second note");
    assert_eq!(comment_of(&session, placed).as_deref(), Some("written"));
    // At the edge of the page it is kept on the page.
    edit.note_press(0, 295.0, 199.0);
    edit.note_click(note_at(0, 295.0, 199.0));
    run(&mut edit, &mut session);
    let (_, rect) = edit.bounds_of(edit.picked().unwrap()).unwrap();
    assert_eq!((rect.x1, rect.y1), (300.0, 200.0));

    // Before the session: queued; on a note it picks it.
    let session = comments();
    let mut waiting = DocEdit::default();
    waiting.note_click(note_at(0, 210.0, 30.0));
    assert!(waiting.has_queued() && !waiting.has_outbox());
    waiting.ready(EditInfo {
        annots: session.annotations(),
        ..EditInfo::default()
    });
    waiting.run_queued_ops();
    assert!(!waiting.has_outbox(), "no second note");
    assert_eq!(waiting.picked(), Some(note));
    // A markup tool's click picks too.
    let mut waiting = DocEdit::default();
    waiting.pick_at(0, 50.0, 44.0);
    waiting.ready(EditInfo {
        annots: session.annotations(),
        ..EditInfo::default()
    });
    waiting.run_queued_ops();
    assert_eq!(waiting.picked(), Some(session.annotations()[0].key));
}

/// A note is dragged as one change and stays on its page; replies and read-only ones stay put.
#[test]
fn a_note_is_moved_by_dragging() {
    let (mut edit, mut session, [_, note, ..]) = ready_with_comments();
    edit.begin_move(0, 210.0, 30.0);
    edit.move_to(260.0, 90.0, PAGE);
    assert_eq!(edit.moving().map(|m| m.0), Some(note));
    edit.move_to(1000.0, 1000.0, PAGE);
    edit.end_move();
    run(&mut edit, &mut session);
    let (_, rect) = edit.bounds_of(note).unwrap();
    assert_eq!((rect.x1, rect.y1), (300.0, 200.0));
    assert_eq!(edit.picked(), Some(note));
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(edit.bounds_of(note).unwrap().1.x0, 200.0);
    // A press and a release without a move change nothing; the drawing is read only.
    edit.begin_move(0, 210.0, 30.0);
    edit.end_move();
    edit.begin_move(0, 230.0, 160.0);
    assert!(edit.moving().is_none());
    assert!(!edit.has_outbox());
}

/// A colour chosen while the new comment is on its way to the worker keeps the comment: a change
/// starts from the value last asked for, not from the older answer.
#[test]
fn a_change_made_before_the_answer_starts_from_the_last_one() {
    let (mut edit, mut session, [highlight, note, ..]) = ready_with_comments();
    edit.begin_comment(highlight);
    edit.comment_draft().unwrap().text = "kept".into();
    edit.finish_comment();
    edit.recolor(highlight, [0, 255, 0]);
    // The same for a note moved twice before an answer.
    edit.begin_move(0, 210.0, 30.0);
    edit.move_to(220.0, 30.0, PAGE);
    edit.end_move();
    edit.begin_move(0, 221.0, 31.0);
    edit.move_to(231.0, 31.0, PAGE);
    edit.end_move();
    run(&mut edit, &mut session);
    let listed = session.annotations();
    let marked = listed.iter().find(|l| l.key == highlight).unwrap();
    assert_eq!(marked.annot.comment(), "kept");
    assert_eq!(marked.annot.color(), Some([0, 255, 0]));
    let (_, rect) = edit.bounds_of(note).unwrap();
    assert_eq!(rect.x0, 220.0);
    assert!(edit.pending.is_empty());
    // A refused change is forgotten: the next one starts from the answer again.
    edit.recolor(highlight, [0, 0, 255]);
    edit.take_outbox(|_| None);
    edit.answered(&Err(EditError::Forbidden));
    assert!(edit.pending.is_empty());
    assert_eq!(
        edit.latest(highlight).and_then(Annot::color),
        Some([0, 255, 0])
    );
}

/// A document of `pages` pages that is ready for editing.
fn ready_of(pages: usize) -> (DocEdit, EditSession) {
    let session = session_of(pages);
    let mut edit = DocEdit::default();
    edit.ready(EditInfo {
        annots: session.annotations(),
        pages_allowed: true,
        pages: session.page_state().clone(),
        ..EditInfo::default()
    });
    (edit, session)
}

/// Types a box on `page` and finishes it.
fn box_on(edit: &mut DocEdit, page: usize) {
    edit.press(page, 50.0, 60.0, REACH);
    edit.click(page, 50.0, 60.0, &style(), PAGE);
    type_text(edit, "box");
    edit.finish_typing();
}

fn first_page(edit: &DocEdit) -> Option<usize> {
    edit.current().notes.values().next().map(Annot::page)
}

#[test]
fn the_document_information_is_a_step_of_the_history() {
    use crate::pdf::edit::InfoFields;
    let (mut edit, mut session) = ready_of(1);
    let new = InfoFields {
        title: "T".into(),
        ..Default::default()
    };
    assert!(edit.request_info(new.clone()));
    run(&mut edit, &mut session);
    assert!(edit.unsaved() && edit.can_undo());
    edit.undo();
    run(&mut edit, &mut session);
    assert!(!edit.unsaved(), "undoing everything is clean again");
    edit.redo();
    run(&mut edit, &mut session);
    assert!(edit.unsaved());
    // Saved: undoing is a change of the file again.
    edit.mark_saved(edit.current(), None);
    assert!(!edit.unsaved());
    edit.undo();
    run(&mut edit, &mut session);
    assert!(edit.unsaved());
    edit.redo();
    run(&mut edit, &mut session);
    assert!(!edit.unsaved(), "the saved values again");
    // The same values are no step.
    let (mut edit, mut session) = ready_of(1);
    assert!(edit.request_info(InfoFields::default()));
    run(&mut edit, &mut session);
    assert!(!edit.unsaved() && !edit.can_undo());
}

#[test]
fn a_page_operation_is_a_step_of_the_history_and_makes_the_document_unsaved() {
    let (mut edit, mut session) = ready_of(3);
    assert!(!edit.unsaved());
    assert!(edit.request_pages(PageOp::Delete { pages: vec![0] }));
    assert!(edit.pages_pending());
    run(&mut edit, &mut session);
    assert!(!edit.pages_pending());
    assert!(edit.take_pages_answered());
    assert_eq!(edit.pages.order, vec![1, 2]);
    assert!(edit.unsaved() && edit.can_undo());

    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(edit.pages, PageState::identity(3));
    assert!(!edit.unsaved(), "undoing everything is clean again");
    edit.redo();
    run(&mut edit, &mut session);
    assert_eq!(edit.pages.order, vec![1, 2]);

    // A save makes the pages the saved ones: undoing it is a change again.
    let saved = edit.current();
    edit.mark_saved(saved, None);
    assert!(!edit.unsaved());
    edit.undo();
    run(&mut edit, &mut session);
    assert!(edit.unsaved());
}

#[test]
fn notes_follow_their_pages_and_older_steps_still_undo() {
    let (mut edit, mut session) = ready_of(3);
    box_on(&mut edit, 2);
    run(&mut edit, &mut session);
    assert_eq!(first_page(&edit), Some(2));
    edit.request_pages(PageOp::Delete { pages: vec![0] });
    run(&mut edit, &mut session);
    assert_eq!(first_page(&edit), Some(1));
    // Undo the page step, then the box: the box step meets its page again.
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(first_page(&edit), Some(2));
    edit.undo();
    run(&mut edit, &mut session);
    assert!(session.annotations().is_empty() && !edit.unsaved());
}

#[test]
fn a_page_operation_is_not_taken_while_another_is_on_its_way() {
    let (mut edit, mut session) = ready_of(3);
    assert!(edit.request_pages(PageOp::Delete { pages: vec![0] }));
    let sent = edit.take_outbox(|_| None);
    assert_eq!(sent.len(), 1);
    // The first is not answered yet: the pages the user names may be gone.
    assert!(!edit.request_pages(PageOp::Delete { pages: vec![0] }));
    // And a box clicked meanwhile names a page of the old numbering: it is not sent.
    box_on(&mut edit, 0);
    assert!(edit.take_outbox(|_| None).is_empty());
    let Out::Pages(op) = &sent[0] else {
        panic!("{sent:?}");
    };
    let change = session.apply_pages(op).unwrap();
    edit.answered(&Ok(Edited {
        imported: None,
        applied: Vec::new(),
        reorganised: Some(Box::new(session.reorganised(change))),
        pages: Vec::new(),
        meta: Vec::new(),
        info: None,
        outline: None,
    }));
    assert!(session.annotations().is_empty());
}

#[test]
fn a_refused_operation_is_reported_as_answered_and_changes_nothing() {
    let (mut edit, mut session) = ready_of(2);
    assert!(edit.request_pages(PageOp::Delete { pages: vec![5] }));
    run(&mut edit, &mut session);
    assert!(edit.take_pages_answered());
    assert!(!edit.unsaved() && !edit.can_undo());
    assert_eq!(edit.pages, PageState::identity(2));
}

#[test]
fn the_outline_is_a_step_of_the_history() {
    use crate::pdf::edit::outline::{OutlineNode, OutlineTarget};
    let (mut edit, mut session) = ready_of(2);
    assert!(
        edit.take_outline_answered(),
        "the pane reads the outline of the session"
    );
    let tree = vec![OutlineNode::new(
        "Kapitola",
        OutlineTarget::At { slot: 1, y: 0.0 },
    )];
    assert!(edit.request_outline(tree));
    // Nothing else while it is on its way.
    assert!(!edit.request_outline(Vec::new()));
    run(&mut edit, &mut session);
    assert!(edit.take_outline_answered());
    assert!(matches!(
        edit.outline[0].target,
        OutlineTarget::Page { slot: 1, .. }
    ));
    assert!(edit.unsaved() && edit.can_undo());
    edit.undo();
    run(&mut edit, &mut session);
    assert!(edit.outline.is_empty() && !edit.unsaved());
    edit.redo();
    run(&mut edit, &mut session);
    assert_eq!(edit.outline.len(), 1);
    edit.mark_saved(edit.current(), None);
    assert!(!edit.unsaved());
    edit.undo();
    run(&mut edit, &mut session);
    assert!(edit.unsaved());
    edit.redo();
    run(&mut edit, &mut session);
    assert!(!edit.unsaved(), "the saved outline again");
}

/// #98: drawings are made stroke by stroke and the eraser removes those it passes over as one
/// step; other shapes stay.
#[test]
fn the_eraser_removes_the_drawings_it_passes_over() {
    let (mut edit, mut session) = ready();
    let style = ShapeStyle::default();
    let mut draw = |edit: &mut DocEdit, kind, x: f32, y: f32| {
        edit.shape_press(0, x, y, 3.0, kind, style);
        edit.shape_drag(0, x + 20.0, y + 20.0, PAGE, false);
        edit.shape_release();
        run(edit, &mut session);
    };
    draw(&mut edit, ShapeKind::Pencil, 10.0, 10.0);
    draw(&mut edit, ShapeKind::Pencil, 60.0, 10.0);
    draw(&mut edit, ShapeKind::Rectangle, 110.0, 10.0);
    // A new drawing is not picked: the next stroke may start on it.
    assert_eq!(edit.comments().count(), 3);
    draw(&mut edit, ShapeKind::Pencil, 15.0, 15.0);
    assert_eq!(edit.comments().count(), 4);
    edit.erase_press(0, 0.0, 22.0);
    edit.erase_to(0, 190.0, 22.0);
    assert_eq!(edit.erasing().len(), 3, "the rectangle is no drawing");
    edit.erase_release();
    run(&mut edit, &mut session);
    assert_eq!(edit.comments().count(), 1);
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(edit.comments().count(), 4);
}

/// #134: a drag of the eraser made before the edit session is there is applied when it is, also
/// when the button went up before; and it is dropped when the session cannot be prepared.
#[test]
fn an_eraser_drag_before_the_session_is_applied_when_it_is_ready() {
    let style = ShapeStyle::default();
    for release_first in [false, true] {
        // A file with two drawings, read by a session that is not yet in the edit.
        let (mut first, mut session) = ready();
        for x in [10.0, 60.0] {
            first.shape_press(0, x, 10.0, 3.0, ShapeKind::Pencil, style);
            first.shape_drag(0, x + 20.0, 30.0, PAGE, false);
            first.shape_release();
            run(&mut first, &mut session);
        }
        let mut edit = DocEdit {
            phase: Phase::Preparing,
            ..DocEdit::default()
        };
        edit.erase_press(0, 0.0, 22.0);
        edit.erase_to(0, 100.0, 22.0);
        if release_first {
            edit.erase_release();
        }
        assert!(edit.erasing().is_empty(), "nothing is marked yet");
        edit.ready(EditInfo {
            annots: session.annotations(),
            ..EditInfo::default()
        });
        if release_first {
            assert!(edit.erasing().is_empty());
        } else {
            assert_eq!(edit.erasing().len(), 2);
            edit.erase_release();
        }
        run(&mut edit, &mut session);
        assert_eq!(edit.comments().count(), 0);
        assert!(session.annotations().is_empty());
        assert!(edit.can_undo(), "the erasing is one step");
    }
    // A failed preparation drops the path.
    let mut edit = DocEdit {
        phase: Phase::Preparing,
        ..DocEdit::default()
    };
    edit.erase_press(0, 0.0, 22.0);
    edit.erase_to(0, 100.0, 22.0);
    edit.fail(EditError::Damaged);
    assert!(edit.erasing.is_none());
    edit.erase_release();
    // And with a failure on record a press keeps nothing.
    edit.erase_press(0, 0.0, 22.0);
    assert!(edit.erasing.is_none());
}

/// #101: a pasted comment is picked, is an Undo step of its own, and a note reply stands alone.
#[test]
fn a_pasted_comment_is_picked_and_can_be_undone() {
    let (mut edit, mut session) = ready();
    edit.shape_press(
        0,
        10.0,
        10.0,
        3.0,
        ShapeKind::Rectangle,
        ShapeStyle::default(),
    );
    edit.shape_drag(0, 40.0, 30.0, PAGE, false);
    edit.shape_release();
    run(&mut edit, &mut session);
    let key = edit.clipboard_target().unwrap();
    let (_, annot, access) = edit.clipboard_annot(None).unwrap();
    assert!(clipboard::copyable(annot, access, true));
    let copy = clipboard::placed_at(annot, 0, (100.0, 50.0), PAGE);
    edit.paste(copy);
    run(&mut edit, &mut session);
    assert_eq!(edit.comments().count(), 2);
    assert_ne!(edit.clipboard_target(), Some(key), "the copy is picked");
    edit.undo();
    run(&mut edit, &mut session);
    assert_eq!(edit.comments().count(), 1);
}
