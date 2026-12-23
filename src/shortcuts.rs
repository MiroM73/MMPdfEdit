//! Keyboard shortcuts the user can change (#117): the text form kept in the settings, the effective
//! shortcut of every command (built-in one + the overrides of `Config::shortcuts`), the conflict
//! check and the rows of the shortcuts window. Pure functions; the window is `app/dialogs/shortcuts.rs`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, OnceLock, RwLock};

use eframe::egui::{Key, KeyboardShortcut, Modifiers};

use crate::commands::{COMMANDS, Command, ShortcutScope, Tab, text_field_uses};

/// The shortcut as text, e.g. `Ctrl+Shift+K` or `PageDown` (the modifiers in the order Ctrl, Alt,
/// Shift). Stable: it is stored in the settings.
pub fn format(s: &KeyboardShortcut) -> String {
    let mut text = String::new();
    if s.modifiers.command || s.modifiers.ctrl {
        text.push_str("Ctrl+");
    }
    if s.modifiers.alt {
        text.push_str("Alt+");
    }
    if s.modifiers.shift {
        text.push_str("Shift+");
    }
    text.push_str(s.logical_key.name());
    text
}

/// The shortcut as the user sees it (`Ctrl+Shift+K`, on a Mac with its symbols). egui writes the names
/// of the full stop and the comma out (`Ctrl+Period`); the keyboard shows the characters.
pub fn shown(ctx: &eframe::egui::Context, s: &KeyboardShortcut) -> String {
    let text = ctx.format_shortcut(s);
    let sign = match s.logical_key {
        Key::Period => ".",
        Key::Comma => ",",
        _ => return text,
    };
    match text.strip_suffix(s.logical_key.name()) {
        Some(modifiers) => format!("{modifiers}{sign}"),
        None => text,
    }
}

