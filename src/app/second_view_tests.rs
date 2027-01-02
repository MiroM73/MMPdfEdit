//! One document in several windows (#130, `second_view.rs`), in the program that is drawn without a
//! screen.

use super::*;
use crate::app::second_view::{Seat, holder_of};
use crate::pdf::edit::{PageChange, PageState, Reorganised};
use crate::pdf::service::CancelToken;
use crate::pdf::{Bitmap, RenderSpec};
use crate::tilecache::TileCache;

#[path = "view_loss_tests.rs"]
mod loss;

const ROOT: WinId = WinId::ROOT;

impl Harness {
    /// After every frame: each document is in one of its tabs, the others have a seat in it, no
    /// window has two views of a document, and the current window has the one it shows.
    pub(super) fn check_views(&self) {
        let tabs = &self.app.tabs;
        for tab in tabs {
            let views: Vec<&DocTab> = tabs.iter().filter(|t| t.of == tab.of).collect();
            let holders: Vec<_> = views.iter().filter(|t| !t.parked).collect();
            assert_eq!(holders.len(), 1);
            let mut windows: Vec<WinId> = views.iter().map(|t| t.window).collect();
            windows.sort_unstable();
            windows.dedup();
            assert_eq!(windows.len(), views.len(), "two views in one window");
            if let Some(doc) = &holders[0].doc {
                let parked = views.iter().filter(|t| t.parked).map(|t| t.key);
                let mut parked: Vec<_> = parked.collect();
                let mut seats: Vec<_> = doc.seats.iter().map(|s: &Seat| s.key).collect();
                parked.sort_unstable();
                seats.sort_unstable();
                assert_eq!(parked, seats);
            }
            assert!(!tab.parked || tab.doc.is_none());
        }
        assert!(self.app.active_tab().is_none_or(|t| !t.parked));
    }

    /// View → New Window for the active document of the current window; the system gives the new
    /// window the focus.
    pub(super) fn show_twice(&mut self) -> WinId {
        let before = self.app.window_ids();
        let ctx = self.ctx.clone();
        self.app.run_action(&ctx, Action::NewWindow);
        self.frame();
        let ids = self.app.window_ids().into_iter();
        let new = ids.into_iter().find(|id| !before.contains(id));
        let new = new.expect("a new window");
        self.focus(new);
        self.frame();
        new
    }

    /// The names in the strip of a window.
    fn names(&self, id: WinId) -> String {
        let own = tabs_of(&self.app.tabs, id).into_iter();
        let names: Vec<String> = own.map(|i| self.app.tab_label_of(i)).collect();
        names.join(" ")
    }

    fn active_in(&self, id: WinId) -> usize {
        let window = self.app.window(id).expect("a window");
        window.active_index(&self.app.tabs).expect("a tab")
    }

    /// The document shown in a window, with its view.
    pub(super) fn seen<R>(&mut self, id: WinId, f: impl FnOnce(&mut DocView) -> R) -> R {
        let seen = self.app.in_window(id, |app| f(app.doc_mut().unwrap()));
        seen.expect("a window")
    }

    fn page(&mut self, id: WinId) -> usize {
        self.seen(id, |d| d.view.current)
    }

    fn go(&mut self, id: WinId, page: usize) {
        self.app.in_window(id, |app| app.go_to_page(page));
        self.frames(2);
    }

    fn in_all(&mut self, count: usize) {
        let size = PageSize {
            width: 300.0,
            height: 400.0,
        };
        for tab in &mut self.app.tabs {
            if let Some(doc) = tab.doc.as_mut() {
                doc.pages = vec![size; count];
            }
        }
    }

    /// The pages `gone` (view numbers) are deleted.
    fn delete_pages(&mut self, id: DocId, gone: &[usize]) {
        let count = self.app.doc_by_id(id).unwrap().pages.len();
        let before = PageState::identity(count);
        let mut after = before.clone();
        after.order.retain(|p| !gone.contains(p));
        let from: Vec<Option<usize>> = after.order.iter().copied().map(Some).collect();
        let done = Reorganised {
            sizes: vec![(300.0, 400.0); from.len()],
            from,
            annots: Vec::new(),
            labels: Vec::new(),
            label_ranges: Vec::new(),
            viewports: Default::default(),
            change: PageChange { before, after },
        };
        self.app.pages_answered(id, Some(&done));
    }

