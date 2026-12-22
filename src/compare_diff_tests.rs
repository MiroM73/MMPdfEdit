use super::*;
use std::time::Instant;

/// A small generator of its own (xorshift), so the tests need no dependency and repeat.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn never() -> bool {
    false
}

/// Checks what an answer must satisfy: ascending, not touching, nothing empty, and everything
/// between the edits is equal.
fn check(a: &[u32], b: &[u32], edits: &[Edit]) {
    let (mut pa, mut pb) = (0, 0);
    for e in edits {
        assert!(!(e.a.is_empty() && e.b.is_empty()), "empty edit {e:?}");
        assert!(e.a.start >= pa && e.b.start >= pb, "not ascending: {e:?}");
        assert!(
            e.a.start > pa || e.b.start > pb || pa + pb == 0,
            "edits touch: {e:?}"
        );
        assert_eq!(
            a[pa..e.a.start],
            b[pb..e.b.start],
            "unequal gap before {e:?}"
        );
        (pa, pb) = (e.a.end, e.b.end);
    }
    assert_eq!(a[pa..], b[pb..], "unequal rest");
}

fn run(a: &[u32], b: &[u32]) -> Vec<Edit> {
    let edits = diff(a, b, &never).unwrap();
    check(a, b, &edits);
    edits
}

#[test]
fn equal_input_has_no_edits() {
    let a: Vec<u32> = (0..50).collect();
    assert!(run(&a, &a).is_empty());
    assert!(run(&[], &[]).is_empty());
}

#[test]
fn an_insertion_a_deletion_and_a_replacement() {
    let a: Vec<u32> = (0..40).collect();
    let mut b = a.clone();
    b.splice(10..10, [100, 101]);
    assert_eq!(
        run(&a, &b),
        [Edit {
            a: 10..10,
            b: 10..12
        }]
    );
    assert_eq!(
        run(&b, &a),
        [Edit {
            a: 10..12,
            b: 10..10
        }]
    );
    let mut c = a.clone();
    c[20] = 99;
    assert_eq!(
        run(&a, &c),
        [Edit {
            a: 20..21,
            b: 20..21
        }]
    );
    // Everything on one side.
    assert_eq!(run(&[], &a), [Edit { a: 0..0, b: 0..40 }]);
    assert_eq!(run(&a, &[]), [Edit { a: 0..40, b: 0..0 }]);
}

#[test]
fn repeated_words_are_still_diffed() {
    // No unique run at all: the work is left to Myers.
    let a = [1, 2, 1, 2, 1, 2, 1, 2, 3, 1, 2, 1, 2];
    let b = [1, 2, 1, 2, 3, 1, 2, 1, 2, 1, 2];
    let edits = run(&a, &b);
    assert!(!edits.is_empty());
    let changed: usize = edits.iter().map(|e| e.a.len() + e.b.len()).sum();
    assert!(changed <= 6, "{edits:?}");
}

#[test]
fn random_edits_are_reproduced() {
    let mut rng = Rng(0x1234_5678_9abc_def1);
    for round in 0..300 {
        // A small vocabulary makes repeats, a large one makes unique words.
        let vocabulary = if round % 2 == 0 { 6 } else { 400 };
        let a: Vec<u32> = (0..rng.below(200))
            .map(|_| rng.below(vocabulary) as u32)
            .collect();
        let mut b = a.clone();
        for _ in 0..rng.below(8) {
            let at = rng.below(b.len() + 1);
            match rng.below(3) {
                0 => b.insert(at, rng.below(vocabulary) as u32 + 1000),
                1 if at < b.len() => {
                    b.remove(at);
                }
                _ if at < b.len() => b[at] = rng.below(vocabulary) as u32 + 2000,
                _ => {}
            }
        }
        run(&a, &b);
        run(&b, &a);
    }
}

#[test]
fn an_inserted_block_is_one_edit() {
    let mut rng = Rng(77);
    let a: Vec<u32> = (0..5000).map(|_| rng.below(3000) as u32).collect();
    let mut b = a.clone();
    let block: Vec<u32> = (0..300).map(|i| 10_000 + i).collect();
    b.splice(2000..2000, block);
    let edits = run(&a, &b);
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].b.len(), 300);
    assert!(edits[0].a.is_empty());
}

#[test]
fn cancelling_stops_the_work() {
    let a: Vec<u32> = (0..1000).collect();
    let b: Vec<u32> = (1000..2000).collect();
    assert!(diff(&a, &b, &|| true).is_none());
}

#[test]
fn unrelated_words_are_bounded() {
    // Two documents of 500 pages (about 250 000 words each) that have nothing to do with each other.
    let mut rng = Rng(42);
    let a: Vec<u32> = (0..250_000).map(|_| rng.below(8000) as u32).collect();
    let b: Vec<u32> = (0..250_000)
        .map(|_| rng.below(8000) as u32 + 4000)
        .collect();
    let started = Instant::now();
    let edits = run(&a, &b);
    let took = started.elapsed();
    eprintln!(
        "unrelated 2 x 250 000 words: {took:?}, {} edits",
        edits.len()
    );
    assert!(took.as_secs() < 60, "took {took:?}");
}

#[test]
fn nearly_equal_words_are_fast() {
    let mut rng = Rng(5);
    let a: Vec<u32> = (0..250_000).map(|_| rng.below(8000) as u32).collect();
    let mut b = a.clone();
    for _ in 0..500 {
        let at = rng.below(b.len());
        b[at] = 50_000 + rng.below(1000) as u32;
    }
    let started = Instant::now();
    let edits = run(&a, &b);
    let took = started.elapsed();
    eprintln!(
        "nearly equal 250 000 words: {took:?}, {} edits",
        edits.len()
    );
    assert!(took.as_secs() < 30, "took {took:?}");
    assert!(edits.len() <= 500);
}
