//! The XLSX file of the tables (#258): a ZIP with SpreadsheetML, written by hand like the Word
//! export (`textflow_write::zip`). Text is written as inline strings and never as a formula.

use std::collections::HashSet;

use crate::tables_sheet::{Grid, GridCell, TablesError, Value};
use crate::textflow_write::{xml_escape, zip};

/// The limits of a sheet.
const MAX_ROWS: usize = 1_048_576;
const MAX_COLUMNS: usize = 16_384;
/// The most UTF-16 units of the text of a cell, and of the name of a sheet.
const MAX_TEXT: usize = 32_767;
const MAX_NAME: usize = 31;

const DECL: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const MAIN_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// The first styles are the text ones: plain, bold, wrapped, bold and wrapped. The number styles
/// follow.
const TEXT_STYLES: usize = 4;

/// The cut of `text` at `max` UTF-16 units, never inside a surrogate pair.
fn cut(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            return &text[..i];
        }
    }
    text
}

/// Excel reads `_x0041_` in a string as the letter `A`: the underscore of such a piece of the
/// text is written as `_x005F_`.
fn keep_underscores(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        let code = c == '_'
            && b.len() >= i + 7
            && b[i + 1] == b'x'
            && b[i + 2..i + 6].iter().all(u8::is_ascii_hexdigit)
            && b[i + 6] == b'_';
        if code {
            out.push_str("_x005F_");
        } else {
            out.push(c);
        }
    }
    out
}

/// `A`, `Z`, `AA` … of a column counted from 0.
fn column_name(mut col: usize) -> String {
    let mut name = Vec::new();
    loop {
        name.push(b'A' + (col % 26) as u8);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    name.iter().rev().map(|b| *b as char).collect()
}

fn reference(row: usize, col: usize) -> String {
    format!("{}{}", column_name(col), row + 1)
}

/// Names Excel accepts: no `[]:*?/\`, no apostrophe at the ends, at most 31 UTF-16 units, not
/// empty, no two the same (ignoring case).
fn sheet_names(wanted: impl Iterator<Item = String>) -> Vec<String> {
    let mut used: HashSet<String> = HashSet::new();
    wanted
        .map(|name| {
            let clean: String = name
                .chars()
                .filter(|c| !"[]:*?/\\".contains(*c) && !c.is_control())
                .collect();
            let trim = |s: &str| s.trim_matches(|c: char| c == '\'' || c == ' ').to_owned();
            let mut base = trim(cut(&trim(&clean), MAX_NAME));
            if base.is_empty() || base.eq_ignore_ascii_case("history") {
                base = "Sheet".to_owned();
            }
            let mut name = base.clone();
            let mut n = 1;
            while !used.insert(name.to_lowercase()) {
                n += 1;
                let tail = format!(" ({n})");
                name = format!("{}{tail}", cut(&base, MAX_NAME - tail.len()));
            }
            name
        })
        .collect()
}

/// The number format of a number: its decimals, and its grouping when it had one.
fn number_format(decimals: usize, grouped: bool) -> String {
    let mut code = String::from(if grouped { "#,##0" } else { "0" });
    if decimals > 0 {
        code.push('.');
        code.push_str(&"0".repeat(decimals));
    }
    code
}

/// A sheet before it is written: the tables with the row each one starts at.
struct Sheet<'a> {
    parts: Vec<(usize, &'a Grid)>,
}

impl Sheet<'_> {
    fn columns(&self) -> usize {
        self.parts.iter().map(|(_, g)| g.cols).max().unwrap_or(0)
    }

    fn rows(&self) -> usize {
        self.parts.last().map_or(0, |(at, g)| at + g.rows)
    }

    /// The width of each column in characters: that of the table in points, and wide enough for
    /// the numbers (a column too narrow shows `###`).
    fn widths(&self) -> Vec<f32> {
        let mut widths = vec![8.0_f32; self.columns()];
        for (_, grid) in &self.parts {
            for (w, points) in widths.iter_mut().zip(&grid.widths) {
                *w = w.max(points / 5.25);
            }
            for cell in &grid.cells {
                if let (1, Some(Value::Number(n))) = (cell.col_span, &cell.value) {
                    widths[cell.col] = widths[cell.col].max(n.shown_len() as f32 + 2.0);
                }
            }
        }
        widths.iter().map(|w| w.min(255.0)).collect()
    }
}

