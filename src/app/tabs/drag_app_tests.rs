//! Dragging tabs between the windows of the program that is drawn without a screen (#130).

use super::*;

/// The middle of the page: away from every strip.
const PAGE: egui::Pos2 = pos2(500.0, 450.0);

impl Harness {
    pub(super) fn send(&mut self, id: WinId, events: Vec<egui::Event>) {
        self.screen.borrow_mut().events.insert(id, events);
        self.frame();
    }

    /// The pointer moves to a point in the coordinates of the window `id`, which has the mouse.
    pub(super) fn point(&mut self, id: WinId, to: egui::Pos2) {
        self.send(id, vec![egui::Event::PointerMoved(to)]);
        // The windows drawn before `id` show it now.
        self.frame();
    }

    pub(super) fn button(&mut self, id: WinId, pos: egui::Pos2, pressed: bool) {
        let event = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.send(id, vec![egui::Event::PointerMoved(pos), event]);
    }

    fn tab_rect(&self, name: &str) -> Rect {
        let tab = &self.app.tabs[self.index(name)];
        let own = tabs_of(&self.app.tabs, tab.window);
        let place = own.iter().position(|&i| self.app.tabs[i].key == tab.key);
        self.app.window(tab.window).unwrap().tab_rects[place.unwrap()]
    }

    /// Takes the tab `name` and moves a little; its window has the focus.
    fn grab(&mut self, name: &str) -> WinId {
        let id = self.app.tabs[self.index(name)].window;
        if self.app.windows.focused != id {
            self.focus(id);
        }
        self.frames(2);
        let middle = self.tab_rect(name).center();
        self.point(id, middle);
        self.button(id, middle, true);
        self.point(id, middle + vec2(9.0, 0.0));
        assert!(self.app.window(id).unwrap().tab_drag.is_some());
        id
    }

    fn place(&mut self, id: WinId, x: f32, y: f32, scale: f32) {
        let rect = Rect::from_min_size(pos2(x, y), vec2(1000.0, 650.0));
        self.screen.borrow_mut().places.insert(id, (rect, scale));
        self.frame();
    }

    /// A point of the window `to` in the coordinates of the window `from`.
    fn seen_from(&self, from: WinId, to: WinId, pos: egui::Pos2) -> egui::Pos2 {
        let screen = self.screen.borrow();
        let ((a, scale_a), (b, scale_b)) = (screen.places[&from], screen.places[&to]);
        let at = (b.min + pos.to_vec2()) * scale_b;
        (at / scale_a - a.min).to_pos2()
    }

    fn gap(&self, id: WinId) -> bool {
        self.app.window(id).unwrap().gap_open
    }

    fn nothing_is_dragged(&self) -> bool {
        let quiet = |w: &WindowState| w.tab_drag.as_ref().is_none_or(|d| d.cancelled);
        self.app.windows.carried.is_none() && self.app.all_windows().all(quiet)
    }

    /// `a b` in the first window, `c d` in the second one, whose monitor has another scale.
    fn two_windows() -> (Self, WinId) {
        let mut h = Self::new(&["A", "b", "c", "d"]);
        let id = h.in_new_window("c");
        let index = h.index("d");
        h.app.move_tab_to_window(index, Some(id));
        h.frame();
        h.place(WinId::ROOT, 0.0, 0.0, 1.5);
        h.place(id, 2000.0, 100.0, 1.0);
        assert_eq!(h.strip(id), "c[d]");
        (h, id)
    }

    fn rest(&mut self) {
        // The place of the first window waits to be written, which wakes the program once more.
        self.app.save_config(true);
        let mut quiet = 0;
        for _ in 0..100 {
            self.frame();
            let asked = self.ctx.has_requested_repaint();
            quiet = if asked { 0 } else { quiet + 1 };
        }
        assert!(quiet > 20, "{:?}", self.ctx.repaint_causes());
        assert!(self.app.all_windows().all(|w| !w.gap_open));
    }
}

#[test]
fn a_tab_is_moved_inside_the_strip() {
    let mut h = Harness::new(&["a", "b", "c"]);
    let id = h.grab("a");
    let to = pos2(h.tab_rect("c").right(), h.tab_rect("c").bottom() + 30.0);
    h.point(id, to);
    assert!(h.gap(id));
    h.button(id, to, false);
    h.frame();
    assert_eq!(h.strip(id), "bc[a]");
    assert!(h.app.windows.single() && h.nothing_is_dragged());
    h.rest();
}

