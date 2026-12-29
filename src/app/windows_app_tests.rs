//! The program with several main windows, drawn without a screen: a renderer of the test runs the
//! immediate viewports the way eframe does (an input of its own for every window). No file of the
//! user is read or written (`save_config` writes nothing in tests, `App::with` has no session).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::*;
use crate::app::document::DocView;
use crate::pdf::PageSize;
use crate::pdf::backend::PdfiumBackend;
use crate::view::{ViewMode, ZoomMode};
use egui::{Rect, ViewportCommand as Cmd, ViewportId, pos2, vec2};

#[path = "windows_session_tests.rs"]
mod session_tests;

/// The OS windows of the test.
#[derive(Default)]
struct Screen {
    /// The input every window gets in its next frame, by its name.
    events: BTreeMap<WinId, Vec<egui::Event>>,
    /// × of these windows was pressed. As in eframe the event stays until the window is drawn.
    closing: Vec<WinId>,
    minimized: Vec<WinId>,
    focused: Option<WinId>,
    /// The viewports drawn in the last frame.
    drawn: Vec<ViewportId>,
    /// Inner rectangle and scale of a window; without an entry it is where all the others are.
    places: BTreeMap<WinId, (Rect, f32)>,
    maximized: Option<WinId>,
    /// The main windows there are.
    windows: Vec<WinId>,
}

const NAMES: [WinId; 4] = [WinId::ROOT, WinId(1), WinId(2), WinId(3)];

impl Screen {
    fn input(&mut self, viewport: ViewportId) -> egui::RawInput {
        let usual = Rect::from_min_size(pos2(100.0, 100.0), vec2(1000.0, 650.0));
        let place = |id: &WinId| self.places.get(id).copied().unwrap_or((usual, 1.0));
        let mut viewports: egui::ViewportIdMap<_> = NAMES
            .iter()
            .filter(|id| self.windows.contains(id) || id.viewport() == viewport)
            .map(|id| {
                let (rect, scale) = place(id);
                let mut info = egui::ViewportInfo {
                    native_pixels_per_point: Some(scale),
                    maximized: Some(self.maximized == Some(*id)),
                    focused: Some(self.focused == Some(*id)),
                    inner_rect: Some(rect),
                    outer_rect: Some(rect.expand(8.0)),
                    monitor_size: Some(vec2(1920.0, 1080.0)),
                    ..Default::default()
                };
                info.minimized = Some(self.minimized.contains(id));
                info.occluded = Some(false);
                if self.closing.contains(id) {
                    info.events.push(egui::ViewportEvent::Close);
                }
                (id.viewport(), info)
            })
            .collect();
        // A tool window.
        viewports.entry(viewport).or_default();
        let name = NAMES.iter().find(|id| id.viewport() == viewport);
        let rect = name.map_or(usual, |id| place(id).0);
        self.closing
            .retain(|id| *id == WinId::ROOT || Some(id) != name);
        let events = name.and_then(|id| self.events.remove(id));
        self.drawn.push(viewport);
        egui::RawInput {
            viewport_id: viewport,
            viewports,
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), rect.size())),
            events: events.unwrap_or_default(),
            focused: name.copied() == self.focused,
            ..Default::default()
        }
    }
}

struct Harness {
    app: App,
    ctx: egui::Context,
    screen: Rc<RefCell<Screen>>,
    /// The commands for the first window in the last frame.
    commands: Vec<Cmd>,
    /// Those for the other ones.
    others: Vec<(ViewportId, Cmd)>,
    /// egui runs the next frame twice.
    twice: bool,
    /// Holds the worker back.
    _worker: std::sync::mpsc::Sender<()>,
}