/// The shortcut a text made by [`format`] stands for; `None` for anything else. Built like the
/// shortcuts of the registry (Ctrl is `Modifiers::COMMAND`), so that they compare equal.
pub fn parse(text: &str) -> Option<KeyboardShortcut> {
    let mut rest = text.trim();
    let mut modifiers = Modifiers::NONE;
    loop {
        if let Some(r) = rest.strip_prefix("Ctrl+") {
            modifiers.command = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("Alt+") {
            modifiers.alt = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("Shift+") {
            modifiers.shift = true;
            rest = r;
        } else {
            break;
        }
    }
    // `Key::from_name` also takes single characters and aliases; only the names `format` writes
    // are accepted, so that a text always has one form.
    let key = Key::from_name(rest).filter(|k| k.name() == rest)?;
    Some(KeyboardShortcut::new(modifiers, key))
}

/// Why a shortcut cannot be given to a command.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// The key is kept by the program (Esc closes windows and cancels the capture).
    Reserved,
    /// Another command has this shortcut.
    Taken(&'static Command),
}

/// A shortcut of a command in use: where it works and what it is.
type Entry = (KeyboardShortcut, ShortcutScope);

/// The shortcut each command has now.
#[derive(Default)]
pub struct Effective {
    by_id: HashMap<&'static str, Entry>,
}

/// A shortcut the user may give to a command.
fn assignable(s: &KeyboardShortcut) -> bool {
    s.logical_key != Key::Escape && !is_modifier_key(s.logical_key)
}

/// A Ctrl / Shift / Alt / Windows key itself: egui 0.37 reports it as a key press of its own, it is
/// never the key of a shortcut (the capture waits for the key pressed with it).
pub fn is_modifier_key(key: Key) -> bool {
    matches!(
        key,
        Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight
            | Key::SuperLeft
            | Key::SuperRight
    )
}

/// The scope of a shortcut a user chose: a key a text field uses stays with the field.
fn scope_of(s: &KeyboardShortcut) -> ShortcutScope {
    if text_field_uses(s) {
        ShortcutScope::Viewer
    } else {
        ShortcutScope::Global
    }
}

impl Effective {
    /// The built-in shortcuts with the `overrides` applied. An unknown id, a text that does not
    /// parse and an override that collides with another command's shortcut are ignored (a
    /// hand-edited file), the first command of the registry wins.
    pub fn build(overrides: &BTreeMap<String, Option<String>>) -> Self {
        let mut by_id = HashMap::new();
        // The commands that keep their built-in shortcut come first: an override never takes it.
        for c in COMMANDS {
            if let (None, Some(s)) = (overrides.get(c.id), c.shortcut) {
                by_id.insert(c.id, (s, c.scope));
            }
        }
        for c in COMMANDS {
            match overrides.get(c.id) {
                None | Some(None) => {}
                Some(Some(text)) => {
                    let valid = parse(text).filter(assignable);
                    let free = |s: &KeyboardShortcut| by_id.values().all(|(o, _)| o != s);
                    match valid {
                        Some(s) if free(&s) => {
                            by_id.insert(c.id, (s, scope_of(&s)));
                        }
                        // Unusable: the command keeps the shortcut it was built with, when free.
                        _ => {
                            if let Some(s) = c.shortcut.filter(free) {
                                by_id.insert(c.id, (s, c.scope));
                            }
                        }
                    }
                }
            }
        }
        Self { by_id }
    }

    /// The shortcut of a command and where it works.
    pub fn get(&self, c: &Command) -> Option<Entry> {
        self.by_id.get(c.id).copied()
    }

    /// The command that has this shortcut.
    pub fn owner(&self, s: &KeyboardShortcut) -> Option<&'static Command> {
        COMMANDS
            .iter()
            .find(|c| self.by_id.get(c.id).is_some_and(|(o, _)| o == s))
    }
}

/// Whether command `id` may get `s`: not a reserved key and not the shortcut of another command.
pub fn check(
    overrides: &BTreeMap<String, Option<String>>,
    id: &str,
    s: &KeyboardShortcut,
) -> Result<(), Refused> {
    if !assignable(s) {
        return Err(Refused::Reserved);
    }
    match Effective::build(overrides).owner(s) {
        Some(other) if other.id != id => Err(Refused::Taken(other)),
        _ => Ok(()),
    }
}

/// Gives command `id` the shortcut `s` (kept in `overrides`; the built-in one needs no entry).
pub fn assign(
    overrides: &mut BTreeMap<String, Option<String>>,
    id: &str,
    s: &KeyboardShortcut,
) -> Result<(), Refused> {
    check(overrides, id, s)?;
    let builtin = COMMANDS
        .iter()
        .find(|c| c.id == id)
        .and_then(|c| c.shortcut);
    if builtin.as_ref() == Some(s) {
        overrides.remove(id);
    } else {
        overrides.insert(id.to_owned(), Some(format(s)));
    }
    Ok(())
}

/// Takes the shortcut of command `id` away.
pub fn remove(overrides: &mut BTreeMap<String, Option<String>>, id: &str) {
    let builtin = COMMANDS
        .iter()
        .find(|c| c.id == id)
        .and_then(|c| c.shortcut);
    if builtin.is_some() {
        overrides.insert(id.to_owned(), None);
    } else {
        overrides.remove(id);
    }
}

/// One row of the shortcuts window.
pub struct Row {
    pub command: &'static Command,
    pub shortcut: Option<KeyboardShortcut>,
    /// Differs from the built-in shortcut.
    pub changed: bool,
}

/// A row for every command of the registry (also those without a shortcut), by ribbon tab.
pub fn rows(effective: &Effective) -> Vec<Row> {
    let mut rows: Vec<Row> = COMMANDS
        .iter()
        .map(|c| {
            let shortcut = effective.get(c).map(|(s, _)| s);
            Row {
                command: c,
                shortcut,
                changed: shortcut != c.shortcut,
            }
        })
        .collect();
    let order = |t: Tab| Tab::ALL.iter().position(|x| *x == t).unwrap_or(usize::MAX);
    rows.sort_by_key(|r| order(r.command.tab));
    rows
}

/// Whether a row matches the words of the search box (every word is part of the tab, the command
/// or the shortcut; case does not matter).
pub fn matches(query: &str, tab: &str, command: &str, shortcut: &str) -> bool {
    let haystack = format!("{tab}\n{command}\n{shortcut}").to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| haystack.contains(word))
}

