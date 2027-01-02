//! Tables of the text flow (#195): the type the writers take (`Table`), and the detection of
//! tables that are drawn with rules (a grid of thin lines, read from the page by
//! `pdf/pdfium_rules.rs`). Tables without rules are found by `textflow_tables_aligned.rs`.
//! Pure functions; the result does not depend on a writer, so an Excel or CSV export can take it.
//!
//! All coordinates are those of [`PageText`](crate::pdf::text::PageText): points, y down.

use crate::pdf::text::TextRect;
use crate::textflow::{Block, Kind, Line, join_line};
use crate::textflow_runs::{push_part, push_sep};

/// A table of the flow ([`Kind::Table`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    /// The rows with their cells in the order of the columns. A cell that is covered by the
    /// column span of the one before it is not listed; one that is covered by a cell above it
    /// (a row span) is listed with `row_span == 0` and the column span of the cell above.
    pub rows: Vec<Vec<Cell>>,
    /// The width of each column of the grid in points (the writers fit them to the text width).
    pub widths: Vec<f32>,
    /// The first row is a header: it is bold throughout and the other rows are not, or a rule
    /// separates it in a table with horizontal rules only.
    pub header: bool,
    /// The table was drawn with rules.
    pub borders: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub col_span: usize,
    /// How many rows the cell covers (from this one down); 0 = it goes on from the row above.
    pub row_span: usize,
    /// The paragraphs of the cell (kind `Paragraph` only); none for an empty cell.
    pub blocks: Vec<Block>,
    /// The text came as more than one line (below each other, or far apart in one row) that
    /// `blocks` may have put together with a space: `100` above `200` is not one number.
    pub several_lines: bool,
}

/// A cell before its lines are made into paragraphs.
#[derive(Clone, Debug)]
pub(crate) struct RawCell {
    pub col_span: usize,
    pub row_span: usize,
    pub lines: Vec<Line>,
}

/// A table before the text size of the document is known.
#[derive(Clone, Debug)]
pub(crate) struct RawTable {
    /// The area it covers on the page.
    pub rect: TextRect,
    pub rows: Vec<Vec<RawCell>>,
    pub widths: Vec<f32>,
    pub borders: bool,
    /// The columns from left to right (in the frame of the text): the grid lines, or the extents
    /// of the text.
    pub columns: Vec<(f32, f32)>,
    /// A horizontal rule separates the first row as a header.
    pub header_by_rule: bool,
    /// The text of the table runs another way than to the right.
    pub turned: bool,
}

impl RawTable {
    /// The first row is a header: separated by a rule, or bold throughout (and not all rows are).
    pub fn is_header(&self) -> bool {
        self.rows.len() >= 2
            && (self.header_by_rule || {
                let bold = |row: &[RawCell]| {
                    let lines: Vec<&Line> = row.iter().flat_map(|c| &c.lines).collect();
                    !lines.is_empty() && lines.iter().all(|l| l.bold)
                };
                bold(&self.rows[0]) && !self.rows[1..].iter().all(|r| bold(r))
            })
    }

    /// The cells' lines become paragraphs.
    pub fn into_table(self) -> Table {
        let header = self.is_header();
        Table {
            rows: self
                .rows
                .into_iter()
                .map(|row| {
                    row.into_iter()
                        .map(|c| Cell {
                            col_span: c.col_span,
                            row_span: c.row_span,
                            several_lines: c.lines.len() > 1,
                            blocks: cell_blocks(c.lines),
                        })
                        .collect()
                })
                .collect(),
            widths: self.widths,
            header,
            borders: self.borders,
        }
    }
}

/// The paragraphs of a cell: lines of one row (pieces cut at a wide gap) are one line again, the
/// lines below each other are one paragraph unless there is a gap between them.
fn cell_blocks(mut lines: Vec<Line>) -> Vec<Block> {
    lines.sort_by(|a, b| {
        a.centre_y()
            .total_cmp(&b.centre_y())
            .then(a.rect.x0.total_cmp(&b.rect.x0))
    });
    let mut blocks: Vec<Block> = Vec::new();
    let mut prev: Option<&Line> = None;
    for line in &lines {
        let joined = prev.and_then(|p| {
            let block = blocks.last_mut()?;
            let overlap = p.rect.y1.min(line.rect.y1) - p.rect.y0.max(line.rect.y0);
            let small = (p.rect.y1 - p.rect.y0).min(line.rect.y1 - line.rect.y0);
            if overlap > 0.6 * small {
                // The same row: the pieces are words of one line.
                push_sep(&mut block.text, &mut block.runs, " ");
                push_part(&mut block.text, &mut block.runs, &line.text, &line.runs);
                block.hyphen = line.hyphen;
                Some(())
            } else if line.centre_y() - p.centre_y() <= 1.8 * p.size.max(line.size) {
                join_line(&mut block.text, &mut block.runs, p, line);
                block.hyphen = line.hyphen;
                Some(())
            } else {
                None
            }
        });
        if joined.is_none() {
            blocks.push(Block {
                kind: Kind::Paragraph,
                marker: String::new(),
                text: line.text.clone(),
                hyphen: line.hyphen,
                runs: line.runs.clone(),
            });
        }
        prev = Some(line);
    }
    blocks
}