impl Harness {
    /// The first window with a document per name; a name in capitals has unsaved changes.
    fn new(names: &[&str]) -> Self {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let screen = Rc::new(RefCell::new(Screen {
            focused: Some(WinId::ROOT),
            ..Default::default()
        }));
        let windows = screen.clone();
        egui::Context::set_immediate_viewport_renderer(move |ctx, mut shown| {
            let input = windows.borrow_mut().input(shown.ids.this);
            let output = ctx.run_ui(input, |ui| (shown.viewport_ui_cb)(ui));
            output.drop_without_applying_deltas();
        });
        let cfg = Config {
            recovery: false,
            ..Default::default()
        };
        // The worker answers nothing as long as the test runs: an answer would come in any frame.
        let (worker, wait) = std::sync::mpsc::channel::<()>();
        let make = move || {
            let _ = wait.recv();
            Err(PdfError::Cancelled)
        };
        let pdf = PdfService::start::<PdfiumBackend>(make, || {});
        let places = placesync::PlacesState::unsaved();
        let mut app = App::with(&ctx, cfg, "en".into(), pdf, places);
        for (i, name) in names.iter().enumerate() {
            let zoom = ZoomMode::FitWidth;
            let mut tab = DocTab::new(format!("/{name}").into(), zoom, ViewMode::Single, 0);
            let page = PageSize {
                width: 300.0,
                height: 400.0,
            };
            let mut doc = DocView::new(1000 + i as DocId, vec![page; 3], zoom, 1 << 20, 1 << 20);
            doc.edit.restored = name.chars().all(char::is_uppercase);
            tab.doc = Some(doc);
            app.push_tab(tab);
        }
        let mut harness = Self {
            app,
            ctx,
            screen,
            commands: Vec::new(),
            others: Vec::new(),
            twice: false,
            _worker: worker,
        };
        harness.frame();
        harness
    }

    fn frame(&mut self) {
        let input = {
            let mut screen = self.screen.borrow_mut();
            screen.drawn.clear();
            screen.windows = self.app.window_ids();
            screen.input(ViewportId::ROOT)
        };
        let app = &mut self.app;
        let mut frame = eframe::Frame::_new_kittest();
        let mut twice = std::mem::take(&mut self.twice);
        // eframe runs no `ui` while nothing of the program is shown.
        let hidden = |v: &egui::ViewportInfo| v.minimized == Some(true);
        let windows = app.window_ids();
        let nothing_shown = windows
            .iter()
            .all(|id| hidden(&input.viewports[&id.viewport()]));
        let commands: Vec<(ViewportId, Vec<Cmd>)> = if nothing_shown {
            let output = self
                .ctx
                .run_logic(&input, |ctx| eframe::App::logic(app, ctx, &mut frame));
            output.viewport_commands.into_iter().collect()
        } else {
            let mut output = self.ctx.run_ui(input, |ui| {
                if std::mem::take(&mut twice) {
                    ui.ctx().request_discard("test");
                }
                eframe::App::logic(app, ui.ctx(), &mut frame);
                eframe::App::ui(app, ui, &mut frame);
            });
            let commands = std::mem::take(&mut output.viewport_output);
            output.drop_without_applying_deltas();
            let commands = commands.into_iter();
            commands.map(|(id, v)| (id, v.commands)).collect()
        };
        self.commands.clear();
        self.others.clear();
        for (id, commands) in commands {
            if id == ViewportId::ROOT {
                self.commands = commands;
            } else {
                self.others.extend(commands.into_iter().map(|c| (id, c)));
            }
        }
        let mut screen = self.screen.borrow_mut();
        screen.closing.retain(|id| *id != WinId::ROOT);
        drop(screen);
        // The current window is the focused one whenever nothing is drawn.
        assert_eq!(self.app.win.id, self.app.windows.focused);
        assert!(!self.app.windows.drawing);
        // Every tab is in a window that exists, and the active ones are of their window.
        for tab in &self.app.tabs {
            assert!(self.app.window(tab.window).is_some(), "{}", tab.name());
        }
        for w in self.app.all_windows() {
            let shown = w.tab(&self.app.tabs).map(|t| t.window);
            assert!(shown.is_none_or(|id| id == w.id));
        }
    }

    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            self.frame();
        }
    }

    fn index(&self, name: &str) -> usize {
        let at = self.app.tabs.iter().position(|t| t.name() == name);
        at.unwrap_or_else(|| panic!("no tab {name}"))
    }

    /// Moves a tab into a new window; the system gives that one the focus.
    fn in_new_window(&mut self, name: &str) -> WinId {
        let index = self.index(name);
        self.app.move_tab_to_window(index, None);
        self.frame();
        let id = self.app.tabs[self.index(name)].window;
        self.focus(id);
        id
    }

    fn focus(&mut self, id: WinId) {
        self.screen.borrow_mut().focused = Some(id);
        self.frame();
        assert_eq!(self.app.windows.focused, id);
    }

    fn close(&mut self, id: WinId) {
        self.close_all(&[id]);
    }

    /// The requests come before one frame.
    fn close_all(&mut self, ids: &[WinId]) {
        self.screen.borrow_mut().closing.extend(ids);
        self.frame();
    }

    fn doc(&mut self, name: &str) -> &mut DocView {
        let index = self.index(name);
        self.app.tabs[index].doc.as_mut().expect("a document")
    }

    fn press(&mut self, id: WinId, key: egui::Key) {
        let event = egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        self.screen.borrow_mut().events.insert(id, vec![event]);
        self.frame();
    }

    /// The tabs of a window, the active one in brackets.
    fn strip(&self, id: WinId) -> String {
        let Some(window) = self.app.window(id) else {
            return "-".into();
        };
        let own = tabs_of(&self.app.tabs, id).into_iter();
        own.map(|i| {
            let tab = &self.app.tabs[i];
            match window.active == Some(tab.key) {
                true => format!("[{}]", tab.name()),
                false => tab.name(),
            }
        })
        .collect()
    }

    fn drawn(&self, id: WinId) -> bool {
        self.screen.borrow().drawn.contains(&id.viewport())
    }

    /// The document the question about unsaved changes is about.
    fn asked(&self) -> Option<String> {
        let id = self.app.saving.closing.as_ref()?.asking?;
        Some(self.app.tabs[self.app.tab_of(id)?].name())
    }

    fn discard(&mut self) {
        self.give_up();
        self.frames(2);
    }

    fn give_up(&mut self) {
        let closing = self.app.saving.closing.as_ref().expect("a question");
        let asked = closing.asking.expect("a document");
        self.app.give_up(asked);
    }
}

