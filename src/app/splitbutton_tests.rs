//! The split Save button (#256) in headless frames, in the ribbon and in the toolbar.

use super::*;
use crate::app::quickaccess::{ribbon_button_menu, toolbar_button};
use crate::app::ribbon::group_buttons;
use crate::commands::{CommandState, Tab};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Ribbon,
    Toolbar,
}

const PLACES: [Place; 2] = [Place::Ribbon, Place::Toolbar];

/// What one frame drew of the button under test.
struct Frame {
    actions: Vec<Action>,
    icon: egui::Response,
    arrow: Option<egui::Response>,
    /// The height of the row (the group of the ribbon).
    height: f32,
    /// The texts painted, with their places.
    texts: Vec<(String, egui::Rect)>,
}

struct Rig {
    ctx: egui::Context,
    place: Place,
    id: &'static str,
    state: CommandState,
    time: f64,
}

fn command(id: &str) -> &'static Command {
    COMMANDS.iter().find(|c| c.id == id).unwrap()
}

/// A document with unsaved changes.
fn changed() -> CommandState {
    CommandState {
        has_document: true,
        can_save: true,
        ..Default::default()
    }
}

fn texts(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
    match shape {
        egui::Shape::Text(t) => {
            out.push((t.galley.text().to_owned(), t.visual_bounding_rect()));
        }
        egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
        _ => {}
    }
}

/// The context menu of the button, on the icon and on the arrow, as the program attaches it.
fn context_menus(icon: &egui::Response, arrow: &Option<egui::Response>, c: &Command) {
    for part in std::iter::once(icon).chain(arrow) {
        ribbon_button_menu(part, &[], c);
    }
}

impl Rig {
    fn new(place: Place, state: CommandState) -> Self {
        Self {
            ctx: egui::Context::default(),
            place,
            id: "file.save",
            state,
            time: 0.0,
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> Frame {
        self.time += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 600.0),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let (place, state, c) = (self.place, &self.state, command(self.id));
        let mut got = None;
        let mut actions = Vec::new();
        let mut height = 0.0;
        let mut out = self.ctx.run_ui(input, |ui| {
            let row = ui.horizontal(|ui| match place {
                Place::Ribbon => {
                    let cmds: Vec<_> = COMMANDS
                        .iter()
                        .filter(|k| k.tab == Tab::Home && k.group == c.group)
                        .collect();
                    for d in group_buttons(ui, &cmds, false, state) {
                        actions.extend(d.action);
                        if d.command == c {
                            context_menus(&d.response, &d.arrow, c);
                            got = Some((d.response, d.arrow));
                        }
                    }
                }
                Place::Toolbar => {
                    let (action, response, arrow) = toolbar_button(ui, c, state);
                    actions.extend(action);
                    context_menus(&response, &arrow, c);
                    got = Some((response, arrow));
                }
            });
            height = row.response.rect.height();
        });
        out.textures_delta.clear();
        let mut painted = Vec::new();
        out.shapes
            .iter()
            .for_each(|s| texts(&s.shape, &mut painted));
        let (icon, arrow) = got.unwrap();
        Frame {
            actions,
            height,
            icon,
            arrow,
            texts: painted,
        }
    }

    /// A click at `at`; every action of its frames and what is on the screen after it.
    fn click(&mut self, at: egui::Pos2, button: egui::PointerButton) -> (Vec<Action>, Frame) {
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut actions = Vec::new();
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![press(true)],
            vec![press(false)],
            vec![],
        ] {
            actions.extend(self.frame(events).actions);
        }
        let last = self.frame(vec![]);
        actions.extend(last.actions.iter().copied());
        (actions, last)
    }

    fn left(&mut self, at: egui::Pos2) -> (Vec<Action>, Frame) {
        self.click(at, egui::PointerButton::Primary)
    }

    /// The places of the icon and the arrow, once laid out.
    fn parts(&mut self) -> (egui::Pos2, egui::Pos2) {
        self.frame(vec![]);
        let f = self.frame(vec![]);
        (f.icon.rect.center(), f.arrow.unwrap().rect.center())
    }
}

/// The menu entry of `action`. The button of the ribbon reads the same as one of them, so the
/// lowest text is taken.
fn entry(frame: &Frame, action: Action) -> egui::Pos2 {
    let label = t!(command_of(action).unwrap().label);
    frame
        .texts
        .iter()
        .filter(|(t, _)| *t == label)
        .map(|(_, r)| r.center())
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap()
}

#[test]
fn only_save_is_split_and_its_entries_are_commands() {
    assert_eq!(menu_of("file.save"), [Action::Save, Action::SaveAs]);
    for c in COMMANDS {
        assert_eq!(menu_of(c.id).is_empty(), c.id != "file.save", "{}", c.id);
        for a in menu_of(c.id) {
            assert!(command_of(*a).is_some(), "{a:?}");
        }
    }
}

#[test]
fn the_icon_saves_and_opens_no_menu() {
    for place in PLACES {
        let mut rig = Rig::new(place, changed());
        let (icon, _) = rig.parts();
        let (actions, _) = rig.left(icon);
        assert_eq!(actions, [Action::Save], "{place:?}");
        assert!(!egui::Popup::is_any_open(&rig.ctx), "{place:?}");
    }
}

