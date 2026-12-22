//! The tables of the text flow in the writers (#195): Word (`w:tbl`), RTF (`\trowd`) and HTML
//! (`<table>`). The text of a cell is written by the caller (it knows the runs, links and fonts of
//! its writer), so the cell closures give the content of one paragraph of a cell.

use crate::textflow::{Block, Table};
use crate::textflow_write_pictures::AREA_WIDTH;

/// The narrowest a column may be written (points).
const MIN_COLUMN: f32 = 12.0;

/// The widths of the columns in twips, fitted to the text width of the page when the table is
/// wider; every column keeps a width of its own.
fn twips(table: &Table) -> Vec<i64> {
    let widths: Vec<f32> = table.widths.iter().map(|w| w.max(MIN_COLUMN)).collect();
    let total: f32 = widths.iter().sum();
    let scale = if total > AREA_WIDTH {
        AREA_WIDTH / total
    } else {
        1.0
    };
    widths
        .iter()
        .map(|w| ((w * scale * 20.0).round() as i64).max(1))
        .collect()
}

/// The width of `span` columns from column `from`.
fn span_width(widths: &[i64], from: usize, span: usize) -> i64 {
    widths.iter().skip(from).take(span).sum()
}

/// The columns each cell of a row starts at.
fn starts(row: &[crate::textflow_tables::Cell]) -> Vec<usize> {
    let mut at = 0;
    row.iter()
        .map(|c| {
            let s = at;
            at += c.col_span.max(1);
            s
        })
        .collect()
}

/// `<w:tbl>`; `paragraph` gives the `<w:p>` of one block. The caller puts a paragraph after the
/// table when no paragraph follows (Word does not accept a table at the end of a body or two
/// tables in a row).
pub fn docx(table: &Table, paragraph: &mut dyn FnMut(&Block) -> String) -> String {
    let widths = twips(table);
    let total: i64 = widths.iter().sum();
    let mut out = format!("<w:tbl><w:tblPr><w:tblW w:w=\"{total}\" w:type=\"dxa\"/>");
    if table.borders {
        out.push_str("<w:tblBorders>");
        for side in ["top", "left", "bottom", "right", "insideH", "insideV"] {
            out.push_str(&format!(
                "<w:{side} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"000000\"/>"
            ));
        }
        out.push_str("</w:tblBorders>");
    }
    out.push_str("<w:tblLayout w:type=\"fixed\"/></w:tblPr><w:tblGrid>");
    for w in &widths {
        out.push_str(&format!("<w:gridCol w:w=\"{w}\"/>"));
    }
    out.push_str("</w:tblGrid>");
    for (r, row) in table.rows.iter().enumerate() {
        out.push_str("<w:tr>");
        if r == 0 && table.header {
            out.push_str("<w:trPr><w:tblHeader/></w:trPr>");
        }
        for (cell, from) in row.iter().zip(starts(row)) {
            let span = cell.col_span.max(1);
            out.push_str(&format!(
                "<w:tc><w:tcPr><w:tcW w:w=\"{}\" w:type=\"dxa\"/>",
                span_width(&widths, from, span)
            ));
            if span > 1 {
                out.push_str(&format!("<w:gridSpan w:val=\"{span}\"/>"));
            }
            match cell.row_span {
                0 => out.push_str("<w:vMerge/>"),
                1 => {}
                _ => out.push_str("<w:vMerge w:val=\"restart\"/>"),
            }
            out.push_str("</w:tcPr>");
            if cell.blocks.is_empty() {
                out.push_str("<w:p/>");
            }
            for block in &cell.blocks {
                out.push_str(&paragraph(block));
            }
            out.push_str("</w:tc>");
        }
        out.push_str("</w:tr>");
    }
    out.push_str("</w:tbl>");
    out
}

/// RTF: a row is `\trowd` with the right edge of every cell, then the cells ending in `\cell`,
/// then `\row`; `text` gives the runs of one block. A paragraph follows the table (two tables
/// in a row would be one).
pub fn rtf(table: &Table, text: &mut dyn FnMut(&Block) -> String) -> String {
    let widths = twips(table);
    let mut out = String::new();
    for (r, row) in table.rows.iter().enumerate() {
        out.push_str("\\trowd\\trgaph108\\trleft0");
        if r == 0 && table.header {
            out.push_str("\\trhdr");
        }
        let mut edge = 0;
        for (cell, from) in row.iter().zip(starts(row)) {
            match cell.row_span {
                0 => out.push_str("\\clvmrg"),
                1 => {}
                _ => out.push_str("\\clvmgf"),
            }
            if table.borders {
                for side in ["t", "l", "b", "r"] {
                    out.push_str(&format!("\\clbrdr{side}\\brdrs\\brdrw10"));
                }
            }
            edge += span_width(&widths, from, cell.col_span.max(1));
            out.push_str(&format!("\\cellx{edge}"));
        }
        out.push('\n');
        for cell in row {
            out.push_str("\\pard\\intbl\\f0\\fs22 ");
            let parts: Vec<String> = cell.blocks.iter().map(&mut *text).collect();
            out.push_str(&parts.join("\\par "));
            out.push_str("\\cell\n");
        }
        out.push_str("\\row\n");
    }
    out.push_str("\\pard\\par\n");
    out
}

/// HTML: `<th>` for the cells of the header row.
pub fn html(table: &Table, text: &mut dyn FnMut(&Block) -> String) -> String {
    let mut out = String::from(if table.borders {
        "<table border=\"1\" cellspacing=\"0\" cellpadding=\"4\" style=\"border-collapse:collapse\">\n"
    } else {
        "<table cellspacing=\"0\" cellpadding=\"4\">\n"
    });
    for (r, row) in table.rows.iter().enumerate() {
        out.push_str("<tr>");
        let tag = if r == 0 && table.header { "th" } else { "td" };
        for cell in row.iter().filter(|c| c.row_span > 0) {
            out.push_str(&format!("<{tag}"));
            if cell.col_span > 1 {
                out.push_str(&format!(" colspan=\"{}\"", cell.col_span));
            }
            if cell.row_span > 1 {
                out.push_str(&format!(" rowspan=\"{}\"", cell.row_span));
            }
            out.push('>');
            let parts: Vec<String> = cell.blocks.iter().map(&mut *text).collect();
            out.push_str(&parts.join("<br>"));
            out.push_str(&format!("</{tag}>"));
        }
        out.push_str("</tr>\n");
    }
    out.push_str("</table>\n");
    out
}
