//! What was typed or asked for is not lost: when a view of a document is left or closed (#130),
//! and when a change waits for the edit session.

use super::*;
use crate::editing::{CommentOp, Phase};
use crate::panes::OutlineState;
use crate::panes::bookmarks_edit::Rename;
use crate::pdf::edit::{EditError, EditInfo, Edited};

const OTHER_FILE: crate::pdf::edit::Stamp = Some((7, std::time::UNIX_EPOCH));

impl Harness {
    /// A text is being typed into a form field of the active document, before its session is there.
    fn type_text(&mut self) {
        let edit = &mut self.app.doc_mut().unwrap().edit;
        edit.begin_field(7, "text".into(), "Arial", Some(None));
        self.frames(2);
        assert!(self.typed());
    }

    /// A new name is being typed for a bookmark of the active document.
    fn rename_bookmark(&mut self) {
        let pane = &mut self.app.doc_mut().unwrap().pane;
        pane.outline = OutlineState::Loaded(vec![bookmark("old")]);
        pane.marks.rename = Some(Rename {
            id: 0,
            text: "new".into(),
            focus: false,
        });
    }

    fn typed(&mut self) -> bool {
        self.app.doc_mut().unwrap().edit.field_draft().is_some()
    }

    fn ready(&mut self, id: DocId) {
        let info = EditInfo {
            pages_allowed: true,
            ..EditInfo::default()
        };
        self.app.edit_ready(id, Ok(info));
    }

    /// The worker did the oldest change, which touched nothing.
    fn answer(&mut self, id: DocId) {
        let ctx = self.ctx.clone();
        let done = Edited {
            applied: Vec::new(),
            reorganised: None,
            pages: Vec::new(),
            meta: Vec::new(),
            imported: None,
            info: None,
            outline: None,
        };
        self.app.edit_answered(&ctx, id, Ok(done));
    }

    fn told(&self) -> &str {
        let told = self.app.status_info.as_ref();
        told.map_or("", |(text, _)| text)
    }
}

fn bookmark(title: &str) -> crate::pdf::OutlineItem {
    crate::pdf::OutlineItem {
        title: title.into(),
        page: Some(0),
        top: None,
        zoom: None,
        open: false,
        kept: false,
        children: Vec::new(),
    }
}

/// #130: the tab that is typed into is left, and the other window gets the document.
#[test]
fn a_text_is_taken_when_its_tab_is_left() {
    for turned in [false, true] {
        let mut h = Harness::new(&["a", "b"]);
        let two = h.show_twice();
        if turned {
            h.app.set_view_turn(Turn::R90);
        }
        h.focus(ROOT);
        h.type_text();
        h.rename_bookmark();
        h.app.show_tab(h.index("b"));
        h.frames(3);
        assert_eq!(h.names(ROOT), "a:1 b");
        let doc = h.app.in_window(two, |app| {
            let doc = app.doc_mut().unwrap();
            assert!(doc.edit.field_draft().is_none(), "still typed: {turned}");
            assert!(doc.edit.unsaved() && doc.edit.has_queued());
            assert!(doc.pane.marks.rename.is_none());
            assert!(doc.outline_queued.is_some(), "the name of the bookmark");
        });
        assert!(doc.is_some());
        assert_ne!(h.told(), t!("view.rotate.upright_to_type"));
    }
}

/// #130: a view is closed while its document is typed into in the other one, and the other way.
#[test]
fn closing_a_view_ends_the_typing_in_that_one_only() {
    for typed_is_closed in [false, true] {
        let mut h = Harness::new(&["a", "b"]);
        let two = h.show_twice();
        h.type_text();
        h.rename_bookmark();
        let index = h.active_in(if typed_is_closed { two } else { ROOT });
        h.app.request_close_tab(index);
        h.frames(2);
        let doc = h.doc("a");
        assert_eq!(doc.edit.field_draft().is_none(), typed_is_closed);
        assert_eq!(doc.outline_queued.is_some(), typed_is_closed);
        assert!(doc.edit.unsaved());
    }
}

/// #130: the document lives on, so do the dialogs that work with the document that is shown.
#[test]
fn a_dialog_about_the_shown_document_outlives_its_view() {
    let mut h = Harness::new(&["a", "b"]);
    let two = h.show_twice();
    h.focus(ROOT);
    h.app.open_optimise_dialog();
    h.frame();
    assert!(h.app.optimise_win.is_open() && h.app.optimise_win.doc().is_none());
    let index = h.active_in(ROOT);
    h.app.request_close_tab(index);
    h.frames(3);
    assert_eq!(h.strip(ROOT), "[b]");
    assert!(h.app.optimise_win.is_open(), "the document is shown still");
    assert_eq!(h.app.optimise_win.owner(), Some(two));

    // The view that is closed is not the one shown: the dialog is about the other tab.
    let mut h = Harness::new(&["a", "b"]);
    h.show_twice();
    h.focus(ROOT);
    h.app.show_tab(h.index("b"));
    h.app.open_optimise_dialog();
    h.frame();
    let tab = h.app.tabs.iter().position(|t| t.window == ROOT).unwrap();
    h.app.request_close_tab(tab);
    h.frames(3);
    assert!(h.app.optimise_win.is_open());
    assert_eq!(h.app.optimise_win.owner(), Some(ROOT));
}