#[test]
fn the_arrow_opens_the_menu_and_its_entries_run_their_commands() {
    for place in PLACES {
        for action in [Action::Save, Action::SaveAs] {
            let mut rig = Rig::new(place, changed());
            let (_, arrow) = rig.parts();
            let (actions, menu) = rig.left(arrow);
            assert!(actions.is_empty(), "{place:?} {actions:?}");
            assert!(egui::Popup::is_any_open(&rig.ctx));
            let entry = entry(&menu, action);
            // Above the overlay of a minimised ribbon, which ignores clicks there.
            let layer = rig.ctx.layer_id_at(entry).unwrap();
            assert_eq!(layer.order, egui::Order::Foreground);
            let shortcut = crate::shortcuts::of(command_of(action).unwrap()).unwrap();
            let shortcut = crate::shortcuts::shown(&rig.ctx, &shortcut);
            assert!(menu.texts.iter().any(|(t, _)| *t == shortcut), "{shortcut}");
            let (actions, _) = rig.left(entry);
            assert_eq!(actions, [action], "{place:?}");
            assert!(!egui::Popup::is_any_open(&rig.ctx));
        }
    }
}

#[test]
fn without_changes_only_save_as_works() {
    for place in PLACES {
        let state = CommandState {
            has_document: true,
            ..Default::default()
        };
        let mut rig = Rig::new(place, state);
        let (icon, arrow) = rig.parts();
        assert!(rig.left(icon).0.is_empty(), "{place:?}");
        assert!(!egui::Popup::is_any_open(&rig.ctx));
        let (_, menu) = rig.left(arrow);
        // Save is there but disabled: a click on it runs nothing.
        assert!(
            rig.left(entry(&menu, Action::Save)).0.is_empty(),
            "{place:?}"
        );
        // egui may have closed the menu with that click.
        let (_, menu) = if egui::Popup::is_any_open(&rig.ctx) {
            (Vec::new(), rig.frame(vec![]))
        } else {
            rig.left(arrow)
        };
        let (actions, _) = rig.left(entry(&menu, Action::SaveAs));
        assert_eq!(actions, [Action::SaveAs], "{place:?}");
    }
}

#[test]
fn without_a_document_the_arrow_does_nothing() {
    for place in PLACES {
        let mut rig = Rig::new(place, CommandState::default());
        let (icon, arrow) = rig.parts();
        for at in [icon, arrow] {
            assert!(rig.left(at).0.is_empty(), "{place:?}");
            assert!(!egui::Popup::is_any_open(&rig.ctx), "{place:?}");
        }
    }
}

#[test]
fn a_right_click_opens_the_context_menu_only() {
    for place in PLACES {
        for on_arrow in [false, true] {
            let mut rig = Rig::new(place, changed());
            let (icon, arrow) = rig.parts();
            let at = if on_arrow { arrow } else { icon };
            let (actions, f) = rig.click(at, egui::PointerButton::Secondary);
            assert!(actions.is_empty(), "{place:?}");
            let arrow = f.arrow.clone().unwrap();
            let part = if on_arrow { &arrow } else { &f.icon };
            let context = egui::Popup::default_response_id(part);
            assert!(egui::Popup::is_id_open(&rig.ctx, context), "{place:?}");
            let split = arrow.id.with("split_menu");
            assert!(!egui::Popup::is_id_open(&rig.ctx, split), "{place:?}");
            assert!(f.texts.iter().any(|(t, _)| *t == t!("quick.add")));
        }
    }
}

#[test]
fn a_left_click_after_a_right_click_on_the_arrow_never_shows_both_menus() {
    for place in PLACES {
        let mut rig = Rig::new(place, changed());
        let (_, at) = rig.parts();
        rig.click(at, egui::PointerButton::Secondary);
        // The context menu lies at the pointer, so the arrow may be under it: click beside it.
        let (actions, f) = rig.left(at - egui::vec2(1.0, 1.0));
        assert!(actions.is_empty(), "{place:?}");
        let arrow = f.arrow.unwrap();
        let split = egui::Popup::is_id_open(&rig.ctx, arrow.id.with("split_menu"));
        let context = egui::Popup::is_id_open(&rig.ctx, egui::Popup::default_response_id(&arrow));
        assert!(split && !context, "{place:?} {split} {context}");
    }
}

#[test]
fn the_other_buttons_stay_plain() {
    for place in PLACES {
        let mut rig = Rig::new(place, changed());
        rig.id = "file.save_as";
        assert!(rig.frame(vec![]).arrow.is_none(), "{place:?}");
    }
}

#[test]
fn the_button_keeps_its_height_at_every_zoom() {
    for (place, height) in [(Place::Ribbon, 68.0), (Place::Toolbar, 24.0)] {
        for z in [1.0, 1.5] {
            let mut rig = Rig::new(place, changed());
            uizoom::set_zoom(&rig.ctx, uizoom::Part::Interface, z);
            let mut f = None;
            for _ in 0..2 {
                let ctx = rig.ctx.clone();
                uizoom::with_ctx_zoom(&ctx, z, || f = Some(rig.frame(vec![])));
            }
            let f = f.unwrap();
            let arrow = f.arrow.unwrap().rect;
            assert_eq!(f.height, height * z, "{place:?}");
            assert_eq!(f.icon.rect.height(), height * z, "{place:?}");
            assert_eq!(arrow.height(), height * z, "{place:?}");
            assert_eq!(arrow.left(), f.icon.rect.right(), "{place:?}");
        }
    }
}