#[test]
fn a_tab_released_away_from_the_strip_gets_a_window_under_the_pointer() {
    let mut h = Harness::new(&["a", "B", "c"]);
    // Also from a maximized window: the pointer does not have to leave it.
    h.screen.borrow_mut().maximized = Some(WinId::ROOT);
    h.grab("B");
    h.point(WinId::ROOT, PAGE);
    assert_eq!(h.strip(WinId::ROOT), "[a]Bc", "nothing before the release");
    h.frames(20);
    assert!(!h.gap(WinId::ROOT), "the gap closes");
    h.button(WinId::ROOT, PAGE, false);
    let id = WinId(1);
    // (600, 550) on the screen, held at (120, 16); it is made lower to stay on the monitor.
    let place = h.app.window(id).unwrap().native.corner();
    assert_eq!(place, Some(pos2(480.0, 534.0)));
    h.frame();
    assert_eq!(
        (h.strip(WinId::ROOT), h.strip(id)),
        ("[a]c".into(), "[B]".into())
    );
    let moved = (id.viewport(), Cmd::OuterPosition(pos2(480.0, 534.0)));
    assert!(h.others.contains(&moved));
    let doc = h.app.tabs[h.index("B")].doc.as_ref().unwrap();
    assert!(doc.edit.restored, "its changes travel along");
    h.focus(id);
    h.rest();
}

#[test]
fn a_tab_goes_into_the_strip_of_another_window() {
    let (mut h, id) = Harness::two_windows();
    h.focus(WinId::ROOT);
    h.grab("A");
    let rect = h.tab_rect("d");
    let to = h.seen_from(WinId::ROOT, id, pos2(rect.left() + 2.0, rect.center().y));
    h.point(WinId::ROOT, to);
    assert!(h.gap(id), "the strip shows where it goes");
    h.frames(20);
    assert!(!h.gap(WinId::ROOT));
    assert_eq!(h.tab_rect("d"), rect, "the gap does not count");
    h.button(WinId::ROOT, to, false);
    assert_eq!(h.app.windows.focused, id, "it comes to the front");
    h.frame();
    assert_eq!(
        (h.strip(WinId::ROOT), h.strip(id)),
        ("[b]".into(), "c[A]d".into())
    );
    h.focus(id);
    h.rest();
}

#[test]
fn a_window_goes_with_its_only_tab() {
    let (mut h, id) = Harness::two_windows();
    let index = h.index("c");
    h.app.move_tab_to_window(index, Some(WinId::ROOT));
    h.frame();
    assert_eq!(
        (h.strip(WinId::ROOT), h.strip(id)),
        ("Ab[c]".into(), "[d]".into())
    );
    h.grab("d");
    let rect = h.tab_rect("A");
    let to = h.seen_from(id, WinId::ROOT, pos2(rect.left() - 2.0, rect.center().y));
    h.point(id, to);
    h.button(id, to, false);
    h.frame();
    assert_eq!(h.strip(WinId::ROOT), "[d]Abc");
    assert!(h.app.windows.single() && !h.drawn(id));
    h.focus(WinId::ROOT);
    h.rest();
}

#[test]
fn the_first_window_takes_over_the_one_its_only_tab_goes_to() {
    let (mut h, id) = Harness::two_windows();
    let index = h.index("b");
    h.app.move_tab_to_window(index, Some(id));
    h.frame();
    h.grab("A");
    let rect = h.tab_rect("c");
    let to = h.seen_from(WinId::ROOT, id, pos2(rect.right() + 2.0, rect.center().y));
    h.point(WinId::ROOT, to);
    h.button(WinId::ROOT, to, false);
    h.frame();
    assert_eq!(h.strip(WinId::ROOT), "c[A]db");
    assert!(h.app.windows.single() && !h.drawn(id));
}

#[test]
fn the_only_tab_moves_its_window() {
    let mut h = Harness::new(&["a"]);
    h.grab("a");
    h.point(WinId::ROOT, PAGE);
    h.button(WinId::ROOT, PAGE, false);
    // (600, 550) on the screen.
    let moved = Cmd::OuterPosition(pos2(480.0, 534.0));
    assert!(h.commands.contains(&moved), "{:?}", h.commands);
    assert!(h.app.windows.single() && h.nothing_is_dragged());

    h.screen.borrow_mut().maximized = Some(WinId::ROOT);
    h.grab("a");
    h.point(WinId::ROOT, PAGE);
    h.button(WinId::ROOT, PAGE, false);
    let moves = |c: &Cmd| matches!(c, Cmd::OuterPosition(_));
    assert!(!h.commands.iter().any(moves), "a maximized window stays");
    assert!(h.app.windows.single() && h.nothing_is_dragged());
    h.rest();
}