/// A change of a list that was read from another file is dropped: Save and closing stop.
#[test]
fn a_dropped_change_stops_a_save_and_the_closing() {
    for shown in [true, false] {
        for (op, lost) in [(CommentOp::Delete(3), true), (CommentOp::Edit(3), false)] {
            let mut h = Harness::new(&["a", "b"]);
            let id = h.doc("a").id;
            h.doc("a").edit.restored = true;
            h.doc("a").edit.request(op, Some(OTHER_FILE));
            if !shown {
                h.app.show_tab(h.index("b"));
            }
            h.app.prepare_session(id);
            h.app.save(id);
            h.app.request_close_tab(h.index("a"));
            h.frame();
            assert!(h.app.saving.busy(id) && h.app.saving.closing.is_some());
            h.ready(id);
            assert_eq!(h.told(), t!("comments.changed"));
            assert_eq!(h.app.saving.busy(id), !lost);
            assert_eq!(h.app.saving.closing.is_none(), lost);
        }
    }
}

/// Everything asked for before the session was there is done, also in a tab that is not shown: an
/// operation on the pages waits until what goes before it is answered.
#[test]
fn a_page_operation_waits_for_an_import_in_any_tab() {
    let file = r#"<xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
        <text page="0" rect="10,10,30,30" name="a"/></annots></xfdf>"#;
    let items = crate::pdf::xfdf::read(file.as_bytes()).unwrap().items;
    for shown in [true, false] {
        let mut h = Harness::new(&["a", "b"]);
        let id = h.doc("a").id;
        let turn = PageOp::Rotate {
            pages: vec![0],
            quarters: 1,
        };
        assert!(h.doc("a").edit.request_pages(turn));
        h.doc("a").edit.import(items.clone());
        let requests = h.doc("a").edit.requests();
        if !shown {
            h.app.show_tab(h.index("b"));
        }
        h.frame();
        h.app.prepare_session(id);
        h.app.save(id);
        h.ready(id);
        h.doc("a").edit.take_outbox(|_| None);
        h.frame();
        let edit = &h.doc("a").edit;
        assert!(edit.has_outbox() && edit.unsaved(), "the pages wait");
        assert!(!edit.pages_pending());
        h.answer(id);
        let edit = &h.doc("a").edit;
        assert!(edit.pages_pending() && !edit.has_queued());
        assert_eq!(edit.requests(), requests);
        assert!(h.app.saving.busy(id), "the save waits for it");
    }
}

/// The session cannot be read: nothing of what waited is done.
#[test]
fn a_session_that_fails_stops_the_save() {
    let mut h = Harness::new(&["a", "b"]);
    let id = h.doc("a").id;
    h.type_text();
    h.app.save(id);
    h.frames(2);
    assert!(h.app.saving.busy(id) && h.doc("a").edit.phase == Phase::Preparing);
    h.app.edit_ready(id, Err(EditError::Damaged));
    assert!(!h.app.saving.busy(id));
}

/// #130: a file that turns out to be one that is open already shows the view of the window it was
/// opened in.
#[test]
fn another_name_of_a_file_shows_the_view_of_this_window() {
    let mut h = Harness::new(&["a", "b"]);
    let two = h.show_twice();
    let path = PathBuf::from("/other-name");
    let canonical = crate::app::document::path_key(&path);
    h.app.open_file_at(path.clone(), true, Some(2));
    h.frame();
    assert_eq!(h.names(two), "a:2 other-name");
    // Only now is it known that it is the same file.
    let holder = h.index("a");
    assert_eq!(h.app.tabs[holder].window, ROOT);
    h.app.tabs[holder].canonical = Some(canonical);
    let index = h.active_in(two);
    let id = h.app.tabs[index].opening.expect("being opened");
    h.app.document_opened(id, path, Ok(info(3)));
    h.frames(2);
    assert_eq!(h.names(two), "a:2");
    assert_eq!(h.app.win.id, two);
    assert_eq!(h.page(two), 2);
    assert_eq!(h.page(ROOT), 0, "the other window shows what it showed");
}

/// #130: both windows ask for the password, one of them gets the keys.
#[test]
fn the_password_is_typed_in_the_window_worked_with() {
    let mut h = Harness::new(&["a"]);
    let two = h.show_twice();
    let ctx = h.ctx.clone();
    let (spec, _) = h.requests()[0].clone();
    let failed = PdfError::Failed("broken".into());
    h.app.tile_rendered(&ctx, spec, Err(failed));
    let holder = holder_of(&h.app.tabs, 0);
    h.app.start_opening(holder);
    let id = h.app.tabs[holder].opening.expect("being opened");
    let path = h.app.tabs[holder].path.clone();
    h.app.document_opened(id, path, Err(PdfError::Password));
    h.frames(2);
    let text = egui::Event::Text("x".into());
    h.screen.borrow_mut().events.insert(two, vec![text]);
    h.frame();
    let holder = holder_of(&h.app.tabs, 0);
    let prompt = h.app.tabs[holder].password.as_ref().expect("a question");
    assert_eq!(prompt.input, "x");
}