#[test]
fn a_tab_goes_to_a_window_of_its_own_and_back() {
    let mut h = Harness::new(&["a", "b", "c"]);
    let id = h.in_new_window("b");
    assert_eq!(
        (h.strip(WinId::ROOT), h.strip(id)),
        ("[a]c".into(), "[b]".into())
    );
    assert!(h.drawn(WinId::ROOT) && h.drawn(id));
    // The only tab of a window cannot have a new one.
    let index = h.index("b");
    h.app.move_tab_to_window(index, None);
    h.frame();
    assert_eq!(h.app.window_ids(), [WinId::ROOT, id]);

    h.app.move_tab_to_window(index, Some(WinId::ROOT));
    h.frames(2);
    assert_eq!(h.strip(WinId::ROOT), "ac[b]");
    assert!(h.app.windows.single());
    assert!(!h.drawn(id), "its window is not shown any more");
}

#[test]
fn a_new_tab_opens_in_the_focused_window_and_an_open_file_where_it_is() {
    let mut h = Harness::new(&["a", "b", "c"]);
    let id = h.in_new_window("c");
    h.app.open_file_at("/d".into(), true, None);
    h.frame();
    assert_eq!(h.strip(id), "c[d]");
    // `b` is open in the first window: it is shown there, and that window comes to the front.
    h.app.open_file_at("/b".into(), true, None);
    assert_eq!(
        h.app.win.id,
        WinId::ROOT,
        "at once, the caller goes on with it"
    );
    h.screen.borrow_mut().focused = Some(WinId::ROOT);
    h.frame();
    assert_eq!(
        (h.strip(WinId::ROOT), h.strip(id)),
        ("a[b]".into(), "c[d]".into())
    );
    assert!(h.commands.contains(&Cmd::Focus));
}

#[test]
fn ctrl_tab_and_closing_stay_in_the_window() {
    let mut h = Harness::new(&["a", "b", "c", "d"]);
    let id = h.in_new_window("b");
    let index = h.index("d");
    h.app.move_tab_to_window(index, Some(id));
    h.frame();
    assert_eq!(
        (h.strip(WinId::ROOT), h.strip(id)),
        ("[a]c".into(), "b[d]".into())
    );
    h.app.switch_tab(true);
    assert_eq!(h.strip(id), "[b]d");
    assert_eq!(h.app.command_state().tab_count, 2);
    let index = h.index("b");
    h.app.close_tab(index);
    h.frame();
    assert_eq!(
        (h.strip(WinId::ROOT), h.strip(id)),
        ("[a]c".into(), "[d]".into())
    );
    // The last one: the window goes.
    let index = h.index("d");
    h.app.request_close_tab(index);
    h.screen.borrow_mut().focused = Some(WinId::ROOT);
    h.frames(2);
    assert!(h.app.windows.single() && !h.drawn(id));
    assert_eq!(h.strip(WinId::ROOT), "[a]c");
}

