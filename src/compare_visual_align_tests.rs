use super::*;
use crate::compare_visual_synth::{Scan, dark, dump, page, scan};

const W: usize = 583;
const H: usize = 826;

/// How far the registration is from the truth, the worst of a grid of points (pixels).
fn worst_error(found: &Affine, truth: &Affine) -> f64 {
    let mut worst = 0f64;
    for y in (80..H - 80).step_by(120) {
        for x in (80..W - 80).step_by(100) {
            let (fx, fy) = found.apply(x as f64, y as f64);
            let (tx, ty) = truth.apply(x as f64, y as f64);
            worst = worst.max((fx - tx).hypot(fy - ty));
        }
    }
    worst
}

#[test]
fn the_shift_turn_and_scale_of_a_second_scan_are_found() {
    for (seed, turn) in [
        (1u64, 0.0),
        (2, 0.3),
        (3, -0.3),
        (4, 1.0),
        (5, -1.0),
        (6, 2.0),
        (7, -2.0),
    ] {
        let original = page(seed, W, H, &[]);
        let spec = Scan::typical(turn);
        let second = scan(&original.img, &spec, seed + 100);
        dump(&second, &format!("align-{seed}"));
        let (a, b) = (dark(&original.img), dark(&second));
        let found = register(&a, &b);
        let error = worst_error(&found, &spec.truth(W, H));
        assert!(
            error < 1.5,
            "seed {seed} turn {turn}: error {error:.2} px, {found:?}"
        );
    }
}
