//! Split View (#114): two views of the same document, one above the other or side by side. The
//! pure parts: the choice of the commands, where the halves are and which half has the focus.

use eframe::egui;

/// How the document area is split.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDir {
    /// One view above the other (View → Split Horizontally).
    Horizontal,
    /// The views side by side (View → Split Vertically).
    Vertical,
}

/// The space between the halves (points); the divider is drawn in it and can be dragged.
pub const DIVIDER: f32 = 6.0;
/// The smallest share of a half.
const MIN_RATIO: f32 = 0.1;

/// The split after choosing `chosen` while the split is `now`: the checked direction again
/// removes the split, the other one turns it.
pub fn toggled(now: Option<SplitDir>, chosen: SplitDir) -> Option<SplitDir> {
    if now == Some(chosen) {
        None
    } else {
        Some(chosen)
    }
}

/// The share of the first half, kept away from the edges.
pub fn clamp_ratio(ratio: f32) -> f32 {
    if ratio.is_finite() {
        ratio.clamp(MIN_RATIO, 1.0 - MIN_RATIO)
    } else {
        0.5
    }
}

/// The two halves of `rect` (top / left first) and the divider between them; `ratio` is the share
/// of the first half.
pub fn halves(rect: egui::Rect, dir: SplitDir, ratio: f32) -> ([egui::Rect; 2], egui::Rect) {
    let ratio = clamp_ratio(ratio);
    match dir {
        SplitDir::Horizontal => {
            let room = (rect.height() - DIVIDER).max(0.0);
            let y = (rect.min.y + room * ratio).round();
            let first = egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x, y));
            let divider = egui::Rect::from_min_max(
                egui::pos2(rect.min.x, y),
                egui::pos2(rect.max.x, y + DIVIDER),
            );
            let second = egui::Rect::from_min_max(egui::pos2(rect.min.x, y + DIVIDER), rect.max);
            ([first, second], divider)
        }
        SplitDir::Vertical => {
            let room = (rect.width() - DIVIDER).max(0.0);
            let x = (rect.min.x + room * ratio).round();
            let first = egui::Rect::from_min_max(rect.min, egui::pos2(x, rect.max.y));
            let divider = egui::Rect::from_min_max(
                egui::pos2(x, rect.min.y),
                egui::pos2(x + DIVIDER, rect.max.y),
            );
            let second = egui::Rect::from_min_max(egui::pos2(x + DIVIDER, rect.min.y), rect.max);
            ([first, second], divider)
        }
    }
}

/// The new share of the first half after the divider was dragged by `delta` in `rect`.
pub fn dragged_ratio(rect: egui::Rect, dir: SplitDir, ratio: f32, delta: egui::Vec2) -> f32 {
    let (moved, room) = match dir {
        SplitDir::Horizontal => (delta.y, rect.height() - DIVIDER),
        SplitDir::Vertical => (delta.x, rect.width() - DIVIDER),
    };
    if room <= 0.0 {
        return clamp_ratio(ratio);
    }
    clamp_ratio(ratio + moved / room)
}

/// Whether this frame's input moves the focus (#165): a button was pressed, a notch of the wheel
/// (or Ctrl + wheel) arrived, a pinch gesture is under way. The raw events count, not the
/// smoothed scroll and zoom of egui: those coast on for a while after the last notch and would
/// take the focus when the pointer crosses into the other half right after a scroll.
pub fn takes_focus(pressed: bool, events: &[egui::Event], multi_touch: bool) -> bool {
    pressed
        || multi_touch
        || events
            .iter()
            .any(|e| matches!(e, egui::Event::MouseWheel { .. } | egui::Event::Zoom(_)))
}