#[test]
fn closing_a_further_window_asks_about_its_documents_only() {
    let mut h = Harness::new(&["A", "b", "C", "D"]);
    let id = h.in_new_window("b");
    for name in ["C", "D"] {
        let index = h.index(name);
        h.app.move_tab_to_window(index, Some(id));
        h.frame();
    }
    let index = h.index("b");
    h.app.activate_tab(index);
    let before = h.strip(id);
    assert_eq!(before, "[b]CD");
    h.close(id);
    h.frame();
    assert_eq!(h.asked().as_deref(), Some("C"));
    assert_eq!(h.strip(id), "b[C]D", "the document asked about is shown");
    h.discard();
    assert_eq!(h.asked().as_deref(), Some("D"));
    // Cancel: everything is as it was, also what was given up before.
    h.app.cancel_closing();
    h.frame();
    assert_eq!(h.strip(id), before);
    assert_eq!(h.strip(WinId::ROOT), "[A]");

    h.close(id);
    h.frame();
    h.discard();
    h.discard();
    assert_eq!(
        (h.strip(WinId::ROOT), h.strip(id)),
        ("[A]".into(), "-".into())
    );
    assert!(!h.commands.contains(&Cmd::Close), "the program goes on");
}

#[test]
fn another_window_takes_the_place_of_the_first_one() {
    let mut h = Harness::new(&["a", "B", "C"]);
    let id = h.in_new_window("C");
    h.app.win.find_input = "text".into();
    h.focus(WinId::ROOT);
    h.close(WinId::ROOT);
    assert!(
        h.commands.contains(&Cmd::CancelClose),
        "the root never ends here"
    );
    h.frame();
    assert_eq!(h.asked().as_deref(), Some("B"), "C is in the other window");
    h.discard();
    assert_eq!(h.strip(WinId::ROOT), "[C]");
    assert_eq!(h.app.win.find_input, "text", "with its state");
    assert!(h.app.windows.single() && !h.drawn(id));
    assert!(
        !h.app
            .saving
            .closing
            .as_ref()
            .is_some_and(|c| c.asking.is_some())
    );
    // The last window: closing it is the end of the program, and asks.
    h.close(WinId::ROOT);
    h.frame();
    assert_eq!(h.asked().as_deref(), Some("C"));
    h.give_up();
    h.frame();
    assert!(h.commands.contains(&Cmd::Close));
}

#[test]
fn exit_asks_about_every_window() {
    let mut h = Harness::new(&["a", "B", "C"]);
    let id = h.in_new_window("C");
    let ctx = h.ctx.clone();
    h.app.request_exit(&ctx);
    h.frame();
    let mut asked = vec![h.asked().unwrap()];
    h.discard();
    asked.push(h.asked().unwrap());
    assert_eq!(asked, ["B", "C"]);
    assert!(h.drawn(WinId::ROOT) && h.drawn(id), "nothing closed yet");
    h.give_up();
    h.frame();
    assert!(h.commands.contains(&Cmd::Close));
    assert_eq!(h.app.tabs.len(), 3, "the session keeps the tabs");
}

/// With *Open windows separately* off the tool windows are drawn in the focused main window: their
/// Esc is read there and nowhere else.
#[test]
fn embedded_tool_windows_belong_to_the_focused_window() {
    let mut h = Harness::new(&["a", "b"]);
    h.app.cfg.separate_windows = false;
    let id = h.in_new_window("b");
    h.app.about.open();
    h.frames(2);
    h.press(WinId::ROOT, egui::Key::Escape);
    assert!(h.app.about.is_open(), "Esc of the other window");
    h.press(id, egui::Key::Escape);
    h.frame();
    assert!(!h.app.about.is_open());
}

#[test]
fn a_tool_window_with_the_focus_keeps_the_window_it_works_with() {
    let mut h = Harness::new(&["a", "b"]);
    let id = h.in_new_window("b");
    h.screen.borrow_mut().focused = None;
    h.frames(2);
    assert_eq!(h.app.windows.focused, id);
    assert_eq!(h.app.active_tab().map(DocTab::name).as_deref(), Some("b"));
}

