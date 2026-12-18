//! Tests of `editing.rs`: page operations, document information, outline, eraser and paste.

use super::*;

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
