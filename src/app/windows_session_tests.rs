//! The windows of the last session: written by one program, made again by the next one. No session
//! file is read or written.

use super::*;
use crate::app::monitor::Monitor;
use crate::session::{Session, SessionEntry, SessionWindow};

/// The only monitor there is.
fn monitor(_: Rect) -> Option<Monitor> {
    Some(Monitor {
        area: Rect::from_min_size(pos2(0.0, 0.0), vec2(1920.0, 1040.0)),
        scale: 1.0,
    })
}

/// `a0 b1`: the document `a` in the first window, `b` in the second one.
fn session(tabs: &[&str], active: &[usize]) -> Session {
    let entry = |name: &&str| {
        let (name, window) = name.split_at(1);
        SessionEntry {
            path: format!("/{name}"),
            window: window.parse().unwrap(),
            ..Default::default()
        }
    };
    let window = |active: &usize| SessionWindow {
        active: *active,
        ..Default::default()
    };
    Session {
        tabs: tabs.iter().map(entry).collect(),
        active: active[0],
        windows: active.iter().map(window).collect(),
        ..Default::default()
    }
}

/// A program just started, before its first frame; no window has the focus yet.
fn started(last: &Session) -> Harness {
    let mut h = Harness::new(&[]);
    h.screen.borrow_mut().focused = None;
    let ctx = h.ctx.clone();
    h.app.restore_from(&ctx, last, monitor);
    // The files do not exist: their tabs would be closed as soon as the check says so.
    h.app.session_check = None;
    h
}

fn strips(h: &Harness) -> Vec<String> {
    h.app.window_ids().iter().map(|id| h.strip(*id)).collect()
}

fn opening(h: &Harness) -> String {
    let tabs = h.app.tabs.iter().filter(|t| t.opening.is_some());
    tabs.map(DocTab::name).collect()
}

#[test]
fn the_windows_come_back_as_they_were() {
    let mut h = Harness::new(&["a", "b", "c", "d", "e"]);
    let one = h.in_new_window("b");
    let index = h.index("d");
    h.app.move_tab_to_window(index, Some(one));
    h.frame();
    let two = h.in_new_window("e");
    h.focus(one);
    let index = h.index("b");
    h.app.activate_tab(index);
    h.frame();
    h.app.win.native.maximized = true;
    h.app.in_window(two, |app| {
        app.win.native.normal = Some((Some([200.0, 100.0]), [700.0, 500.0]));
        app.win.native.scale = Some(1.5);
    });
    let before = strips(&h);
    assert_eq!(before, ["[a]c", "[b]d", "[e]"]);

    let written = h.app.current_session(false);
    assert_eq!(written.active, 0);
    assert_eq!(written.last_window, 1);
    assert_eq!(written.windows[0].pos, None, "left to the system");
    assert!(written.windows[1].maximized);
    // In the pixels of the desktop.
    assert_eq!(written.windows[2].pos, Some([300.0, 150.0]));
    assert_eq!(written.windows[2].size, Some([700.0, 500.0]));

    let text = serde_json::to_string(&written).unwrap();
    let mut h = started(&serde_json::from_str(&text).unwrap());
    assert_eq!(strips(&h), before);
    assert_eq!(h.app.current_session(false), written, "nothing to write");
    // The files of the command line go to the window used last.
    h.app.open_files_at(vec!["/f".into()], None);
    assert_eq!(strips(&h), ["[a]c", "bd[f]", "[e]"]);
    let ids = h.app.window_ids();
    h.frame();
    assert!(ids.iter().all(|id| h.drawn(*id)));
    assert_eq!(opening(&h), "aef", "only the active tab of each window");
    // The hidden first frame says nothing about the place.
    let native = |h: &Harness| h.app.window(ids[2]).unwrap().native.normal;
    assert_eq!(native(&h), Some((Some([300.0, 150.0]), [700.0, 500.0])));
    assert_eq!(h.app.windows.focused, ids[1]);
    h.frame();
    assert_ne!(
        native(&h),
        Some((Some([300.0, 150.0]), [700.0, 500.0])),
        "from now on it is what the system says"
    );
}

/// The system gives the focus to the windows in any order while they are made.
#[test]
fn the_window_used_last_comes_to_the_front() {
    let mut last = session(&["a0", "b1", "c2"], &[0, 1, 2]);
    let mut h = started(&last);
    h.frame();
    h.screen.borrow_mut().focused = Some(WinId(2));
    h.frame();
    assert_eq!(h.app.windows.focused, WinId::ROOT);
    assert!(h.commands.contains(&Cmd::Focus));
    // Once only: then the user decides.
    h.focus(WinId(2));

    last.last_window = 2;
    let mut h = started(&last);
    assert_eq!(h.app.win.id, WinId(2));
    h.frame();
    h.focus_seen(WinId::ROOT);
    assert_eq!(h.app.windows.focused, WinId(2));
}

impl Harness {
    /// A frame with the focus in `id`, whatever the program makes of it.
    fn focus_seen(&mut self, id: WinId) {
        self.screen.borrow_mut().focused = Some(id);
        self.frame();
    }
}

