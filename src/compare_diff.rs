//! The difference of two sequences of words (#124), on numbers (one per distinct word). Pure, knows
//! nothing of PDF.
//!
//! The words of a whole document are one sequence, so no pages have to be aligned first. The
//! method is "patience" with a fallback: runs of words that occur once on each side are anchors
//! (the longest increasing chain of them), the gaps between them are searched again with shorter
//! runs, and what is left without an anchor goes to Myers' algorithm with a bounded number of
//! edits. A gap that needs more is one edit as a whole, so unrelated documents cost a bounded time.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::Range;

/// A part that is not equal: `a` of the first sequence became `b` of the second (either may be
/// empty). The list of them is ascending and no two touch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub a: Range<usize>,
    pub b: Range<usize>,
}

/// Myers' search gives up beyond this many edits in one gap.
const MAX_EDITS: usize = 1000;
/// The length of the runs that are tried as anchors, longest first.
const RUNS: [usize; 2] = [4, 1];

/// A cheap hasher for the runs of numbers (the default one is made for hostile keys).
#[derive(Default)]
struct Fx(u64);

impl Hasher for Fx {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(u64::from(*b));
        }
    }

    fn write_u32(&mut self, n: u32) {
        self.write_u64(u64::from(n));
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
}

type Map<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

/// What is not equal in `a` and `b`; `None` when `cancelled` said stop.
pub fn diff(a: &[u32], b: &[u32], cancelled: &dyn Fn() -> bool) -> Option<Vec<Edit>> {
    let mut out: Vec<Edit> = Vec::new();
    // Ranges still to do, the next one on top (no recursion as deep as the input).
    let mut stack = vec![(0..a.len(), 0..b.len())];
    while let Some((ra, rb)) = stack.pop() {
        if cancelled() {
            return None;
        }
        let (ra, rb) = trim(a, b, ra, rb);
        if ra.is_empty() || rb.is_empty() {
            if !(ra.is_empty() && rb.is_empty()) {
                push(&mut out, Edit { a: ra, b: rb });
            }
            continue;
        }
        let anchors = RUNS
            .iter()
            .map(|len| anchors(a, b, &ra, &rb, *len))
            .find(|found| !found.is_empty());
        if let Some(found) = anchors {
            let mut gaps = Vec::new();
            let (mut ca, mut cb) = (ra.start, rb.start);
            for (i, j) in found {
                if i < ca || j < cb {
                    continue;
                }
                // The equal block around the anchor, as far as it goes.
                let (mut s, mut t) = (i, j);
                while s > ca && t > cb && a[s - 1] == b[t - 1] {
                    s -= 1;
                    t -= 1;
                }
                let (mut e, mut f) = (i, j);
                while e < ra.end && f < rb.end && a[e] == b[f] {
                    e += 1;
                    f += 1;
                }
                if (s, t) != (ca, cb) {
                    gaps.push((ca..s, cb..t));
                }
                (ca, cb) = (e, f);
            }
            if (ca, cb) != (ra.end, rb.end) {
                gaps.push((ca..ra.end, cb..rb.end));
            }
            // Ascending order: the first gap must be on top.
            stack.extend(gaps.into_iter().rev());
            continue;
        }
        match myers(&a[ra.clone()], &b[rb.clone()], cancelled)? {
            Some(edits) => {
                for e in edits {
                    let edit = Edit {
                        a: ra.start + e.a.start..ra.start + e.a.end,
                        b: rb.start + e.b.start..rb.start + e.b.end,
                    };
                    push(&mut out, edit);
                }
            }
            None => push(&mut out, Edit { a: ra, b: rb }),
        }
    }
    Some(out)
}

/// Adds an edit; one that touches the last one is joined to it.
fn push(out: &mut Vec<Edit>, edit: Edit) {
    if let Some(last) = out.last_mut()
        && last.a.end == edit.a.start
        && last.b.end == edit.b.start
    {
        last.a.end = edit.a.end;
        last.b.end = edit.b.end;
        return;
    }
    out.push(edit);
}

/// Takes off what the ranges have equal at the start and at the end.
fn trim(
    a: &[u32],
    b: &[u32],
    mut ra: Range<usize>,
    mut rb: Range<usize>,
) -> (Range<usize>, Range<usize>) {
    while !ra.is_empty() && !rb.is_empty() && a[ra.start] == b[rb.start] {
        ra.start += 1;
        rb.start += 1;
    }
    while !ra.is_empty() && !rb.is_empty() && a[ra.end - 1] == b[rb.end - 1] {
        ra.end -= 1;
        rb.end -= 1;
    }
    (ra, rb)
}

