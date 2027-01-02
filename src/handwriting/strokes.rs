//! Drawn strokes: smoothed into round lines and drawn antialiased into an ink mask.

use super::{Ink, MAX_SIDE};

/// A point of the drawing area.
pub type Point = (f32, f32);

/// How much a small drawing is enlarged at most.
const MAX_SCALE: f32 = 8.0;

/// The line of a stroke: rounded through the middles of its segments (a quadratic curve), so that
/// a fast stroke with few points has no corners. It starts and ends at the first and last point.
pub fn smooth(points: &[Point]) -> Vec<Point> {
    let mut kept: Vec<Point> = Vec::with_capacity(points.len());
    for &p in points {
        if kept.last().is_none_or(|&last| distance(last, p) >= 0.5) {
            kept.push(p);
        }
    }
    if kept.len() < 3 {
        return kept;
    }
    let middle = |a: Point, b: Point| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let mut line = vec![kept[0]];
    for i in 1..kept.len() - 1 {
        let (from, to) = (middle(kept[i - 1], kept[i]), middle(kept[i], kept[i + 1]));
        let control = kept[i];
        let length = distance(from, control) + distance(control, to);
        let steps = (length / 2.0).ceil().clamp(1.0, 64.0) as usize;
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            let u = 1.0 - t;
            line.push((
                u * u * from.0 + 2.0 * u * t * control.0 + t * t * to.0,
                u * u * from.1 + 2.0 * u * t * control.1 + t * t * to.1,
            ));
        }
    }
    line.push(kept[kept.len() - 1]);
    line
}

fn distance(a: Point, b: Point) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// The ink of strokes drawn with a line `thickness` wide, about [`MAX_SIDE`] pixels on the longer
/// side; `None` when nothing was drawn. A stroke of one point is a dot.
pub fn rasterise(strokes: &[Vec<Point>], thickness: f32) -> Option<Ink> {
    let lines: Vec<Vec<Point>> = strokes.iter().map(|s| smooth(s)).collect();
    let (mut low, mut high) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for &(x, y) in lines.iter().flatten() {
        low = (low.0.min(x), low.1.min(y));
        high = (high.0.max(x), high.1.max(y));
    }
    if low.0 > high.0 {
        return None;
    }
    let thickness = thickness.clamp(0.5, 32.0);
    let size = (high.0 - low.0 + thickness, high.1 - low.1 + thickness);
    // The margin the crop adds is on top of this.
    let scale = ((MAX_SIDE - 60) as f32 / size.0.max(size.1)).min(MAX_SCALE);
    let radius = thickness / 2.0 * scale;
    let width = (size.0 * scale).ceil() as usize + 2;
    let height = (size.1 * scale).ceil() as usize + 2;
    let mut alpha = vec![0u8; width * height];
    let place = |(x, y): Point| {
        (
            (x - low.0) * scale + radius + 1.0,
            (y - low.1) * scale + radius + 1.0,
        )
    };
    for line in &lines {
        let points: Vec<Point> = line.iter().map(|&p| place(p)).collect();
        if let &[dot] = points.as_slice() {
            segment(&mut alpha, width, dot, dot, radius);
        }
        for pair in points.windows(2) {
            segment(&mut alpha, width, pair[0], pair[1], radius);
        }
    }
    Ink::cropped(width as u32, height as u32, &alpha)
}

/// A line from `a` to `b` with round ends. Where lines overlap the larger coverage counts, so the
/// joints are no darker.
fn segment(alpha: &mut [u8], width: usize, a: Point, b: Point, radius: f32) {
    let height = alpha.len() / width;
    let reach = radius + 1.0;
    let span = |low: f32, high: f32, size: usize| {
        let from = (low - reach).floor().max(0.0) as usize;
        let to = ((high + reach).ceil().max(0.0) as usize).min(size);
        from..to
    };
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    for y in span(a.1.min(b.1), a.1.max(b.1), height) {
        for x in span(a.0.min(b.0), a.0.max(b.0), width) {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let t = if length > 0.0 {
                (((px - a.0) * dx + (py - a.1) * dy) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let away = distance((px, py), (a.0 + t * dx, a.1 + t * dy));
            let cover = ((radius + 0.5 - away).clamp(0.0, 1.0) * 255.0).round() as u8;
            let at = &mut alpha[y * width + x];
            *at = (*at).max(cover);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ink: &Ink, x: u32, y: u32) -> u8 {
        ink.alpha[(y * ink.width + x) as usize]
    }

    #[test]
    fn a_click_is_a_round_dot() {
        let ink = rasterise(&[vec![(10.0, 10.0)]], 4.0).unwrap();
        assert!(ink.width == ink.height && ink.width > 30, "{}", ink.width);
        assert_eq!(at(&ink, ink.width / 2, ink.height / 2), 255);
        assert_eq!(at(&ink, 0, 0), 0);
    }

    #[test]
    fn nothing_drawn_is_no_ink() {
        assert!(rasterise(&[], 3.0).is_none());
        assert!(rasterise(&[Vec::new()], 3.0).is_none());
    }

    #[test]
    fn a_line_fills_the_width_it_is_saved_in() {
        let ink = rasterise(&[vec![(0.0, 20.0), (600.0, 20.0)]], 3.0).unwrap();
        assert!(ink.width > 1100 && ink.width <= MAX_SIDE, "{}", ink.width);
        assert!(ink.height < 60, "{}", ink.height);
        let middle = ink.height / 2;
        assert!((100..ink.width - 100).all(|x| at(&ink, x, middle) == 255));
        assert!((0..ink.width).all(|x| at(&ink, x, 0) == 0));
        // Antialiased: the edge is neither paper nor full ink somewhere.
        let slanted = rasterise(&[vec![(0.0, 0.0), (100.0, 37.0)]], 3.0).unwrap();
        assert!(slanted.alpha.iter().any(|&a| (40..220).contains(&a)));
    }

    #[test]
    fn a_fast_stroke_with_few_points_is_round() {
        let corner = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)];
        let line = smooth(&corner);
        assert_eq!((line[0], line[line.len() - 1]), (corner[0], corner[2]));
        assert!(line.len() > 20);
        // The corner is cut, and no two neighbouring parts turn sharply.
        assert!(line.iter().all(|p| distance(*p, (100.0, 0.0)) > 15.0));
        for w in line.windows(3) {
            let angle = |a: Point, b: Point| (b.1 - a.1).atan2(b.0 - a.0);
            let turn = (angle(w[1], w[2]) - angle(w[0], w[1])).abs();
            assert!(turn < 0.3, "{turn}");
        }
    }

    #[test]
    fn the_points_of_a_resting_pointer_are_one() {
        assert_eq!(smooth(&[(5.0, 5.0); 10]).len(), 1);
    }
}
