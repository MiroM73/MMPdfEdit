//! Tables drawn with horizontal rules only (#204), such as a line under the header and one at the
//! end. Rules over the same stretch are strong evidence, so the cells between them may be long or
//! have several lines. A header is required (between the first two rules, or just above the first
//! one), and two columns of running text are no table: rules above and below an article look the
//! same as those of a table.

use crate::pdf::text::TextRect;
use crate::textflow::{Line, median};
use crate::textflow_tables::{Grid, RawTable, Seg, split_rules};
use crate::textflow_tables_aligned::{columns_of, rows_of};
use crate::textflow_tables_multiline::{Body, logical_rows, pick, raw_table, rows_are_data};

/// Rules of one table start and end at the same x within this (points).
const SAME_EXTENT: f32 = 3.0;
/// A shorter rule underlines a word or a signature.
const MIN_WIDTH: f32 = 100.0;
/// Too many horizontal rules: a drawing or a form to fill in (also bounds the work of a page).
const MAX_RULES: usize = 100;
/// The most rows of a header between the first two rules.
const MAX_HEADER_ROWS: usize = 3;
/// A header above the first rule is at most this many line heights above it.
const HEADER_REACH: f32 = 2.2;
/// A header cell is at most this long (letters).
const MAX_HEADER_CHARS: usize = 40;

/// The stretches of horizontal rules with the same x extent, each from the top down.
fn stacks(rules: &[TextRect], grids: &[Grid]) -> Vec<Vec<Seg>> {
    let (mut h, _) = split_rules(rules);
    if h.len() > MAX_RULES {
        return Vec::new();
    }
    h.retain(|s| {
        s.b - s.a >= MIN_WIDTH
            && !grids.iter().any(|g| {
                s.pos >= g.rect.y0 - 2.0
                    && s.pos <= g.rect.y1 + 2.0
                    && s.a < g.rect.x1
                    && s.b > g.rect.x0
            })
    });
    h.sort_by(|a, b| a.a.total_cmp(&b.a));
    let mut out: Vec<Vec<Seg>> = Vec::new();
    for s in h {
        match out
            .iter_mut()
            .find(|g| (g[0].a - s.a).abs() <= SAME_EXTENT && (g[0].b - s.b).abs() <= SAME_EXTENT)
        {
            Some(g) => g.push(s),
            None => out.push(vec![s]),
        }
    }
    out.retain(|g| g.len() >= 2);
    for g in &mut out {
        g.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    }
    out
}

/// The lines (indices) between two heights over the extent of the rules.
fn between(lines: &[Option<Line>], x: (f32, f32), y: (f32, f32)) -> Vec<usize> {
    lines
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            l.as_ref().is_some_and(|l| {
                let cy = l.centre_y();
                cy > y.0 && cy < y.1 && l.rect.x1 > x.0 && l.rect.x0 < x.1
            })
        })
        .map(|(k, _)| k)
        .collect()
}

/// Columns of the lines when they are at least two.
fn column_count(lines: &[Line]) -> usize {
    if lines.is_empty() {
        0
    } else {
        columns_of(&rows_of(lines), lines).len()
    }
}

