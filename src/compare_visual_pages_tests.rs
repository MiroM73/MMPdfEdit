use super::*;
use crate::compare_visual_synth::{Edit, Rng, Scan, page, scan, thumb};

const W: usize = 583;
const H: usize = 826;

/// The fingerprint of a thumbnail (about 256 pixels on the long side) of a picture.
fn print(g: &Grey) -> Fingerprint {
    let (w, h) = (
        g.w * 180 / g.h.max(g.w) * 256 / 180,
        g.h * 256 / g.h.max(g.w),
    );
    fingerprint(&thumb(g, w, h))
}

#[test]
fn a_scan_is_like_its_page_and_unlike_other_pages() {
    let pages: Vec<_> = (1..=12u64).map(|s| page(s, W, H, &[])).collect();
    // The first scans have a look of their own as well.
    let mut older: Vec<_> = pages
        .iter()
        .enumerate()
        .map(|(i, p)| print(&scan(&p.img, &Scan::random(i as u64 * 2), i as u64 + 200)))
        .collect();
    let mut newer: Vec<_> = pages
        .iter()
        .enumerate()
        .map(|(i, p)| {
            print(&scan(
                &p.img,
                &Scan::random(i as u64 * 2 + 1),
                i as u64 + 300,
            ))
        })
        .collect();
    // One paragraph changed is still the same page.
    let changed = page(5, W, H, &[Edit::Paragraph(1)]);
    newer[4] = print(&scan(&changed.img, &Scan::random(77), 9));
    remove_common(&mut older, &mut newer);
    let (mut lowest, mut highest) = (1.0f32, 0.0f32);
    for i in 0..older.len() {
        lowest = lowest.min(similarity(&older[i], &newer[i]));
        for (j, other) in older.iter().enumerate() {
            if j != i {
                highest = highest.max(similarity(other, &newer[i]));
            }
        }
    }
    eprintln!("same pages: lowest {lowest:.2}; other pages: highest {highest:.2}");
    assert!(lowest > THRESHOLD + 0.1, "{lowest}");
    assert!(highest < lowest - 0.1, "{highest}");
}

#[test]
fn a_scan_with_a_dark_border_and_a_shift_is_like_its_page() {
    let original = page(3, W, H, &[]);
    for seed in 1..=4u64 {
        let spec = Scan {
            border: true,
            ..Scan::random(seed)
        };
        let (fa, fb) = (
            print(&original.img),
            print(&scan(&original.img, &spec, seed)),
        );
        let likeness = similarity(&fa, &fb);
        assert!(
            likeness > THRESHOLD + 0.1,
            "seed {seed}: {likeness} {spec:?}"
        );
    }
}

fn ops_of(older: &[u64], newer: &[u64]) -> Vec<Op> {
    // Pages of the same number are the same page (scanned again), the others differ.
    let make = |n: u64, salt: u64| {
        let p = page(n, W, H, &[]);
        let img = scan(&p.img, &Scan::typical(0.4), n * 10 + salt);
        print(&img)
    };
    let mut a: Vec<_> = older.iter().map(|&n| make(n, 1)).collect();
    let mut b: Vec<_> = newer.iter().map(|&n| make(n, 2)).collect();
    remove_common(&mut a, &mut b);
    align(&a, &b, &|| false, &mut |_| {}).unwrap()
}

#[test]
fn pages_are_aligned_with_an_inserted_a_removed_and_swapped_pages() {
    let older: Vec<u64> = (1..=10).collect();
    // 4 removed, 20 inserted after 6, 8 and 9 swapped.
    let newer = [1, 2, 3, 5, 6, 20, 7, 9, 8, 10];
    let ops = ops_of(&older, &newer);
    let matches = ops.iter().filter(|o| matches!(o, Op::Match(..))).count();
    assert!(ops.contains(&Op::Older(3)), "{ops:?}");
    assert!(ops.contains(&Op::Newer(5)), "{ops:?}");
    // The swap costs one pair: 9 or 8 is removed and added again (8 of 10 pages match).
    assert_eq!(matches, 8, "{ops:?}");
    for op in &ops {
        if let Op::Match(a, b) = op {
            assert_eq!(older[*a], newer[*b], "{ops:?}");
        }
    }
}

