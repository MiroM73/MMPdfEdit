//! Ctrl+Shift+Plus / Minus on keyboard layouts where `+` and `-` are typed without Shift (#162).
//!
//! egui reports the logical key of an event, or the physical one when the character has no egui
//! key. On a Slovak layout the `+` key (the position of US `1`) gives Ctrl+Shift+`1`, which would
//! run Actual Size (a shortcut also matches with an extra Shift), and the `-` key gives `_`, which
//! is no key at all (it falls back to the physical `Slash`). [`rewrite`] turns such events into
//! `Key::Plus` / `Key::Minus` before the shortcuts are matched; the layout is asked only when a
//! Ctrl+Shift key press is there (no caching, so a layout switch needs no tracking).
//!
//! Known limit: Ctrl+Shift + keypad `/` cannot be told from the Slovak `-` key (both are
//! `Key::Slash` at the physical `Slash` position) and also rotates counterclockwise there.

use eframe::egui::{Event, Key, Modifiers};

/// The physical keys (as egui reports them) that type `+` and `-` without Shift on the current
/// layout; `None` when the character needs Shift or is not on the layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Aliases {
    pub plus: Option<Key>,
    pub minus: Option<Key>,
}

/// The aliases of the layout in use (none outside Windows).
pub fn system_aliases() -> Aliases {
    #[cfg(windows)]
    {
        win::aliases()
    }
    #[cfg(not(windows))]
    {
        Aliases::default()
    }
}

/// The egui key at the US position of a keyboard scan code of the main block.
#[cfg(any(windows, test))]
pub fn key_of_scancode(scancode: u32) -> Option<Key> {
    Some(match scancode {
        0x02 => Key::Num1,
        0x03 => Key::Num2,
        0x04 => Key::Num3,
        0x05 => Key::Num4,
        0x06 => Key::Num5,
        0x07 => Key::Num6,
        0x08 => Key::Num7,
        0x09 => Key::Num8,
        0x0A => Key::Num9,
        0x0B => Key::Num0,
        0x0C => Key::Minus,
        0x0D => Key::Equals,
        0x1A => Key::OpenBracket,
        0x1B => Key::CloseBracket,
        0x27 => Key::Semicolon,
        0x28 => Key::Quote,
        0x29 => Key::Backtick,
        0x2B => Key::Backslash,
        0x33 => Key::Comma,
        0x34 => Key::Period,
        0x35 => Key::Slash,
        _ => return None,
    })
}

fn navigation(key: Key) -> bool {
    matches!(
        key,
        Key::End
            | Key::Home
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::PageUp
            | Key::PageDown
            | Key::Insert
            | Key::Delete
    )
}

/// Rewrites the Ctrl+Shift key presses made with the `+` / `-` key of the layout to
/// `Key::Plus` / `Key::Minus`. `aliases` is asked at most once and only when such a press is there.
/// `exact` tells whether a command has exactly the combination (Ctrl+Shift and this key) as its
/// shortcut: then the event stays as it is.
pub fn rewrite(
    events: &mut [Event],
    aliases: impl FnOnce() -> Aliases,
    exact: impl Fn(Key) -> bool,
) {
    let candidate = |e: &Event| {
        matches!(e, Event::Key { key, physical_key: Some(_), pressed: true, modifiers, .. }
            if modifiers.command && modifiers.shift && !modifiers.alt
                && !matches!(key, Key::Plus | Key::Minus) && !navigation(*key))
    };
    if !events.iter().any(candidate) {
        return;
    }
    let aliases = aliases();
    for e in events.iter_mut().filter(|e| candidate(e)) {
        let Event::Key {
            key, physical_key, ..
        } = e
        else {
            continue;
        };
        let physical = *physical_key;
        let to = if physical.is_some() && physical == aliases.plus {
            Key::Plus
        } else if physical.is_some() && physical == aliases.minus {
            Key::Minus
        } else {
            continue;
        };
        if !exact(*key) {
            *key = to;
        }
    }
}

/// The combination the shortcuts are compared with: Ctrl+Shift and `key`.
pub fn ctrl_shift() -> Modifiers {
    Modifiers::COMMAND.plus(Modifiers::SHIFT)
}