#[test]
fn full_screen_is_of_one_window() {
    let mut h = Harness::new(&["a", "b"]);
    let id = h.in_new_window("b");
    let ctx = h.ctx.clone();
    h.app.toggle_presentation(&ctx);
    h.frames(2);
    assert!(h.app.window(id).unwrap().full_screen.is_some());
    assert!(h.app.window(WinId::ROOT).unwrap().full_screen.is_none());
    assert!(!h.commands.iter().any(|c| matches!(c, Cmd::Fullscreen(_))));
    h.press(WinId::ROOT, egui::Key::Escape);
    assert!(h.app.window(id).unwrap().full_screen.is_some());
    h.press(id, egui::Key::Escape);
    assert!(h.app.window(id).unwrap().full_screen.is_none());
}

#[test]
fn the_find_bar_of_a_window_leaves_the_hits_of_the_others() {
    let mut h = Harness::new(&["a", "b", "c"]);
    let id = h.in_new_window("c");
    let search = |app: &mut App| {
        app.win.find_input = "word".into();
        app.open_find();
        app.start_find();
    };
    let searched = |h: &Harness| -> String {
        let docs = h.app.tabs.iter().filter(|t| {
            let doc = t.doc.as_ref();
            doc.is_some_and(|d| d.find.matcher.is_some())
        });
        docs.map(DocTab::name).collect()
    };
    search(&mut h.app);
    h.app.in_window(WinId::ROOT, search);
    assert_eq!(searched(&h), "ac");
    h.app.close_find();
    assert_eq!(searched(&h), "a");

    // In all documents: the search goes over both windows, and ends with the window it is of.
    h.app.cfg.find_scope = FindScope::AllOpen;
    search(&mut h.app);
    assert_eq!(h.app.find_all.total, 3);
    assert_eq!(h.app.find_all.by, id);
    h.app.in_window(WinId::ROOT, App::close_find);
    assert!(
        h.app.find_all.started,
        "it is not the search of that window"
    );
    assert_eq!(h.app.find_all.total, 1);
    h.app.close_find();
    assert!(!h.app.find_all.started);
    assert_eq!(searched(&h), "");
}