/// Cancels a drag over the other window with `cancel` and lets the button go.
fn cancelled(cancel: impl Fn(&mut Harness)) {
    for over_strip in [true, false] {
        let (mut h, id) = Harness::two_windows();
        h.focus(WinId::ROOT);
        h.grab("A");
        let to = if over_strip {
            h.tab_rect("d").center()
        } else {
            PAGE
        };
        let to = h.seen_from(WinId::ROOT, id, to);
        h.point(WinId::ROOT, to);
        assert_eq!(h.gap(id), over_strip);
        cancel(&mut h);
        h.frame();
        assert!(h.nothing_is_dragged());
        assert!(!h.gap(id));
        h.button(WinId::ROOT, to, false);
        h.frames(2);
        assert_eq!(
            (h.strip(WinId::ROOT), h.strip(id)),
            ("[A]b".into(), "c[d]".into())
        );
        assert_eq!(h.app.window_ids(), [WinId::ROOT, id]);
        h.rest();
    }
}

#[test]
fn escape_and_a_lost_focus_cancel_the_drag() {
    cancelled(|h| h.press(WinId::ROOT, egui::Key::Escape));
    cancelled(|h| h.focus(WinId(1)));
    cancelled(|h| {
        h.screen.borrow_mut().focused = None;
        h.frame();
    });
}

#[test]
fn another_button_does_not_drop_the_tab() {
    cancelled(|h| {
        let button = |pressed| egui::Event::PointerButton {
            pos: PAGE,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        h.send(WinId::ROOT, vec![button(true)]);
        h.send(WinId::ROOT, vec![button(false)]);
    });
}

#[test]
fn a_tab_or_a_window_that_vanishes_ends_the_drag() {
    // The dragged tab, and another one of its strip.
    for name in ["a", "b"] {
        let mut h = Harness::new(&["a", "b", "c"]);
        h.grab("a");
        h.point(WinId::ROOT, PAGE);
        let index = h.index(name);
        h.app.close_tab(index);
        h.frame();
        assert!(h.nothing_is_dragged());
        h.button(WinId::ROOT, PAGE, false);
        h.frame();
        assert!(h.app.windows.single());
        assert_eq!(h.app.tabs.len(), 2);
    }
    // The window it would go into: closed between the move and the release.
    let (mut h, id) = Harness::two_windows();
    h.focus(WinId::ROOT);
    h.grab("A");
    let to = h.seen_from(WinId::ROOT, id, h.tab_rect("d").center());
    h.point(WinId::ROOT, to);
    h.app.close_tabs_of_window(id);
    h.button(WinId::ROOT, to, false);
    h.frames(2);
    assert!(h.app.tabs.iter().any(|t| t.name() == "A"));
    assert!(h.nothing_is_dragged());
    // The window it comes from.
    let (mut h, id) = Harness::two_windows();
    h.grab("c");
    h.point(id, PAGE);
    h.app.close_tabs_of_window(id);
    h.frames(2);
    assert!(h.nothing_is_dragged() && h.app.windows.single());
    assert_eq!(h.strip(WinId::ROOT), "[A]b");
}

#[test]
fn full_screen_ends_the_drag() {
    let mut h = Harness::new(&["a", "b"]);
    h.grab("a");
    h.point(WinId::ROOT, PAGE);
    let ctx = h.ctx.clone();
    h.app.toggle_presentation(&ctx);
    h.frames(2);
    assert!(h.nothing_is_dragged());
    h.button(WinId::ROOT, PAGE, false);
    h.frames(2);
    assert!(h.app.windows.single());
}

#[test]
fn without_windows_of_the_system_tabs_are_only_reordered() {
    let mut h = Harness::new(&["a", "b"]);
    h.ctx.set_embed_viewports(true);
    h.frame();
    h.grab("a");
    let to = pos2(h.tab_rect("b").right(), 450.0);
    h.point(WinId::ROOT, to);
    h.button(WinId::ROOT, to, false);
    h.frame();
    assert_eq!(h.strip(WinId::ROOT), "b[a]");
    assert!(h.app.windows.single());
}

#[test]
fn two_new_windows_from_one_do_not_cover_each_other() {
    let mut h = Harness::new(&["a", "b", "c"]);
    for name in ["b", "c"] {
        let index = h.index(name);
        h.app.move_tab_to_window(index, None);
    }
    h.frame();
    let place = |h: &Harness, id| h.app.window(id).unwrap().native.corner();
    let (first, second) = (place(&h, WinId(1)), place(&h, WinId(2)));
    assert!(first.is_some() && second.is_some());
    assert_ne!(first, second);
}