    /// What the worker was asked for and has not answered.
    fn requests(&self) -> Vec<(RenderSpec, CancelToken)> {
        let docs = self.app.tabs.iter().filter_map(|t| t.doc.as_ref());
        let mut all = Vec::new();
        for doc in docs {
            all.extend(doc.pending.iter().map(|(s, t)| (*s, t.clone())));
            all.extend(doc.pane.thumb_pending.iter().map(|(s, t)| (*s, t.clone())));
            all.extend(doc.previews.waiting().cloned());
        }
        all
    }
}

#[test]
fn a_document_in_two_windows_has_one_edit_session_and_two_views() {
    let mut h = Harness::new(&["a", "b"]);
    let two = h.show_twice();
    assert_eq!(
        (h.names(ROOT), h.names(two)),
        ("a:1 b".into(), "a:2".into())
    );
    assert_eq!(
        h.app.window(two).unwrap().title,
        format!("{} – a:2", base_title())
    );
    assert_eq!(
        h.app.window(ROOT).unwrap().title,
        format!("{} – a:1", base_title())
    );
    // Each goes its own way: page, zoom, view mode, turn, night reading.
    h.go(two, 2);
    assert_eq!((h.page(ROOT), h.page(two)), (0, 2));
    h.app.set_zoom_mode(ZoomMode::Percent(300.0));
    h.app.set_view_turn(Turn::R90);
    h.app.toggle_dark_pages();
    h.frames(2);
    let look = |app: &mut App| {
        let tab = app.active_tab().unwrap();
        (tab.zoom(), tab.turn, tab.dark.is_on())
    };
    let first = h.app.in_window(ROOT, look).unwrap();
    assert_eq!(first, (ZoomMode::FitWidth, Turn::R0, false));
    let second = h.app.in_window(two, look).unwrap();
    assert_eq!(second, (ZoomMode::Percent(300.0), Turn::R90, true));
    // They scroll on their own.
    h.seen(two, |d| d.view.jump = Some(vec2(0.0, 250.0)));
    h.frames(3);
    assert_eq!(h.seen(two, |d| d.view.scroll.y), 250.0);
    assert_eq!(h.seen(ROOT, |d| d.view.scroll.y), 0.0);
    // A change is one of the document.
    h.seen(two, |d| d.edit.restored = true);
    h.frame();
    for id in [ROOT, two] {
        assert!(h.seen(id, |d| d.edit.unsaved()));
        let title = &h.app.window(id).unwrap().title;
        assert!(title.contains("*a:"), "{title}");
    }
}

#[test]
fn the_document_is_where_the_program_works_also_nested() {
    let mut h = Harness::new(&["a", "b"]);
    let two = h.show_twice();
    h.go(two, 2);
    let id = h.app.doc().unwrap().id;
    let pages = h.app.in_window(ROOT, |app| {
        let one = app.doc().unwrap().view.current;
        let inner = app.in_window(two, |app| app.doc().unwrap().view.current);
        (one, inner, app.doc().unwrap().view.current)
    });
    assert_eq!(pages, Some((0, Some(2), 0)));
    assert_eq!(h.app.doc().unwrap().view.current, 2);
    assert_eq!(h.app.with_doc(id, |app| app.win.id), Some(two));
    // The other tab of the first window is shown there, and the document asked for nevertheless.
    let b = h.index("b");
    h.app.in_window(ROOT, |app| app.show_tab(b));
    h.frame();
    assert_eq!(h.app.window_showing(id), Some(two));
    assert!(!h.app.shows(ROOT, id));
    h.focus(ROOT);
    assert_eq!(h.app.window_showing(id), Some(two));
    assert!(h.app.with_doc(id, |app| app.doc().unwrap().id).is_some());
    h.frame();
}