/// A frame asked for by nobody would keep the processor busy.
#[test]
fn a_second_window_at_rest_asks_for_no_frames() {
    let mut h = Harness::new(&["a", "b"]);
    h.in_new_window("b");
    let ctx = h.ctx.clone();
    let mut quiet = 0;
    for _ in 0..200 {
        // It goes after a few seconds, which is asked for.
        h.app.status_info = None;
        h.frame();
        quiet = if ctx.has_requested_repaint() {
            0
        } else {
            quiet + 1
        };
    }
    assert!(quiet > 20, "{:?}", ctx.repaint_causes());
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
fn windows_closed_together_are_asked_about_once() {
    let mut h = Harness::new(&["A", "b", "C"]);
    let b = h.in_new_window("b");
    h.focus(WinId::ROOT);
    let c = h.in_new_window("C");
    h.close_all(&[WinId::ROOT, c]);
    h.frame();
    let mut asked = vec![h.asked().unwrap()];
    assert!(h.drawn(WinId::ROOT) && h.drawn(c), "nothing closed yet");
    h.discard();
    asked.push(h.asked().unwrap());
    assert_eq!(asked, ["A", "C"]);
    h.give_up();
    h.frames(2);
    assert!(h.app.windows.single() && !h.drawn(b) && !h.drawn(c));
    assert_eq!(h.strip(WinId::ROOT), "[b]");
    assert!(!h.commands.contains(&Cmd::Close));
}

#[test]
fn a_frame_run_twice_closes_one_window() {
    let mut h = Harness::new(&["a", "B"]);
    h.in_new_window("B");
    h.twice = true;
    h.close(WinId::ROOT);
    assert!(h.commands.contains(&Cmd::CancelClose));
    h.frames(2);
    assert_eq!(h.strip(WinId::ROOT), "[B]");
    assert_eq!(h.asked(), None, "the one that stays is not to close");
}

#[test]
fn closing_all_windows_is_the_end_of_the_program() {
    let mut h = Harness::new(&["a", "b"]);
    let id = h.in_new_window("b");
    h.close_all(&[WinId::ROOT, id]);
    assert!(
        !h.commands.contains(&Cmd::CancelClose),
        "the root may close"
    );
    assert_eq!(h.app.tabs.len(), 2, "the session keeps the tabs");

    let mut h = Harness::new(&["a", "B"]);
    let id = h.in_new_window("B");
    // The second request comes while the question of the first one is open.
    h.close(id);
    h.frame();
    assert_eq!(h.asked().as_deref(), Some("B"));
    h.close(WinId::ROOT);
    assert!(h.commands.contains(&Cmd::CancelClose));
    h.give_up();
    h.frame();
    assert!(h.commands.contains(&Cmd::Close));
    assert_eq!(h.app.tabs.len(), 2);
}

#[test]
fn a_minimized_window_closes_too() {
    let mut h = Harness::new(&["a", "b", "C"]);
    let b = h.in_new_window("b");
    h.focus(WinId::ROOT);
    let c = h.in_new_window("C");
    h.screen.borrow_mut().minimized = vec![WinId::ROOT, b, c];
    h.close(b);
    assert!(h.app.window(b).is_none());
    // Its OS window ends in `ui`, which has to be asked for.
    assert!(h.commands.contains(&Cmd::RequestPaintWhileHidden));
    h.close(c);
    let restored = (c.viewport(), Cmd::Minimized(false));
    assert!(h.others.contains(&restored), "for the question");
    // The event is still in the input: it is not asked for again.
    h.others.clear();
    h.frame();
    assert!(!h.others.contains(&restored));
    h.screen.borrow_mut().minimized = vec![WinId::ROOT];
    h.frames(2);
    assert_eq!(h.asked().as_deref(), Some("C"));
    // The worker wakes the window that is shown.
    assert_eq!(h.app.windows.wake.load(Ordering::Relaxed), c.0);
    h.screen.borrow_mut().minimized.clear();
    h.frame();
    assert_eq!(h.app.windows.wake.load(Ordering::Relaxed), WinId::ROOT.0);
}

#[test]
fn a_change_after_dont_save_is_asked_about_again() {
    let mut h = Harness::new(&["A", "B", "c"]);
    let id = h.in_new_window("A");
    let index = h.index("B");
    h.app.move_tab_to_window(index, Some(id));
    h.frame();
    h.close(id);
    h.frame();
    let first = h.asked().unwrap();
    h.discard();
    let second = h.asked().unwrap();
    assert_ne!(first, second);
    // As when the worker answered a change.
    h.doc(&first).edit.revision += 1;
    h.frame();
    assert_eq!(h.asked().as_ref(), Some(&second), "one after the other");
    h.discard();
    assert_eq!(h.asked().as_ref(), Some(&first));
    h.discard();
    assert_eq!(h.strip(id), "-");
}

#[test]
fn a_window_waits_for_a_save_and_a_move_of_its_files() {
    let mut h = Harness::new(&["a", "b"]);
    let id = h.in_new_window("b");
    let doc = h.doc("b").id;
    let saved = h.app.pretend_saving(doc);
    h.close(id);
    h.frames(2);
    assert_eq!(h.strip(id), "[b]", "the file is being written");
    assert_eq!(h.asked(), None);
    let index = h.index("b");
    h.app.tabs[index].relocating = true;
    saved.send(Ok(None)).unwrap();
    h.frames(2);
    assert_eq!(h.strip(id), "[b]", "the file is being moved");
    h.app.tabs[index].relocating = false;
    h.frames(2);
    assert_eq!(h.strip(id), "-");
}

#[test]
fn closing_a_tab_does_not_take_the_place_of_a_question() {
    let mut h = Harness::new(&["A", "b", "C"]);
    let id = h.in_new_window("C");
    h.close(id);
    h.frame();
    let index = h.index("A");
    h.app.request_close_tab(index);
    h.frame();
    assert_eq!(h.asked().as_deref(), Some("C"));
    assert_eq!(h.strip(WinId::ROOT), "[A]b");
    assert!(h.app.status_info.is_some());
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
fn a_find_bar_does_not_show_the_search_of_another_window() {
    let mut h = Harness::new(&["a", "b"]);
    h.in_new_window("b");
    h.app.cfg.find_scope = FindScope::AllOpen;
    h.app.win.find_input = "word".into();
    h.app.open_find();
    h.app.start_find();
    assert!(h.app.finds_in_all());
    let other = h.app.in_window(WinId::ROOT, |app| app.finds_in_all());
    assert_eq!(other, Some(false));
}
#[path = "tabs/drag_app_tests.rs"]
mod drag;