// ---------------------------------------------------------------------------------------------
// Ruled tables

/// A rule is at least this long (points); shorter ones are bullets and dashes.
const MIN_LENGTH: f32 = 8.0;
/// A rule is at most this thick (points).
const MAX_THICK: f32 = 4.0;
/// Rules on one line (the same x or y) when they differ by less than this ...
const SAME_LINE: f32 = 1.0;
/// ... and pieces of one rule with a gap under this are one.
const JOIN_GAP: f32 = 1.5;
/// Rules that cross within this distance are connected.
const TOUCH: f32 = 2.0;
/// Grid lines closer than this are one.
const GRID_TOL: f32 = 2.0;
/// A wall between two cells exists when rules cover this much of it.
const WALL_SHARE: f32 = 0.8;
/// Too many rules of one kind: a drawing, no table is looked for.
const MAX_RULES: usize = 2000;
/// The most cells of a grid.
const MAX_CELLS: usize = 4000;

/// A straight rule: its position across and its extent along.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Seg {
    pub pos: f32,
    pub a: f32,
    pub b: f32,
}

/// A vertical rule inside a table: lines of text are cut at it, so the cells do not run together
/// (the gap between two columns is often narrower than the gap that cuts a line).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Barrier {
    pub x: f32,
    pub y0: f32,
    pub y1: f32,
}

/// The grid of a table drawn with rules.
#[derive(Clone, Debug)]
pub(crate) struct Grid {
    pub rect: TextRect,
    /// The x of the vertical grid lines and the y of the horizontal ones.
    xs: Vec<f32>,
    ys: Vec<f32>,
    /// For every cell of the grid the number of the (merged) cell that covers it.
    owner: Vec<Vec<usize>>,
    verticals: Vec<Barrier>,
}

/// Joins pieces of rules that lie on one line.
fn merge(mut segs: Vec<Seg>) -> Vec<Seg> {
    segs.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    let mut out: Vec<Seg> = Vec::new();
    let mut i = 0;
    while i < segs.len() {
        let mut j = i;
        while j < segs.len() && segs[j].pos - segs[i].pos <= SAME_LINE {
            j += 1;
        }
        let group = &mut segs[i..j];
        group.sort_by(|a, b| a.a.total_cmp(&b.a));
        let pos = group.iter().map(|s| s.pos).sum::<f32>() / group.len() as f32;
        let mut current: Option<Seg> = None;
        for s in group.iter() {
            match current.as_mut() {
                Some(c) if s.a <= c.b + JOIN_GAP => c.b = c.b.max(s.b),
                _ => {
                    out.extend(current.take());
                    current = Some(Seg {
                        pos,
                        a: s.a,
                        b: s.b,
                    });
                }
            }
        }
        out.extend(current);
        i = j;
    }
    out
}

/// The horizontal and the vertical rules among the thin rectangles.
pub(crate) fn split_rules(rules: &[TextRect]) -> (Vec<Seg>, Vec<Seg>) {
    let (mut h, mut v) = (Vec::new(), Vec::new());
    for r in rules {
        let (w, t) = (r.x1 - r.x0, r.y1 - r.y0);
        if w >= t {
            if w >= MIN_LENGTH && t <= MAX_THICK {
                h.push(Seg {
                    pos: (r.y0 + r.y1) / 2.0,
                    a: r.x0,
                    b: r.x1,
                });
            }
        } else if t >= MIN_LENGTH && w <= MAX_THICK {
            v.push(Seg {
                pos: (r.x0 + r.x1) / 2.0,
                a: r.y0,
                b: r.y1,
            });
        }
    }
    (merge(h), merge(v))
}

struct Union(Vec<usize>);

impl Union {
    fn new(n: usize) -> Self {
        Union((0..n).collect())
    }

    fn find(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.0[a.max(b)] = a.min(b);
        }
    }
}