#[test]
fn either_view_is_closed_without_a_question() {
    for close_first in [true, false] {
        let mut h = Harness::new(&["A", "b"]);
        let two = h.show_twice();
        h.go(two, 2);
        let id = h.app.doc().unwrap().id;
        // Whichever window has the focus.
        h.focus(if close_first { two } else { ROOT });
        if close_first {
            let index = h.active_in(ROOT);
            h.app.request_close_tab(index);
        } else {
            h.close(two);
        }
        h.frames(2);
        assert_eq!(h.asked(), None);
        let (stays, page) = if close_first { (two, 2) } else { (ROOT, 0) };
        let doc = h.seen(stays, |d| (d.id, d.edit.unsaved(), d.view.current));
        assert_eq!(doc, (id, true, page));
        let name = if close_first { "A" } else { "A b" };
        assert_eq!(h.names(stays), name, "no number any more");
        // The last one asks.
        h.focus(stays);
        let index = h.index("A");
        h.app.request_close_tab(index);
        h.frame();
        assert_eq!(h.asked().as_deref(), Some("A"));
        h.discard();
        let docs = h.app.tabs.iter().map(DocTab::name).collect::<String>();
        assert_eq!(docs, "b");
    }
}

#[test]
fn closing_windows_and_the_program_asks_about_a_document_once() {
    let mut h = Harness::new(&["A"]);
    let two = h.show_twice();
    // The first window: the other one takes its place, with the document.
    h.close(ROOT);
    h.frames(2);
    assert_eq!(h.asked(), None);
    assert!(h.app.windows.single() && !h.drawn(two));
    assert_eq!(h.names(ROOT), "A");
    let two = h.show_twice();
    h.close_all(&[ROOT, two]);
    assert!(h.commands.contains(&Cmd::CancelClose));
    h.frame();
    assert_eq!(h.asked().as_deref(), Some("A"));
    h.give_up();
    h.frame();
    assert!(h.commands.contains(&Cmd::Close));

    // Two of three windows, which have both views.
    let mut h = Harness::new(&["b", "A"]);
    let index = h.index("A");
    h.app.activate_tab(index);
    h.frame();
    let two = h.show_twice();
    h.focus(ROOT);
    let three = h.in_new_window("A");
    h.close_all(&[two, three]);
    h.frame();
    assert_eq!(h.asked().as_deref(), Some("A"));
    h.discard();
    h.frame();
    assert_eq!(h.names(ROOT), "b");
    assert!(h.app.windows.single());
}

#[test]
fn close_other_tabs_leaves_the_view_of_the_other_window() {
    let mut h = Harness::new(&["b", "A", "c"]);
    let index = h.index("A");
    h.app.activate_tab(index);
    h.frame();
    let two = h.show_twice();
    h.focus(ROOT);
    let own = tabs_of(&h.app.tabs, ROOT);
    h.app.request_close_tabs(&own[1..], Some(own[0]));
    h.frames(2);
    assert_eq!(h.asked(), None);
    assert_eq!((h.names(ROOT), h.names(two)), ("b".into(), "A".into()));
    assert!(h.seen(two, |d| d.edit.unsaved()));
}

#[test]
fn a_tab_that_comes_to_a_window_with_the_other_view_joins_it() {
    // Which of the two goes, and whose window is worked with.
    for (back, focus_first) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut h = Harness::new(&["A", "b"]);
        let two = h.show_twice();
        h.go(two, 2);
        let id = h.app.doc().unwrap().id;
        h.focus(if focus_first { ROOT } else { two });
        let (from, to) = if back { (two, ROOT) } else { (ROOT, two) };
        let index = h.active_in(from);
        h.app.move_tab_to_window(index, Some(to));
        h.frames(2);
        assert_eq!(h.asked(), None);
        // The window is raised; the system gives it the focus.
        h.focus(to);
        let doc = h.seen(to, |d| (d.id, d.edit.unsaved(), d.view.current));
        assert_eq!(doc, (id, true, if back { 0 } else { 2 }), "the view there");
        assert_eq!(h.app.windows.single(), back);
        let names = (h.names(ROOT), h.names(two));
        let all = if back { ("A b", "") } else { ("b", "A") };
        assert_eq!(names, (all.0.to_owned(), all.1.to_owned()));
    }
}