/// The style of a cell; a number format not seen before is added to `formats`.
fn style(cell: &GridCell, formats: &mut Vec<(usize, bool)>) -> usize {
    match &cell.value {
        Some(Value::Number(n)) => {
            let key = (n.frac.len(), n.grouped);
            let at = formats.iter().position(|f| *f == key).unwrap_or_else(|| {
                formats.push(key);
                formats.len() - 1
            });
            TEXT_STYLES + at
        }
        value => {
            let wrap = matches!(value, Some(Value::Text(t)) if t.contains('\n'));
            usize::from(cell.header) + 2 * usize::from(wrap)
        }
    }
}

fn cell_xml(row: usize, cell: &GridCell, formats: &mut Vec<(usize, bool)>) -> String {
    let Some(value) = &cell.value else {
        return String::new();
    };
    let at = reference(row, cell.col);
    let s = style(cell, formats);
    match value {
        Value::Number(n) => format!("<c r=\"{at}\" s=\"{s}\"><v>{}</v></c>", n.written('.')),
        Value::Text(text) => format!(
            "<c r=\"{at}\" s=\"{s}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
            xml_escape(&keep_underscores(cut(text, MAX_TEXT)))
        ),
    }
}

fn worksheet(sheet: &Sheet, formats: &mut Vec<(usize, bool)>) -> String {
    let mut out = format!("{DECL}<worksheet xmlns=\"{MAIN_NS}\">");
    let widths = sheet.widths();
    if !widths.is_empty() {
        out.push_str("<cols>");
        for (i, w) in widths.iter().enumerate() {
            out.push_str(&format!(
                "<col min=\"{0}\" max=\"{0}\" width=\"{w:.2}\" customWidth=\"1\"/>",
                i + 1
            ));
        }
        out.push_str("</cols>");
    }
    out.push_str("<sheetData>");
    let mut merges = Vec::new();
    for (top, grid) in &sheet.parts {
        let mut cells = grid.cells.iter().peekable();
        for r in 0..grid.rows {
            let row = top + r;
            let mut xml = String::new();
            while let Some(cell) = cells.next_if(|c| c.row == r) {
                xml.push_str(&cell_xml(row, cell, formats));
                if cell.row_span > 1 || cell.col_span > 1 {
                    merges.push(format!(
                        "{}:{}",
                        reference(row, cell.col),
                        reference(row + cell.row_span - 1, cell.col + cell.col_span - 1)
                    ));
                }
            }
            if !xml.is_empty() {
                out.push_str(&format!("<row r=\"{}\">{xml}</row>", row + 1));
            }
        }
    }
    out.push_str("</sheetData>");
    if !merges.is_empty() {
        out.push_str(&format!("<mergeCells count=\"{}\">", merges.len()));
        for m in merges {
            out.push_str(&format!("<mergeCell ref=\"{m}\"/>"));
        }
        out.push_str("</mergeCells>");
    }
    out.push_str("</worksheet>");
    out
}

fn styles(formats: &[(usize, bool)]) -> String {
    let mut out = format!("{DECL}<styleSheet xmlns=\"{MAIN_NS}\">");
    if !formats.is_empty() {
        out.push_str(&format!("<numFmts count=\"{}\">", formats.len()));
        for (i, (decimals, grouped)) in formats.iter().enumerate() {
            out.push_str(&format!(
                "<numFmt numFmtId=\"{}\" formatCode=\"{}\"/>",
                164 + i,
                number_format(*decimals, *grouped)
            ));
        }
        out.push_str("</numFmts>");
    }
    out.push_str(
        "<fonts count=\"2\"><font><sz val=\"11\"/><name val=\"Calibri\"/><family val=\"2\"/></font>\
         <font><b/><sz val=\"11\"/><name val=\"Calibri\"/><family val=\"2\"/></font></fonts>\
         <fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill>\
         <fill><patternFill patternType=\"gray125\"/></fill></fills>\
         <borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders>\
         <cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/>\
         </cellStyleXfs>",
    );
    out.push_str(&format!(
        "<cellXfs count=\"{}\">",
        TEXT_STYLES + formats.len()
    ));
    // Text cells have the format `@` (49): editing one in Excel does not make a formula or a
    // number of it.
    for (font, wrap) in [(0, false), (1, false), (0, true), (1, true)] {
        out.push_str(&format!(
            "<xf numFmtId=\"49\" fontId=\"{font}\" fillId=\"0\" borderId=\"0\" xfId=\"0\" \
             applyNumberFormat=\"1\" applyFont=\"1\" applyAlignment=\"1\">\
             <alignment vertical=\"top\"{}/></xf>",
            if wrap { " wrapText=\"1\"" } else { "" }
        ));
    }
    for i in 0..formats.len() {
        out.push_str(&format!(
            "<xf numFmtId=\"{}\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" \
             applyNumberFormat=\"1\" applyAlignment=\"1\"><alignment vertical=\"top\"/></xf>",
            164 + i
        ));
    }
    out.push_str(
        "</cellXfs><cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/>\
         </cellStyles></styleSheet>",
    );
    out
}

