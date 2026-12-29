//! Headless frames of the Quick Launch box, with the key handling in the order of the frame loop.

use super::*;
use crate::commands::CommandState;
use std::collections::BTreeMap;

// Other tests switch the language while these run: the queries are shortcuts, which are the same
// in every language.
struct Rig {
    ctx: egui::Context,
    quick: QuickLaunch,
    state: CommandState,
    shortcuts: Effective,
    width: f32,
    time: f64,
    /// The commands that shortcuts and the box asked for.
    ran: Vec<Action>,
    /// Keys the handlers after the box still saw.
    left: Vec<egui::Key>,
}

impl Rig {
    fn new() -> Self {
        // A user's shortcut of one letter: it must stay with the box while typing.
        let overrides = BTreeMap::from([("tool.hand".to_owned(), Some("H".to_owned()))]);
        let mut rig = Rig {
            ctx: egui::Context::default(),
            quick: QuickLaunch::default(),
            state: CommandState {
                has_document: true,
                page_count: 3,
                ..Default::default()
            },
            shortcuts: Effective::build(&overrides),
            width: 900.0,
            time: 0.0,
            ran: Vec::new(),
            left: Vec::new(),
        };
        rig.frame(Vec::new());
        rig
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.width, 700.0),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            self.quick.keys(&ctx, self.state.full_screen);
            let typing = ctx.text_edit_focused();
            for action in engine::shortcut_actions(&ctx, &self.shortcuts, &self.state, typing) {
                if action == Action::QuickLaunch {
                    self.quick.activate();
                }
                self.ran.push(action);
            }
            self.left = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key {
                            key, pressed: true, ..
                        } => Some(*key),
                        _ => None,
                    })
                    .collect()
            });
            if !self.state.full_screen {
                let run = egui::CentralPanel::default()
                    .show(ui, |ui| {
                        ui.horizontal(|ui| self.quick.show(ui, &self.state)).inner
                    })
                    .inner;
                self.ran.extend(run);
            }
        });
        out.textures_delta.clear();
    }

    fn press(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        self.frame(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
    }

    fn key(&mut self, key: egui::Key) {
        self.press(key, egui::Modifiers::NONE);
    }

    fn open(&mut self) {
        self.press(egui::Key::Period, egui::Modifiers::COMMAND);
        assert_eq!(self.ran.pop(), Some(Action::QuickLaunch));
        self.frame(Vec::new());
        assert!(self.has_focus(), "Ctrl+. focuses the box");
    }

    fn type_text(&mut self, text: &str) {
        self.frame(vec![egui::Event::Text(text.to_owned())]);
        self.frame(Vec::new());
    }

    fn has_focus(&self) -> bool {
        let id = box_id(&self.ctx);
        self.ctx.memory(|m| m.has_focus(id))
    }

    fn found(&self) -> Vec<&'static str> {
        let index = self.quick.index.as_ref().unwrap();
        self.quick
            .hits
            .iter()
            .map(|h| index.commands[h.index].id)
            .collect()
    }

    fn list_height(&self) -> f32 {
        self.quick.list_rect.map_or(0.0, |r| r.height())
    }
}

#[test]
fn the_list_opens_from_two_characters() {
    let mut rig = Rig::new();
    rig.open();
    rig.type_text("o");
    assert!(rig.quick.list_rect.is_none());
    rig.type_text("p");
    assert!(rig.quick.list_rect.is_some());
    rig.key(egui::Key::Backspace);
    rig.frame(Vec::new());
    assert!(rig.quick.list_rect.is_none());
}

#[test]
fn typing_arrows_and_enter_run_the_selected_command() {
    let mut rig = Rig::new();
    rig.open();
    rig.type_text("ctrl+1");
    assert_eq!(rig.found()[0], "view.actual_size");
    rig.key(egui::Key::Enter);
    assert_eq!(rig.ran, [Action::ActualSize]);
    assert!(rig.quick.text.is_empty() && !rig.has_focus());
    assert!(rig.quick.list_rect.is_none());

    rig.ran.clear();
    rig.open();
    rig.type_text("ctrl");
    let found = rig.found();
    for _ in 0..2 {
        rig.key(egui::Key::ArrowDown);
    }
    rig.key(egui::Key::ArrowUp);
    assert_eq!(rig.quick.selected, 1);
    assert!(rig.left.is_empty(), "the arrows stay in the list");
    // No wrap at the start.
    for _ in 0..3 {
        rig.key(egui::Key::ArrowUp);
    }
    assert_eq!(rig.quick.selected, 0);
    rig.key(egui::Key::PageDown);
    assert_eq!(rig.quick.selected, rig.quick.page.min(found.len() - 1));
    assert!(rig.ran.is_empty());
}

