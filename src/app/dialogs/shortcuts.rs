//! Help → Keyboard Shortcuts (#117): a searchable table of every command with its shortcut, made from
//! the registry; a shortcut is changed, removed or reset here and the change is saved at once.

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::shortcuts::{self, Refused};
use egui::{Key, KeyboardShortcut, Modifiers};

/// What the Keyboard Shortcuts window edits.
#[derive(Default)]
pub(in crate::app) struct ShortcutsDialog {
    search: String,
    /// The command (id) chosen in the table.
    selected: Option<&'static str>,
    /// The next key combination pressed becomes the shortcut of the selected command.
    capturing: bool,
    /// Why the last change was refused.
    error: Option<String>,
}

impl ShortcutsDialog {
    /// A key is being captured: the commands must not run on it.
    pub(in crate::app) fn capturing(&self) -> bool {
        self.capturing
    }
}

/// The key combination pressed in this frame, or `Esc` as `None` inside `Some`: `Some(None)`
/// cancels the capture.
fn pressed(ui: &egui::Ui) -> Option<Option<KeyboardShortcut>> {
    ui.input_mut(|i| {
        // As on a US layout the capture records Ctrl+Shift+Plus for the main-row `+` key (#162);
        // a combination that is taken is not an exception here.
        crate::keylayout::rewrite(&mut i.events, crate::keylayout::system_aliases, |_| false);
        let found = i.events.iter().find_map(|e| match e {
            // Ctrl / Shift / Alt pressed first come as keys of their own: wait for the real key.
            egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if !shortcuts::is_modifier_key(*key) => Some((*key, *modifiers)),
            _ => None,
        })?;
        let (key, m) = found;
        // The key is ours: the window must not close on Esc, nothing else may act on it.
        i.events
            .retain(|e| !matches!(e, egui::Event::Key { key: k, .. } if *k == key));
        if key == Key::Escape {
            return Some(None);
        }
        let modifiers = Modifiers {
            alt: m.alt,
            shift: m.shift,
            command: m.command,
            ..Modifiers::NONE
        };
        Some(Some(KeyboardShortcut::new(modifiers, key)))
    })
}

