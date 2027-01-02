use std::collections::HashSet;

use super::*;
use crate::textflow::{Block, Flow, Table};
use crate::textflow_tables::Cell;

fn cell(text: &str, col_span: usize, row_span: usize) -> Cell {
    Cell {
        col_span,
        row_span,
        several_lines: false,
        blocks: text
            .split('\n')
            .filter(|t| !t.is_empty())
            .map(|t| Block {
                kind: Kind::Paragraph,
                marker: String::new(),
                text: t.to_owned(),
                hyphen: false,
                runs: Vec::new(),
            })
            .collect(),
    }
}

fn table(header: bool, rows: &[&[&str]]) -> Table {
    Table {
        rows: rows
            .iter()
            .map(|r| r.iter().map(|t| cell(t, 1, 1)).collect())
            .collect(),
        widths: vec![60.0; rows[0].len()],
        header,
        borders: true,
    }
}

fn flow(tables: Vec<Table>) -> Flow {
    Flow {
        blocks: (0..tables.len())
            .map(|i| Block {
                kind: Kind::Table(i),
                marker: String::new(),
                text: String::new(),
                hyphen: false,
                runs: Vec::new(),
            })
            .collect(),
        tables,
        ..Flow::default()
    }
}

/// A table with a header, a column merged over two rows and a cell over two columns.
fn merged() -> Table {
    Table {
        rows: vec![
            vec![cell("A", 1, 1), cell("B", 1, 1), cell("C", 1, 1)],
            vec![cell("tall", 1, 2), cell("wide", 2, 1)],
            vec![cell("", 1, 0), cell("x", 1, 1), cell("1 234,50", 1, 1)],
        ],
        widths: vec![50.0; 3],
        header: true,
        borders: true,
    }
}

fn options(format: TableFormat, one_sheet: bool, separator: Separator) -> Options {
    Options {
        format,
        one_sheet,
        separator,
    }
}

/// The parts of the XLSX file, each checked to be well-formed XML.
fn parts(flow: &Flow, one_sheet: bool) -> Vec<(String, String)> {
    let out = export(
        flow,
        options(TableFormat::Xlsx, one_sheet, Separator::Semicolon),
    )
    .unwrap();
    assert_eq!(out.len(), 1);
    let files = crate::update::unzip(&out[0].bytes).unwrap();
    files
        .into_iter()
        .map(|(name, bytes)| {
            let xml = String::from_utf8(bytes).unwrap();
            if let Err(e) = roxmltree::Document::parse(&xml) {
                panic!("{name}: {e}\n{xml}");
            }
            (name, xml)
        })
        .collect()
}

fn part<'a>(parts: &'a [(String, String)], name: &str) -> &'a str {
    &parts.iter().find(|(n, _)| n == name).unwrap().1
}

/// `(reference, type, text or value, style)` of the cells of a worksheet.
fn cells(xml: &str) -> Vec<(String, String, String, usize)> {
    let doc = roxmltree::Document::parse(xml).unwrap();
    doc.descendants()
        .filter(|n| n.tag_name().name() == "c")
        .map(|c| {
            let value = c
                .descendants()
                .find(|n| matches!(n.tag_name().name(), "t" | "v"))
                .and_then(|n| n.text())
                .unwrap_or_default();
            (
                c.attribute("r").unwrap().to_owned(),
                c.attribute("t").unwrap_or("n").to_owned(),
                value.to_owned(),
                c.attribute("s").unwrap().parse().unwrap(),
            )
        })
        .collect()
}

fn attributes(xml: &str, element: &str, name: &str) -> Vec<String> {
    roxmltree::Document::parse(xml)
        .unwrap()
        .descendants()
        .filter(|n| n.tag_name().name() == element)
        .filter_map(|n| n.attribute(name).map(str::to_owned))
        .collect()
}

