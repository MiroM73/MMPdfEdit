//! Allowed changes with a save and a reopen between them (#212), made by the edit session: nothing
//! the first save left in the file may count against the signature.

use super::*;
use crate::pdf::annot::StickyNote;

fn sample(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    std::fs::read(root.join("tests/signatures").join(name)).unwrap()
}

#[track_caller]
fn intact(bytes: &[u8], field: &str) {
    let report = verified(bytes);
    let report = of(&report, field);
    assert!(
        matches!(report.later, Later::Allowed | Later::NoChangeFound),
        "{:?} {:?} {:?}",
        report.later,
        report.changes,
        report.notes
    );
}

fn note(text: &str) -> Annot {
    Annot::Note(StickyNote {
        page: 0,
        rect: crate::pdf::text::TextRect {
            x0: 20.0,
            y0: 20.0,
            x1: 40.0,
            y1: 40.0,
        },
        color: [255, 200, 0],
        comment: text.into(),
        state: String::new(),
        parent: None,
    })
}

/// The note of the file, with what `change` makes of it; `None` deletes it.
fn note_changed(bytes: &[u8], change: Option<&str>) -> Vec<u8> {
    let mut session = session(bytes, None);
    let list = session.annotations();
    let found = list.iter().find(|l| matches!(l.annot, Annot::Note(_)));
    let listed = found.expect("a note");
    session.apply(Some(listed.key), change.map(note)).unwrap();
    whole(&mut session)
}

#[test]
fn a_field_filled_twice_leaves_the_signature_intact() {
    let once = fill(&sample("signed_locked_one.pdf"), "note", "ok").unwrap();
    intact(&once, "First");
    let twice = fill(&once, "note", "again").unwrap();
    intact(&twice, "First");
    assert_eq!(
        kinds(of(&verified(&twice), "First")),
        [ChangeKind::FormFill]
    );
    // Empty again, filled a third time, and the second person signs.
    let cleared = fill(&twice, "note", "").unwrap();
    intact(&cleared, "First");
    let thrice = fill(&cleared, "note", "done").unwrap();
    let signed = sign_field(&thrice, "Second").unwrap();
    intact(&signed, "First");
}

#[test]
fn a_comment_changed_or_deleted_after_a_save_leaves_the_signature_intact() {
    for file in [sample("signed_locked_one.pdf"), sample("signed_two.pdf")] {
        let name = entries(&file)[0].field.clone();
        let mut session = session(&file, None);
        session.apply(None, Some(note("first"))).unwrap();
        let once = whole(&mut session);
        intact(&once, &name);
        let changed = note_changed(&once, Some("second"));
        intact(&changed, &name);
        intact(&note_changed(&once, None), &name);
        intact(&note_changed(&changed, None), &name);
    }
}

/// The same in a file with cross-reference streams, whose updates have streams too.
#[test]
fn files_with_cross_reference_streams_are_compared_too() {
    use super::super::tests::{modern, xref_stream};
    let table = form(&["a", "b"], &[("S", None), ("T", None)]);
    // With and without object streams.
    for write in [xref_stream, modern] {
        let base = write(Document::load_mem(&table).unwrap());
        let once = sign_field(&base, "S").unwrap();
        let mut file = once;
        for value in ["x", "y", "z"] {
            file = fill(&file, "a", value).unwrap();
            intact(&file, "S");
        }
        let signed = sign_field(&file, "T").unwrap();
        intact(&signed, "S");
    }
}
