//! A request to close that comes in one frame with input (#245): what the input changes is asked
//! about.

use super::*;
use egui::accesskit::{Action, ActionRequest, Role, TreeId};

impl Harness {
    /// *Organize → Rotate Right* of a main window, pressed as UI Automation does it; the event
    /// waits for the next frame.
    fn rotate_waits(&mut self, id: WinId) {
        self.ctx.enable_accesskit();
        self.app.cfg.ribbon_tab = crate::commands::Tab::Organize.id().into();
        for tab in &mut self.app.tabs {
            tab.doc.as_mut().unwrap().edit.pages_allowed = true;
        }
        self.frames(2);
        let label = t!("organize.rotate_right");
        let mut screen = self.screen.borrow_mut();
        let mut trees = screen.trees.iter().filter(|(v, _)| *v == id.viewport());
        let node = trees.find_map(|(_, tree)| {
            let mut nodes = tree.nodes.iter();
            nodes.find(|(_, n)| {
                n.role() == Role::Button && !n.is_disabled() && n.label() == Some(&*label)
            })
        });
        let press = egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: node.expect("the button").0,
            data: None,
        });
        screen.events.insert(id, vec![press]);
    }
}

#[test]
fn a_change_in_the_frame_of_the_close_request_is_asked_about() {
    let mut h = Harness::new(&["a"]);
    h.rotate_waits(WinId::ROOT);
    h.close(WinId::ROOT);
    assert!(h.commands.contains(&Cmd::CancelClose));
    h.frames(2);
    assert_eq!(h.asked().as_deref(), Some("a"));
    assert!(!h.commands.contains(&Cmd::Close));
    h.give_up();
    h.frame();
    assert!(h.commands.contains(&Cmd::Close));
}

#[test]
fn a_change_in_the_frame_a_further_window_closes_is_asked_about() {
    let mut h = Harness::new(&["a", "b"]);
    let id = h.in_new_window("b");
    h.rotate_waits(id);
    h.close(id);
    h.frames(2);
    assert_eq!(h.asked().as_deref(), Some("b"));
    assert_eq!(h.strip(id), "[b]");
    h.discard();
    assert_eq!(h.strip(id), "-");

    // All windows at once: the end of the program.
    let mut h = Harness::new(&["a", "b"]);
    let id = h.in_new_window("b");
    h.rotate_waits(id);
    h.close_all(&[WinId::ROOT, id]);
    assert!(h.commands.contains(&Cmd::CancelClose));
    h.frames(2);
    assert_eq!(h.asked().as_deref(), Some("b"));
}

#[test]
fn without_input_the_program_closes_at_once() {
    let mut h = Harness::new(&["a"]);
    h.close(WinId::ROOT);
    assert!(!h.commands.contains(&Cmd::CancelClose));

    // Input that changes nothing: one frame later.
    let mut h = Harness::new(&["a"]);
    let moved = egui::Event::PointerMoved(pos2(5.0, 5.0));
    let mut screen = h.screen.borrow_mut();
    screen.events.insert(WinId::ROOT, vec![moved]);
    drop(screen);
    h.close(WinId::ROOT);
    assert!(h.commands.contains(&Cmd::CancelClose));
    h.frame();
    assert!(h.commands.contains(&Cmd::Close));
}

/// While the system does not let the program draw, eframe runs `logic` alone: the input waits.
#[test]
fn a_held_request_waits_for_a_frame_that_is_drawn() {
    // eframe tells the hook about the input that waits, `run_logic` does not hand it on.
    let logic_only = |h: &mut Harness, close: bool| {
        if close {
            h.screen.borrow_mut().closing.push(WinId::ROOT);
        }
        let mut input = h.screen.borrow_mut().input(ViewportId::ROOT);
        h.screen.borrow_mut().closing.clear();
        let events = input.events.clone();
        let mut frame = eframe::Frame::_new_kittest();
        eframe::App::raw_input_hook(&mut h.app, &h.ctx, &mut input);
        let app = &mut h.app;
        let output = h
            .ctx
            .run_logic(&input, |ctx| eframe::App::logic(app, ctx, &mut frame));
        h.screen.borrow_mut().events.insert(WinId::ROOT, events);
        let mut commands = output.viewport_commands.into_iter();
        let root = commands.find(|(id, _)| *id == ViewportId::ROOT);
        root.map(|c| c.1).unwrap_or_default()
    };
    let mut h = Harness::new(&["a"]);
    h.rotate_waits(WinId::ROOT);
    assert!(logic_only(&mut h, true).contains(&Cmd::CancelClose));
    assert!(!logic_only(&mut h, false).contains(&Cmd::Close));
    h.frames(3);
    assert_eq!(h.asked().as_deref(), Some("a"));

    // It never draws again: the program can be closed all the same.
    let mut h = Harness::new(&["a"]);
    h.rotate_waits(WinId::ROOT);
    logic_only(&mut h, true);
    let closed = (0..5).any(|_| logic_only(&mut h, false).contains(&Cmd::Close));
    assert!(closed);
}
