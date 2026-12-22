//! Reading order of the lines of a page (#121): columns told apart by vertical gutters, the pieces
//! of one row joined again. Pure functions on the lines of `textflow.rs`.

use crate::textflow::{Line, Region, median};
use crate::textflow_runs::{Run, push_part, push_run};

/// Puts the lines of a page in reading order, in regions: a stretch with columns gives one region
/// per column, everything else (also headings across the columns) is one region.
pub(crate) fn reading_order(mut lines: Vec<Line>) -> Vec<Region> {
    lines.sort_by(|a, b| {
        a.centre_y()
            .total_cmp(&b.centre_y())
            .then(a.rect.x0.total_cmp(&b.rect.x0))
    });
    let mut sizes: Vec<f32> = lines.iter().map(|l| l.size).collect();
    let gutter = (1.2 * median(&mut sizes)).max(6.0);
    let cuts = find_gutters(&lines, gutter);
    if cuts.is_empty() {
        return vec![join_rows(lines)];
    }
    // A line crosses a gutter when it has text on both sides of its cut.
    let crosses = |l: &Line| cuts.iter().any(|c| l.rect.x0 < *c && l.rect.x1 > *c);
    let mut out: Vec<Region> = Vec::new();
    let mut columns: Vec<Region> = vec![Vec::new(); cuts.len() + 1];
    let mut wide: Region = Vec::new();
    for line in lines {
        if crosses(&line) {
            // A heading across the columns ends the stretch of columns before it.
            out.extend(
                columns
                    .iter_mut()
                    .map(std::mem::take)
                    .filter(|c| !c.is_empty()),
            );
            wide.push(line);
        } else {
            if !wide.is_empty() {
                out.push(std::mem::take(&mut wide));
            }
            let at = cuts.iter().filter(|c| **c <= line.rect.x0).count();
            columns[at].push(line);
        }
    }
    out.extend(columns.into_iter().filter(|c| !c.is_empty()));
    if !wide.is_empty() {
        out.push(wide);
    }
    out.into_iter().map(join_rows).collect()
}

/// The vertical gutters of a page, as the x of their cuts: ranges at least `gutter` wide that
/// (almost) no line crosses, with two lines at least on each side. A few lines may cross (a
/// heading over the columns, a caption): they are not part of the columns.
fn find_gutters(lines: &[Line], gutter: f32) -> Vec<f32> {
    if lines.len() < 4 {
        return Vec::new();
    }
    let allowed = (lines.len() / 4).max(1);
    let mut marks: Vec<f32> = lines.iter().flat_map(|l| [l.rect.x0, l.rect.x1]).collect();
    marks.sort_by(f32::total_cmp);
    marks.dedup();
    // The ranges of low coverage; the cut is the middle of the emptiest stretch of a range.
    let mut found: Vec<f32> = Vec::new();
    let mut open: Vec<(f32, f32, usize)> = Vec::new();
    let close = |open: &mut Vec<(f32, f32, usize)>, found: &mut Vec<f32>| {
        let (Some(first), Some(last)) = (open.first(), open.last()) else {
            return;
        };
        let (s, e) = (first.0, last.1);
        let left = lines.iter().filter(|l| l.rect.x1 <= s + 0.5).count();
        let right = lines.iter().filter(|l| l.rect.x0 >= e - 0.5).count();
        if e - s >= gutter && left >= 2 && right >= 2 && 2 * (left + right) >= lines.len() {
            let least = open.iter().map(|o| o.2).min().unwrap_or(0);
            let (mut best, mut run): ((f32, f32), Option<f32>) = ((s, s), None);
            for o in open.iter() {
                if o.2 == least {
                    let from = *run.get_or_insert(o.0);
                    if o.1 - from > best.1 - best.0 {
                        best = (from, o.1);
                    }
                } else {
                    run = None;
                }
            }
            found.push((best.0 + best.1) / 2.0);
        }
        open.clear();
    };
    for pair in marks.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let covering = lines
            .iter()
            .filter(|l| l.rect.x0 < b && l.rect.x1 > a)
            .count();
        if covering <= allowed {
            open.push((a, b, covering));
        } else {
            close(&mut open, &mut found);
        }
    }
    close(&mut open, &mut found);
    found
}

/// Lines on the same row of one region (the pieces of a line that were cut at a wide gap, the
/// cells of a table row) are one line again; the columns were told apart before.
fn join_rows(lines: Vec<Line>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::with_capacity(lines.len());
    for line in lines {
        if let Some(prev) = out.last_mut() {
            let overlap = prev.rect.y1.min(line.rect.y1) - prev.rect.y0.max(line.rect.y0);
            let small = (prev.rect.y1 - prev.rect.y0).min(line.rect.y1 - line.rect.y0);
            if overlap > 0.6 * small && line.rect.x0 >= prev.rect.x1 {
                prev.text.push_str("  ");
                push_run(&mut prev.runs, Run::plain("  "));
                push_part(&mut prev.text, &mut prev.runs, &line.text, &line.runs);
                prev.bold = prev.bold && line.bold;
                prev.rect = prev.rect.union(&line.rect);
                prev.hyphen = line.hyphen;
                continue;
            }
        }
        out.push(line);
    }
    out
}