/// The half with the focus after this frame's input: the one under the pointer when a button was
/// pressed or the wheel turned (`active`), else the one that had it.
pub fn focus_after(
    focused: usize,
    halves: &[egui::Rect; 2],
    pointer: Option<egui::Pos2>,
    active: bool,
) -> usize {
    if !active {
        return focused;
    }
    pointer
        .and_then(|pos| halves.iter().position(|r| r.contains(pos)))
        .unwrap_or(focused)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(406.0, 206.0))
    }

    #[test]
    fn the_checked_direction_unsplits_the_other_turns() {
        use SplitDir::*;
        assert_eq!(toggled(None, Horizontal), Some(Horizontal));
        assert_eq!(toggled(Some(Horizontal), Horizontal), None);
        assert_eq!(toggled(Some(Horizontal), Vertical), Some(Vertical));
        assert_eq!(toggled(Some(Vertical), Vertical), None);
    }

    #[test]
    fn halves_share_the_area_around_the_divider() {
        let ([a, b], d) = halves(rect(), SplitDir::Horizontal, 0.5);
        assert_eq!(a.min, rect().min);
        assert_eq!(a.height(), 100.0);
        assert_eq!(d.height(), DIVIDER);
        assert_eq!(b.min.y, d.max.y);
        assert_eq!(b.max, rect().max);
        assert_eq!(a.width(), rect().width());
        let ([a, b], d) = halves(rect(), SplitDir::Vertical, 0.5);
        assert_eq!(a.width(), 200.0);
        assert_eq!((d.min.x, d.max.x), (a.max.x, b.min.x));
        assert_eq!(b.max, rect().max);
        assert_eq!(b.height(), rect().height());
    }

    #[test]
    fn the_divider_drags_within_limits() {
        let r = rect();
        let moved = dragged_ratio(r, SplitDir::Horizontal, 0.5, egui::vec2(0.0, 50.0));
        assert!((moved - 0.75).abs() < 1e-6);
        // Sideways movement does not move a horizontal divider.
        assert_eq!(
            dragged_ratio(r, SplitDir::Horizontal, 0.5, egui::vec2(80.0, 0.0)),
            0.5
        );
        assert_eq!(
            dragged_ratio(r, SplitDir::Vertical, 0.5, egui::vec2(-5000.0, 0.0)),
            MIN_RATIO
        );
        assert_eq!(clamp_ratio(f32::NAN), 0.5);
    }

    #[test]
    fn the_focus_follows_a_click_or_the_wheel() {
        let (h, _) = halves(rect(), SplitDir::Horizontal, 0.5);
        let in_second = Some(egui::pos2(50.0, 200.0));
        // Only moving the pointer over the other half does not take the focus.
        assert_eq!(focus_after(0, &h, in_second, false), 0);
        assert_eq!(focus_after(0, &h, in_second, true), 1);
        assert_eq!(focus_after(1, &h, Some(egui::pos2(50.0, 30.0)), true), 0);
        // A click outside of both halves (the ribbon, the divider) keeps it.
        assert_eq!(focus_after(1, &h, Some(egui::pos2(50.0, 5.0)), true), 1);
        assert_eq!(focus_after(1, &h, None, true), 1);
    }

    #[test]
    fn a_coasting_wheel_does_not_take_the_focus_a_notch_does() {
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -1.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        };
        let ctrl_wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::CTRL,
        };
        let (h, _) = halves(rect(), SplitDir::Horizontal, 0.5);
        let in_second = Some(egui::pos2(50.0, 200.0));
        // The smoothed scroll still runs but no raw event arrived: nothing moves.
        let coasting = takes_focus(false, &[egui::Event::PointerGone], false);
        assert_eq!(focus_after(0, &h, in_second, coasting), 0);
        // A real notch (also with Ctrl, the zoom) over the other half moves it.
        for event in [wheel, ctrl_wheel, egui::Event::Zoom(1.1)] {
            let active = takes_focus(false, &[event], false);
            assert_eq!(focus_after(0, &h, in_second, active), 1);
        }
        assert!(takes_focus(true, &[], false));
        assert!(takes_focus(false, &[], true));
        assert!(!takes_focus(false, &[], false));
    }
}
