//! Tables without rules (#195): rows of pieces of text whose columns line up. Deliberately
//! conservative: losing the reading order of an article is much worse than missing a table, so
//! anything that looks like body text in columns, a list or a contents page is left alone.
//!
//! The pieces are the lines of `textflow.rs` (a line is cut at a gap of more than 1.2 line
//! heights, so the cells of a row are lines of their own). A table here has one line per cell.

use crate::pdf::text::TextRect;
use crate::textflow::{Line, marker_len, median};
use crate::textflow_tables::{RawCell, RawTable};

/// At least this many rows of a table without rules.
pub(crate) const MIN_ROWS: usize = 3;
/// A cell is at most this long (letters) on the median.
const MAX_MEDIAN_CHARS: usize = 28;
/// A cell longer than this is a sentence.
const LONG_CELL: usize = 40;
/// At most this share of the cells may be long.
const MAX_LONG_SHARE: f32 = 0.2;
/// Rows are one table when the distance of their centres is under this many line heights.
pub(crate) const MAX_PITCH: f32 = 2.5;
/// A column of a body text: this share of the consecutive cells go on a sentence.
const MAX_RUN_ON: f32 = 0.3;

/// One row of pieces of text.
pub(crate) struct Row {
    /// Indices into the lines, left to right.
    pub pieces: Vec<usize>,
    pub y0: f32,
    pub y1: f32,
    pub size: f32,
}

impl Row {
    pub(crate) fn centre(&self) -> f32 {
        (self.y0 + self.y1) / 2.0
    }
}

/// The lines that lie on the same row.
pub(crate) fn rows_of(lines: &[Line]) -> Vec<Row> {
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_by(|&a, &b| {
        lines[a]
            .centre_y()
            .total_cmp(&lines[b].centre_y())
            .then(lines[a].rect.x0.total_cmp(&lines[b].rect.x0))
    });
    let mut rows: Vec<Row> = Vec::new();
    for k in order {
        let l = &lines[k];
        if let Some(row) = rows.last_mut() {
            let overlap = row.y1.min(l.rect.y1) - row.y0.max(l.rect.y0);
            let small = (row.y1 - row.y0).min(l.rect.y1 - l.rect.y0);
            if overlap > 0.6 * small {
                row.pieces.push(k);
                row.y0 = row.y0.min(l.rect.y0);
                row.y1 = row.y1.max(l.rect.y1);
                continue;
            }
        }
        rows.push(Row {
            pieces: vec![k],
            y0: l.rect.y0,
            y1: l.rect.y1,
            size: l.size,
        });
    }
    for row in &mut rows {
        row.pieces
            .sort_by(|&a, &b| lines[a].rect.x0.total_cmp(&lines[b].rect.x0));
        let mut sizes: Vec<f32> = row.pieces.iter().map(|&k| lines[k].size).collect();
        row.size = median(&mut sizes).max(1.0);
    }
    rows
}

/// A table found among the lines: the rows (indices into the lines per column) and the column
/// intervals.
struct Found {
    rows: Vec<Vec<Vec<usize>>>,
    columns: Vec<(f32, f32)>,
}

/// The columns of the rows: x ranges that some piece covers, with a gap of free space between
/// them in every row.
pub(crate) fn columns_of(rows: &[Row], lines: &[Line]) -> Vec<(f32, f32)> {
    let size = {
        let mut s: Vec<f32> = rows.iter().map(|r| r.size).collect();
        median(&mut s)
    };
    let gap = (0.5 * size).max(3.0);
    let mut spans: Vec<(f32, f32)> = rows
        .iter()
        .flat_map(|r| {
            r.pieces
                .iter()
                .map(|&k| (lines[k].rect.x0, lines[k].rect.x1))
        })
        .collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f32, f32)> = Vec::new();
    for s in spans {
        match out.last_mut() {
            Some(last) if s.0 < last.1 + gap => last.1 = last.1.max(s.1),
            _ => out.push(s),
        }
    }
    out
}

/// The column of a piece.
pub(crate) fn column_of(columns: &[(f32, f32)], line: &Line) -> usize {
    let cx = (line.rect.x0 + line.rect.x1) / 2.0;
    columns
        .iter()
        .position(|c| cx >= c.0 && cx <= c.1)
        .unwrap_or(0)
}

/// The most common value of the anchors (within `tol`) as a share of all.
pub(crate) fn best_alignment(values: &[f32], tol: f32) -> f32 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    let mut best = 0;
    let mut start = 0;
    for end in 0..sorted.len() {
        while sorted[end] - sorted[start] > tol {
            start += 1;
        }
        best = best.max(end - start + 1);
    }
    best as f32 / values.len().max(1) as f32
}

