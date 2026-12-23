//! Tables that go on over a page break (#204): the part at the top of the next page is appended to
//! the part at the bottom of the page before, and a header row repeated there is left out. The
//! caller (`FlowBuilder::finish`) decides that nothing stands between the two parts; here only the
//! tables themselves are compared. A row divided by the page break stays two rows.

use crate::textflow::Region;
use crate::textflow_tables::{Cell, RawTable, Table};

/// The column edges of two ruled tables are the same within this (points).
const EDGE_TOL: f32 = 3.0;
/// The text of a column of a table without rules lines up with the other part within this.
const TEXT_TOL: f32 = 8.0;
/// The other part may be shifted sideways by this much (mirrored margins).
const MAX_SHIFT: f32 = 72.0;

/// What is needed of a table to tell whether another one goes on it.
#[derive(Clone, Debug)]
struct Shape {
    /// The columns from left to right: the grid lines of a ruled table, the extents of the text of
    /// the others.
    columns: Vec<(f32, f32)>,
    /// How many rows at the top are the header; 0 = none.
    header_rows: usize,
    borders: bool,
}

/// The shape of a table before it is made into a [`Table`].
fn shape(raw: &RawTable) -> Shape {
    let bold = |r: usize| {
        let mut lines = raw.rows[r].iter().flat_map(|c| &c.lines).peekable();
        lines.peek().is_some() && lines.all(|l| l.bold)
    };
    let mut header_rows = if !raw.is_header() {
        0
    } else if raw.header_by_rule {
        1
    } else {
        (0..raw.rows.len() - 1).take_while(|&r| bold(r)).count()
    };
    // A cell of the header that reaches further down takes its rows along.
    let mut r = 0;
    while r < header_rows {
        for c in &raw.rows[r] {
            header_rows = header_rows.max(r + c.row_span);
        }
        r += 1;
    }
    Shape {
        columns: raw.columns.clone(),
        header_rows,
        borders: raw.borders,
    }
}

/// The same columns, measured from the left edge of the table: the grid lines of ruled tables are
/// equal; the text of the others lines up at its left, right or centre.
fn same_columns(a: &Shape, b: &Shape) -> bool {
    if a.borders != b.borders || a.columns.len() != b.columns.len() || a.columns.is_empty() {
        return false;
    }
    let shift = b.columns[0].0 - a.columns[0].0;
    if shift.abs() > MAX_SHIFT {
        return false;
    }
    a.columns.iter().zip(&b.columns).all(|(x, y)| {
        let (left, right) = (y.0 - shift - x.0, y.1 - shift - x.1);
        if a.borders {
            left.abs() <= EDGE_TOL && right.abs() <= EDGE_TOL
        } else {
            x.0 < y.1 - shift
                && y.0 - shift < x.1
                && [left, right, (left + right) / 2.0]
                    .iter()
                    .any(|d| d.abs() <= TEXT_TOL)
        }
    })
}

/// The spans and words of the cells of a row.
fn words(row: &[Cell]) -> Vec<(usize, usize, Vec<String>)> {
    row.iter()
        .map(|c| {
            let text = c
                .blocks
                .iter()
                .flat_map(|b| b.text.split_whitespace().map(str::to_owned))
                .collect();
            (c.col_span, c.row_span, text)
        })
        .collect()
}

/// The tables of the flow while the pages are put together.
#[derive(Default)]
pub(crate) struct FlowTables {
    pub tables: Vec<Table>,
    shapes: Vec<Shape>,
    /// The lines of each table (they count for the look of the document).
    pub text: Vec<Region>,
}

impl FlowTables {
    /// Takes a table of a page; its index.
    pub fn add(&mut self, raw: RawTable) -> usize {
        self.text.push(
            raw.rows
                .iter()
                .flatten()
                .flat_map(|c| c.lines.iter().cloned())
                .collect(),
        );
        self.shapes.push(shape(&raw));
        self.tables.push(raw.into_table());
        self.tables.len() - 1
    }

    /// Appends table `next`, which begins a page, to table `first`, which ended the page before,
    /// when it goes on there. `next` is then gone and the tables after it move up by one.
    pub fn go_on(&mut self, first: usize, next: usize) -> bool {
        let part = self.tables.remove(next);
        match join(
            &mut self.tables[first],
            &self.shapes[first],
            part,
            &self.shapes[next],
        ) {
            Ok(()) => {
                self.shapes.remove(next);
                true
            }
            Err(part) => {
                self.tables.insert(next, part);
                false
            }
        }
    }
}

/// Appends `next` to `first` when it is the same table going on; gives `next` back when it is not.
fn join(first: &mut Table, a: &Shape, mut next: Table, b: &Shape) -> Result<(), Table> {
    if !same_columns(a, b) {
        return Err(next);
    }
    let k = a.header_rows;
    let repeated = k > 0
        && next.rows.len() >= k
        && first.rows.len() >= k
        && (0..k).all(|r| words(&first.rows[r]) == words(&next.rows[r]));
    if repeated {
        next.rows.drain(..k);
    } else if b.header_rows > 0 {
        // It begins with a header of its own: another table.
        return Err(next);
    }
    first.rows.append(&mut next.rows);
    Ok(())
}