#[test]
fn merged_cells_stay_in_their_columns() {
    let g = grid(&merged());
    assert_eq!((g.rows, g.cols), (3, 3));
    let at: Vec<_> = g
        .cells
        .iter()
        .map(|c| (c.row, c.col, c.row_span, c.col_span))
        .collect();
    assert_eq!(
        at,
        [
            (0, 0, 1, 1),
            (0, 1, 1, 1),
            (0, 2, 1, 1),
            (1, 0, 2, 1),
            (1, 1, 1, 2),
            (2, 1, 1, 1),
            (2, 2, 1, 1)
        ]
    );
    let xml = parts(&flow(vec![merged()]), false);
    let sheet = part(&xml, "xl/worksheets/sheet1.xml");
    assert_eq!(attributes(sheet, "mergeCell", "ref"), ["A2:A3", "B2:C2"]);
    let found = cells(sheet);
    assert_eq!(found[6].0, "C3");
    assert_eq!((found[6].1.as_str(), found[6].2.as_str()), ("n", "1234.50"));
    let csv = export(
        &flow(vec![merged()]),
        options(TableFormat::Csv, true, Separator::Semicolon),
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(csv[0].bytes.clone()).unwrap(),
        "\u{feff}A;B;C\r\ntall;wide;\r\n;x;1234,50\r\n"
    );
}

#[test]
fn numbers_have_a_format_and_headers_stay_text() {
    let t = table(
        true,
        &[&["2026", "Sum"], &["007", "1 234,50"], &["8", "2 000,00"]],
    );
    let mut stacked = table(false, &[&["100 200,50", "1"], &["5", "2"]]);
    stacked.rows[0][0].several_lines = true;
    let xml = parts(&flow(vec![t, stacked]), false);
    let sheet = part(&xml, "xl/worksheets/sheet1.xml");
    let found = cells(sheet);
    let kinds: Vec<_> = found.iter().map(|c| (c.1.as_str(), c.2.as_str())).collect();
    assert_eq!(
        kinds,
        [
            ("inlineStr", "2026"),
            ("inlineStr", "Sum"),
            ("inlineStr", "007"),
            ("n", "1234.50"),
            ("n", "8"),
            ("n", "2000.00"),
        ]
    );
    // Header cells are bold (style 1), the amounts have two decimals and grouping.
    assert_eq!(found[0].3, 1);
    let styles = part(&xml, "xl/styles.xml");
    let codes = attributes(styles, "numFmt", "formatCode");
    assert_eq!(codes, ["#,##0.00", "0"]);
    assert_eq!(found[3].3, 4);
    assert!(!sheet.contains("<f>"));
    let second = cells(part(&xml, "xl/worksheets/sheet2.xml"));
    assert_eq!(second[0].1, "inlineStr");
}

#[test]
fn text_is_never_a_formula() {
    let texts = [
        "=1+1",
        "+421 905",
        "-x",
        "@SUM(A1)",
        " =2",
        "\tx",
        "-5",
        "a;b \"c\"",
    ];
    let rows: Vec<Vec<&str>> = texts.iter().map(|t| vec![*t]).collect();
    let rows: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();
    let flow = flow(vec![table(false, &rows)]);
    let xml = parts(&flow, false);
    let sheet = part(&xml, "xl/worksheets/sheet1.xml");
    assert!(!sheet.contains("<f"));
    let found = cells(sheet);
    assert_eq!(
        (found[0].1.as_str(), found[0].2.as_str()),
        ("inlineStr", "=1+1")
    );
    assert_eq!((found[6].1.as_str(), found[6].2.as_str()), ("n", "-5"));
    let csv = export(&flow, options(TableFormat::Csv, true, Separator::Comma)).unwrap();
    assert_eq!(
        String::from_utf8(csv[0].bytes.clone()).unwrap(),
        "\u{feff}'=1+1\r\n'+421 905\r\n'-x\r\n'@SUM(A1)\r\n' =2\r\n\"'\tx\"\r\n-5\r\n\"a;b \"\"c\"\"\"\r\n"
    );
}