#[test]
fn after_a_crash_no_shown_document_is_opened() {
    let mut last = session(&["a0", "b1", "c0", "d1"], &[2, 1]);
    last.running = true;
    let mut h = started(&last);
    let closed = |h: &Harness| -> String {
        let tabs = h.app.tabs.iter().filter(|t| t.error.is_some());
        tabs.map(DocTab::name).collect()
    };
    assert_eq!(closed(&h), "bc");
    h.frames(3);
    assert_eq!((closed(&h), opening(&h)), ("bc".into(), "".into()));
    // The others can be opened.
    let index = h.index("d");
    h.app.activate_tab(index);
    h.frame();
    assert_eq!(opening(&h), "d");
}

#[test]
fn without_windows_of_its_own_everything_is_in_one() {
    let mut last = session(&["a0", "b1", "c0", "d1"], &[2, 3]);
    last.last_window = 1;
    last.running = true;
    let mut h = Harness::new(&[]);
    h.ctx.set_embed_viewports(true);
    let ctx = h.ctx.clone();
    h.app.restore_from(&ctx, &last, monitor);
    assert_eq!(strips(&h), ["abc[d]"]);
    let closed = h.app.tabs.iter().filter(|t| t.error.is_some());
    assert_eq!(closed.map(DocTab::name).collect::<String>(), "cd");
    // The files do not exist: their tabs would be closed as soon as the check says so.
    h.app.session_check = None;
    h.frame();
    assert!(h.app.windows.single());
    assert!(h.app.current_session(true).windows.len() == 1);
}

#[test]
fn a_session_of_one_window_is_restored_as_before() {
    let old =
        r#"{ "tabs": [ { "path": "/a" }, { "path": "/b" }, { "path": "/A" } ], "active": 1 }"#;
    let old: Session = serde_json::from_str(old).unwrap();
    let mut h = started(&old);
    let count = if cfg!(windows) { 2 } else { 3 };
    assert_eq!(h.app.tabs.len(), count, "one file, one tab");
    assert_eq!(h.app.active(), Some(1));
    h.frames(2);
    assert!(h.app.windows.single());
    assert!(!h.commands.contains(&Cmd::Focus), "nothing to raise");
    // None at all.
    let mut h = started(&Session::default());
    h.frame();
    assert!(h.app.tabs.is_empty() && h.app.windows.single());
    assert_eq!(h.app.current_session(false), Session::default());
}

/// The first window of the file is empty: another one is the first, no window is without tabs.
#[test]
fn a_window_without_tabs_is_not_made() {
    let mut h = started(&session(&["a1", "b2", "c9"], &[0, 0, 1, 0]));
    assert_eq!(strips(&h), ["[c]", "[a]", "[b]"]);
    h.app = started(&session(&["a2", "b2"], &[0, 0, 1])).app;
    assert_eq!(strips(&h), ["a[b]"]);
}

#[test]
fn a_closed_window_is_not_in_the_session() {
    let mut h = Harness::new(&["a", "b", "c"]);
    let id = h.in_new_window("c");
    assert_eq!(h.app.current_session(true).windows.len(), 2);
    h.close(id);
    h.frame();
    let left = h.app.current_session(true);
    assert_eq!((left.tabs.len(), left.windows.len()), (2, 1));

    // Exit keeps all of them.
    let mut h = Harness::new(&["a", "b", "c"]);
    h.in_new_window("c");
    let ctx = h.ctx.clone();
    h.app.request_exit(&ctx);
    h.frame();
    assert!(h.commands.contains(&Cmd::Close));
    let left = h.app.current_session(false);
    assert_eq!((left.tabs.len(), left.windows.len()), (3, 2));
}

/// The file is compared with what was written last: at rest nothing may change.
#[test]
fn windows_at_rest_write_nothing() {
    let mut h = Harness::new(&["a", "b"]);
    let id = h.in_new_window("b");
    h.frames(2);
    let written = h.app.current_session(true);
    h.frames(5);
    assert_eq!(h.app.current_session(true), written);
    // A place that is no number would never equal itself.
    let native = &mut h.app.win.native;
    native.normal = Some((Some([f32::NAN, 0.0]), [f32::INFINITY, 1.0]));
    let session = h.app.current_session(true);
    assert_eq!(session, h.app.current_session(true));
    assert_eq!(session.windows[1].pos, None);
    // Another window is used: that can wait, it is no other structure.
    h.focus(WinId::ROOT);
    let now = h.app.current_session(true);
    assert_eq!((written.last_window, now.last_window), (1, 0));
    assert!(!now.moved_since(&written));
    let index = h.index("a");
    h.app.move_tab_to_window(index, Some(id));
    h.frame();
    assert!(h.app.current_session(true).moved_since(&written));
}