#[test]
fn the_dialogs_of_a_view_go_with_it() {
    for third in [false, true] {
        let mut h = Harness::new(&["a", "b"]);
        let two = h.show_twice();
        h.focus(ROOT);
        h.app.open_insert_dialog();
        assert_eq!(h.app.insert_win.owner(), Some(ROOT));
        // The other window is worked with: it has the document when the tab goes.
        h.focus(two);
        let index = h.active_in(ROOT);
        let key = h.app.tabs[index].key;
        assert!(h.app.tabs[index].parked);
        h.app.move_tab_to_window(index, (!third).then_some(two));
        h.frames(2);
        let moved = h.app.tabs.iter().find(|t| t.key == key).map(|t| t.window);
        assert_eq!(moved.is_some(), third);
        assert!(h.app.insert_win.is_open());
        assert_eq!(h.app.insert_win.owner(), moved.or(Some(two)));
    }
}

#[test]
fn a_view_goes_to_a_third_window() {
    let mut h = Harness::new(&["a", "b"]);
    let two = h.show_twice();
    h.focus(ROOT);
    h.go(ROOT, 1);
    let index = h.active_in(ROOT);
    let key = h.app.tabs[index].key;
    h.app.move_tab_to_window(index, None);
    h.frames(2);
    let moved = h.app.tabs.iter().find(|t| t.key == key);
    let three = moved.unwrap().window;
    assert!(three != ROOT && three != two);
    h.focus(three);
    assert_eq!(h.names(three), "a:1");
    assert_eq!((h.page(three), h.page(two)), (1, 0));
    // One more of them.
    h.focus(two);
    h.show_twice();
    assert_eq!(h.names(two), "a:2");
}

#[test]
fn opening_the_file_again_shows_the_view_of_this_window() {
    let mut h = Harness::new(&["a", "b"]);
    let two = h.show_twice();
    h.app.open_file_at("/a".into(), true, Some(1));
    h.frames(2);
    assert_eq!(h.app.windows.focused, two);
    assert_eq!((h.page(ROOT), h.page(two)), (0, 1));
    h.focus(ROOT);
    let b = h.index("b");
    h.app.activate_tab(b);
    h.frame();
    h.app.open_file_at("/a".into(), true, Some(2));
    h.frames(2);
    assert_eq!(h.app.windows.focused, ROOT);
    assert_eq!((h.page(ROOT), h.page(two)), (2, 1));
    // From a window without a view: one that has it.
    let b = h.in_new_window("b");
    h.app.open_file_at("/a".into(), true, None);
    assert!(h.app.win.id != b);
    assert_eq!(h.app.tabs.len(), 3);
}

#[test]
fn deleted_pages_renumber_both_views() {
    let mut h = Harness::new(&["a"]);
    h.in_all(20);
    let two = h.show_twice();
    h.go(ROOT, 7);
    h.go(two, 12);
    let id = h.app.doc().unwrap().id;
    h.delete_pages(id, &[0, 1, 2, 3, 4]);
    h.frames(2);
    assert_eq!((h.page(ROOT), h.page(two)), (2, 7));
    h.delete_pages(id, &[7, 8, 9, 10, 11, 12, 13, 14]);
    h.frames(2);
    assert_eq!((h.page(ROOT), h.page(two)), (2, 6));
}

#[test]
fn the_session_has_a_document_in_two_windows_once() {
    let mut h = Harness::new(&["a", "b"]);
    let before = h.app.current_session(true);
    let two = h.show_twice();
    h.go(two, 2);
    for id in [ROOT, two] {
        h.focus(id);
        assert_eq!(h.app.current_session(true), before, "whoever has the focus");
    }
    // Only the second view is left: it is the one remembered.
    let index = h.active_in(ROOT);
    h.app.close_tab(index);
    h.frame();
    let now = h.app.current_session(true);
    let tabs: Vec<_> = now
        .tabs
        .iter()
        .map(|t| (&*t.path, t.page, t.window))
        .collect();
    assert_eq!(tabs, [("/b", 0, 0), ("/a", 2, 1)]);
    // A window whose only tab is a second view is not written.
    h.focus(ROOT);
    h.app.show_in_new_window(h.index("b"));
    h.frames(2);
    assert_eq!(h.app.window_ids().len(), 3);
    assert_eq!(h.app.current_session(true).windows.len(), 2);
}