#[test]
fn csv_separators_and_files_of_their_own() {
    let two = flow(vec![
        table(false, &[&["a", "1 234,5"]]),
        table(false, &[&["b", "-2.50"]]),
    ]);
    let text = |o: &Output| String::from_utf8(o.bytes.clone()).unwrap();
    let one = export(&two, options(TableFormat::Csv, true, Separator::Tab)).unwrap();
    assert_eq!(text(&one[0]), "\u{feff}a\t1234,5\r\n\r\nb\t-2,50\r\n");
    let many = export(&two, options(TableFormat::Csv, false, Separator::Comma)).unwrap();
    assert_eq!(many.len(), 2);
    assert_eq!(text(&many[0]), "\u{feff}a,1234.5\r\n");
    assert_eq!(text(&many[1]), "\u{feff}b,-2.50\r\n");
    let path = std::path::Path::new("dir").join("my.table.csv");
    assert_eq!(part_path(&path, None), path);
    assert_eq!(
        part_path(&path, many[1].part),
        std::path::Path::new("dir").join("my.table-2.csv")
    );
}

#[test]
fn one_sheet_has_the_tables_below_each_other() {
    let xml = parts(&flow(vec![merged(), merged()]), true);
    let sheet = part(&xml, "xl/worksheets/sheet1.xml");
    assert_eq!(
        attributes(sheet, "mergeCell", "ref"),
        ["A2:A3", "B2:C2", "A6:A7", "B6:C6"]
    );
    assert_eq!(
        attributes(sheet, "row", "r"),
        ["1", "2", "3", "5", "6", "7"]
    );
    assert!(!xml.iter().any(|(n, _)| n == "xl/worksheets/sheet2.xml"));
}

#[test]
fn the_parts_of_the_workbook_belong_together() {
    let xml = parts(
        &flow(vec![
            table(false, &[&["a", "b"]]),
            table(false, &[&["c", "d"]]),
        ]),
        false,
    );
    let types = part(&xml, "[Content_Types].xml");
    for (name, _) in &xml {
        if !name.ends_with(".rels") && name != "[Content_Types].xml" {
            assert!(types.contains(&format!("PartName=\"/{name}\"")), "{name}");
        }
    }
    let book = part(&xml, "xl/workbook.xml");
    let names = attributes(book, "sheet", "name");
    assert_eq!(names.len(), 2);
    assert_eq!(names.iter().collect::<HashSet<_>>().len(), 2);
    let rels = part(&xml, "xl/_rels/workbook.xml.rels");
    assert_eq!(
        attributes(rels, "Relationship", "Id"),
        ["rId1", "rId2", "rId3"]
    );
    // The order the schema wants.
    let sheet = part(&xml, "xl/worksheets/sheet1.xml");
    assert!(sheet.find("<cols>") < sheet.find("<sheetData>"));
    assert!(!sheet.contains("mergeCells"));
    let styles = part(&xml, "xl/styles.xml");
    assert!(!styles.contains("numFmts"));
    assert!(styles.find("<fonts") < styles.find("<cellXfs"));
}

#[test]
fn no_table_and_no_text_give_no_file() {
    let all = options(TableFormat::Xlsx, false, Separator::Semicolon);
    assert_eq!(export(&Flow::default(), all), Err(TablesError::NoText));
    let mut text = Flow::default();
    text.blocks.push(Block {
        kind: Kind::Paragraph,
        marker: String::new(),
        text: "only text".into(),
        hyphen: false,
        runs: Vec::new(),
    });
    assert_eq!(export(&text, all), Err(TablesError::NoTable));
}

#[test]
fn a_table_with_too_many_columns_is_refused() {
    let mut wide = table(false, &[&["a"]]);
    wide.widths = vec![10.0; 16_385];
    let all = options(TableFormat::Xlsx, false, Separator::Semicolon);
    assert_eq!(export(&flow(vec![wide]), all), Err(TablesError::TooBig));
}