/// Runs of `len` words that occur once in each range, as the longest chain that rises on both
/// sides: (start in `a`, start in `b`).
fn anchors(
    a: &[u32],
    b: &[u32],
    ra: &Range<usize>,
    rb: &Range<usize>,
    len: usize,
) -> Vec<(usize, usize)> {
    if ra.len() < len || rb.len() < len {
        return Vec::new();
    }
    // The run -> (first position, how often) in `a`.
    let mut seen: Map<&[u32], (usize, u32)> = Map::default();
    for i in ra.start..=ra.end - len {
        let entry = seen.entry(&a[i..i + len]).or_insert((i, 0));
        entry.1 += 1;
    }
    // The same for `b`; a run that is unique on both sides gives a pair.
    let mut in_b: Map<&[u32], (usize, u32)> = Map::default();
    for j in rb.start..=rb.end - len {
        let key = &b[j..j + len];
        if seen.contains_key(key) {
            let entry = in_b.entry(key).or_insert((j, 0));
            entry.1 += 1;
        }
    }
    let mut pairs: Vec<(usize, usize)> = in_b
        .iter()
        .filter(|(_, (_, n))| *n == 1)
        .filter_map(|(key, (j, _))| {
            let (i, n) = seen[key];
            (n == 1).then_some((i, *j))
        })
        .collect();
    pairs.sort_unstable();
    longest_rising(&pairs)
}

/// The longest chain of pairs whose second numbers rise (the first ones do already).
fn longest_rising(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    // `tails[k]` = index in `pairs` of the smallest end of a chain of k + 1 pairs.
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = vec![None; pairs.len()];
    for (n, pair) in pairs.iter().enumerate() {
        let at = tails.partition_point(|t| pairs[*t].1 < pair.1);
        if at > 0 {
            prev[n] = Some(tails[at - 1]);
        }
        if at == tails.len() {
            tails.push(n);
        } else {
            tails[at] = n;
        }
    }
    let mut chain = Vec::with_capacity(tails.len());
    let mut at = tails.last().copied();
    while let Some(n) = at {
        chain.push(pairs[n]);
        at = prev[n];
    }
    chain.reverse();
    chain
}

/// Myers' O(ND) difference with the trace kept; `Some(None)` when more than [`MAX_EDITS`] edits
/// are needed, `None` when cancelled. The edits are relative to the slices.
fn myers(a: &[u32], b: &[u32], cancelled: &dyn Fn() -> bool) -> Option<Option<Vec<Edit>>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m).min(MAX_EDITS as isize);
    let offset = max + 1;
    let mut v = vec![0isize; (2 * max + 3) as usize];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut found = None;
    'search: for d in 0..=max {
        if cancelled() {
            return None;
        }
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let at = |k: isize| (offset + k) as usize;
            let mut x = if k == -d || (k != d && v[at(k - 1)] < v[at(k + 1)]) {
                v[at(k + 1)]
            } else {
                v[at(k - 1)] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[at(k)] = x;
            if x >= n && y >= m {
                found = Some(d);
                break 'search;
            }
            k += 2;
        }
    }
    let Some(last) = found else {
        return Some(None);
    };
    // Walk back from the end; every step that is not a diagonal is one word of an edit.
    let (mut x, mut y) = (n, m);
    let mut steps: Vec<Edit> = Vec::new();
    for d in (1..=last).rev() {
        let v = &trace[d as usize];
        let at = |k: isize| (offset + k) as usize;
        let k = x - y;
        let prev_k = if k == -d || (k != d && v[at(k - 1)] < v[at(k + 1)]) {
            k + 1
        } else {
            k - 1
        };
        let (px, py) = (v[at(prev_k)], v[at(prev_k)] - prev_k);
        // From (px, py) one step (a word added or taken away), then the diagonal to (x, y).
        if prev_k == k + 1 {
            steps.push(Edit {
                a: px as usize..px as usize,
                b: py as usize..(py + 1) as usize,
            });
        } else {
            steps.push(Edit {
                a: px as usize..(px + 1) as usize,
                b: py as usize..py as usize,
            });
        }
        (x, y) = (px, py);
    }
    steps.reverse();
    let mut out: Vec<Edit> = Vec::new();
    for step in steps {
        push(&mut out, step);
    }
    Some(Some(out))
}

#[cfg(test)]
#[path = "compare_diff_tests.rs"]
mod tests;
