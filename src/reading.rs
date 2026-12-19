//! Places reached by reading (#175): where the view rested, so that Previous View leads back to
//! the places the reader really stayed at, not to every step of the wheel.
//!
//! `Settled` is pure (the time is a parameter, so it is tested without a clock): the view code
//! tells it where the top of the view is in every frame, and it says which place to push into the
//! history and how long to wait for the next check (the frame loop repaints once then, never
//! continuously).

use crate::pdf::links::ViewPlace;

/// How long the view has to stand still before it counts as rested (seconds).
pub const REST: f64 = 2.0;

/// How far (in pages) a place must be from the last recorded one to be worth a record.
pub const FAR: f32 = 1.0;

/// The distance of two places in pages: the page plus how far down it the top of the view is,
/// as a fraction of the page height, so it works for any zoom and view mode. `height` gives the
/// height of a page in points.
pub fn distance_pages(a: &ViewPlace, b: &ViewPlace, height: impl Fn(usize) -> f32) -> f32 {
    let at = |p: &ViewPlace| p.page as f32 + p.y / height(p.page).max(1.0);
    (at(a) - at(b)).abs()
}

#[derive(Clone, Debug, PartialEq)]
struct Candidate {
    place: ViewPlace,
    since: f64,
    /// The rest was judged already (nothing more to do until the view moves).
    done: bool,
}

/// What `Settled::observe` found.
#[derive(Debug, Default, PartialEq)]
pub struct Observed {
    /// A place to push into the history (the one left behind).
    pub push: Option<ViewPlace>,
    /// Look again after this many seconds (the view is at rest but not for long enough yet).
    pub wait: Option<f64>,
}

/// The last place the view rested at, and the place it is resting at now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settled {
    place: Option<ViewPlace>,
    candidate: Option<Candidate>,
}

impl Settled {
    /// The view is at `here` at the time `now`. When it has been still for `REST` seconds at a place
    /// `far` away from the settled one, the settled place is returned to be pushed and `here`
    /// becomes the settled one. A rest less than a page away leaves the settled place as it is, so
    /// slow creeping gives a place about every page and never places next to each other.
    pub fn observe(
        &mut self,
        now: f64,
        here: ViewPlace,
        far: impl Fn(&ViewPlace, &ViewPlace) -> bool,
    ) -> Observed {
        let Some(settled) = self.place.as_ref() else {
            self.place = Some(here);
            self.candidate = Some(Candidate {
                place: here,
                since: now,
                done: true,
            });
            return Observed::default();
        };
        match &mut self.candidate {
            Some(c) if c.place.almost(&here) => {
                if c.done {
                    return Observed::default();
                }
                let left = REST - (now - c.since);
                if left > 0.0 {
                    return Observed {
                        push: None,
                        wait: Some(left),
                    };
                }
                c.done = true;
                if far(settled, &here) {
                    let push = self.place.replace(here);
                    return Observed { push, wait: None };
                }
                Observed::default()
            }
            _ => {
                self.candidate = Some(Candidate {
                    place: here,
                    since: now,
                    done: false,
                });
                Observed {
                    push: None,
                    wait: Some(REST),
                }
            }
        }
    }

    /// An explicit jump or Back / Forward reached `here`: it is the settled place now, with no push.
    pub fn arrived(&mut self, here: ViewPlace) {
        self.candidate = Some(Candidate {
            place: here,
            since: 0.0,
            done: true,
        });
        self.place = Some(here);
    }

    /// The settled place when it is `far` from `here`: what an explicit jump from a place that was
    /// not rested at yet has to push before the place it jumps from.
    pub fn unrecorded(
        &self,
        here: &ViewPlace,
        far: impl Fn(&ViewPlace, &ViewPlace) -> bool,
    ) -> Option<ViewPlace> {
        self.place.filter(|s| far(s, here))
    }