#[test]
fn esc_closes_and_gives_the_focus_back() {
    let mut rig = Rig::new();
    rig.open();
    rig.type_text("zoom");
    rig.key(egui::Key::Escape);
    assert!(rig.left.is_empty(), "nobody else sees that Esc");
    assert!(!rig.has_focus());
    rig.frame(Vec::new());
    assert!(rig.quick.list_rect.is_none() && rig.quick.text.is_empty());
    assert!(rig.ran.is_empty());
}

#[test]
fn typing_does_not_reach_the_tool_shortcuts() {
    let mut rig = Rig::new();
    // Without the box the letter is the tool's.
    rig.key(egui::Key::H);
    assert_eq!(rig.ran, [Action::HandTool]);
    rig.ran.clear();
    rig.open();
    rig.key(egui::Key::H);
    rig.key(egui::Key::Delete);
    rig.key(egui::Key::PageDown);
    assert!(rig.ran.is_empty());
}

#[test]
fn a_disabled_command_does_not_run() {
    let mut rig = Rig::new();
    rig.state = CommandState::default();
    rig.frame(Vec::new());
    rig.open();
    rig.type_text("ctrl+1");
    rig.key(egui::Key::Enter);
    assert!(rig.ran.is_empty());
    assert!(rig.quick.list_rect.is_some() && rig.has_focus());
}

/// The height follows the number of rows, also when it grows again, and stays on the screen.
#[test]
fn the_list_is_as_high_as_its_rows() {
    let mut rig = Rig::new();
    rig.open();
    rig.type_text("ctrl+1");
    rig.frame(Vec::new());
    let one = rig.list_height();
    assert_eq!(rig.found().len(), 1);
    assert!(one > 20.0 && one < 80.0, "{one}");
    rig.quick.text = "ctrl".into();
    rig.frame(Vec::new());
    rig.frame(Vec::new());
    let many = rig.quick.list_rect.unwrap();
    assert!(many.height() > 400.0, "{many:?}");
    assert!(many.max.y <= 700.0, "{many:?}");
    rig.quick.text = "ctrl+1".into();
    rig.frame(Vec::new());
    rig.frame(Vec::new());
    assert!((rig.list_height() - one).abs() < 1.0);
    rig.quick.text = "qqqq".into();
    rig.frame(Vec::new());
    rig.frame(Vec::new());
    assert!(rig.found().is_empty() && rig.list_height() < one);
}

/// A click on a row runs it, a click outside closes the list.
#[test]
fn clicks() {
    let click = |rig: &mut Rig, at: egui::Pos2| {
        rig.frame(vec![egui::Event::PointerMoved(at)]);
        for pressed in [true, false] {
            rig.frame(vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        rig.frame(Vec::new());
    };
    let mut rig = Rig::new();
    rig.open();
    rig.type_text("ctrl+1");
    rig.frame(Vec::new());
    let row = rig.quick.list_rect.unwrap().center();
    click(&mut rig, row);
    assert_eq!(rig.ran, [Action::ActualSize]);
    assert!(!rig.has_focus() && rig.quick.list_rect.is_none());

    rig.ran.clear();
    rig.open();
    rig.type_text("zoom");
    click(&mut rig, egui::pos2(880.0, 690.0));
    assert!(rig.quick.list_rect.is_none() && !rig.has_focus());
    assert!(rig.ran.is_empty());
}

/// In a narrow window only the magnifier is in the row; the shortcut opens the box.
#[test]
fn a_narrow_row_opens_the_box_on_demand() {
    let mut rig = Rig::new();
    rig.width = 120.0;
    rig.frame(Vec::new());
    assert!(!rig.quick.compact);
    rig.open();
    assert!(rig.quick.compact);
    rig.type_text("ctrl+1");
    rig.key(egui::Key::Enter);
    assert_eq!(rig.ran, [Action::ActualSize]);
    rig.frame(Vec::new());
    assert!(!rig.quick.compact);
}

/// Full screen does not draw the toolbar: nothing of the box stays behind.
#[test]
fn full_screen_leaves_no_box_behind() {
    let mut rig = Rig::new();
    rig.open();
    rig.type_text("zoom");
    rig.state.full_screen = true;
    rig.frame(Vec::new());
    assert!(!rig.has_focus() && !rig.quick.open);
    rig.press(egui::Key::Period, egui::Modifiers::COMMAND);
    assert!(rig.ran.is_empty());
    rig.state.full_screen = false;
    rig.frame(Vec::new());
    assert!(!rig.has_focus() && rig.quick.list_rect.is_none());
}