#[test]
fn equal_documents_are_aligned_page_for_page() {
    let ids: Vec<u64> = (1..=6).collect();
    let ops = ops_of(&ids, &ids);
    let wanted: Vec<Op> = (0..6).map(|i| Op::Match(i, i)).collect();
    assert_eq!(ops, wanted);
}

#[test]
fn blank_pages_match_blank_pages_and_never_ink() {
    let blank = fingerprint(&Grey::new(200, 280, 250));
    let text = print(&page(3, W, H, &[]).img);
    assert_eq!(similarity(&blank, &blank), 1.0);
    assert_eq!(similarity(&blank, &text), 0.0);
    // Two pages with only a number are alike; a page of text is not like them.
    let mut number = Grey::new(200, 280, 250);
    number.px[270 * 200 + 100..270 * 200 + 110].fill(20);
    number.px[271 * 200 + 100..271 * 200 + 110].fill(20);
    number.px[272 * 200 + 100..272 * 200 + 110].fill(20);
    let sparse = fingerprint(&number);
    assert!(similarity(&sparse, &sparse) >= THRESHOLD);
    assert_eq!(similarity(&sparse, &text), 0.0);
}

#[test]
fn no_pages_and_one_sided_documents() {
    let text = print(&page(3, W, H, &[]).img);
    assert_eq!(align(&[], &[], &|| false, &mut |_| {}).unwrap(), []);
    let ops = align(&[], &[text.clone(), text.clone()], &|| false, &mut |_| {}).unwrap();
    assert_eq!(ops, [Op::Newer(0), Op::Newer(1)]);
    let ops = align(&[text], &[], &|| false, &mut |_| {}).unwrap();
    assert_eq!(ops, [Op::Older(0)]);
}

#[test]
fn aligning_can_be_cancelled() {
    let text = print(&page(3, W, H, &[]).img);
    let many = vec![text; 50];
    assert!(align(&many, &many, &|| true, &mut |_| {}).is_none());
}

/// A normalised fingerprint of a common part (what the pages of a document share) and a part of
/// its own: pages of text correlate about 0.3 to 0.5 with each other, not 0 like random ones.
fn print_of(common: &[f32], own: &[f32]) -> Fingerprint {
    let mut v: Vec<f32> = common.iter().zip(own).map(|(c, o)| 0.6 * c + o).collect();
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    v.iter_mut().for_each(|x| *x -= mean);
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.iter_mut().for_each(|x| *x /= norm);
    Fingerprint {
        content: Content::Full,
        v,
    }
}

fn noise(rng: &mut Rng) -> Vec<f32> {
    (0..SIG * SIG).map(|_| rng.unit() - 0.5).collect()
}

#[test]
fn three_hundred_pages_are_aligned_quickly() {
    let mut rng = Rng::new(5);
    let count = if cfg!(debug_assertions) { 120 } else { 300 };
    let common = noise(&mut rng);
    let owns: Vec<Vec<f32>> = (0..count).map(|_| noise(&mut rng)).collect();
    let older: Vec<Fingerprint> = owns.iter().map(|o| print_of(&common, o)).collect();
    // The same pages with a little noise, one page removed and one inserted.
    let mut newer: Vec<Fingerprint> = older
        .iter()
        .map(|p| {
            let mut v: Vec<f32> = p.v.iter().map(|x| x + (rng.unit() - 0.5) * 0.01).collect();
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            v.iter_mut().for_each(|x| *x /= norm);
            Fingerprint {
                content: Content::Full,
                v,
            }
        })
        .collect();
    newer.remove(count / 3);
    let extra = noise(&mut rng);
    newer.insert(count * 2 / 3, print_of(&common, &extra));
    let started = std::time::Instant::now();
    let ops = align(&older, &newer, &|| false, &mut |_| {}).unwrap();
    let took = started.elapsed();
    let matches = ops.iter().filter(|o| matches!(o, Op::Match(..))).count();
    assert_eq!(matches, count - 1, "{took:?}");
    let limit = if cfg!(debug_assertions) { 30.0 } else { 1.0 };
    assert!(took.as_secs_f32() < limit, "{took:?}");
    eprintln!("{count} x {count} pages aligned in {took:?}");
}