    /// The pages were renumbered: nothing is known.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(page: usize, y: f32) -> ViewPlace {
        ViewPlace {
            page,
            y,
            exact: None,
            turn: Default::default(),
            centre_page: page,
            centre: (0.0, 0.0),
        }
    }

    fn far(a: &ViewPlace, b: &ViewPlace) -> bool {
        distance_pages(a, b, |_| 800.0) >= FAR
    }

    #[test]
    fn distance_counts_pages_and_fractions() {
        let h = |_| 800.0;
        assert_eq!(distance_pages(&at(3, 0.0), &at(3, 0.0), h), 0.0);
        assert!((distance_pages(&at(3, 400.0), &at(2, 0.0), h) - 1.5).abs() < 1e-6);
        // Pages of different heights.
        let h = |p| if p == 0 { 400.0 } else { 800.0 };
        assert!((distance_pages(&at(1, 0.0), &at(0, 200.0), h) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_rest_a_page_away_pushes_the_place_left() {
        let mut s = Settled::default();
        assert_eq!(s.observe(0.0, at(0, 0.0), far), Observed::default());
        // Scrolling: every frame is a new place, nothing is pushed.
        for (n, page) in (1..=4).enumerate() {
            let o = s.observe(0.1 * (n + 1) as f64, at(page, 0.0), far);
            assert_eq!(o.push, None);
            assert_eq!(o.wait, Some(REST));
        }
        // Standing still: waits, then pushes the place it came from.
        let o = s.observe(0.9, at(4, 0.0), far);
        assert!(o.push.is_none() && o.wait.is_some_and(|w| w > 1.0 && w <= REST));
        let o = s.observe(0.4 + REST + 0.01, at(4, 0.0), far);
        assert_eq!(o.push, Some(at(0, 0.0)));
        // Judged once: no more pushes and no more waiting.
        assert_eq!(s.observe(10.0, at(4, 0.0), far), Observed::default());
    }

    #[test]
    fn creeping_gives_a_place_about_every_page_not_neighbours() {
        let mut s = Settled::default();
        s.observe(0.0, at(0, 0.0), far);
        let mut now = 0.0;
        let mut pushed = Vec::new();
        // Each step is 0.3 of a page, then a rest.
        for step in 1..=10 {
            now += 0.5;
            let place = at(0, 0.3 * 800.0 * step as f32);
            s.observe(now, place, far);
            now += REST + 0.1;
            if let Some(p) = s.observe(now, place, far).push {
                pushed.push(p);
            }
        }
        // Pushed places are never closer than a page to each other.
        assert!(pushed.len() >= 2);
        for pair in pushed.windows(2) {
            assert!(far(&pair[0], &pair[1]));
        }
    }

    #[test]
    fn a_jump_makes_the_target_the_settled_place_without_a_push() {
        let mut s = Settled::default();
        s.observe(0.0, at(0, 0.0), far);
        // An explicit jump from a place not rested at yet: the settled place is still to be pushed.
        assert_eq!(s.unrecorded(&at(5, 0.0), far), Some(at(0, 0.0)));
        assert_eq!(s.unrecorded(&at(0, 100.0), far), None);
        s.arrived(at(20, 0.0));
        assert_eq!(s.observe(1.0, at(20, 0.0), far), Observed::default());
        assert_eq!(s.observe(5.0, at(20, 0.0), far), Observed::default());
        // Back then forward: arriving at each place settles it, so reading on from there pushes
        // the place that was reached, not an older one.
        s.arrived(at(3, 0.0));
        s.observe(6.0, at(5, 0.0), far);
        let o = s.observe(6.0 + REST + 0.1, at(5, 0.0), far);
        assert_eq!(o.push, Some(at(3, 0.0)));
    }

    #[test]
    fn a_small_move_keeps_the_settled_place() {
        let mut s = Settled::default();
        s.observe(0.0, at(2, 0.0), far);
        s.observe(1.0, at(2, 300.0), far);
        assert_eq!(s.observe(4.0, at(2, 300.0), far), Observed::default());
        // The settled place is still page 2 (top): a rest a page away from it pushes it.
        s.observe(5.0, at(3, 300.0), far);
        let o = s.observe(8.0, at(3, 300.0), far);
        assert_eq!(o.push, Some(at(2, 0.0)));
        s.reset();
        assert_eq!(s, Settled::default());
    }
}