/// The share of the cells that are about as wide as the widest one (the column is filled to its
/// edge: a justified column of text, or lines of one length).
fn fill_share(col: &[&Line]) -> f32 {
    let widest = col
        .iter()
        .map(|l| l.rect.x1 - l.rect.x0)
        .fold(0.0, f32::max);
    let full = col
        .iter()
        .filter(|l| l.rect.x1 - l.rect.x0 >= 0.9 * widest)
        .count();
    full as f32 / col.len().max(1) as f32
}

/// Only a bullet or a number such as `•`, `3.` or `b)`.
pub(crate) fn is_marker(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && t.chars().count() <= 4 && marker_len(&format!("{t} x")).is_some()
}

/// A page number or a Roman numeral.
pub(crate) fn page_number(text: &str) -> Option<u32> {
    let t = text.trim();
    if t.len() <= 4 && !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        return t.parse().ok();
    }
    None
}

/// Dots that lead the eye from a title to its page.
pub(crate) fn has_leader(text: &str) -> bool {
    text.contains("....") || text.contains("…") || text.contains(". . .") || text.contains("· ·")
}

/// Whether the rows are a table: the cells line up, are short, and the rows are no list, no
/// contents page, no body text in columns.
fn plausible(found: &Found, lines: &[Line], size: f32) -> bool {
    let n = found.columns.len();
    let tol = (0.3 * size).max(1.5);
    let cells: Vec<&Line> = found
        .rows
        .iter()
        .flatten()
        .flatten()
        .map(|&k| &lines[k])
        .collect();
    // Alignment: each column lines up at its left, right or centre.
    let (mut aligned_columns, mut aligned_pieces, mut pieces) = (0usize, 0usize, 0usize);
    for c in 0..n {
        let col: Vec<&Line> = found
            .rows
            .iter()
            .flat_map(|r| r[c].iter().map(|&k| &lines[k]))
            .collect();
        if col.is_empty() {
            continue;
        }
        pieces += col.len();
        let share = [
            best_alignment(&col.iter().map(|l| l.rect.x0).collect::<Vec<_>>(), tol),
            best_alignment(&col.iter().map(|l| l.rect.x1).collect::<Vec<_>>(), tol),
            best_alignment(
                &col.iter()
                    .map(|l| (l.rect.x0 + l.rect.x1) / 2.0)
                    .collect::<Vec<_>>(),
                tol,
            ),
        ]
        .into_iter()
        .fold(0.0, f32::max);
        // Sentences in a column: most cells are phrases of four words, or of three that fill the
        // width of the column (justified or equally long lines): body text, not data.
        let words = |l: &&Line| l.text.split_whitespace().count();
        let phrases = col.iter().filter(|l| words(l) >= 4).count();
        let triples = col.iter().filter(|l| words(l) >= 3).count();
        let fills = fill_share(&col) >= 0.7;
        if phrases as f32 >= 0.6 * col.len() as f32
            || (fills && triples as f32 >= 0.6 * col.len() as f32)
        {
            return false;
        }
        if col.len() >= MIN_ROWS && share >= 0.7 {
            aligned_columns += 1;
            aligned_pieces += col.len();
        }
    }
    if aligned_columns < 2 || (aligned_pieces as f32) < 0.7 * pieces as f32 {
        return false;
    }
    // Short cells.
    let mut lengths: Vec<usize> = cells.iter().map(|l| l.text.chars().count()).collect();
    lengths.sort_unstable();
    let long = lengths.iter().filter(|&&n| n > LONG_CELL).count();
    if lengths[lengths.len() / 2] > MAX_MEDIAN_CHARS
        || long as f32 > MAX_LONG_SHARE * lengths.len() as f32
    {
        return false;
    }
    // A contents page.
    if cells.iter().any(|l| has_leader(&l.text)) {
        return false;
    }
    let first = |c: usize| -> Vec<&Line> {
        found
            .rows
            .iter()
            .flat_map(|r| r[c].iter().map(|&k| &lines[k]))
            .collect()
    };
    if n == 2 {
        // A list: bullets or numbers and the items.
        let marks = first(0);
        if !marks.is_empty() && marks.iter().all(|l| is_marker(&l.text)) {
            return false;
        }
        // Titles and ascending page numbers.
        let pages: Vec<Option<u32>> = first(1).iter().map(|l| page_number(&l.text)).collect();
        if pages.len() >= 3
            && pages.iter().all(Option::is_some)
            && pages.windows(2).all(|w| w[0] <= w[1])
        {
            return false;
        }
    }
    // Body text in columns: a cell that does not end a sentence, followed by one that goes on in
    // lower case.
    for c in 0..n {
        let mut pairs = 0usize;
        let mut run_on = 0usize;
        for pair in found.rows.windows(2) {
            let (Some(&a), Some(&b)) = (pair[0][c].first(), pair[1][c].first()) else {
                continue;
            };
            pairs += 1;
            let ends = lines[a]
                .text
                .trim_end()
                .ends_with(['.', '!', '?', ':', ';', ')', '"', '”']);
            let lower = lines[b].text.chars().next().is_some_and(char::is_lowercase);
            if lower && (!ends || lines[a].hyphen) {
                run_on += 1;
            }
        }
        if pairs >= 2 && run_on as f32 >= MAX_RUN_ON * pairs as f32 {
            return false;
        }
    }
    true
}

