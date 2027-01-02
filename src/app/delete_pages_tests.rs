//! The Delete Pages window and its preview (#252), in the program that is drawn without a screen.

use super::*;
use crate::app::page_preview::{PagePreview, PreviewSource};
use crate::pdf::edit::{PageChange, PageOp, PageState, Reorganised};
use crate::pdf::service::CancelToken;
use crate::pdf::{Bitmap, RenderSpec};
use egui::accesskit::Role;

impl Harness {
    /// The command for the active document, drawn.
    fn open_delete(&mut self) {
        let ctx = self.ctx.clone();
        self.ctx.enable_accesskit();
        self.app.run_action(&ctx, Action::DeletePages);
        self.frames(2);
    }

    fn type_range(&mut self, text: &str) {
        self.app.delete_dlg.text = text.into();
        self.frames(2);
    }

    fn can_delete(&self) -> bool {
        self.node(&t!("delete.delete"), Role::Button).is_some()
    }

    fn preview_request(&self) -> Option<(RenderSpec, CancelToken)> {
        self.app.delete_dlg.preview.waiting().cloned()
    }

    fn picture(&mut self, spec: RenderSpec) {
        self.deliver(spec);
        self.frames(2);
    }

    /// The answer alone, without a frame.
    fn deliver(&mut self, spec: RenderSpec) {
        let bitmap = Bitmap {
            width: 2,
            height: 2,
            rgba: vec![0; 16],
        };
        let ctx = self.ctx.clone();
        self.app.thumb_rendered(&ctx, spec, Ok(bitmap));
    }

    /// The pages that wait to be deleted from the document.
    fn deleting(&mut self, name: &str) -> Option<Vec<usize>> {
        match self.doc(name).edit.queued_pages() {
            Some(PageOp::Delete { pages }) => Some(pages.clone()),
            None => None,
            Some(other) => panic!("{other:?}"),
        }
    }

    fn key(&mut self, key: egui::Key) {
        let found = self.node(&t!("delete.cancel"), Role::Button);
        let viewport = found.expect("the window").0;
        let event = egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        self.screen.borrow_mut().tool_events.push((viewport, event));
        self.frames(2);
    }
}

#[test]
fn cancel_and_esc_delete_nothing_and_drop_the_requests() {
    for esc in [false, true] {
        let mut h = Harness::new(&["a"]);
        h.open_delete();
        assert_eq!(h.app.delete_dlg.text, "1");
        let (spec, token) = h.preview_request().expect("the shown page");
        assert_eq!(spec.page, 0);
        if esc {
            h.key(egui::Key::Escape);
        } else {
            h.click("delete.cancel");
        }
        assert!(!h.app.delete_win.is_open());
        assert!(token.is_cancelled() && h.preview_request().is_none());
        assert_eq!(h.deleting("a"), None);
    }
}

#[test]
fn delete_takes_exactly_the_typed_pages() {
    for enter in [false, true] {
        let mut h = Harness::new(&["a"]);
        h.open_delete();
        for refused in ["", "x", "4", "1-3", "3,1-2"] {
            h.type_range(refused);
            assert!(
                !h.can_delete() && h.preview_request().is_none(),
                "{refused}"
            );
        }
        h.type_range("3,1,3");
        assert_eq!(h.preview_request().expect("a picture").0.page, 0);
        assert_eq!(h.deleting("a"), None);
        if enter {
            h.key(egui::Key::Enter);
        } else {
            h.click("delete.delete");
        }
        assert_eq!(h.deleting("a"), Some(vec![0, 2]));
        assert!(!h.app.delete_win.is_open());
    }
}