/// The table of the rules `top..=end` of a stack with its header between the first two rules
/// (`booktabs`) or above the first one, and the lines it took.
fn table_of(
    stack: &[Seg],
    segments: &[Vec<usize>],
    lines: &[Option<Line>],
    above_limit: f32,
    booktabs: bool,
) -> Option<(RawTable, Vec<usize>)> {
    let x = (stack[0].a, stack[0].b);
    let (header, body) = if booktabs {
        if segments.len() < 2 {
            return None;
        }
        (segments[0].clone(), &segments[1..])
    } else {
        let top = stack[0].pos;
        let near = between(lines, x, (above_limit, top));
        let found: Vec<Line> = pick(lines, &near);
        let rows = rows_of(&found);
        let last = rows.last()?;
        if top - last.y1 > HEADER_REACH * last.size {
            return None;
        }
        (last.pieces.iter().map(|&i| near[i]).collect(), segments)
    };
    let mut taken = header.clone();
    taken.extend(body.iter().flatten().copied());
    // Nothing may stick out of the extent of the rules.
    let inside = taken.iter().all(|&k| {
        lines[k]
            .as_ref()
            .is_some_and(|l| l.rect.x0 >= x.0 - SAME_EXTENT && l.rect.x1 <= x.1 + SAME_EXTENT)
    });
    let own: Vec<Line> = pick(lines, &taken);
    if !inside || header.is_empty() {
        return None;
    }
    let rows = rows_of(&own);
    let columns = columns_of(&rows, &own);
    let head: Vec<Line> = pick(lines, &header);
    if columns.len() < 2
        || rows_of(&head).len() > MAX_HEADER_ROWS
        || head
            .iter()
            .any(|l| l.text.chars().count() > MAX_HEADER_CHARS)
    {
        return None;
    }
    // Positions in `own`, the header first, then segment by segment.
    let mut at = header.len();
    let mut grouped: Vec<Vec<usize>> = Vec::new();
    for segment in body {
        grouped.push((at..at + segment.len()).collect());
        at += segment.len();
    }
    let ruled_rows = body.len() >= 3;
    let mut table = Body::new(&own, &columns);
    table.push((0..header.len()).collect());
    if table.filled(0) < 2 {
        return None;
    }
    let mut single = true;
    for segment in grouped {
        let found = logical_rows(&own, &columns, &segment, body.len() >= 2);
        single &= found.len() <= 1;
        for row in found {
            table.push(row);
        }
    }
    let data = table.len() - 1;
    let full = (1..table.len()).filter(|&r| table.filled(r) >= 2).count();
    if data < 2 || 2 * full < data || !table.columns_used() {
        return None;
    }
    // Rules between all rows tell running text apart from cells with long text.
    if !rows_are_data(&table, if ruled_rows && single { usize::MAX } else { 1 }) {
        return None;
    }
    let mut sizes: Vec<f32> = own.iter().map(|l| l.size).collect();
    let edge = median(&mut sizes) / 4.0;
    let mut raw = raw_table(&table, (x.0 - edge, x.1 + edge));
    raw.rect.y0 = raw.rect.y0.min(stack[0].pos);
    raw.rect.y1 = raw.rect.y1.max(stack[stack.len() - 1].pos);
    raw.header_by_rule = true;
    Some((raw, taken))
}

/// Takes the tables with horizontal rules only out of `lines`.
pub(crate) fn hrule_tables(
    rules: &[TextRect],
    grids: &[Grid],
    lines: Vec<Line>,
) -> (Vec<Line>, Vec<RawTable>) {
    let stacks = stacks(rules, grids);
    if stacks.is_empty() {
        return (lines, Vec::new());
    }
    let mut lines: Vec<Option<Line>> = lines.into_iter().map(Some).collect();
    let mut tables = Vec::new();
    for stack in stacks {
        let x = (stack[0].a, stack[0].b);
        let segments: Vec<Vec<usize>> = stack
            .windows(2)
            .map(|w| between(&lines, x, (w[0].pos, w[1].pos)))
            .collect();
        let mut start = 0;
        let mut above = f32::MIN;
        while start < segments.len() {
            // As far down as the columns stay: a paragraph between two tables ends the first.
            let mut end = start;
            let mut taken: Vec<usize> = Vec::new();
            while end < segments.len() && !segments[end].is_empty() {
                let mut more = taken.clone();
                more.extend(&segments[end]);
                // The header of a table may be one column wide in its first segment only.
                if column_count(&pick(&lines, &more)) < 2 {
                    break;
                }
                taken = more;
                end += 1;
            }
            if end == start {
                above = stack[start].pos;
                start += 1;
                continue;
            }
            let part = &stack[start..=end];
            let found = [true, false].into_iter().find_map(|booktabs| {
                table_of(part, &segments[start..end], &lines, above, booktabs)
            });
            if let Some((table, taken)) = found {
                for k in taken {
                    lines[k] = None;
                }
                tables.push(table);
                above = stack[end].pos;
                start = end + 1;
                // The stretch between two tables is no part of either.
            } else {
                above = stack[start].pos;
                start += 1;
            }
        }
    }
    (lines.into_iter().flatten().collect(), tables)
}