/// The workbook: a sheet per table, or one sheet with the tables below each other and an empty
/// row between them. `name` gives the name of sheet `n` (from 1).
pub fn write(
    grids: &[Grid],
    one_sheet: bool,
    name: &dyn Fn(usize) -> String,
) -> Result<Vec<u8>, TablesError> {
    let sheets: Vec<Sheet> = if one_sheet {
        let mut at = 0;
        let parts = grids
            .iter()
            .map(|g| {
                let top = at;
                at += g.rows + 1;
                (top, g)
            })
            .collect();
        vec![Sheet { parts }]
    } else {
        grids
            .iter()
            .map(|g| Sheet {
                parts: vec![(0, g)],
            })
            .collect()
    };
    if sheets
        .iter()
        .any(|s| s.rows() > MAX_ROWS || s.columns() > MAX_COLUMNS)
    {
        return Err(TablesError::TooBig);
    }
    let names = sheet_names((1..=sheets.len()).map(name));

    let mut types = format!(
        "{DECL}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" \
         ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/xl/workbook.xml\" ContentType=\"application/\
         vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\
         <Override PartName=\"/xl/styles.xml\" ContentType=\"application/\
         vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>"
    );
    let mut book = format!("{DECL}<workbook xmlns=\"{MAIN_NS}\" xmlns:r=\"{REL_NS}\"><sheets>");
    let mut rels = format!(
        "{DECL}<Relationships \
         xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">"
    );
    let mut formats = Vec::new();
    let mut files: Vec<(String, String)> = Vec::new();
    for (i, (sheet, name)) in sheets.iter().zip(&names).enumerate() {
        let n = i + 1;
        types.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/\
             vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        ));
        book.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{n}\" r:id=\"rId{n}\"/>",
            xml_escape(name)
        ));
        rels.push_str(&format!(
            "<Relationship Id=\"rId{n}\" Type=\"{REL_NS}/worksheet\" \
             Target=\"worksheets/sheet{n}.xml\"/>"
        ));
        files.push((
            format!("xl/worksheets/sheet{n}.xml"),
            worksheet(sheet, &mut formats),
        ));
    }
    types.push_str("</Types>");
    book.push_str("</sheets></workbook>");
    rels.push_str(&format!(
        "<Relationship Id=\"rId{}\" Type=\"{REL_NS}/styles\" Target=\"styles.xml\"/>\
         </Relationships>",
        sheets.len() + 1
    ));
    let root = format!(
        "{DECL}<Relationships \
         xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
         <Relationship Id=\"rId1\" Type=\"{REL_NS}/officeDocument\" Target=\"xl/workbook.xml\"/>\
         </Relationships>"
    );
    files.extend([
        ("[Content_Types].xml".to_owned(), types),
        ("_rels/.rels".to_owned(), root),
        ("xl/workbook.xml".to_owned(), book),
        ("xl/_rels/workbook.xml.rels".to_owned(), rels),
        ("xl/styles.xml".to_owned(), styles(&formats)),
    ]);
    // The only failure of the ZIP writer is a file too large for it.
    zip(&files).map_err(|_| TablesError::TooBig)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_names_are_accepted_by_excel() {
        let long = "Table of a very long name indeed 1";
        let names = sheet_names(
            [
                "a[1]:*?/\\b",
                "",
                "'quoted'",
                "History",
                long,
                long,
                "x",
                "X",
            ]
            .into_iter()
            .map(str::to_owned),
        );
        assert_eq!(names[..4], ["a1b", "Sheet", "quoted", "Sheet (2)"]);
        assert!(names.iter().all(|n| n.encode_utf16().count() <= 31));
        assert_eq!(names[4].len(), 31);
        assert!(names[5].ends_with(" (2)") && names[5].len() <= 31);
        assert_eq!(names[7], "X (2)");
    }

    #[test]
    fn long_text_is_cut_between_characters() {
        let text = format!("{}\u{1f600}", "a".repeat(MAX_TEXT - 1));
        assert_eq!(cut(&text, MAX_TEXT).len(), MAX_TEXT - 1);
        assert_eq!(cut("abc", 10), "abc");
        assert_eq!(keep_underscores("a_x0041_b_x"), "a_x005F_x0041_b_x");
        assert_eq!(column_name(0), "A");
        assert_eq!(column_name(26), "AA");
        assert_eq!(column_name(16_383), "XFD");
        assert_eq!(number_format(2, true), "#,##0.00");
        assert_eq!(number_format(0, false), "0");
    }
}
