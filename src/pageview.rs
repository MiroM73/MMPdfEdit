//! Rotate View (#113): the view of a document turned by quarter turns, the file unchanged. The pure
//! maths between a page and its turned box on the screen is here, so every part of the viewer
//! (tools, highlights, links, form fields, jumps) maps through one tested transform.
//!
//! Page coordinates are PDF points with the origin at the top left of the page as PDFium shows it
//! (the page's own `/Rotate` applied), y down – the space of `pdf::text`. The turned box is the page
//! turned clockwise by the [`Turn`]; at 90° and 270° it is as wide as the page is high.

use eframe::egui::{CursorIcon, Pos2, Rect, Vec2, pos2, vec2};

use crate::pdf::PageSize;
use crate::pdf::text::TextRect;

/// How far the view is turned clockwise, in quarter turns.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum Turn {
    #[default]
    R0,
    R90,
    R180,
    R270,
}

impl Turn {
    pub const ALL: [Self; 4] = [Self::R0, Self::R90, Self::R180, Self::R270];

    fn quarters(self) -> usize {
        match self {
            Self::R0 => 0,
            Self::R90 => 1,
            Self::R180 => 2,
            Self::R270 => 3,
        }
    }

    fn from_quarters(q: usize) -> Self {
        Self::ALL[q % 4]
    }

    /// A quarter turn further clockwise.
    pub fn cw(self) -> Self {
        Self::from_quarters(self.quarters() + 1)
    }

    /// A quarter turn counterclockwise.
    pub fn ccw(self) -> Self {
        Self::from_quarters(self.quarters() + 3)
    }

    pub fn degrees(self) -> u16 {
        self.quarters() as u16 * 90
    }

    /// The turned page is as wide as the page is high (90° and 270°).
    pub fn swaps(self) -> bool {
        matches!(self, Self::R90 | Self::R270)
    }

    /// The value stored in the session: the degrees.
    pub fn to_config(self) -> u16 {
        self.degrees()
    }

    /// From a stored value; anything but 90, 180 or 270 is no turn.
    pub fn from_config(degrees: u16) -> Self {
        Self::ALL
            .into_iter()
            .find(|t| t.degrees() == degrees)
            .unwrap_or_default()
    }

    /// The size of the turned box of a page of `size`.
    pub fn turned(self, size: PageSize) -> PageSize {
        if self.swaps() {
            PageSize {
                width: size.height,
                height: size.width,
            }
        } else {
            size
        }
    }

    /// A direction on the page as it points on the screen.
    pub fn rotate_vec(self, v: Vec2) -> Vec2 {
        match self {
            Self::R0 => v,
            Self::R90 => vec2(-v.y, v.x),
            Self::R180 => -v,
            Self::R270 => vec2(v.y, -v.x),
        }
    }

    /// A direction on the screen as it points on the page.
    pub fn unrotate_vec(self, v: Vec2) -> Vec2 {
        match self {
            Self::R0 => v,
            Self::R90 => vec2(v.y, -v.x),
            Self::R180 => -v,
            Self::R270 => vec2(-v.y, v.x),
        }
    }

    /// The texture coordinates (0..1 of the upright picture of a page) shown at the fractions
    /// `f` (0..1) of the turned box: a picture of the upright page is drawn turned with them.
    pub fn uv_at(self, f: Pos2) -> Pos2 {
        match self {
            Self::R0 => f,
            Self::R90 => pos2(f.y, 1.0 - f.x),
            Self::R180 => pos2(1.0 - f.x, 1.0 - f.y),
            Self::R270 => pos2(1.0 - f.y, f.x),
        }
    }
}

/// The resize pointer for a handle of the page as it points on the screen of a view turned by
/// `turn` (#163): the tools name the direction on the page, the screen shows it turned. Other
/// pointers stay as they are.
pub fn turned_cursor(icon: CursorIcon, turn: Turn) -> CursorIcon {
    use CursorIcon::*;
    // The eight directions clockwise from the north; a quarter turn moves two places on.
    const RING: [CursorIcon; 8] = [
        ResizeNorth,
        ResizeNorthEast,
        ResizeEast,
        ResizeSouthEast,
        ResizeSouth,
        ResizeSouthWest,
        ResizeWest,
        ResizeNorthWest,
    ];
    let shift = 2 * turn.quarters();
    let ring = |from: CursorIcon| {
        RING.iter()
            .position(|i| *i == from)
            .map(|at| RING[(at + shift) % 8])
    };
    let odd = turn.swaps();
    match icon {
        ResizeHorizontal | ResizeColumn if odd => ResizeVertical,
        ResizeVertical | ResizeRow if odd => ResizeHorizontal,
        ResizeNwSe if odd => ResizeNeSw,
        ResizeNeSw if odd => ResizeNwSe,
        other => ring(other).unwrap_or(other),
    }
}

