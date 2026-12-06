//! The command registry: **one list** every part of the UI is built from.
//!
//! A command is declared once in [`COMMANDS`]; the menus, the keyboard shortcuts and (issue #5) the
//! ribbon and the shortcuts window are generated from it, so a new feature registers its command
//! here and appears everywhere. Handlers are not stored in the table: a command names an
//! [`Action`] and `App::run_action` executes it (keeps this module free of the UI state and the
//! table a plain `const`).

use eframe::egui::{Key, KeyboardShortcut, Modifiers};

/// The ribbon tabs (modelled on PDF-XChange Editor), in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // the ribbon (#5) lists them all; commands of the other tabs come with their features
pub enum Tab {
    Home,
    View,
    Comment,
    Protect,
    Form,
    Organize,
    Convert,
    Share,
    Review,
    Accessibility,
    Bookmarks,
    Help,
}

#[allow(dead_code)] // see `Tab`
impl Tab {
    pub const ALL: [Tab; 12] = [
        Tab::Home,
        Tab::View,
        Tab::Comment,
        Tab::Protect,
        Tab::Form,
        Tab::Organize,
        Tab::Convert,
        Tab::Share,
        Tab::Review,
        Tab::Accessibility,
        Tab::Bookmarks,
        Tab::Help,
    ];

    /// The translation key of the tab title.
    pub fn label(self) -> &'static str {
        match self {
            Tab::Home => "tab.home",
            Tab::View => "tab.view",
            Tab::Comment => "tab.comment",
            Tab::Protect => "tab.protect",
            Tab::Form => "tab.form",
            Tab::Organize => "tab.organize",
            Tab::Convert => "tab.convert",
            Tab::Share => "tab.share",
            Tab::Review => "tab.review",
            Tab::Accessibility => "tab.accessibility",
            Tab::Bookmarks => "tab.bookmarks",
            Tab::Help => "tab.help",
        }
    }
}

/// The menus of the menu bar a command can be listed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    File,
    Help,
}

/// What a command does; executed by `App::run_action`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Exit,
    About,
}

/// What the enabled predicates may look at. Extended as features need it.
#[derive(Clone, Copy, Debug, Default)]
pub struct CommandState {
    /// A document is open in the active tab (set by the document tabs, #4).
    #[allow(dead_code)] // read by the commands of the next issues
    pub has_document: bool,
}

#[allow(dead_code)] // id, icon, tab and group are read by the ribbon (#5) and the shortcuts window
pub struct Command {
    /// Stable id, e.g. "file.exit" (used by the configuration of shortcuts, the command line …).
    pub id: &'static str,
    /// Translation key of the label.
    pub label: &'static str,
    /// Id of the SVG icon of the ribbon (#5); empty = none.
    pub icon: &'static str,
    pub tab: Tab,
    /// Translation key of the ribbon group the command belongs to.
    pub group: &'static str,
    /// The menu bar menu that lists the command, if any.
    pub menu: Option<Menu>,
    pub shortcut: Option<KeyboardShortcut>,
    pub enabled: fn(&CommandState) -> bool,
    pub action: Action,
}

fn always(_: &CommandState) -> bool {
    true
}

pub const COMMANDS: &[Command] = &[
    Command {
        id: "file.exit",
        label: "menu.file.exit",
        icon: "exit",
        tab: Tab::Home,
        group: "group.file",
        menu: Some(Menu::File),
        shortcut: Some(KeyboardShortcut::new(Modifiers::COMMAND, Key::Q)),
        enabled: always,
        action: Action::Exit,
    },
    Command {
        id: "help.about",
        label: "menu.help.about",
        icon: "info",
        tab: Tab::Help,
        group: "group.help",
        menu: Some(Menu::Help),
        shortcut: Some(KeyboardShortcut::new(Modifiers::NONE, Key::F1)),
        enabled: always,
        action: Action::About,
    },
];

/// The commands listed in a menu, in registry order.
pub fn menu_commands(menu: Menu) -> impl Iterator<Item = &'static Command> {
    COMMANDS.iter().filter(move |c| c.menu == Some(menu))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_and_shortcuts_are_unique() {
        let mut ids = HashSet::new();
        let mut shortcuts = HashSet::new();
        for c in COMMANDS {
            assert!(ids.insert(c.id), "duplicate command id {}", c.id);
            if let Some(s) = c.shortcut {
                assert!(
                    shortcuts.insert((s.modifiers, s.logical_key)),
                    "shortcut of {} is used twice",
                    c.id
                );
            }
        }
    }

    /// Every label, group and tab key exists in every built-in language.
    #[test]
    fn translation_keys_exist() {
        for (code, map) in crate::i18n::builtin_catalogs() {
            let mut keys: Vec<&str> = Tab::ALL.iter().map(|t| t.label()).collect();
            for c in COMMANDS {
                keys.push(c.label);
                keys.push(c.group);
            }
            for k in keys {
                assert!(map.contains_key(k), "{code}: missing translation key {k}");
            }
        }
    }

    #[test]
    fn every_menu_command_is_found_by_its_menu() {
        assert_eq!(menu_commands(Menu::File).count(), 1);
        assert_eq!(menu_commands(Menu::Help).count(), 1);
    }
}
