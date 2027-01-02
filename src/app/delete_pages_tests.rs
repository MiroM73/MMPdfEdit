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

// The page menu (#255).

use crate::tools::ClickedPage;
use egui::accesskit::{ActionRequest, NodeId, TreeId};

const ROOT: WinId = WinId::ROOT;
const ONE: &str = "organize.delete_page";
const WINDOW: &str = "organize.delete";

impl Harness {
    /// The three pages of the active document, all in view.
    fn all_in_view(&mut self) {
        self.ctx.enable_accesskit();
        self.app.set_view_mode(ViewMode::Continuous);
        self.app.set_zoom_mode(ZoomMode::Percent(25.0));
        self.frames(3);
    }

    fn send_events(&mut self, id: WinId, events: Vec<egui::Event>) {
        self.screen.borrow_mut().events.insert(id, events);
        self.frame();
    }

    /// A point of the window where `page` is shown.
    fn point_on(&mut self, id: WinId, page: usize) -> egui::Pos2 {
        let x = self.seen(id, |d| d.view.view_rect.center().x);
        for y in (0..650).step_by(10) {
            let pos = pos2(x, y as f32);
            self.seen(id, |d| d.view.hover = None);
            self.send_events(id, vec![egui::Event::PointerMoved(pos)]);
            if self
                .seen(id, |d| d.view.hover)
                .is_some_and(|h| h.page == page)
            {
                return pos;
            }
        }
        panic!("page {page} is not in view");
    }

    fn right_click(&mut self, id: WinId, page: usize) {
        let pos = self.point_on(id, page);
        for pressed in [true, false] {
            let button = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.send_events(id, vec![button]);
        }
        self.frames(2);
    }

    /// An entry of the open page menu, and whether it works.
    fn entry(&self, id: WinId, key: &str) -> Option<(NodeId, bool)> {
        let label = t!(key);
        let screen = self.screen.borrow();
        let mut trees = screen.trees.iter().filter(|t| t.0 == id.viewport());
        trees.find_map(|(_, tree)| {
            let mut nodes = tree.nodes.iter();
            let found = nodes.find(|(_, n)| n.label() == Some(label.as_str()));
            found.map(|(node, n)| (*node, !n.is_disabled()))
        })
    }

    fn works(&self, id: WinId) -> [bool; 2] {
        [ONE, WINDOW].map(|key| self.entry(id, key).expect("the menu").1)
    }

    fn choose(&mut self, id: WinId, key: &str) {
        let (target_node, works) = self.entry(id, key).expect("the menu");
        assert!(works, "{key}");
        let press = egui::Event::AccessKitActionRequest(ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: TreeId::ROOT,
            target_node,
            data: None,
        });
        self.send_events(id, vec![press]);
        self.frames(2);
    }

    /// Someone else leaves the pages `order` (their numbers now).
    fn reorganise(&mut self, name: &str, order: &[usize]) {
        let doc = self.doc(name);
        let (id, count) = (doc.id, doc.pages.len());
        let before = PageState::identity(count);
        let mut after = before.clone();
        after.order = order.to_vec();
        let done = Reorganised {
            from: order.iter().copied().map(Some).collect(),
            sizes: vec![(300.0, 400.0); order.len()],
            annots: Vec::new(),
            labels: Vec::new(),
            label_ranges: Vec::new(),
            viewports: Default::default(),
            change: PageChange { before, after },
        };
        self.doc(name).edit.set_pages(done.change.after.clone());
        self.app.pages_answered(id, Some(&done));
        self.frames(2);
    }
}

#[test]
fn the_page_menu_deletes_the_clicked_page() {
    let mut h = Harness::new(&["a"]);
    h.all_in_view();
    h.doc("a").pane.selected.insert(1);
    h.right_click(ROOT, 2);
    assert_eq!(h.doc("a").view.current, 0);
    assert_eq!(h.works(ROOT), [true, true]);
    h.choose(ROOT, ONE);
    assert_eq!(h.deleting("a"), Some(vec![2]));
    assert!(!h.app.delete_win.is_open());
    assert!(h.entry(ROOT, ONE).is_none(), "the menu is closed");
}

#[test]
fn the_window_of_the_page_menu_has_the_clicked_page() {
    let mut h = Harness::new(&["a"]);
    h.all_in_view();
    h.doc("a").pane.selected.insert(0);
    h.right_click(ROOT, 1);
    h.choose(ROOT, WINDOW);
    assert!(h.app.delete_win.is_open());
    assert_eq!(h.app.delete_dlg.text, "2");
    assert_eq!(h.deleting("a"), None);
}

#[test]
fn the_entries_are_disabled_where_pages_cannot_be_deleted() {
    for case in ["one page", "forbidden", "read only", "printing"] {
        let mut h = Harness::new(&["a"]);
        h.all_in_view();
        match case {
            "one page" => h.doc("a").pages.truncate(1),
            "forbidden" => h.doc("a").edit.pages_allowed = false,
            "read only" => h.doc("a").edit.make_read_only(),
            _ => {
                h.app.open_print_dialog();
                h.app.print_dlg.printer = "none".into();
                h.frames(3);
                h.click("print.print");
                assert!(h.app.print_job.is_some());
            }
        }
        h.frames(2);
        h.right_click(ROOT, 0);
        assert_eq!(h.works(ROOT), [false, false], "{case}");
        // Nor does a click that was already on its way.
        let count = h.doc("a").pages.len();
        let clicked = ClickedPage {
            page: 0,
            slot: 0,
            count,
        };
        h.app.delete_clicked_page(clicked);
        h.app.open_delete_on(clicked);
        assert_eq!(h.deleting("a"), None, "{case}");
        assert!(!h.app.delete_win.is_open(), "{case}");
    }
}

#[test]
fn pages_that_changed_since_the_click_are_left_alone() {
    // The first page goes: the number of the middle one is another page then, that of the last one
    // is gone. A page moved: as many pages as before.
    for (page, order) in [(1, &[1, 2][..]), (2, &[1, 2]), (1, &[1, 0, 2])] {
        let mut h = Harness::new(&["a"]);
        h.all_in_view();
        h.right_click(ROOT, page);
        let clicked = ClickedPage {
            page,
            slot: h.doc("a").edit.slot_of(page),
            count: 3,
        };
        h.reorganise("a", order);
        assert_eq!(h.doc("a").pages.len(), order.len());
        assert_ne!(h.doc("a").edit.slot_of(1), 1);
        assert_eq!(h.works(ROOT), [false, false]);
        h.app.delete_clicked_page(clicked);
        h.app.open_delete_on(clicked);
        assert_eq!(h.deleting("a"), None);
        assert!(!h.app.delete_win.is_open());
    }
}

#[test]
fn each_view_of_a_document_has_its_own_clicked_page() {
    let mut h = Harness::new(&["a"]);
    h.all_in_view();
    let two = h.show_twice();
    h.all_in_view();
    h.focus(ROOT);
    h.right_click(ROOT, 1);
    h.focus(two);
    h.right_click(two, 2);
    h.choose(two, ONE);
    let deleting = h.seen(two, |d| d.edit.queued_pages().cloned());
    assert!(matches!(deleting, Some(PageOp::Delete { pages }) if pages == [2]));
    // The menu of the first window still means its own page.
    h.focus(ROOT);
    h.choose(ROOT, ONE);
    let deleting = h.seen(ROOT, |d| d.edit.queued_pages().cloned());
    assert!(matches!(deleting, Some(PageOp::Delete { pages }) if pages == [1]));
}