impl App {
    pub(in crate::app) fn shortcuts_window(&mut self, ctx: &egui::Context) {
        if !self.shortcuts_win.is_open() {
            // A closed window does not keep a capture running.
            self.shortcuts_dlg.capturing = false;
            return;
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("shortcuts.title"),
            default_size: [640.0, 560.0],
            min_size: [480.0, 360.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.shortcuts_win, ToolWindow::new("shortcuts"));
        let mut state = std::mem::take(&mut self.cfg.shortcuts_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.shortcuts_dlg);
        let mut overrides = self.cfg.shortcuts.clone();
        let mut copied = false;
        window.show(ctx, native, &spec, &mut state, |ui| {
            copied = shortcuts_content(ui, &mut dlg, &mut overrides);
        });
        // A closed window does not keep a capture running.
        if !window.is_open() {
            dlg.capturing = false;
        }
        self.shortcuts_win = window;
        self.shortcuts_dlg = dlg;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.shortcuts_window = state;
        if overrides != self.cfg.shortcuts {
            self.cfg.shortcuts = overrides;
            shortcuts::install(&self.cfg.shortcuts);
            self.cfg_dirty = true;
        }
        if copied {
            self.info(t!("shortcuts.copied"));
        }
    }
}

/// The text of a row of the table: the translated tab and command, and the shortcut.
fn cells(ctx: &egui::Context, r: &shortcuts::Row) -> [String; 3] {
    [
        t!(r.command.tab.label()),
        t!(r.command.label),
        r.shortcut
            .map(|s| crate::shortcuts::shown(ctx, &s))
            .unwrap_or_default(),
    ]
}

/// Draws the window; returns whether the table was copied.
fn shortcuts_content(
    ui: &mut egui::Ui,
    dlg: &mut ShortcutsDialog,
    overrides: &mut std::collections::BTreeMap<String, Option<String>>,
) -> bool {
    let mut copied = false;
    if dlg.capturing
        && let Some(captured) = pressed(ui)
    {
        dlg.capturing = false;
        if let (Some(id), Some(s)) = (dlg.selected, captured) {
            dlg.error = match shortcuts::assign(overrides, id, &s) {
                Ok(()) => None,
                Err(Refused::Reserved) => Some(t!("shortcuts.reserved")),
                Err(Refused::Taken(other)) => Some(t!(
                    "shortcuts.taken",
                    shortcut = crate::shortcuts::shown(ui.ctx(), &s),
                    command = t!(other.label)
                )),
            };
        }
    }
    let effective = shortcuts::Effective::build(overrides);
    let rows = shortcuts::rows(&effective);
    let ctx = ui.ctx().clone();
    let shown: Vec<(&shortcuts::Row, [String; 3])> = rows
        .iter()
        .map(|r| (r, cells(&ctx, r)))
        .filter(|(_, c)| shortcuts::matches(&dlg.search, &c[0], &c[1], &c[2]))
        .collect();
    ui.horizontal(|ui| {
        ui.label(t!("shortcuts.search"));
        ui.add(
            egui::TextEdit::singleline(&mut dlg.search)
                .hint_text(t!("shortcuts.search.hint"))
                .desired_width(ui.available_width() - 8.0),
        );
    });
    let selected = dlg
        .selected
        .and_then(|id| rows.iter().find(|r| r.command.id == id));
    ui.horizontal_wrapped(|ui| {
        let change = if dlg.capturing {
            t!("shortcuts.press")
        } else {
            t!("shortcuts.change")
        };
        if ui
            .add_enabled(
                selected.is_some() && !dlg.capturing,
                egui::Button::new(change),
            )
            .clicked()
        {
            dlg.capturing = true;
            dlg.error = None;
        }
        if ui
            .add_enabled(
                selected.is_some_and(|r| r.shortcut.is_some()),
                egui::Button::new(t!("shortcuts.remove")),
            )
            .clicked()
            && let Some(id) = dlg.selected
        {
            shortcuts::remove(overrides, id);
            dlg.capturing = false;
            dlg.error = None;
        }
        if ui
            .add_enabled(
                selected.is_some_and(|r| r.changed),
                egui::Button::new(t!("shortcuts.reset")),
            )
            .clicked()
            && let Some(id) = dlg.selected
        {
            overrides.remove(id);
            dlg.capturing = false;
            dlg.error = None;
        }
        if ui
            .add_enabled(
                !overrides.is_empty(),
                egui::Button::new(t!("shortcuts.reset_all")),
            )
            .clicked()
        {
            overrides.clear();
            dlg.capturing = false;
            dlg.error = None;
        }
        if ui.button(t!("shortcuts.copy")).clicked() {
            let mut text = format!(
                "{}\t{}\t{}\n",
                t!("shortcuts.col.tab"),
                t!("shortcuts.col.command"),
                t!("shortcuts.col.shortcut")
            );
            for (_, c) in &shown {
                text.push_str(&c.join("\t"));
                text.push('\n');
            }
            ui.ctx().copy_text(text);
            copied = true;
        }
    });
    if let Some(error) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    } else if dlg.capturing {
        ui.weak(t!("shortcuts.press.hint"));
    }
    ui.separator();
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            egui::Grid::new("shortcuts_grid")
                .num_columns(3)
                .striped(true)
                .spacing([16.0, 4.0])
                .show(ui, |ui| {
                    ui.strong(t!("shortcuts.col.tab"));
                    ui.strong(t!("shortcuts.col.command"));
                    ui.strong(t!("shortcuts.col.shortcut"));
                    ui.end_row();
                    for (r, c) in &shown {
                        let on = dlg.selected == Some(r.command.id);
                        let mut clicked = false;
                        for (n, text) in c.iter().enumerate() {
                            let mut text = egui::RichText::new(text);
                            if n == 2 && r.changed {
                                text = text.strong();
                            }
                            clicked |= ui.selectable_label(on, text).clicked();
                        }
                        ui.end_row();
                        if clicked && !on {
                            dlg.selected = Some(r.command.id);
                            dlg.capturing = false;
                            dlg.error = None;
                        }
                    }
                });
        });
    copied
}
