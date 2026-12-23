//! Tables without vertical rules whose cells have several lines (#204): the rows of the table are
//! told apart from the rows of text by a larger gap between them, or by a first column that has
//! text where a row starts. Without any rule this stays conservative: when in doubt, no table.
//! The grouping of lines into rows and cells is also used for tables with horizontal rules.

use crate::pdf::text::TextRect;
use crate::textflow::{Line, median};
use crate::textflow_tables::{RawCell, RawTable};
use crate::textflow_tables_aligned::{
    MAX_PITCH, MIN_ROWS, Row, best_alignment, column_of, columns_of, has_leader, is_marker,
    page_number, rows_of,
};

/// A gap this many times the distance of the lines of a cell parts two rows.
const ROW_GAP: f32 = 1.35;
/// A column of running text: this share of its lines have three words and fill most of its width.
const PROSE_SHARE: f32 = 0.6;
const PROSE_FILL: f32 = 0.75;
/// The first column of a table without rules has cells of at most this many letters (median).
const MAX_KEY_CHARS: usize = 28;
/// The most visual rows of one table without rules (bounds the work of a page).
const MAX_BLOCK: usize = 300;

/// The lines at the given indices (those that are still there).
pub(crate) fn pick(lines: &[Option<Line>], at: &[usize]) -> Vec<Line> {
    at.iter().filter_map(|&k| lines[k].clone()).collect()
}

/// The rows of a table as indices into its lines.
pub(crate) struct Body<'a> {
    lines: &'a [Line],
    columns: &'a [(f32, f32)],
    /// Row, column, lines.
    rows: Vec<Vec<Vec<usize>>>,
}

impl<'a> Body<'a> {
    pub fn new(lines: &'a [Line], columns: &'a [(f32, f32)]) -> Self {
        Body {
            lines,
            columns,
            rows: Vec::new(),
        }
    }

    pub fn push(&mut self, row: Vec<usize>) {
        let mut cells = vec![Vec::new(); self.columns.len()];
        for k in row {
            cells[column_of(self.columns, &self.lines[k])].push(k);
        }
        self.rows.push(cells);
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// The number of cells of a row that have text.
    pub fn filled(&self, row: usize) -> usize {
        self.rows[row].iter().filter(|c| !c.is_empty()).count()
    }

    fn column(&self, c: usize) -> Vec<&'a Line> {
        self.rows
            .iter()
            .flat_map(|r| r[c].iter().map(|&k| &self.lines[k]))
            .collect()
    }

    /// Every column has text in half of the rows at least.
    pub fn columns_used(&self) -> bool {
        (0..self.columns.len())
            .all(|c| 2 * self.rows.iter().filter(|r| !r[c].is_empty()).count() >= self.rows.len())
    }
}

/// Whether the column reads as running text: most of its lines are several words and fill its width.
fn is_prose(col: &[&Line]) -> bool {
    if col.len() < MIN_ROWS {
        return false;
    }
    let width = |l: &Line| l.rect.x1 - l.rect.x0;
    let widest = col.iter().map(|l| width(l)).fold(0.0, f32::max);
    let words = col
        .iter()
        .filter(|l| l.text.split_whitespace().count() >= 3)
        .count();
    let full = col
        .iter()
        .filter(|l| width(l) >= PROSE_FILL * widest)
        .count();
    let need = PROSE_SHARE * col.len() as f32;
    words as f32 >= need && full as f32 >= need
}

/// The cells are no list, no contents page and at most `prose` columns are running text.
pub(crate) fn rows_are_data(body: &Body, prose: usize) -> bool {
    let n = body.columns.len();
    if (0..n).filter(|&c| is_prose(&body.column(c))).count() > prose {
        return false;
    }
    if (0..n).any(|c| body.column(c).iter().any(|l| has_leader(&l.text))) {
        return false;
    }
    let first = body.column(0);
    if !first.is_empty() && first.iter().all(|l| is_marker(&l.text)) {
        return false;
    }
    if n == 2 {
        // Below the header, which may name the column.
        let pages: Vec<Option<u32>> = body
            .rows
            .iter()
            .skip(1)
            .flat_map(|r| r[1].iter().map(|&k| page_number(&body.lines[k].text)))
            .collect();
        if pages.len() >= 3
            && pages.iter().all(Option::is_some)
            && pages.windows(2).all(|w| w[0] <= w[1])
        {
            return false;
        }
    }
    true
}

/// Ends like an entry of an index: words, a comma and a page (`paging, 12`, `heaps, 335–337`).
fn is_index_entry(text: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit());
    text.trim()
        .trim_end_matches(',')
        .rsplit_once(',')
        .is_some_and(|(words, page)| {
            words.chars().any(char::is_alphabetic) && page.trim().split(['-', '–']).all(digits)
        })
}

