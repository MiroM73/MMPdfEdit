//! Tests of `editing.rs`: comments, marked text and notes.

use super::*;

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

/// What waits for the session was asked for on the pages as the file has them: an operation on the
/// pages goes last, and after an import only when that is answered.
#[test]
fn a_page_operation_that_waited_goes_last() {
    let turn = PageOp::Rotate {
        pages: vec![0],
        quarters: 1,
    };
    let file = r#"<xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
        <text page="0" rect="10,10,30,30" name="new"/></annots></xfdf>"#;
    let items = crate::pdf::xfdf::read(file.as_bytes()).unwrap().items;
    for import in [false, true] {
        let mut session = comments();
        let listed = session.annotations();
        let before = listed.len();
        let mut edit = DocEdit::default();
        assert!(edit.request_pages(turn.clone()));
        edit.request(CommentOp::Delete(listed[0].key), Some(None));
        if import {
            edit.import(items.clone());
        }
        let requests = edit.requests();
        edit.ready(EditInfo {
            annots: listed,
            pages: session.page_state().clone(),
            pages_allowed: true,
            ..EditInfo::default()
        });
        assert_eq!(edit.run_queued_ops(), Dropped::default());
        assert_eq!(edit.pages_pending(), !import);
        assert!(!edit.settled() && edit.has_outbox());
        run(&mut edit, &mut session);
        assert_eq!(edit.has_outbox(), import, "it waits for the answer");
        assert_eq!(edit.run_queued_ops(), Dropped::default());
        run(&mut edit, &mut session);
        assert!(edit.settled() && !edit.has_queued());
        assert_eq!(edit.requests(), requests);
        assert_ne!(edit.pages, edit.saved.pages, "turned");
        let left = before - 1 + usize::from(import);
        assert_eq!(session.annotations().len(), left);
    }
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
    for (read, dropped) in [(stamp, false), (other, true)] {
        let mut edit = DocEdit::default();
        edit.request(CommentOp::Delete(note), Some(stamp));
        assert!(edit.has_queued() && edit.has_queued_op());
        assert!(edit.outbox.is_empty(), "nothing before the session");
        assert!(edit.unsaved(), "closing asks about it");
        edit.ready(EditInfo {
            annots: listed.clone(),
            stamp: read,
            ..EditInfo::default()
        });
        let told = edit.run_queued_ops();
        assert_eq!((told.any, told.changes), (dropped, dropped));
        assert!(!edit.has_queued());
        assert_eq!(edit.has_outbox(), !dropped);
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
    assert!(edit.has_queued() && edit.outbox.is_empty() && edit.unsaved());
    assert!(!edit.has_queued_op(), "the pane is not held up");
    edit.ready(EditInfo::default());
    assert_eq!(edit.run_queued_ops(), Dropped::default());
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

/// A page with one empty signature field.
fn with_signature_field() -> EditSession {
    let bodies = [
        "<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[4 0 R]/SigFlags 3>>>>",
        "<</Type/Pages/Kids[3 0 R]/Count 1>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]/Annots[4 0 R]>>",
        "<</Type/Annot/Subtype/Widget/FT/Sig/T(Approval)/Rect[10 10 110 50]/F 4>>",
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

/// #187: an empty signature field is taken out as one step; asked before the session is there it
/// waits (and makes the file be prepared), the message of success comes with the answer of the
/// worker, a field the session does not know is reported.
#[test]
fn an_empty_signature_field_is_removed_as_one_step_once_the_session_is_ready() {
    let mut session = with_signature_field();
    let id = (4, 0);
    let mut edit = DocEdit::default();
    // Not there yet: it waits, the window may offer the button once.
    assert!(edit.can_remove_signature_field(id));
    edit.remove_signature_field(id);
    assert!(edit.has_queued() && edit.outbox.is_empty() && edit.unsaved());
    assert!(!edit.can_remove_signature_field(id), "asked for already");
    edit.ready(EditInfo {
        annots: session.annotations(),
        ..EditInfo::default()
    });
    assert!(!edit.can_remove_signature_field((8, 0)));
    assert!(edit.can_remove_signature_field(id));
    assert_eq!(edit.run_queued_ops(), Dropped::default());
    assert!(edit.has_outbox(), "one change on its way");
    assert!(!edit.can_remove_signature_field(id), "being removed");
    assert_eq!(edit.take_signature_removed(), None, "not before the answer");
    run(&mut edit, &mut session);
    assert_eq!(edit.take_signature_removed().as_deref(), Some("Approval"));
    assert_eq!(edit.take_signature_removed(), None);
    assert!(edit.comments().next().is_none(), "not a comment");
    assert!(edit.can_undo());
    // Unknown: nothing is sent, the refusal is remembered once.
    let mut other = DocEdit::default();
    other.ready(EditInfo::default());
    other.remove_signature_field(id);
    assert!(!other.has_outbox());
    assert!(other.take_signature_refused());
    assert!(!other.take_signature_refused());
}