/// Values that differ by less than [`GRID_TOL`] are one (their mean).
fn cluster(mut values: Vec<f32>) -> Vec<f32> {
    values.sort_by(f32::total_cmp);
    let mut out: Vec<f32> = Vec::new();
    let mut group: Vec<f32> = Vec::new();
    for v in values {
        if group.first().is_some_and(|f| v - f > GRID_TOL) {
            out.push(group.iter().sum::<f32>() / group.len() as f32);
            group.clear();
        }
        group.push(v);
    }
    if !group.is_empty() {
        out.push(group.iter().sum::<f32>() / group.len() as f32);
    }
    out
}

/// How much of `[a, b]` the rules on the line `pos` cover.
fn covered(segs: &[Seg], pos: f32, a: f32, b: f32) -> bool {
    let sum: f32 = segs
        .iter()
        .filter(|s| (s.pos - pos).abs() <= GRID_TOL + SAME_LINE)
        .map(|s| (s.b.min(b) - s.a.max(a)).max(0.0))
        .sum();
    sum >= WALL_SHARE * (b - a)
}

/// The grid of one set of connected rules; `None` when it is no table (a frame, merged cells that
/// are not rectangles, too few columns or rows).
fn grid_of(h: &[Seg], v: &[Seg]) -> Option<Grid> {
    let x_min = h.iter().map(|s| s.a).fold(f32::MAX, f32::min);
    let x_max = h.iter().map(|s| s.b).fold(f32::MIN, f32::max);
    let y_min = v.iter().map(|s| s.a).fold(f32::MAX, f32::min);
    let y_max = v.iter().map(|s| s.b).fold(f32::MIN, f32::max);
    let xs = cluster(v.iter().map(|s| s.pos).chain([x_min, x_max]).collect());
    let ys = cluster(h.iter().map(|s| s.pos).chain([y_min, y_max]).collect());
    let (cols, rows) = (xs.len().checked_sub(1)?, ys.len().checked_sub(1)?);
    if cols < 2 || rows < 2 || cols * rows > MAX_CELLS {
        return None;
    }
    let id = |i: usize, j: usize| i * cols + j;
    let mut cells = Union::new(rows * cols);
    for i in 0..rows {
        for j in 0..cols {
            if j + 1 < cols && !covered(v, xs[j + 1], ys[i] + 1.0, ys[i + 1] - 1.0) {
                cells.join(id(i, j), id(i, j + 1));
            }
            if i + 1 < rows && !covered(h, ys[i + 1], xs[j] + 1.0, xs[j + 1] - 1.0) {
                cells.join(id(i, j), id(i + 1, j));
            }
        }
    }
    // Every merged cell must be a rectangle, or the table cannot be written.
    let mut bounds: std::collections::BTreeMap<usize, (usize, usize, usize, usize, usize)> =
        Default::default();
    for i in 0..rows {
        for j in 0..cols {
            let e = bounds
                .entry(cells.find(id(i, j)))
                .or_insert((i, j, i, j, 0));
            *e = (e.0.min(i), e.1.min(j), e.2.max(i), e.3.max(j), e.4 + 1);
        }
    }
    if bounds
        .values()
        .any(|b| (b.2 - b.0 + 1) * (b.3 - b.1 + 1) != b.4)
        || bounds.len() < 4
    {
        return None;
    }
    let owner = (0..rows)
        .map(|i| (0..cols).map(|j| cells.find(id(i, j))).collect())
        .collect();
    Some(Grid {
        rect: TextRect {
            x0: xs[0],
            y0: ys[0],
            x1: xs[cols],
            y1: ys[rows],
        },
        xs,
        ys,
        owner,
        verticals: v
            .iter()
            .map(|s| Barrier {
                x: s.pos,
                y0: s.a,
                y1: s.b,
            })
            .collect(),
    })
}