/// Looks for tables in a stretch of rows (consecutive, each with at least two pieces).
fn in_stretch(rows: &[Row], lines: &[Line], found: &mut Vec<Found>, depth: usize) {
    if rows.len() < MIN_ROWS || depth > 3 {
        return;
    }
    let columns = columns_of(rows, lines);
    if columns.len() < 2 {
        return;
    }
    let spread: Vec<Vec<Vec<usize>>> = rows
        .iter()
        .map(|r| {
            let mut cells = vec![Vec::new(); columns.len()];
            for &k in &r.pieces {
                cells[column_of(&columns, &lines[k])].push(k);
            }
            cells
        })
        .collect();
    // A row that does not reach two columns ends the stretch; the parts are tried again.
    let valid: Vec<bool> = spread
        .iter()
        .map(|r| r.iter().filter(|c| !c.is_empty()).count() >= 2)
        .collect();
    if valid.iter().any(|v| !v) {
        let mut start = 0;
        for end in 0..=rows.len() {
            if end == rows.len() || !valid[end] {
                in_stretch(&rows[start..end], lines, found, depth + 1);
                start = end + 1;
            }
        }
        return;
    }
    let mut sizes: Vec<f32> = rows.iter().map(|r| r.size).collect();
    let candidate = Found {
        rows: spread,
        columns,
    };
    if plausible(&candidate, lines, median(&mut sizes)) {
        found.push(candidate);
    }
}

/// Takes the tables without rules out of `lines`.
pub(crate) fn aligned_tables(lines: Vec<Line>) -> (Vec<Line>, Vec<RawTable>) {
    if lines.len() < 2 * MIN_ROWS {
        return (lines, Vec::new());
    }
    let rows = rows_of(&lines);
    let mut found: Vec<Found> = Vec::new();
    let mut start: Option<usize> = None;
    for i in 0..=rows.len() {
        let ok = i < rows.len() && rows[i].pieces.len() >= 2;
        let apart = i > 0
            && i < rows.len()
            && rows[i].centre() - rows[i - 1].centre()
                > MAX_PITCH * rows[i].size.max(rows[i - 1].size);
        if let Some(s) = start
            && (!ok || apart)
        {
            in_stretch(&rows[s..i], &lines, &mut found, 0);
            start = None;
        }
        if ok && start.is_none() {
            start = Some(i);
        }
    }
    if found.is_empty() {
        return (lines, Vec::new());
    }
    let mut lines: Vec<Option<Line>> = lines.into_iter().map(Some).collect();
    let mut tables = Vec::new();
    for f in found {
        let mut cells: Vec<Vec<RawCell>> = Vec::new();
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for row in &f.rows {
            let mut out: Vec<RawCell> = Vec::new();
            for cell in row {
                let taken: Vec<Line> = cell.iter().filter_map(|&k| lines[k].take()).collect();
                for l in &taken {
                    x0 = x0.min(l.rect.x0);
                    y0 = y0.min(l.rect.y0);
                    x1 = x1.max(l.rect.x1);
                    y1 = y1.max(l.rect.y1);
                }
                out.push(RawCell {
                    col_span: 1,
                    row_span: 1,
                    lines: taken,
                });
            }
            cells.push(out);
        }
        // The columns end in the middle of the free space between them.
        let mut widths = Vec::with_capacity(f.columns.len());
        for (c, col) in f.columns.iter().enumerate() {
            let left = if c == 0 {
                x0
            } else {
                (f.columns[c - 1].1 + col.0) / 2.0
            };
            let right = f
                .columns
                .get(c + 1)
                .map_or(x1, |next| (col.1 + next.0) / 2.0);
            widths.push((right - left).max(1.0));
        }
        tables.push(RawTable {
            rect: TextRect { x0, y0, x1, y1 },
            rows: cells,
            widths,
            borders: false,
            columns: f.columns,
            header_by_rule: false,
            turned: false,
        });
    }
    (lines.into_iter().flatten().collect(), tables)
}