/// Columns of an index at the end of a book: in two of them at least a quarter of the lines name a
/// page (the others are headings and entries that go on in the next line).
fn is_index(body: &Body) -> bool {
    let named = (0..body.columns.len()).filter(|&c| {
        let col = body.column(c);
        let entries = col.iter().filter(|l| is_index_entry(&l.text)).count();
        entries >= 2 && 4 * entries >= col.len()
    });
    named.count() >= 2
}

/// The distances of the centres of rows that follow each other.
fn pitches(rows: &[Row]) -> Vec<f32> {
    rows.windows(2)
        .map(|w| w[1].centre() - w[0].centre())
        .collect()
}

/// Where rows of the table start, by the gaps: `None` when all the distances are about alike.
fn by_gaps(rows: &[Row]) -> Option<Vec<bool>> {
    let d = pitches(rows);
    let least = d.iter().copied().fold(f32::MAX, f32::min);
    let starts: Vec<bool> = std::iter::once(true)
        .chain(d.iter().map(|&d| d >= ROW_GAP * least))
        .collect();
    let apart = starts.iter().filter(|s| **s).count();
    (apart > 1 && apart < rows.len()).then_some(starts)
}

/// Where rows of the table start: a row of text with something in the first column.
fn by_first_column(rows: &[Row], lines: &[Line], columns: &[(f32, f32)]) -> Vec<bool> {
    rows.iter()
        .enumerate()
        .map(|(i, r)| i == 0 || r.pieces.iter().any(|&k| column_of(columns, &lines[k]) == 0))
        .collect()
}

/// The visual rows grouped at the starts.
fn grouped(rows: &[Row], starts: &[bool], index: &[usize]) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    for (row, &start) in rows.iter().zip(starts) {
        let pieces = row.pieces.iter().map(|&k| index[k]);
        match out.last_mut() {
            Some(last) if !start => last.extend(pieces),
            _ => out.push(pieces.collect()),
        }
    }
    out
}

/// The rows of a table among the lines `segment` (indices into `lines`) between two horizontal
/// rules. `ruled` says that the rules may part the rows: a segment whose further lines all go on
/// in lower case is then one row.
pub(crate) fn logical_rows(
    lines: &[Line],
    columns: &[(f32, f32)],
    segment: &[usize],
    ruled: bool,
) -> Vec<Vec<usize>> {
    let own: Vec<Line> = segment.iter().map(|&k| lines[k].clone()).collect();
    let rows = rows_of(&own);
    let mut wrapped = false;
    let goes_on = ruled
        && (0..columns.len()).all(|c| {
            let mut col = rows
                .iter()
                .flat_map(|r| r.pieces.iter().map(|&k| &own[k]))
                .filter(|l| column_of(columns, l) == c)
                .skip(1)
                .peekable();
            wrapped |= col.peek().is_some();
            col.all(|l| l.text.chars().next().is_some_and(char::is_lowercase))
        });
    let starts = if goes_on && wrapped {
        (0..rows.len()).map(|i| i == 0).collect()
    } else if let Some(gaps) = by_gaps(&rows) {
        gaps
    } else {
        let first = by_first_column(&rows, &own, columns);
        let has_first = rows
            .first()
            .is_some_and(|r| r.pieces.iter().any(|&k| column_of(columns, &own[k]) == 0));
        if has_first {
            first
        } else {
            vec![true; rows.len()]
        }
    };
    grouped(&rows, &starts, segment)
}

/// The table of the rows; the columns are parted in the middle of the free space, the outer
/// edges are `x`.
pub(crate) fn raw_table(body: &Body, x: (f32, f32)) -> RawTable {
    let columns = body.columns;
    let mut rect: Option<TextRect> = None;
    let rows = body
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| RawCell {
                    col_span: 1,
                    row_span: 1,
                    lines: cell
                        .iter()
                        .map(|&k| {
                            let l = body.lines[k].clone();
                            rect = Some(rect.map_or(l.rect, |r| r.union(&l.rect)));
                            l
                        })
                        .collect(),
                })
                .collect()
        })
        .collect();
    let widths = columns
        .iter()
        .enumerate()
        .map(|(c, col)| {
            let left = if c == 0 {
                x.0
            } else {
                (columns[c - 1].1 + col.0) / 2.0
            };
            let right = columns
                .get(c + 1)
                .map_or(x.1, |next| (col.1 + next.0) / 2.0);
            (right - left).max(1.0)
        })
        .collect();
    let mut rect = rect.unwrap_or_default();
    rect.x0 = rect.x0.min(x.0);
    rect.x1 = rect.x1.max(x.1);
    RawTable {
        rect,
        rows,
        widths,
        borders: false,
        columns: columns.to_vec(),
        header_by_rule: false,
        turned: false,
    }
}

/// Each column lines up at its left, right or centre.
fn lines_up(body: &Body, size: f32) -> bool {
    let tol = (0.3 * size).max(1.5);
    (0..body.columns.len()).all(|c| {
        let col = body.column(c);
        [
            |l: &Line| l.rect.x0,
            |l: &Line| l.rect.x1,
            |l: &Line| (l.rect.x0 + l.rect.x1) / 2.0,
        ]
        .iter()
        .any(|f| best_alignment(&col.iter().map(|l| f(l)).collect::<Vec<_>>(), tol) >= 0.7)
    })
}