/// The worker answers everything: the requests of the windows must come to an end, and none may be
/// cancelled because of the other window.
#[test]
fn two_windows_do_not_cancel_each_others_requests() {
    for (dark, scale) in [(false, 1.0), (true, 1.0), (false, 1.5), (true, 1.5)] {
        let mut h = Harness::new(&["a"]);
        h.in_all(120);
        // The budgets of the settings (the documents of the harness have none to speak of).
        let doc = h.app.doc_mut().unwrap();
        doc.tiles = TileCache::new(128 << 20);
        doc.pane.thumbs = TileCache::new(32 << 20);
        h.app.cfg.side_pane_visible = true;
        h.app.cfg.side_pane_active = "thumbnails".into();
        let two = h.show_twice();
        let place = Rect::from_min_size(pos2(0.0, 0.0), vec2(700.0, 600.0));
        h.screen.borrow_mut().places.insert(two, (place, scale));
        if dark {
            h.app.toggle_dark_pages();
        }
        h.app.set_view_mode_chosen(ViewMode::Continuous);
        // Very many pages in view: the previews of both fill their cache.
        h.app.set_zoom_mode(ZoomMode::Percent(10.0));
        h.app.in_window(ROOT, |app| {
            app.set_view_mode_chosen(ViewMode::Continuous);
            app.set_zoom_mode(ZoomMode::Percent(10.0));
        });
        h.go(ROOT, 5);
        h.go(two, 80);
        // Until the panes have scrolled to their pages.
        h.frames(90);
        let ctx = h.ctx.clone();
        let mut asked = Vec::new();
        for round in 0.. {
            let requests = h.requests();
            if requests.is_empty() {
                break;
            }
            assert!(round < 400, "{dark} {scale}: it never ends");
            h.frames(2);
            for (spec, token) in requests {
                assert!(!token.is_cancelled(), "{dark} {scale}: {spec:?}");
                asked.push(spec.page);
                let bitmap = Bitmap {
                    width: spec.tile.w,
                    height: spec.tile.h,
                    rgba: vec![0; (spec.tile.w * spec.tile.h * 4) as usize],
                };
                let doc = h.app.doc_by_id(spec.doc).unwrap();
                if doc.pending.contains_key(&spec) {
                    h.app.tile_rendered(&ctx, spec, Ok(bitmap));
                } else {
                    h.app.thumb_rendered(&ctx, spec, Ok(bitmap));
                }
            }
            h.frame();
        }
        // Tiles, thumbnails and previews of both windows.
        for page in [5, 8, 80, 83] {
            let times = asked.iter().filter(|p| **p == page).count();
            assert!(times > 0, "page {page} of {asked:?}");
        }
        h.frames(5);
        assert!(h.requests().is_empty(), "{dark} {scale}");
    }
}

#[test]
fn a_view_that_is_left_frees_nothing_the_other_shows() {
    let mut h = Harness::new(&["a", "b"]);
    let two = h.show_twice();
    h.go(two, 2);
    h.focus(ROOT);
    let waiting = |h: &mut Harness| h.seen(two, |d| d.pending.clone());
    let wanted = h.seen(two, |d| d.shown.wanted.clone());
    assert!(!wanted.is_empty());
    let b = h.index("b");
    h.app.activate_tab(b);
    h.frame();
    let left = waiting(&mut h);
    assert!(wanted.iter().all(|s| left.contains_key(s)));
    assert!(left.values().all(|t| !t.is_cancelled()));
    assert!(
        left.keys().all(|s| s.page == 2),
        "those of the view left go"
    );
    // Nobody shows it: everything goes.
    h.focus(two);
    let index = h.active_in(two);
    h.app.close_tab(index);
    h.frames(2);
    assert!(left.values().all(CancelToken::is_cancelled));
    assert!(h.doc("a").pending.is_empty());
}

