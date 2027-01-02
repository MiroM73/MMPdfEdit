//! Which document a dialog works with: its buttons are pressed as a screen reader does it.

use super::*;
use crate::ocr::{OcrLine, OcrPage, OcrWord};
use egui::accesskit::{Action, ActionRequest, NodeId, Role, TreeId};

impl Harness {
    /// The button (or the text) `label` of an open tool window.
    pub(super) fn node(&self, label: &str, role: Role) -> Option<(ViewportId, NodeId)> {
        let screen = self.screen.borrow();
        screen.trees.iter().find_map(|(viewport, tree)| {
            let main = NAMES.iter().any(|id| id.viewport() == *viewport);
            let named = |node: &egui::accesskit::Node| {
                node.role() == role && (node.label() == Some(label) || node.value() == Some(label))
            };
            let mut nodes = tree.nodes.iter();
            let node = nodes.find(|(_, node)| !main && named(node) && !node.is_disabled())?;
            Some((*viewport, node.0))
        })
    }

    pub(super) fn click(&mut self, key: &str) {
        self.ctx.enable_accesskit();
        self.frame();
        let label = t!(key);
        let found = self.node(&label, Role::Button);
        let (viewport, target_node) = found.unwrap_or_else(|| panic!("no button {label}"));
        let press = egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node,
            data: None,
        });
        let mut screen = self.screen.borrow_mut();
        screen.tool_events.push((viewport, press));
        drop(screen);
        self.frames(2);
    }

    /// The dialog says that it was opened for another document.
    fn refused(&self) -> bool {
        let text = t!("dialog.err.other_document");
        self.node(&text, Role::Label).is_some()
    }

    fn show(&mut self, name: &str) {
        let index = self.index(name);
        self.app.show_tab(index);
        self.frame();
    }

    /// Insert Pages for the active document, with a file chosen.
    fn open_insert(&mut self) {
        let file = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/signatures/stamped_document.pdf"
        );
        self.app.open_insert_dialog();
        self.app.insert_dlg.path = Some(file.into());
    }

    /// The documents with changes, once the file of the Insert window was read.
    fn changed(&mut self) -> String {
        let start = Instant::now();
        while self.app.insert_win.is_open() && !self.refused() {
            assert!(start.elapsed() < Duration::from_secs(60), "not inserted");
            std::thread::sleep(Duration::from_millis(5));
            self.frame();
        }
        let tabs = self.app.tabs.iter();
        let changed = tabs.filter(|t| t.doc.as_ref().is_some_and(|d| d.edit.unsaved()));
        changed.map(DocTab::name).collect()
    }
}

#[test]
fn insert_changes_the_document_it_was_opened_for() {
    // A click into another window.
    let mut h = Harness::new(&["a", "b"]);
    let id = h.in_new_window("b");
    h.focus(WinId::ROOT);
    h.open_insert();
    h.focus(id);
    h.click("insert.insert");
    assert_eq!(h.changed(), "a");

    // Its tab goes to a new window, then to one that is there.
    let mut h = Harness::new(&["a", "b", "c"]);
    h.open_insert();
    let one = h.in_new_window("a");
    assert_eq!(h.app.insert_win.owner(), Some(one));
    let index = h.index("a");
    h.app.move_tab_to_window(index, Some(WinId::ROOT));
    h.frame();
    // The window that lost its only tab is gone, the dialog is not.
    assert!(h.app.window(one).is_none() && h.app.insert_win.is_open());
    h.click("insert.insert");
    assert_eq!(h.changed(), "a");

    // Another tab of its window: nothing happens until its document is shown again.
    let mut h = Harness::new(&["a", "b"]);
    h.open_insert();
    h.show("b");
    h.click("insert.insert");
    assert!(h.refused());
    assert_eq!(h.changed(), "");
    h.show("a");
    h.click("insert.insert");
    assert_eq!(h.changed(), "a");
}