/// The sizes of the turned boxes of the pages: what the layout, the zoom and the renders work with.
pub fn turned_sizes(pages: &[PageSize], turn: Turn) -> Vec<PageSize> {
    pages.iter().map(|&p| turn.turned(p)).collect()
}

/// A page shown turned: `size` (points, upright) at `scale` screen points per point, its turned box
/// with the top left at `origin`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageTransform {
    pub size: PageSize,
    pub turn: Turn,
    pub scale: f32,
    pub origin: Pos2,
}

impl PageTransform {
    pub fn new(size: PageSize, turn: Turn, scale: f32, origin: Pos2) -> Self {
        Self {
            size,
            turn,
            scale,
            origin,
        }
    }

    /// A point of the page in the turned box, in points (no scale, no origin).
    fn turn_point(&self, x: f32, y: f32) -> Vec2 {
        let (w, h) = (self.size.width, self.size.height);
        match self.turn {
            Turn::R0 => vec2(x, y),
            Turn::R90 => vec2(h - y, x),
            Turn::R180 => vec2(w - x, h - y),
            Turn::R270 => vec2(y, w - x),
        }
    }

    /// Where a point of the page is on the screen.
    pub fn to_screen(self, x: f32, y: f32) -> Pos2 {
        self.origin + self.turn_point(x, y) * self.scale
    }

    /// The point of the page at a screen position (also outside of the page).
    pub fn to_page(self, pos: Pos2) -> (f32, f32) {
        let q = (pos - self.origin) / self.scale;
        let (w, h) = (self.size.width, self.size.height);
        match self.turn {
            Turn::R0 => (q.x, q.y),
            Turn::R90 => (q.y, h - q.x),
            Turn::R180 => (w - q.x, h - q.y),
            Turn::R270 => (w - q.y, q.x),
        }
    }

    /// A rectangle of the page on the screen (its corners swap places under a turn).
    pub fn rect_to_screen(&self, r: &TextRect) -> Rect {
        Rect::from_two_pos(self.to_screen(r.x0, r.y0), self.to_screen(r.x1, r.y1))
    }