/// The first rows of `block` as a table without rules when the evidence is good enough; how many
/// visual rows it takes.
fn table_of(
    block: &[Row],
    lines: &[Line],
    index: &[usize],
    columns: &[(f32, f32)],
) -> Option<(RawTable, usize)> {
    let n = columns.len();
    // By the gaps first; in three columns and more also by the first column.
    let gaps = by_gaps(block);
    let first = (n >= 3).then(|| by_first_column(block, lines, columns));
    for (by_gap, starts) in [(true, gaps), (false, first)] {
        let Some(starts) = starts else { continue };
        let mut groups = grouped(block, &starts, index);
        // The row of each group where it starts.
        let heads: Vec<usize> = (0..block.len()).filter(|&i| starts[i]).collect();
        // A row starts in the first column and in one more at least; text below the table and
        // other rows that do not are not part of it.
        let good = heads
            .iter()
            .take_while(|&&i| {
                let at = |k: &usize| column_of(columns, &lines[*k]);
                block[i].pieces.len() >= 2 && block[i].pieces.iter().any(|k| at(k) == 0)
            })
            .count();
        if good < MIN_ROWS {
            continue;
        }
        let used = heads.get(good).copied().unwrap_or(block.len());
        groups.truncate(good);
        if good == used {
            // Every cell is one line: the business of the tables without rules.
            continue;
        }
        let mut body = Body::new(lines, columns);
        for g in groups {
            body.push(g);
        }
        let header = body.rows[0].iter().flatten().all(|&k| lines[k].bold);
        if n == 2 && !(by_gap && header && body.filled(0) == 2) {
            continue;
        }
        let key = body.column(0);
        let mut lengths: Vec<usize> = key.iter().map(|l| l.text.chars().count()).collect();
        lengths.sort_unstable();
        let mut sizes: Vec<f32> = block.iter().map(|r| r.size).collect();
        let size = median(&mut sizes);
        if is_prose(&key)
            || lengths.get(lengths.len() / 2).copied().unwrap_or(0) > MAX_KEY_CHARS
            || !rows_are_data(&body, n.saturating_sub(2).max(1))
            || is_index(&body)
            || !lines_up(&body, size)
        {
            continue;
        }
        let x = (columns[0].0, columns.last().map_or(columns[0].1, |c| c.1));
        return Some((raw_table(&body, x), used));
    }
    None
}

/// Adds the pieces of a row to the columns; `false` when that makes a new column or joins two.
fn fits(columns: &mut [(f32, f32)], row: &Row, lines: &[Line], gap: f32) -> bool {
    for &k in &row.pieces {
        let (x0, x1) = (lines[k].rect.x0, lines[k].rect.x1);
        let mut near =
            (0..columns.len()).filter(|&c| x0 < columns[c].1 + gap && x1 > columns[c].0 - gap);
        let (Some(c), None) = (near.next(), near.next()) else {
            return false;
        };
        columns[c] = (columns[c].0.min(x0), columns[c].1.max(x1));
    }
    true
}

/// Takes the tables with cells of several lines out of `lines`.
pub(crate) fn multiline_tables(lines: Vec<Line>) -> (Vec<Line>, Vec<RawTable>) {
    if lines.len() < 2 * MIN_ROWS {
        return (lines, Vec::new());
    }
    let rows = rows_of(&lines);
    let mut tables = Vec::new();
    let mut taken = vec![false; lines.len()];
    let index: Vec<usize> = (0..lines.len()).collect();
    let mut i = 0;
    while i + MIN_ROWS <= rows.len() {
        let mut columns = if rows[i].pieces.len() >= 2 {
            columns_of(&rows[i..=i], &lines)
        } else {
            Vec::new()
        };
        if columns.len() < 2 {
            i += 1;
            continue;
        }
        let gap = (0.5 * rows[i].size).max(3.0);
        let mut end = i + 1;
        while end < rows.len().min(i + MAX_BLOCK)
            && rows[end].centre() - rows[end - 1].centre()
                <= MAX_PITCH * rows[end].size.max(rows[end - 1].size)
        {
            let mut wider = columns.clone();
            if !fits(&mut wider, &rows[end], &lines, gap) {
                break;
            }
            columns = wider;
            end += 1;
        }
        match table_of(&rows[i..end], &lines, &index, &columns) {
            Some((table, used)) => {
                for k in rows[i..i + used].iter().flat_map(|r| &r.pieces) {
                    taken[*k] = true;
                }
                tables.push(table);
                i += used;
            }
            None => i += 1,
        }
    }
    let mut taken = taken.into_iter();
    let mut lines = lines;
    lines.retain(|_| !taken.next().unwrap_or(false));
    (lines, tables)
}
