//! The logic of the presentation mode (#116) that needs no window: which key does what, how the
//! black / white screen toggles, how a page is stepped to, when the page advances by itself and
//! when the toolbar and the mouse cursor hide. The UI part is `app/fullscreen.rs`.

use std::time::{Duration, Instant};

/// How long after the last mouse move the thin toolbar and the mouse cursor stay.
pub const IDLE_HIDE: Duration = Duration::from_secs(2);

/// One notch of the mouse wheel in points (a touchpad sends many small steps that add up).
pub const WHEEL_STEP: f32 = 50.0;

/// The keys of a presentation (no modifier, except Shift + Space).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PKey {
    Right,
    Down,
    PageDown,
    Space,
    Enter,
    N,
    Left,
    Up,
    PageUp,
    Backspace,
    P,
    ShiftSpace,
    Home,
    End,
    B,
    W,
}

/// Every key the presentation uses (the UI consumes them).
pub const ALL_KEYS: [PKey; 16] = [
    PKey::Right,
    PKey::Down,
    PKey::PageDown,
    PKey::Space,
    PKey::Enter,
    PKey::N,
    PKey::Left,
    PKey::Up,
    PKey::PageUp,
    PKey::Backspace,
    PKey::P,
    PKey::ShiftSpace,
    PKey::Home,
    PKey::End,
    PKey::B,
    PKey::W,
];

/// What a key (or a click, the wheel) does in a presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PAction {
    Next,
    Prev,
    First,
    Last,
    ToggleBlack,
    ToggleWhite,
}

/// The action of a key; nothing when no presentation runs (plain full screen leaves the keys to
/// the viewer, and the letters must not act then).
pub fn action_of(key: PKey, presenting: bool) -> Option<PAction> {
    if !presenting {
        return None;
    }
    Some(match key {
        PKey::Right | PKey::Down | PKey::PageDown | PKey::Space | PKey::Enter | PKey::N => {
            PAction::Next
        }
        PKey::Left | PKey::Up | PKey::PageUp | PKey::Backspace | PKey::P | PKey::ShiftSpace => {
            PAction::Prev
        }
        PKey::Home => PAction::First,
        PKey::End => PAction::Last,
        PKey::B => PAction::ToggleBlack,
        PKey::W => PAction::ToggleWhite,
    })
}

/// What the presentation shows instead of the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Screen {
    #[default]
    Page,
    Black,
    White,
}

impl Screen {
    /// The screen after an action: B / W toggle their screen (and switch to the other one), any
    /// page change shows the page again.
    pub fn after(self, action: PAction) -> Screen {
        match (action, self) {
            (PAction::ToggleBlack, Screen::Black) => Screen::Page,
            (PAction::ToggleBlack, _) => Screen::Black,
            (PAction::ToggleWhite, Screen::White) => Screen::Page,
            (PAction::ToggleWhite, _) => Screen::White,
            _ => Screen::Page,
        }
    }
}

/// When the page advances by itself next, `secs` after `from` (None = off).
pub fn advance_due(secs: u32, from: Instant) -> Option<Instant> {
    (secs > 0).then(|| from + Duration::from_secs(u64::from(secs)))
}

/// What the timer does at `now`: `Some(true)` = turn the page, `Some(false)` = the time has
/// come but this is the last page (the timer stops), `None` = not yet / off.
pub fn advance_tick(due: Option<Instant>, now: Instant, page: usize, count: usize) -> Option<bool> {
    let due = due?;
    if now < due {
        return None;
    }
    Some(page + 1 < count)
}

/// The wheel: the sum of the movement so far and the new `delta` (points, positive = up). Returns
/// the sum left over and the turn: +1 next page (wheel down), -1 previous page (wheel up).
pub fn wheel_turn(sum: f32, delta: f32) -> (f32, i32) {
    let sum = sum + delta;
    if sum <= -WHEEL_STEP {
        (0.0, 1)
    } else if sum >= WHEEL_STEP {
        (0.0, -1)
    } else {
        (sum, 0)
    }
}

/// The thin toolbar shows while the mouse moved lately or the pointer is on it.
pub fn toolbar_visible(since_move: Duration, pointer_on_bar: bool) -> bool {
    pointer_on_bar || since_move < IDLE_HIDE
}