    /// The scroll offsets that bring a place of the page to the view (`view`: its size). `x` / `y`
    /// are page coordinates (either may be missing); the answer is the offset for the screen x and
    /// the screen y, `None` where no page coordinate decides it.
    ///
    /// `upright`: the place comes from the file (a link, a bookmark) and means "this point at the
    /// top left of the upright page": a page axis that runs backwards on the screen puts its
    /// coordinate at the far edge of the view, so that what follows it on the page is in view.
    /// Otherwise the point goes to the top left of the view as it is (Back, the Zoom tool).
    pub fn scroll_to(
        &self,
        x: Option<f32>,
        y: Option<f32>,
        upright: bool,
        view: Vec2,
    ) -> (Option<f32>, Option<f32>) {
        let mut out = (None, None);
        // For each page axis: the screen axis it runs along (true = screen x) and its direction.
        let along = |page_x: bool| -> (bool, bool) {
            let d = self.turn.rotate_vec(if page_x {
                vec2(1.0, 0.0)
            } else {
                vec2(0.0, 1.0)
            });
            if d.x != 0.0 {
                (true, d.x < 0.0)
            } else {
                (false, d.y < 0.0)
            }
        };
        for (value, page_x) in [(x, true), (y, false)] {
            let Some(v) = value else { continue };
            let p = if page_x {
                self.to_screen(v, 0.0)
            } else {
                self.to_screen(0.0, v)
            };
            let (screen_x, backwards) = along(page_x);
            let edge = if upright && backwards {
                if screen_x { view.x } else { view.y }
            } else {
                0.0
            };
            if screen_x {
                out.0 = Some(p.x - edge);
            } else {
                out.1 = Some(p.y - edge);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: PageSize = PageSize {
        width: 600.0,
        height: 800.0,
    };

    fn close(a: Pos2, b: Pos2) -> bool {
        (a - b).length() < 0.001
    }

    #[test]
    fn resize_cursors_turn_with_the_view() {
        use CursorIcon::*;
        for t in [Turn::R0, Turn::R180] {
            for i in [ResizeHorizontal, ResizeVertical, ResizeNwSe, ResizeNeSw] {
                assert_eq!(turned_cursor(i, t), i, "{t:?} {i:?}");
            }
        }
        for t in [Turn::R90, Turn::R270] {
            assert_eq!(turned_cursor(ResizeHorizontal, t), ResizeVertical);
            assert_eq!(turned_cursor(ResizeVertical, t), ResizeHorizontal);
            assert_eq!(turned_cursor(ResizeNwSe, t), ResizeNeSw);
            assert_eq!(turned_cursor(ResizeNeSw, t), ResizeNwSe);
        }
        // One-sided: the page north is the screen east after a clockwise quarter turn.
        assert_eq!(turned_cursor(ResizeNorth, Turn::R90), ResizeEast);
        assert_eq!(turned_cursor(ResizeNorth, Turn::R180), ResizeSouth);
        assert_eq!(turned_cursor(ResizeNorth, Turn::R270), ResizeWest);
        assert_eq!(turned_cursor(ResizeNorthEast, Turn::R90), ResizeSouthEast);
        assert_eq!(turned_cursor(ResizeSouthWest, Turn::R270), ResizeSouthEast);
        // The others are not directions.
        for t in Turn::ALL {
            assert_eq!(turned_cursor(Move, t), Move);
            assert_eq!(turned_cursor(Crosshair, t), Crosshair);
        }
        // A handle that follows the page agrees with the transform of its direction.
        for t in Turn::ALL {
            let east = t.rotate_vec(vec2(1.0, 0.0));
            let icon = turned_cursor(ResizeHorizontal, t);
            assert_eq!(icon == ResizeHorizontal, east.x != 0.0, "{t:?}");
        }
    }

    #[test]
    fn a_turn_goes_round_and_back() {
        assert_eq!(Turn::R0.cw(), Turn::R90);
        assert_eq!(Turn::R270.cw(), Turn::R0);
        assert_eq!(Turn::R0.ccw(), Turn::R270);
        for t in Turn::ALL {
            assert_eq!(t.cw().ccw(), t);
            assert_eq!(t.cw().cw().cw().cw(), t);
            assert_eq!(Turn::from_config(t.to_config()), t);
        }
        assert_eq!(Turn::R180.degrees(), 180);
        assert!(Turn::R90.swaps() && Turn::R270.swaps());
        assert!(!Turn::R0.swaps() && !Turn::R180.swaps());
        // Nothing stored, or nonsense: upright.
        assert_eq!(Turn::from_config(0), Turn::R0);
        assert_eq!(Turn::from_config(45), Turn::R0);
        assert_eq!(Turn::default(), Turn::R0);
    }

    #[test]
    fn the_layout_gets_the_turned_sizes() {
        let pages = [
            A4,
            PageSize {
                width: 300.0,
                height: 100.0,
            },
        ];
        assert_eq!(turned_sizes(&pages, Turn::R0), pages.to_vec());
        assert_eq!(turned_sizes(&pages, Turn::R180), pages.to_vec());
        let turned = turned_sizes(&pages, Turn::R90);
        assert_eq!((turned[0].width, turned[0].height), (800.0, 600.0));
        assert_eq!((turned[1].width, turned[1].height), (100.0, 300.0));
        assert_eq!(turned_sizes(&pages, Turn::R270), turned);
    }

    #[test]
    fn a_point_goes_to_the_screen_and_back() {
        let origin = pos2(30.0, 70.0);
        for t in Turn::ALL {
            let tr = PageTransform::new(A4, t, 1.5, origin);
            for (x, y) in [(0.0, 0.0), (12.5, 700.0), (600.0, 3.0), (-20.0, 900.0)] {
                let (bx, by) = tr.to_page(tr.to_screen(x, y));
                assert!(
                    (bx - x).abs() < 0.001 && (by - y).abs() < 0.001,
                    "{t:?} {x} {y}"
                );
            }
        }
    }

    #[test]
    fn the_corners_of_the_page_are_the_corners_of_the_box() {
        let origin = pos2(10.0, 20.0);
        let scale = 2.0;
        for t in Turn::ALL {
            let tr = PageTransform::new(A4, t, scale, origin);
            let turned = t.turned(A4);
            let bx = Rect::from_min_size(origin, vec2(turned.width, turned.height) * scale);
            let corners = [(0.0, 0.0), (600.0, 0.0), (600.0, 800.0), (0.0, 800.0)]
                .map(|(x, y)| tr.to_screen(x, y));
            for c in [
                bx.left_top(),
                bx.right_top(),
                bx.right_bottom(),
                bx.left_bottom(),
            ] {
                assert!(corners.iter().any(|p| close(*p, c)), "{t:?}: {c:?}");
            }
        }
        // Turned clockwise: the top left of the page is at the top right of the box.
        let tr = PageTransform::new(A4, Turn::R90, 1.0, Pos2::ZERO);
        assert!(close(tr.to_screen(0.0, 0.0), pos2(800.0, 0.0)));
        let tr = PageTransform::new(A4, Turn::R270, 1.0, Pos2::ZERO);
        assert!(close(tr.to_screen(0.0, 0.0), pos2(0.0, 600.0)));
        let tr = PageTransform::new(A4, Turn::R180, 1.0, Pos2::ZERO);
        assert!(close(tr.to_screen(0.0, 0.0), pos2(600.0, 800.0)));
    }

    #[test]
    fn a_rectangle_stays_a_rectangle() {
        let r = TextRect {
            x0: 100.0,
            y0: 50.0,
            x1: 160.0,
            y1: 70.0,
        };
        for t in Turn::ALL {
            let tr = PageTransform::new(A4, t, 1.25, pos2(5.0, 5.0));
            let s = tr.rect_to_screen(&r);
            assert!(s.min.x < s.max.x && s.min.y < s.max.y, "{t:?}");
            let size = if t.swaps() {
                vec2(20.0, 60.0)
            } else {
                vec2(60.0, 20.0)
            } * 1.25;
            assert!((s.size() - size).length() < 0.001, "{t:?}");
            // The middle stays the middle.
            assert!(close(s.center(), tr.to_screen(130.0, 60.0)), "{t:?}");
        }
    }

    #[test]
    fn vectors_turn_like_points() {
        for t in Turn::ALL {
            let tr = PageTransform::new(A4, t, 1.0, Pos2::ZERO);
            let d = tr.to_screen(10.0, 30.0) - tr.to_screen(0.0, 0.0);
            assert!(
                (d - t.rotate_vec(vec2(10.0, 30.0))).length() < 0.001,
                "{t:?}"
            );
            assert!(
                (t.unrotate_vec(d) - vec2(10.0, 30.0)).length() < 0.001,
                "{t:?}"
            );
        }
    }

    #[test]
    fn the_picture_of_the_upright_page_is_drawn_turned() {
        // The corner of the box where a corner of the page is shows that corner of the picture.
        for t in Turn::ALL {
            let tr = PageTransform::new(A4, t, 1.0, Pos2::ZERO);
            let turned = t.turned(A4);
            for (u, v) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
                let p = tr.to_screen(u * A4.width, v * A4.height);
                let f = pos2(p.x / turned.width, p.y / turned.height);
                assert!(close(t.uv_at(f), pos2(u, v)), "{t:?} {u} {v}");
            }
        }
    }

    #[test]
    fn a_place_goes_to_the_top_left_of_the_view() {
        let view = vec2(400.0, 300.0);
        for t in Turn::ALL {
            let tr = PageTransform::new(A4, t, 2.0, pos2(10.0, 10.0));
            // Back / Zoom tool: the point is exactly at the top left.
            let (sx, sy) = tr.scroll_to(Some(100.0), Some(200.0), false, view);
            assert!(close(
                pos2(sx.unwrap(), sy.unwrap()),
                tr.to_screen(100.0, 200.0)
            ));
        }
        // Upright, nothing turned: the same, a missing coordinate decides nothing.
        let tr = PageTransform::new(A4, Turn::R0, 2.0, pos2(10.0, 10.0));
        assert_eq!(
            tr.scroll_to(None, Some(200.0), true, view),
            (None, Some(410.0))
        );
    }

    #[test]
    fn a_destination_shows_what_follows_it_on_the_page() {
        // A link to y = 200 (top only): the page below that line must be in view at every turn.
        let view = vec2(400.0, 300.0);
        for t in Turn::ALL {
            let tr = PageTransform::new(A4, t, 1.0, Pos2::ZERO);
            let (sx, sy) = tr.scroll_to(None, Some(200.0), true, view);
            assert!(sx.is_some() != sy.is_some(), "{t:?}: one screen axis");
            let shown = Rect::from_min_size(pos2(sx.unwrap_or(0.0), sy.unwrap_or(0.0)), view);
            // Just below the line (on the page) is in view, just above is not.
            let below = tr.to_screen(300.0, 205.0);
            let above = tr.to_screen(300.0, 195.0);
            let axis = |p: Pos2| if sx.is_some() { p.x } else { p.y };
            let range = if sx.is_some() {
                shown.x_range()
            } else {
                shown.y_range()
            };
            assert!(range.contains(axis(below)), "{t:?}: below");
            assert!(!range.contains(axis(above)), "{t:?}: above");
        }
    }
}
