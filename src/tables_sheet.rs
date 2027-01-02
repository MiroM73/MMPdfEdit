//! The tables of the text flow as grids of a spreadsheet (#258): merged cells in their columns,
//! numbers recognised per column, and the files made of them (`tables_xlsx.rs`,
//! `tables_csv.rs`). Pure.

use crate::t;
use crate::tables_number::{Column, Number, Parsed, parse};
use crate::textflow::{Flow, Kind, Table};

/// What the tables are written as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TableFormat {
    #[default]
    Xlsx,
    Csv,
}

impl TableFormat {
    pub fn extension(self) -> &'static str {
        match self {
            TableFormat::Xlsx => "xlsx",
            TableFormat::Csv => "csv",
        }
    }
}

/// The separator of the fields of a CSV file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Separator {
    #[default]
    Semicolon,
    Comma,
    Tab,
}

impl Separator {
    pub fn char(self) -> char {
        match self {
            Separator::Semicolon => ';',
            Separator::Comma => ',',
            Separator::Tab => '\t',
        }
    }

    /// The decimal separator that does not collide with this one.
    pub fn decimal(self) -> char {
        match self {
            Separator::Comma => '.',
            Separator::Semicolon | Separator::Tab => ',',
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Number(Number),
}

/// A cell with something in it, or a merged one; the others are empty.
#[derive(Clone, Debug, PartialEq)]
pub struct GridCell {
    pub row: usize,
    pub col: usize,
    pub row_span: usize,
    pub col_span: usize,
    pub value: Option<Value>,
    /// A cell of the header rows.
    pub header: bool,
}

/// One table: its cells by row and column. Merged cells never overlap.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    pub rows: usize,
    pub cols: usize,
    /// In the order of the rows, in a row in the order of the columns.
    pub cells: Vec<GridCell>,
    /// The width of each column in points.
    pub widths: Vec<f32>,
}

pub fn grid(table: &Table) -> Grid {
    let rows = table.rows.len();
    // The header: the first row and what its cells reach down to.
    let header_rows = if table.header {
        table.rows.first().map_or(0, |r| {
            r.iter().map(|c| c.row_span).max().unwrap_or(1).max(1)
        })
    } else {
        0
    };
    let mut taken: std::collections::HashSet<(usize, usize)> = Default::default();
    let mut cells = Vec::new();
    let mut parsed: Vec<Parsed> = Vec::new();
    let mut columns: Vec<Column> = Vec::new();
    let mut cols = table.widths.len();
    for (r, row) in table.rows.iter().enumerate() {
        let mut col = 0;
        for cell in row {
            let at = col;
            col += cell.col_span.max(1);
            cols = cols.max(col);
            // Covered by a cell above (its `row_span` is 0): nothing of its own.
            if taken.contains(&(r, at)) {
                continue;
            }
            let row_span = cell.row_span.clamp(1, rows - r);
            let mut col_span = 1;
            while col_span < cell.col_span.max(1)
                && (r..r + row_span).all(|y| !taken.contains(&(y, at + col_span)))
            {
                col_span += 1;
            }
            for y in r..r + row_span {
                taken.extend((at..at + col_span).map(|x| (y, x)));
            }
            let header = r < header_rows;
            let text = cell
                .blocks
                .iter()
                .map(|b| b.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            // Several lines or paragraphs are no number: `100` above `200,50` is not one.
            let may_be_number = !header && cell.blocks.len() == 1 && !cell.several_lines;
            let found = if may_be_number {
                parse(&text)
            } else {
                Parsed::Text
            };
            if columns.len() <= at {
                columns.resize_with(at + 1, Column::default);
            }
            if col_span == 1 {
                columns[at].add(&found);
            }
            parsed.push(found);
            cells.push(GridCell {
                row: r,
                col: at,
                row_span,
                col_span,
                value: (!text.is_empty()).then_some(Value::Text(text)),
                header,
            });
        }
    }
    for (cell, found) in cells.iter_mut().zip(parsed) {
        if let Some(number) = columns[cell.col].resolve(found) {
            cell.value = Some(Value::Number(number));
        }
    }
    cells.retain(|c| c.value.is_some() || c.row_span > 1 || c.col_span > 1);
    let mut widths = table.widths.clone();
    widths.resize(cols, 0.0);
    Grid {
        rows,
        cols,
        cells,
        widths,
    }
}

/// The tables of the document in reading order.
pub fn grids(flow: &Flow) -> Vec<Grid> {
    flow.blocks
        .iter()
        .filter_map(|b| match b.kind {
            Kind::Table(at) => flow.tables.get(at),
            _ => None,
        })
        .map(grid)
        .filter(|g| g.rows > 0 && g.cols > 0)
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub format: TableFormat,
    /// All tables below each other on one sheet (in one CSV file).
    pub one_sheet: bool,
    pub separator: Separator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TablesError {
    /// The pages have no text at all.
    NoText,
    /// No table on the pages.
    NoTable,
    /// More rows or columns than a sheet has.
    TooBig,
}

/// What the user is told when there is nothing to write.
pub fn message(error: TablesError) -> String {
    match error {
        TablesError::NoText => t!("tables.err.no_text"),
        TablesError::NoTable => t!("tables.err.no_table"),
        TablesError::TooBig => t!("tables.err.too_big"),
    }
}

/// A file of the export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    /// The number in the name when every table is a file of its own (CSV).
    pub part: Option<usize>,
    pub bytes: Vec<u8>,
}

/// The files of the tables of the flow. There is always at least one.
pub fn export(flow: &Flow, options: Options) -> Result<Vec<Output>, TablesError> {
    if flow.is_empty() {
        return Err(TablesError::NoText);
    }
    let grids = grids(flow);
    if grids.is_empty() {
        return Err(TablesError::NoTable);
    }
    match options.format {
        TableFormat::Xlsx => {
            let bytes = crate::tables_xlsx::write(&grids, options.one_sheet, &|n| {
                if options.one_sheet {
                    t!("tables.sheet_all")
                } else {
                    t!("tables.sheet", n = n)
                }
            })?;
            Ok(vec![Output { part: None, bytes }])
        }
        TableFormat::Csv if options.one_sheet => Ok(vec![Output {
            part: None,
            bytes: crate::tables_csv::write(&grids, options.separator),
        }]),
        TableFormat::Csv => Ok(grids
            .iter()
            .enumerate()
            .map(|(i, g)| Output {
                part: Some(i + 1),
                bytes: crate::tables_csv::write(std::slice::from_ref(g), options.separator),
            })
            .collect()),
    }
}

/// The path of a file of the export: `name.csv`, or `name-2.csv` for the second part.
pub fn part_path(path: &std::path::Path, part: Option<usize>) -> std::path::PathBuf {
    let Some(n) = part else {
        return path.to_path_buf();
    };
    let mut name = path.file_stem().unwrap_or_default().to_os_string();
    name.push(format!("-{n}"));
    if let Some(ext) = path.extension() {
        name.push(".");
        name.push(ext);
    }
    path.with_file_name(name)
}

#[cfg(test)]
#[path = "tables_tests.rs"]
mod tests;