#[test]
fn changed_pages_are_previewed_anew_before_delete_works() {
    let mut h = Harness::new(&["a"]);
    h.open_delete();
    h.type_range("2");
    let (spec, _) = h.preview_request().expect("a picture");
    h.picture(spec);
    assert_eq!(h.app.delete_dlg.preview.pictures(), 1);
    h.type_range("3");
    let old = h.preview_request().expect("the next one").1;
    // A refused operation: asked again, nothing said.
    let id = h.doc("a").id;
    h.app.pages_answered(id, None);
    h.frames(2);
    assert_eq!(h.app.delete_dlg.preview.pictures(), 0);
    let (spec, _) = h.preview_request().expect("asked again");
    h.picture(spec);
    assert!(h.can_delete() && old.is_cancelled());
    h.type_range("2");
    let spec = h.preview_request().expect("page 2").0;
    h.picture(spec);
    assert_eq!(h.app.delete_dlg.preview.pictures(), 2);
    // The first page goes.
    let before = PageState::identity(3);
    let mut after = before.clone();
    after.order.remove(0);
    let done = Reorganised {
        from: vec![Some(1), Some(2)],
        sizes: vec![(300.0, 400.0); 2],
        annots: Vec::new(),
        labels: Vec::new(),
        label_ranges: Vec::new(),
        viewports: Default::default(),
        change: PageChange { before, after },
    };
    h.app.pages_answered(id, Some(&done));
    h.frames(2);
    assert_eq!(h.app.delete_dlg.preview.pictures(), 0, "no old pictures");
    assert!(!h.can_delete(), "the new preview is not there yet");
    h.key(egui::Key::Enter);
    assert_eq!(h.deleting("a"), None);
    let (spec, _) = h.preview_request().expect("asked again");
    h.picture(spec);
    h.click("delete.delete");
    assert_eq!(h.deleting("a"), Some(vec![1]));
}

#[test]
fn a_range_that_went_wrong_does_not_count_as_seen() {
    let mut h = Harness::new(&["a"]);
    h.open_delete();
    h.type_range("1, 3");
    let id = h.doc("a").id;
    // The first page goes: "3" is out of range now.
    let before = PageState::identity(3);
    let mut after = before.clone();
    after.order.remove(0);
    let done = Reorganised {
        from: vec![Some(1), Some(2)],
        sizes: vec![(300.0, 400.0); 2],
        annots: Vec::new(),
        labels: Vec::new(),
        label_ranges: Vec::new(),
        viewports: Default::default(),
        change: PageChange { before, after },
    };
    h.app.pages_answered(id, Some(&done));
    h.frames(3);
    h.type_range("1");
    assert!(!h.can_delete());
    h.key(egui::Key::Enter);
    assert_eq!(h.deleting("a"), None);
    let (spec, _) = h.preview_request().expect("a picture");
    h.picture(spec);
    assert!(h.can_delete());
}

#[test]
fn another_document_cannot_be_deleted_from() {
    let mut h = Harness::new(&["a", "b"]);
    h.open_delete();
    let (_, token) = h.preview_request().expect("a picture");
    let index = h.index("b");
    h.app.show_tab(index);
    h.frames(2);
    assert!(h.app.delete_win.is_open() && !h.can_delete());
    assert!(token.is_cancelled() && h.preview_request().is_none());
}

#[test]
fn the_preview_and_the_pane_each_get_their_answer() {
    let mut h = Harness::new(&["a"]);
    h.open_delete();
    let (spec, _) = h.preview_request().expect("a picture");
    let token = CancelToken::default();
    h.doc("a").pane.thumb_pending.insert(spec, token);
    h.deliver(spec);
    assert_eq!(h.app.delete_dlg.preview.pictures(), 1);
    assert!(h.doc("a").pane.thumb_pending.contains_key(&spec));
    h.deliver(spec);
    assert!(!h.doc("a").pane.thumb_pending.contains_key(&spec));
}

#[test]
fn a_document_without_a_tab_is_previewed() {
    let mut h = Harness::new(&["a"]);
    let mut preview = PagePreview::default();
    let ctx = h.ctx.clone();
    let size = |_| PageSize {
        width: 595.0,
        height: 842.0,
    };
    let source = PreviewSource {
        doc: 7,
        pages: &[0, 1],
        size: &size,
        revision: &|_| 0,
    };
    let draw = |preview: &mut PagePreview| {
        let output = ctx.run_ui(Default::default(), |ui| preview.ui(ui, &source));
        output.drop_without_applying_deltas();
    };
    draw(&mut preview);
    assert!(!preview.is_ready());
    preview.ask(|_| CancelToken::default());
    let spec = preview.waiting().expect("asked").0;
    assert_eq!((spec.doc, spec.page, preview.page()), (7, 0, Some(0)));
    h.app.delete_dlg.preview = preview;
    h.deliver(spec);
    let mut preview = std::mem::take(&mut h.app.delete_dlg.preview);
    draw(&mut preview);
    assert!(preview.is_ready() && preview.pictures() == 1);
    // The neighbour is next.
    preview.ask(|_| CancelToken::default());
    assert_eq!(preview.waiting().expect("asked").0.page, 1);
}