#[test]
fn export_draws_the_document_it_was_opened_for() {
    let exported = |h: &Harness| h.app.export_dlg.job_doc();
    let mut h = Harness::new(&["a", "b", "c"]);
    let (a, c) = (h.doc("a").id, h.doc("c").id);
    let id = h.in_new_window("b");
    h.focus(WinId::ROOT);
    h.app.open_export_dialog();
    h.focus(id);
    h.click("export.start");
    assert_eq!(exported(&h), Some(a));
    // A run goes with its document, and the command for another one does not take it over.
    let index = h.index("a");
    h.app.move_tab_to_window(index, Some(id));
    h.frame();
    assert_eq!(h.app.export_win.owner(), Some(id));
    h.focus(WinId::ROOT);
    h.app.open_export_dialog();
    h.frame();
    assert_eq!(h.app.export_win.owner(), Some(id));
    assert_eq!(exported(&h), Some(a));

    h.click("export.cancel");
    h.focus(WinId::ROOT);
    h.app.open_export_dialog();
    assert_eq!(h.app.export_win.owner(), Some(WinId::ROOT));
    h.show("c");
    h.click("export.start");
    assert_eq!(exported(&h), Some(c));
    h.app.export_win.close();
}

#[test]
fn a_dialog_refuses_another_document() {
    type Case = (fn(&mut App), &'static str);
    let cases: [Case; 6] = [
        (App::open_export_dialog, "export.start"),
        (App::open_word_dialog, "word.start"),
        (App::open_enhance_dialog, "enhance.start"),
        (App::open_security_dialog, "security.apply"),
        (
            |app| {
                app.open_replace_dialog();
                app.replace_dlg.path = Some("/other".into());
            },
            "replace.replace",
        ),
        (
            |app| {
                app.open_print_dialog();
                app.print_dlg.printer = "none".into();
            },
            "print.print",
        ),
    ];
    for (open, button) in cases {
        let mut h = Harness::new(&["a", "b"]);
        open(&mut h.app);
        h.show("b");
        h.click(button);
        assert!(h.refused(), "{button}");
        assert!(h.app.print_job.is_none());
        assert_eq!(h.changed(), "");
    }
}

#[test]
fn print_prints_the_document_it_was_opened_for() {
    let mut h = Harness::new(&["a", "b"]);
    let a = h.doc("a").id;
    h.app.open_print_dialog();
    h.app.print_dlg.printer = "none".into();
    let id = h.in_new_window("b");
    h.focus(id);
    h.click("print.print");
    assert_eq!(h.app.print_job.as_ref().map(|j| j.doc()), Some(a));
}

#[test]
fn replace_keeps_its_fields_while_it_reads() {
    let mut h = Harness::new(&["a", "b"]);
    h.app.open_replace_dialog();
    h.app.replace_dlg.target_text = "2".into();
    let doc = h.doc("a").id;
    let _reading = h.app.replace_dlg.pretend_reading(doc);
    let id = h.in_new_window("b");
    h.app.open_replace_dialog();
    assert_ne!(h.app.replace_win.owner(), Some(id));
    assert_eq!(h.app.replace_dlg.target_text, "2");
}

#[test]
fn a_dialog_works_with_the_window_it_was_opened_from() {
    let mut h = Harness::new(&["a", "b", "c"]);
    let id = h.in_new_window("b");
    h.focus(WinId::ROOT);
    // Those that end when another document is shown, and one that takes whatever is active.
    h.app.open_optimise_dialog();
    h.app.open_sanitize_dialog();
    h.app.open_insert_dialog();
    h.app.open_merge_dialog();
    h.app.preferences.open();
    h.frame();
    h.focus(id);
    h.frames(3);
    assert!(h.app.optimise_win.is_open() && h.app.sanitize_win.is_open());
    let ctx = h.ctx.clone();
    assert_eq!(h.app.insert_win.owner(), Some(WinId::ROOT));
    h.app.cfg.separate_windows = false;
    let hosted = |app: &mut App, w| app.in_window(w, |app| app.hosts(&ctx, &app.insert_win));
    assert_eq!(hosted(&mut h.app, WinId::ROOT), Some(true));
    assert_eq!(hosted(&mut h.app, id), Some(false));
    assert!(h.app.hosts(&ctx, &h.app.preferences));
    h.app.cfg.separate_windows = true;

    // Another tab of its own window ends them, as before.
    let index = h.index("c");
    h.app.in_window(WinId::ROOT, |app| app.show_tab(index));
    h.frames(2);
    assert!(!h.app.optimise_win.is_open() && !h.app.sanitize_win.is_open());
    assert!(h.app.insert_win.is_open());

    // The first window closes: its dialogs end, those of the one that takes its place stay.
    h.app.open_number_dialog();
    assert_eq!(h.app.number_win.owner(), Some(id));
    h.close(WinId::ROOT);
    h.frames(2);
    assert!(h.app.windows.single());
    assert!(!h.app.insert_win.is_open());
    assert!(h.app.number_win.is_open());
    assert_eq!(h.app.number_win.owner(), Some(WinId::ROOT));
    assert!(
        h.app.merge_win.is_open(),
        "it has a list of files of its own"
    );
    assert!(h.app.preferences.is_open());
}

#[test]
fn an_embedded_dialog_is_inside_its_window() {
    let mut h = Harness::new(&["a", "b"]);
    h.app.cfg.separate_windows = false;
    let id = h.in_new_window("b");
    h.app.open_insert_dialog();
    h.frames(2);
    h.focus(WinId::ROOT);
    h.press(WinId::ROOT, egui::Key::Escape);
    h.frame();
    assert!(h.app.insert_win.is_open(), "Esc of the other window");
    h.press(id, egui::Key::Escape);
    h.frame();
    assert!(!h.app.insert_win.is_open());
}

#[test]
fn enter_is_that_of_the_window_of_the_dialog() {
    let mut h = Harness::new(&["a", "b"]);
    let id = h.in_new_window("b");
    h.press(id, egui::Key::Enter);
    assert!(h.app.window(id).unwrap().enter);
    assert!(!h.app.window(WinId::ROOT).unwrap().enter);
    h.frame();
    assert!(!h.app.window(id).unwrap().enter);
}

#[test]
fn work_for_a_document_does_not_need_it_shown() {
    let mut h = Harness::new(&["a", "b", "c"]);
    h.in_new_window("c");
    let doc = h.doc("b").id;
    let seen = h
        .app
        .with_doc(doc, |app| (app.win.id, app.active_tab().map(DocTab::name)));
    assert_eq!(seen, Some((WinId::ROOT, Some("b".into()))));
    assert_eq!(h.strip(WinId::ROOT), "[a]b");
    assert_eq!(h.app.active_tab().map(DocTab::name).as_deref(), Some("c"));
    assert_eq!(h.app.with_doc(7, |_| ()), None);
}

#[test]
fn a_tab_that_was_not_shown_takes_only_its_own_dialogs() {
    let mut h = Harness::new(&["a", "b", "c"]);
    h.app.open_export_dialog();
    h.app.open_split_dialog();
    h.show("b");
    let id = h.in_new_window("a");
    assert_eq!(h.app.export_win.owner(), Some(id), "opened for it");
    assert_eq!(
        h.app.split_win.owner(),
        Some(WinId::ROOT),
        "it follows what is shown"
    );
}

#[test]
fn entries_survive_the_move_of_the_document() {
    let mut h = Harness::new(&["a", "b"]);
    h.app.open_optimise_dialog();
    h.app.open_sanitize_dialog();
    h.app.open_number_dialog();
    let id = h.in_new_window("a");
    h.frames(2);
    for window in [&h.app.optimise_win, &h.app.sanitize_win, &h.app.number_win] {
        assert!(window.is_open());
        assert_eq!(window.owner(), Some(id));
    }
}

#[test]
fn recognised_text_is_of_the_document_that_was_read() {
    let mut h = Harness::new(&["a", "b", "c"]);
    // Not by the command, which asks the system for its languages: Windows wants the thread that
    // did it first to live on, and that of a test does not.
    let here = h.app.here();
    h.app.ocr_win.open_for(here, false);
    let doc = h.doc("a").id;
    h.show("b");
    let id = h.in_new_window("c");
    h.focus(id);
    let word = OcrWord {
        text: "read".into(),
        x: 0.0,
        y: 0.0,
        w: 9.0,
        h: 9.0,
    };
    let page = OcrPage {
        lines: vec![OcrLine { words: vec![word] }],
        ..Default::default()
    };
    let _engine = h.app.pretend_ocr(doc, 3, page);
    h.frame();
    assert!(!h.app.ocr_dlg.running() && !h.app.ocr_win.is_open());
    let told = h.app.status_info.as_ref().map(|(text, _)| text.clone());
    assert_eq!(told, Some(t!("ocr.copied", count = 1)));
    let place = h.app.with_doc(doc, |app| app.ocr_text_place());
    let (folder, name) = place.unwrap();
    assert_eq!((folder, name.as_str()), (Some("/".into()), "a.txt"));
    assert_eq!(h.strip(WinId::ROOT), "a[b]");
}