#[test]
fn a_field_is_typed_into_in_one_window() {
    let mut h = Harness::new(&["a"]);
    let two = h.show_twice();
    // The first window shows the document turned: no text can be typed there.
    h.app.in_window(ROOT, |app| app.set_view_turn(Turn::R90));
    let doc = h.app.doc_mut().unwrap();
    doc.edit.begin_field(7, "text".into(), "Arial", None);
    h.frames(3);
    let draft = |h: &mut Harness| h.app.doc_mut().unwrap().edit.field_draft().is_some();
    assert!(draft(&mut h), "the turned view is not the one typed into");
    assert!(h.app.types_here());
    assert_eq!(h.app.in_window(ROOT, |app| app.types_here()), Some(false));
    // A tool window or another program takes the focus: it goes on.
    h.screen.borrow_mut().focused = None;
    h.frames(2);
    assert!(draft(&mut h));
    // The user goes on in the first window: what was typed is taken.
    h.screen.borrow_mut().focused = Some(ROOT);
    h.frame();
    assert!(!draft(&mut h));
    assert!(h.app.types_here());
    h.focus(two);
    assert!(h.app.types_here());
}

#[test]
fn a_find_bar_leaves_the_hits_of_the_other_window() {
    let mut h = Harness::new(&["a"]);
    let two = h.show_twice();
    let search = |app: &mut App, text: &str| {
        app.win.find_input = text.into();
        app.open_find();
        app.start_find();
    };
    search(&mut h.app, "word");
    let by = |h: &Harness| {
        let doc = h.app.doc().unwrap();
        doc.find.matcher.is_some().then_some(doc.find.by)
    };
    assert_eq!(by(&h), Some(two));
    h.app.in_window(ROOT, App::close_find);
    assert_eq!(by(&h), Some(two), "the other bar was closed");
    // The last search wins.
    h.app.in_window(ROOT, |app| search(app, "other"));
    assert_eq!(by(&h), Some(ROOT));
    h.app.doc_mut().unwrap().reveal_in = Some(ROOT);
    assert!(!h.app.reveals_here(), "the window that searched jumps");
    assert_eq!(h.app.in_window(ROOT, |app| app.reveals_here()), Some(true));
    h.app.in_window(ROOT, App::close_find);
    assert_eq!(by(&h), None);
}

/// The other window, with the same page, sees a mouse without a button: it ends no drag.
#[test]
fn a_drag_in_one_window_is_not_ended_by_the_other() {
    for first in [true, false] {
        let mut h = Harness::new(&["a"]);
        let two = h.show_twice();
        let id = if first { ROOT } else { two };
        let doc = h.app.doc().unwrap().id;
        let mut text = crate::pdf::text::sample("abcdefghijklmnopqrstuvwxyz1234");
        for c in &mut text.chars {
            c.rect.y1 = 400.0;
        }
        h.app.text_received(doc, 0, Ok(text));
        let drag = |h: &mut Harness, during: &dyn Fn(&DocView) -> bool| {
            h.focus(id);
            h.frames(2);
            h.point(id, pos2(450.0, 350.0));
            h.button(id, pos2(450.0, 350.0), true);
            for x in [480.0, 520.0, 560.0, 600.0] {
                h.point(id, pos2(x, 350.0 + (x - 450.0) / 2.0));
                h.frames(2);
                assert!(during(h.app.doc().unwrap()), "first {first}, at {x}");
            }
            h.button(id, pos2(600.0, 425.0), false);
            h.frames(3);
        };
        h.app.set_tool("select_text");
        drag(&mut h, &|d| d.selection.is_some_and(|s| s.anchor != s.head));
        let selected = h.app.doc().unwrap().selection.expect("a selection");
        assert_eq!(selected.anchor.page, 0);
        assert!(selected.head.index > selected.anchor.index + 2);

        h.app.set_tool("rectangle");
        h.frame();
        let before = h.app.doc().unwrap().edit.requests();
        drag(&mut h, &|d| d.edit.shaping().is_some());
        let edit = &h.app.doc().unwrap().edit;
        assert!(edit.shaping().is_none());
        assert_eq!(edit.requests(), before + 1, "one rectangle");
    }
}