fn current_cell() -> &'static RwLock<Arc<Effective>> {
    static CURRENT: OnceLock<RwLock<Arc<Effective>>> = OnceLock::new();
    CURRENT.get_or_init(|| RwLock::new(Arc::new(Effective::build(&BTreeMap::new()))))
}

/// Makes the shortcuts of `overrides` the ones the program uses (at start and after a change), so
/// the key dispatch and every shortcut shown read them without rebuilding.
pub fn install(overrides: &BTreeMap<String, Option<String>>) {
    let built = Arc::new(Effective::build(overrides));
    if let Ok(mut cell) = current_cell().write() {
        *cell = built;
    }
}

/// The shortcuts in use now.
pub fn current() -> Arc<Effective> {
    current_cell()
        .read()
        .map(|c| c.clone())
        .unwrap_or_else(|_| Arc::new(Effective::default()))
}

/// The shortcut command `c` has now, for tooltips and menus.
pub fn of(c: &Command) -> Option<KeyboardShortcut> {
    current().get(c).map(|(s, _)| s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> BTreeMap<String, Option<String>> {
        BTreeMap::new()
    }

    fn sc(m: Modifiers, k: Key) -> KeyboardShortcut {
        KeyboardShortcut::new(m, k)
    }

    #[test]
    fn the_full_stop_is_shown_as_the_key_says() {
        let ctx = eframe::egui::Context::default();
        let text = |k| shown(&ctx, &sc(Modifiers::COMMAND, k));
        assert!(text(Key::Period).ends_with('.') && !text(Key::Period).contains("Period"));
        assert!(text(Key::Comma).ends_with(','));
        assert!(text(Key::K).ends_with('K'));
    }

    #[test]
    fn every_builtin_shortcut_survives_text() {
        for c in COMMANDS {
            if let Some(s) = c.shortcut {
                assert_eq!(parse(&format(&s)), Some(s), "{}", c.id);
            }
        }
        assert_eq!(
            format(&sc(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::K)),
            "Ctrl+Shift+K"
        );
        assert_eq!(format(&sc(Modifiers::NONE, Key::PageDown)), "PageDown");
    }

    #[test]
    fn bad_text_does_not_parse() {
        for text in [
            "",
            "Ctrl+",
            "Ctrl+Shift",
            "Ctrl+Nothing",
            "ctrl+k",
            "k",
            "Ctrl+k",
        ] {
            assert_eq!(parse(text), None, "{text:?}");
        }
        assert_eq!(
            parse(" Ctrl+Alt+Shift+F5 "),
            Some(sc(
                Modifiers::COMMAND
                    .plus(Modifiers::ALT)
                    .plus(Modifiers::SHIFT),
                Key::F5
            ))
        );
    }

    #[test]
    fn without_overrides_the_registry_is_effective() {
        let eff = Effective::build(&none());
        for c in COMMANDS {
            assert_eq!(eff.get(c), c.shortcut.map(|s| (s, c.scope)), "{}", c.id);
        }
    }

    #[test]
    fn a_changed_and_a_removed_shortcut_are_effective() {
        let mut o = none();
        let new = sc(Modifiers::COMMAND.plus(Modifiers::ALT), Key::K);
        assign(&mut o, "file.open", &new).unwrap();
        remove(&mut o, "file.save");
        let eff = Effective::build(&o);
        let by = |id: &str| COMMANDS.iter().find(|c| c.id == id).unwrap();
        assert_eq!(eff.get(by("file.open")), Some((new, ShortcutScope::Global)));
        assert_eq!(eff.get(by("file.save")), None);
        // The freed Ctrl+O and Ctrl+S can go to other commands now.
        let freed = sc(Modifiers::COMMAND, Key::O);
        assert_eq!(check(&o, "file.save", &freed), Ok(()));
    }

    #[test]
    fn a_taken_shortcut_names_the_other_command() {
        let ctrl_o = sc(Modifiers::COMMAND, Key::O);
        match check(&none(), "file.save", &ctrl_o) {
            Err(Refused::Taken(c)) => assert_eq!(c.id, "file.open"),
            other => panic!("{other:?}"),
        }
        // The command's own shortcut is no conflict.
        assert_eq!(check(&none(), "file.open", &ctrl_o), Ok(()));
        assert_eq!(
            check(&none(), "file.open", &sc(Modifiers::NONE, Key::Escape)),
            Err(Refused::Reserved)
        );
        // A lone modifier key is no shortcut.
        assert_eq!(
            check(
                &none(),
                "file.open",
                &sc(Modifiers::COMMAND, Key::ControlLeft)
            ),
            Err(Refused::Reserved)
        );
        let mut o = none();
        assert!(assign(&mut o, "file.save", &ctrl_o).is_err());
        assert!(o.is_empty(), "a refused change is not stored");
    }

    #[test]
    fn the_builtin_shortcut_needs_no_entry_and_reset_removes_it() {
        let mut o = none();
        let ctrl_s = sc(Modifiers::COMMAND, Key::S);
        remove(&mut o, "file.save");
        assert_eq!(o.get("file.save"), Some(&None));
        assign(&mut o, "file.save", &ctrl_s).unwrap();
        assert!(o.is_empty());
        // A command without a built-in shortcut: removing leaves nothing.
        remove(&mut o, "comments.import");
        assert!(o.is_empty());
    }

    #[test]
    fn the_scope_of_a_custom_shortcut_follows_the_text_field_rule() {
        let mut o = none();
        assign(&mut o, "comments.import", &sc(Modifiers::NONE, Key::J)).unwrap();
        assign(&mut o, "comments.export", &sc(Modifiers::COMMAND, Key::J)).unwrap();
        let eff = Effective::build(&o);
        let by = |id: &str| COMMANDS.iter().find(|c| c.id == id).unwrap();
        assert_eq!(
            eff.get(by("comments.import")).unwrap().1,
            ShortcutScope::Viewer
        );
        assert_eq!(
            eff.get(by("comments.export")).unwrap().1,
            ShortcutScope::Global
        );
    }

    #[test]
    fn a_bad_config_is_ignored() {
        let mut o = none();
        o.insert("no.such.command".into(), Some("Ctrl+K".into()));
        o.insert("file.open".into(), Some("garbage".into()));
        // Collides with Ctrl+S of Save, which keeps it.
        o.insert("file.save_as".into(), Some("Ctrl+S".into()));
        let eff = Effective::build(&o);
        let by = |id: &str| COMMANDS.iter().find(|c| c.id == id).unwrap();
        assert_eq!(
            eff.get(by("file.open")).map(|e| e.0),
            by("file.open").shortcut
        );
        assert_eq!(
            eff.get(by("file.save")).map(|e| e.0),
            Some(sc(Modifiers::COMMAND, Key::S))
        );
        assert_ne!(
            eff.get(by("file.save_as")).map(|e| e.0),
            Some(sc(Modifiers::COMMAND, Key::S))
        );
    }

    /// The table of the shortcuts window is the registry: every command once, with its effective
    /// shortcut.
    #[test]
    fn the_rows_match_the_registry() {
        let mut o = none();
        assign(
            &mut o,
            "file.open",
            &sc(Modifiers::COMMAND.plus(Modifiers::ALT), Key::K),
        )
        .unwrap();
        remove(&mut o, "file.save");
        let eff = Effective::build(&o);
        let rows = rows(&eff);
        assert_eq!(rows.len(), COMMANDS.len());
        for c in COMMANDS {
            let mine: Vec<_> = rows.iter().filter(|r| r.command.id == c.id).collect();
            assert_eq!(mine.len(), 1, "{}", c.id);
            assert_eq!(mine[0].shortcut, eff.get(c).map(|e| e.0), "{}", c.id);
        }
        let changed: Vec<_> = rows
            .iter()
            .filter(|r| r.changed)
            .map(|r| r.command.id)
            .collect();
        assert_eq!(changed.len(), 2);
        assert!(changed.contains(&"file.open") && changed.contains(&"file.save"));
    }

    #[test]
    fn the_search_looks_at_every_column() {
        assert!(matches("", "Home", "Open", "Ctrl+O"));
        assert!(matches("home open", "Home", "Open", "Ctrl+O"));
        assert!(matches("CTRL+o", "Home", "Open", "Ctrl+O"));
        assert!(!matches("save", "Home", "Open", "Ctrl+O"));
    }
}