#[cfg(windows)]
mod win {
    use super::{Aliases, key_of_scancode};

    type Hkl = *mut core::ffi::c_void;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetKeyboardLayout(thread: u32) -> Hkl;
        #[cfg(test)]
        fn GetKeyboardLayoutList(count: i32, list: *mut Hkl) -> i32;
        fn VkKeyScanExW(ch: u16, hkl: Hkl) -> i16;
        fn MapVirtualKeyExW(code: u32, map_type: u32, hkl: Hkl) -> u32;
    }

    /// The physical key that types `ch` without any modifier on the layout `hkl`.
    fn plain_key(ch: char, hkl: Hkl) -> Option<eframe::egui::Key> {
        // SAFETY: plain calls with a character and the handle of an input locale; they read
        // system tables and have no other requirement.
        let vk = unsafe { VkKeyScanExW(ch as u16, hkl) };
        // -1: not on the layout; the high byte is the shift state (0: no Shift / Ctrl / Alt).
        if vk == -1 || (vk >> 8) & 0xFF != 0 {
            return None;
        }
        // SAFETY: as above; MAPVK_VK_TO_VSC = 0.
        let scan = unsafe { MapVirtualKeyExW((vk & 0xFF) as u32, 0, hkl) };
        key_of_scancode(scan)
    }

    pub fn aliases() -> Aliases {
        // SAFETY: thread 0 is the calling thread; the result is an input locale handle.
        let hkl = unsafe { GetKeyboardLayout(0) };
        Aliases {
            plus: plain_key('+', hkl),
            minus: plain_key('-', hkl),
        }
    }

    /// The aliases of every installed layout, with the language id (low word) of each (tests).
    #[cfg(test)]
    pub fn installed() -> Vec<(u16, Aliases)> {
        let mut list: [Hkl; 64] = [core::ptr::null_mut(); 64];
        // SAFETY: the buffer holds the 64 handles announced.
        let n = unsafe { GetKeyboardLayoutList(64, list.as_mut_ptr()) }.max(0) as usize;
        list[..n]
            .iter()
            .map(|&hkl| {
                let a = Aliases {
                    plus: plain_key('+', hkl),
                    minus: plain_key('-', hkl),
                };
                (hkl as usize as u16, a)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::COMMANDS;

    const SK: Aliases = Aliases {
        plus: Some(Key::Num1),
        minus: Some(Key::Slash),
    };
    const US: Aliases = Aliases {
        plus: None,
        minus: None,
    };
    /// Nordic: `+` is at the physical Minus position.
    const NORDIC: Aliases = Aliases {
        plus: Some(Key::Minus),
        minus: Some(Key::Slash),
    };

    fn press(key: Key, physical: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(physical),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn cs() -> Modifiers {
        ctrl_shift()
    }

    fn run(mut e: Event, aliases: Aliases, exact: bool) -> Key {
        rewrite(std::slice::from_mut(&mut e), || aliases, |_| exact);
        match e {
            Event::Key { key, .. } => key,
            _ => unreachable!(),
        }
    }

    #[test]
    fn slovak_main_row_keys_become_plus_and_minus() {
        assert_eq!(run(press(Key::Num1, Key::Num1, cs()), SK, false), Key::Plus);
        assert_eq!(
            run(press(Key::Slash, Key::Slash, cs()), SK, false),
            Key::Minus
        );
    }

    #[test]
    fn nothing_changes_without_aliases_or_on_other_keys() {
        assert_eq!(run(press(Key::Num1, Key::Num1, cs()), US, false), Key::Num1);
        // Slovak: Ctrl+Shift+2 stays (digits are typed with Shift there).
        assert_eq!(run(press(Key::Num2, Key::Num2, cs()), SK, false), Key::Num2);
        // No Ctrl, or Alt held.
        assert_eq!(
            run(press(Key::Num1, Key::Num1, Modifiers::SHIFT), SK, false),
            Key::Num1
        );
        assert_eq!(
            run(press(Key::Num1, Key::Num1, Modifiers::COMMAND), SK, false),
            Key::Num1
        );
        assert_eq!(
            run(
                press(Key::Num1, Key::Num1, cs().plus(Modifiers::ALT)),
                SK,
                false
            ),
            Key::Num1
        );
        // Released keys.
        let mut e = press(Key::Num1, Key::Num1, cs());
        if let Event::Key { pressed, .. } = &mut e {
            *pressed = false;
        }
        assert_eq!(run(e, SK, false), Key::Num1);
    }

    #[test]
    fn keypad_and_navigation_keys_stay() {
        // Nordic keypad minus reports Minus at the physical Minus position, which is `+` there.
        assert_eq!(
            run(press(Key::Minus, Key::Minus, cs()), NORDIC, false),
            Key::Minus
        );
        assert_eq!(
            run(press(Key::Plus, Key::Minus, cs()), NORDIC, false),
            Key::Plus
        );
        // Shift + keypad 1 with NumLock off is End.
        assert_eq!(run(press(Key::End, Key::Num1, cs()), SK, false), Key::End);
    }

    #[test]
    fn an_exactly_assigned_shortcut_stays() {
        assert_eq!(run(press(Key::Num1, Key::Num1, cs()), SK, true), Key::Num1);
    }

    #[test]
    fn aliases_are_asked_only_for_a_candidate() {
        let mut idle = [press(Key::A, Key::A, Modifiers::NONE)];
        rewrite(&mut idle, || panic!("asked"), |_| false);
        let mut ctrl_a = [press(Key::A, Key::A, Modifiers::COMMAND)];
        rewrite(&mut ctrl_a, || panic!("asked"), |_| false);
    }

    /// The command found like `App::handle_shortcuts` does: shortcuts with Shift first.
    fn command_for(events: Vec<Event>, aliases: Aliases) -> Option<&'static str> {
        let ctx = eframe::egui::Context::default();
        let mut found = None;
        let input = eframe::egui::RawInput {
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx();
            ctx.input_mut(|i| rewrite(&mut i.events, || aliases, |_| false));
            let effective = crate::shortcuts::current();
            let shifted = |c: &&crate::commands::Command| {
                effective.get(c).is_some_and(|(s, _)| s.modifiers.shift)
            };
            let all = || COMMANDS.iter();
            for c in all().filter(shifted).chain(all().filter(|c| !shifted(c))) {
                let Some((s, _)) = effective.get(c) else {
                    continue;
                };
                if found.is_none() && ctx.input_mut(|i| i.consume_shortcut(&s)) {
                    found = Some(c.id);
                }
            }
        });
        out.textures_delta.clear();
        found
    }

    #[test]
    fn slovak_ctrl_shift_plus_rotates_instead_of_actual_size() {
        let plus = vec![press(Key::Num1, Key::Num1, cs())];
        assert_eq!(command_for(plus.clone(), SK), Some("view.rotate_view_cw"));
        assert_eq!(command_for(plus, US), Some("view.actual_size"));
        let minus = vec![press(Key::Slash, Key::Slash, cs())];
        assert_eq!(command_for(minus, SK), Some("view.rotate_view_ccw"));
    }

    #[test]
    fn scancode_table_matches_the_us_positions() {
        assert_eq!(key_of_scancode(0x02), Some(Key::Num1));
        assert_eq!(key_of_scancode(0x0B), Some(Key::Num0));
        assert_eq!(key_of_scancode(0x0C), Some(Key::Minus));
        assert_eq!(key_of_scancode(0x35), Some(Key::Slash));
        assert_eq!(key_of_scancode(0x1E), None); // A
        assert_eq!(key_of_scancode(0x4E), None); // keypad +
    }

    #[cfg(windows)]
    #[test]
    fn the_real_query_is_plausible() {
        let a = system_aliases();
        // Both characters exist on every layout in some form; only the position differs.
        println!("aliases of the current layout: {a:?}");
        assert!(a.plus != Some(Key::Num9));
    }

    /// Only reads the installed layouts (never loads or switches one).
    #[cfg(windows)]
    #[test]
    fn installed_slovak_layout_gives_num1_and_slash() {
        for (lang, a) in win::installed() {
            println!("layout {lang:#06x}: {a:?}");
            if lang == 0x041B {
                assert_eq!(a, SK);
            }
        }
    }
}