/// The time left until the toolbar / the cursor hides (None = hidden already).
pub fn hide_in(since_move: Duration) -> Option<Duration> {
    IDLE_HIDE.checked_sub(since_move).filter(|d| !d.is_zero())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_map_to_their_actions() {
        use PAction::*;
        use PKey::*;
        let expected = [
            (Right, Next),
            (Down, Next),
            (PageDown, Next),
            (Space, Next),
            (Enter, Next),
            (N, Next),
            (Left, Prev),
            (Up, Prev),
            (PageUp, Prev),
            (Backspace, Prev),
            (P, Prev),
            (ShiftSpace, Prev),
            (Home, First),
            (End, Last),
            (B, ToggleBlack),
            (W, ToggleWhite),
        ];
        assert_eq!(expected.len(), ALL_KEYS.len());
        for (key, action) in expected {
            assert_eq!(action_of(key, true), Some(action), "{key:?}");
        }
    }

    #[test]
    fn keys_do_nothing_without_a_presentation() {
        for key in ALL_KEYS {
            assert_eq!(action_of(key, false), None, "{key:?}");
        }
    }

    #[test]
    fn black_and_white_toggle_and_page_keys_leave_them() {
        let s = Screen::Page.after(PAction::ToggleBlack);
        assert_eq!(s, Screen::Black);
        assert_eq!(s.after(PAction::ToggleBlack), Screen::Page);
        assert_eq!(s.after(PAction::ToggleWhite), Screen::White);
        for a in [PAction::Next, PAction::Prev, PAction::First, PAction::Last] {
            assert_eq!(Screen::Black.after(a), Screen::Page);
            assert_eq!(Screen::White.after(a), Screen::Page);
        }
    }

    #[test]
    fn stepping_stops_at_the_first_and_the_last_page() {
        use crate::view::step_spread;
        // The presentation steps through `go_relative`, which clamps (Single view).
        let go = |from, delta| step_spread(from, delta, 5, false, false);
        assert_eq!(go(0, -1), 0);
        assert_eq!(go(4, 1), 4);
        assert_eq!(go(2, 1), 3);
        assert_eq!(go(2, -1), 1);
    }

    #[test]
    fn auto_advance_is_off_at_zero_and_stops_at_the_end() {
        let t0 = Instant::now();
        assert_eq!(advance_due(0, t0), None);
        let due = advance_due(5, t0);
        assert_eq!(due, Some(t0 + Duration::from_secs(5)));
        let soon = t0 + Duration::from_secs(4);
        let late = t0 + Duration::from_secs(5);
        assert_eq!(advance_tick(due, soon, 0, 3), None);
        assert_eq!(advance_tick(due, late, 0, 3), Some(true));
        assert_eq!(advance_tick(due, late, 1, 3), Some(true));
        assert_eq!(advance_tick(due, late, 2, 3), Some(false));
        assert_eq!(advance_tick(None, late, 0, 3), None);
    }

    #[test]
    fn wheel_turns_a_page_per_notch() {
        assert_eq!(wheel_turn(0.0, -50.0), (0.0, 1));
        assert_eq!(wheel_turn(0.0, 50.0), (0.0, -1));
        // A touchpad: small steps add up.
        let (s, t) = wheel_turn(0.0, -20.0);
        assert_eq!(t, 0);
        let (s, t) = wheel_turn(s, -20.0);
        assert_eq!(t, 0);
        assert_eq!(wheel_turn(s, -20.0), (0.0, 1));
    }

    #[test]
    fn toolbar_and_cursor_hide_after_two_seconds() {
        assert!(toolbar_visible(Duration::from_millis(500), false));
        assert!(!toolbar_visible(Duration::from_secs(3), false));
        assert!(toolbar_visible(Duration::from_secs(30), true));
        assert_eq!(
            hide_in(Duration::from_millis(500)),
            Some(Duration::from_millis(1500))
        );
        assert_eq!(hide_in(Duration::from_secs(2)), None);
        assert_eq!(hide_in(Duration::from_secs(9)), None);
    }
}