#[test]
fn the_dialogs_of_a_closed_view_go_to_the_other_one() {
    for insert_in_two in [false, true] {
        let mut h = Harness::new(&["a", "b"]);
        let two = h.show_twice();
        let (from, to) = if insert_in_two {
            (two, ROOT)
        } else {
            (ROOT, two)
        };
        h.focus(from);
        h.app.open_insert_dialog();
        assert_eq!(h.app.insert_win.owner(), Some(from));
        let index = h.active_in(from);
        h.app.request_close_tab(index);
        h.frames(2);
        assert!(h.app.insert_win.is_open());
        assert_eq!(h.app.insert_win.owner(), Some(to));
    }
}

#[test]
fn a_presentation_is_of_one_view() {
    let mut h = Harness::new(&["a"]);
    let two = h.show_twice();
    let ctx = h.ctx.clone();
    h.app.toggle_presentation(&ctx);
    h.frames(2);
    assert!(h.app.window(two).unwrap().full_screen.is_some());
    h.press(two, egui::Key::PageDown);
    h.frames(2);
    assert_eq!((h.page(ROOT), h.page(two)), (0, 1));
    assert!(h.app.window(ROOT).unwrap().full_screen.is_none());
}

#[test]
fn a_split_belongs_to_the_view_that_made_it() {
    let mut h = Harness::new(&["a"]);
    let two = h.show_twice();
    h.app.choose_split(crate::splitview::SplitDir::Vertical);
    h.frames(2);
    assert!(h.seen(two, |d| d.split.is_some()));
    assert!(h.seen(ROOT, |d| d.split.is_none()));
    assert_eq!(h.seen(ROOT, |d| d.views().count()), 3);
}

/// What the worker says about an opened file with `count` pages.
fn info(count: usize) -> crate::pdf::DocInfo {
    let page = PageSize {
        width: 300.0,
        height: 400.0,
    };
    crate::pdf::DocInfo {
        pages: vec![page; count],
        has_form: false,
        xfa: false,
        signature_fields: 0,
        signatures: 0,
        may_print: true,
        may_copy: true,
        rights: crate::pdf::Rights::ALL,
        labels: Vec::new(),
        title: String::new(),
        right_to_left: false,
    }
}

/// The document is read again, or cannot be: every view comes back where it was.
#[test]
fn views_outlive_the_document() {
    let mut h = Harness::new(&["a"]);
    let two = h.show_twice();
    h.go(two, 2);
    h.go(ROOT, 1);
    let ctx = h.ctx.clone();
    let (spec, _) = h.requests()[0].clone();
    let failed = PdfError::Failed("broken".into());
    h.app.tile_rendered(&ctx, spec, Err(failed));
    h.frames(2);
    let error = |app: &mut App| app.active_tab().unwrap().error.is_some();
    assert_eq!(h.app.in_window(ROOT, error), Some(true));
    assert_eq!(h.app.in_window(two, error), Some(true));
    let holder = holder_of(&h.app.tabs, 0);
    h.app.start_opening(holder);
    let id = h.app.tabs[holder].opening.expect("being opened");
    let path = h.app.tabs[holder].path.clone();
    h.app.document_opened(id, path, Ok(info(3)));
    // The other one takes its seat when its window is drawn.
    h.frames(2);
    assert_eq!((h.page(ROOT), h.page(two)), (1, 2));
}

#[test]
fn a_change_is_seen_in_the_window_drawn_before() {
    let mut h = Harness::new(&["a"]);
    let two = h.show_twice();
    h.rest_views();
    let ctx = h.ctx.clone();
    assert!(!ctx.has_requested_repaint());
    // The first window is drawn first: after a key in the second one it needs one more frame.
    let causes = |h: &Harness| h.ctx.has_requested_repaint_for(&ViewportId::ROOT);
    h.press(two, egui::Key::F24);
    assert!(causes(&h));
    h.rest_views();
}

impl Harness {
    /// Frames until nobody asks for one any more.
    fn rest_views(&mut self) {
        let mut quiet = 0;
        for _ in 0..200 {
            self.app.status_info = None;
            self.frame();
            let asked = self.ctx.has_requested_repaint();
            quiet = if asked { 0 } else { quiet + 1 };
        }
        assert!(quiet > 20, "{:?}", self.ctx.repaint_causes());
    }
}