/// The grids of the tables drawn with rules: the rules that cross form a table when they make a
/// grid of at least two columns and two rows.
pub(crate) fn ruled_grids(rules: &[TextRect]) -> Vec<Grid> {
    let (h, v) = split_rules(rules);
    if h.len() < 2 || v.is_empty() || h.len() > MAX_RULES || v.len() > MAX_RULES {
        return Vec::new();
    }
    let n = h.len();
    let mut parts = Union::new(n + v.len());
    for (i, hs) in h.iter().enumerate() {
        for (j, vs) in v.iter().enumerate() {
            if vs.pos >= hs.a - TOUCH
                && vs.pos <= hs.b + TOUCH
                && hs.pos >= vs.a - TOUCH
                && hs.pos <= vs.b + TOUCH
            {
                parts.join(i, n + j);
            }
        }
    }
    let mut roots: Vec<usize> = (0..n + v.len()).map(|i| parts.find(i)).collect();
    roots.sort_unstable();
    roots.dedup();
    let mut grids = Vec::new();
    for root in roots {
        let mut mine = |k: usize| parts.find(k) == root;
        let hs: Vec<Seg> = (0..n).filter(|&i| mine(i)).map(|i| h[i]).collect();
        let vs: Vec<Seg> = (0..v.len())
            .filter(|&j| mine(n + j))
            .map(|j| v[j])
            .collect();
        if hs.len() >= 2
            && !vs.is_empty()
            && let Some(grid) = grid_of(&hs, &vs)
        {
            grids.push(grid);
        }
    }
    grids
}

/// The vertical rules of the grids.
pub(crate) fn barriers(grids: &[Grid]) -> Vec<Barrier> {
    grids
        .iter()
        .flat_map(|g| g.verticals.iter().copied())
        .collect()
}

/// Takes the lines that lie in the grids out of `lines` and makes tables of them. A grid with
/// text in fewer than two cells is no table (an empty form box), its lines stay.
pub(crate) fn ruled_tables(grids: &[Grid], lines: Vec<Line>) -> (Vec<Line>, Vec<RawTable>) {
    let mut lines: Vec<Option<Line>> = lines.into_iter().map(Some).collect();
    let mut tables = Vec::new();
    for grid in grids {
        let (cols, rows) = (grid.xs.len() - 1, grid.ys.len() - 1);
        let at = |marks: &[f32], v: f32, n: usize| {
            marks
                .partition_point(|m| *m <= v)
                .saturating_sub(1)
                .min(n - 1)
        };
        let mut taken: Vec<(usize, usize)> = Vec::new();
        for (k, slot) in lines.iter().enumerate() {
            let Some(line) = slot.as_ref() else { continue };
            let (cx, cy) = ((line.rect.x0 + line.rect.x1) / 2.0, line.centre_y());
            let r = grid.rect;
            if cx < r.x0 - 1.0 || cx > r.x1 + 1.0 || cy < r.y0 - 1.0 || cy > r.y1 + 1.0 {
                continue;
            }
            let (i, j) = (at(&grid.ys, cy, rows), at(&grid.xs, cx, cols));
            taken.push((k, grid.owner[i][j]));
        }
        let mut with_text: Vec<usize> = taken.iter().map(|(_, o)| *o).collect();
        with_text.sort_unstable();
        with_text.dedup();
        if with_text.len() < 2 {
            // Not a table (an empty box of a form): its lines stay where they are.
            continue;
        }
        let found: Vec<(usize, Line)> = taken
            .into_iter()
            .filter_map(|(k, owner)| lines[k].take().map(|l| (owner, l)))
            .collect();
        tables.push(raw_table(grid, found));
    }
    (lines.into_iter().flatten().collect(), tables)
}

/// The rows and cells of a grid, each cell with its lines.
fn raw_table(grid: &Grid, found: Vec<(usize, Line)>) -> RawTable {
    let (cols, rows) = (grid.xs.len() - 1, grid.ys.len() - 1);
    let mut out: Vec<Vec<RawCell>> = Vec::with_capacity(rows);
    for i in 0..rows {
        let mut row: Vec<RawCell> = Vec::new();
        let mut j = 0;
        while j < cols {
            let owner = grid.owner[i][j];
            let mut span = 1;
            while j + span < cols && grid.owner[i][j + span] == owner {
                span += 1;
            }
            // How many rows the cell covers from this one down, and whether it starts here.
            let above = i > 0 && grid.owner[i - 1][j] == owner;
            let below = (i..rows).take_while(|&k| grid.owner[k][j] == owner).count();
            row.push(RawCell {
                col_span: span,
                row_span: if above { 0 } else { below },
                lines: if above {
                    Vec::new()
                } else {
                    found
                        .iter()
                        .filter(|(o, _)| *o == owner)
                        .map(|(_, l)| l.clone())
                        .collect()
                },
            });
            j += span;
        }
        out.push(row);
    }
    RawTable {
        rect: grid.rect,
        rows: out,
        widths: grid.xs.windows(2).map(|w| w[1] - w[0]).collect(),
        borders: true,
        columns: grid.xs.windows(2).map(|w| (w[0], w[1])).collect(),
        header_by_rule: false,
        turned: false,
    }
}

#[cfg(test)]
#[path = "textflow_tables_tests.rs"]
mod tests;