#[test]
fn a_window_with_signed_versions_only_is_not_remembered() {
    let root = std::env::temp_dir().join(format!("mmpdfedit-signed-win-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut h = Harness::new(&["a", "b"]);
    let id = h.in_new_window("b");
    let push = |h: &mut Harness, bytes: &[u8]| {
        let index = h.app.push_tab(signed_tab::tests::tab(&root, bytes));
        h.app.activate_tab(index);
    };
    push(&mut h, b"1");
    let session = h.app.current_session(true);
    assert_eq!(session.tabs.len(), 2);
    assert_eq!(session.windows[1].active, 1, "the tab beside it");
    let index = h.index("b");
    h.app.close_tab(index);
    let session = h.app.current_session(true);
    assert_eq!((session.tabs.len(), session.windows.len()), (1, 1));
    assert_eq!(session.last_window, 0);

    // The first window has only such ones: the other one is the first of the session.
    h.focus(WinId::ROOT);
    push(&mut h, b"2");
    let index = h.index("a");
    h.app.move_tab_to_window(index, Some(id));
    h.frame();
    let session = h.app.current_session(true);
    assert_eq!((session.windows.len(), session.tabs[0].window), (1, 0));
    assert_eq!(strips(&started(&session)), ["[a]"]);
    drop(h);
    let _ = std::fs::remove_dir_all(root);
}

thread_local! {
    /// What was written instead of the file of the user.
    static WRITTEN: RefCell<Vec<Session>> = const { RefCell::new(Vec::new()) };
}

fn written() -> usize {
    WRITTEN.with_borrow(Vec::len)
}

#[test]
fn the_session_is_written_when_it_changed() {
    let mut h = Harness::new(&["a", "b", "c"]);
    h.app.session_store = |session| {
        WRITTEN.with_borrow_mut(|w| w.push(session.clone()));
        Ok(())
    };
    h.app.owns_session = true;
    h.frame();
    assert_eq!(written(), 1);
    h.frames(10);
    assert_eq!(written(), 1, "nothing at rest");

    // The page and the place of a window: at most every two seconds.
    h.doc("a").view.current = 1;
    h.frames(3);
    assert_eq!(written(), 1);
    h.app.session_written = Instant::now().checked_sub(SAVE_INTERVAL).unwrap();
    h.frames(3);
    assert_eq!(written(), 2);

    // Another tab, another window: at once.
    let id = h.in_new_window("b");
    let now = written();
    assert!(now > 2);
    h.frames(10);
    assert_eq!(written(), now, "nothing at rest with two windows");
    let last = WRITTEN.with_borrow(|w| w.last().cloned()).unwrap();
    assert_eq!(last.windows.len(), 2);
    let index = h.index("c");
    h.app.move_tab_to_window(index, Some(id));
    h.frame();
    h.frame();
    assert_eq!(written(), now + 1);
}

/// What the first window is told in its first frame when it was at `pos` the last time.
fn first_window(pos: [f32; 2], maximized: bool) -> Vec<Cmd> {
    let mut h = Harness::new(&["a"]);
    h.app.cfg.main_window = crate::config::MainWindowState {
        pos: Some(pos),
        size: Some([800.0, 600.0]),
        maximized,
    };
    h.app.restore_first_window(monitor);
    h.frame();
    let place = |c: &Cmd| {
        matches!(
            c,
            Cmd::OuterPosition(_) | Cmd::InnerSize(_) | Cmd::Maximized(_)
        )
    };
    h.commands.retain(place);
    std::mem::take(&mut h.commands)
}

#[test]
fn the_first_window_comes_back_where_it_was() {
    let size = Cmd::InnerSize(vec2(800.0, 600.0));
    let at = |x, y| Cmd::OuterPosition(pos2(x, y));
    assert_eq!(
        first_window([300.0, 200.0], false),
        [at(300.0, 200.0), size.clone()]
    );
    assert_eq!(
        first_window([300.0, 200.0], true),
        [at(300.0, 200.0), size.clone(), Cmd::Maximized(true)]
    );
    // Its monitor is gone.
    assert_eq!(
        first_window([2500.0, 100.0], false),
        [at(1104.0, 100.0), size]
    );
    // Never noted: the system chooses.
    let mut h = Harness::new(&["a"]);
    h.app.cfg.main_window = Default::default();
    assert!(h.app.restore_first_window(monitor).is_none());
}

/// Also without a document; a maximized window keeps the place it goes back to.
#[test]
fn the_place_of_the_first_window_is_noted() {
    let mut h = Harness::new(&[]);
    let rect = Rect::from_min_size(pos2(208.0, 108.0), vec2(700.0, 500.0));
    let place = |h: &Harness, rect| {
        h.screen
            .borrow_mut()
            .places
            .insert(WinId::ROOT, (rect, 1.5))
    };
    place(&h, rect);
    h.frame();
    let normal = h.app.cfg.main_window.clone();
    assert_eq!(normal.pos, Some([300.0, 150.0]));
    assert_eq!(normal.size, Some([700.0, 500.0]));
    assert!(!normal.maximized && h.app.cfg_dirty);
    h.app.cfg_dirty = false;
    h.frame();
    assert!(!h.app.cfg_dirty, "nothing changed");
    h.screen.borrow_mut().maximized = Some(WinId::ROOT);
    place(&h, rect.translate(vec2(-200.0, -100.0)));
    h.frame();
    let now = h.app.cfg.main_window.clone();
    assert!(now.maximized && (now.pos, now.size) == (normal.pos, normal.size));
}
