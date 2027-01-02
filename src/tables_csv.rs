//! The CSV file of the tables (#258): UTF-8 with BOM, CRLF. Text that a spreadsheet would take for
//! a formula gets an apostrophe in front; recognised numbers do not.

use crate::tables_sheet::{Grid, Separator, Value};

/// Text a spreadsheet would run: it starts with `=`, `+`, `-`, `@` (also their full-width forms),
/// perhaps after white space, or with a tab or a carriage return.
fn is_formula(text: &str) -> bool {
    let rest = text.trim_start();
    let space = &text[..text.len() - rest.len()];
    space.contains(['\t', '\r'])
        || rest.starts_with([
            '=', '+', '-', '@', '\u{ff1d}', '\u{ff0b}', '\u{ff0d}', '\u{ff20}',
        ])
}

fn field(value: &Value, separator: Separator) -> String {
    let text = match value {
        Value::Number(n) => n.written(separator.decimal()),
        Value::Text(t) if is_formula(t) => format!("'{t}"),
        Value::Text(t) => t.clone(),
    };
    // Every separator a program may split at is quoted, not only the chosen one.
    let quote = text.contains([';', ',', '\t', '"', '\r', '\n'])
        || text.starts_with(' ')
        || text.ends_with(' ');
    if quote && !matches!(value, Value::Number(_)) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

/// The tables below each other, an empty line between them.
pub fn write(grids: &[Grid], separator: Separator) -> Vec<u8> {
    let mut out = String::from("\u{feff}");
    for (i, grid) in grids.iter().enumerate() {
        if i > 0 {
            out.push_str("\r\n");
        }
        let mut cells = grid.cells.iter().peekable();
        for row in 0..grid.rows {
            let mut fields = vec![String::new(); grid.cols];
            while let Some(cell) = cells.next_if(|c| c.row == row) {
                if let (Some(value), Some(slot)) = (&cell.value, fields.get_mut(cell.col)) {
                    *slot = field(value, separator);
                }
            }
            out.push_str(&fields.join(&separator.char().to_string()));
            out.push_str("\r\n");
        }
    }
    out.into_bytes()
}
