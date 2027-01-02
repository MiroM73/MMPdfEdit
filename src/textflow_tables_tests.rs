use super::*;
use crate::pdf::text::{PageText, TextChar, TextDir};
use crate::pdf::textstyle::{CharStyle, StyleRun};
use crate::textflow::{Flow, FlowBuilder, Kind};
use crate::textflow_write::{html, rtf, xml_escape};

const W: f32 = 5.0;

/// A page under construction: lines of text with boxes of 5 x 10 points per letter.
#[derive(Default)]
struct Sheet {
    page: PageText,
    rules: Vec<TextRect>,
}

impl Sheet {
    fn put(&mut self, text: &str, x: f32, y: f32, bold: bool) -> &mut Self {
        self.page.styles.push(StyleRun {
            start: self.page.chars.len(),
            style: CharStyle {
                bold,
                italic: false,
                family: None,
                color: [0, 0, 0],
            },
        });
        for (i, ch) in text.chars().enumerate() {
            self.page.chars.push(TextChar {
                ch,
                rect: TextRect {
                    x0: x + i as f32 * W,
                    y0: y,
                    x1: x + (i + 1) as f32 * W,
                    y1: y + 10.0,
                },
                dir: TextDir::Right,
            });
        }
        for ch in ['\r', '\n'] {
            self.page.chars.push(TextChar {
                ch,
                rect: TextRect::default(),
                dir: TextDir::Right,
            });
        }
        self
    }

    /// A horizontal rule at `y` from `x0` to `x1`, half a point thick.
    fn h(&mut self, y: f32, x0: f32, x1: f32) -> &mut Self {
        self.rules.push(TextRect {
            x0,
            y0: y - 0.25,
            x1,
            y1: y + 0.25,
        });
        self
    }

    fn v(&mut self, x: f32, y0: f32, y1: f32) -> &mut Self {
        self.rules.push(TextRect {
            x0: x - 0.25,
            y0,
            x1: x + 0.25,
            y1,
        });
        self
    }

    /// The rules of a full grid.
    fn grid(&mut self, xs: &[f32], ys: &[f32]) -> &mut Self {
        for &y in ys {
            self.h(y, xs[0], xs[xs.len() - 1]);
        }
        for &x in xs {
            self.v(x, ys[0], ys[ys.len() - 1]);
        }
        self
    }

    fn flow(&self) -> Flow {
        let mut b = FlowBuilder::new();
        b.add_page_ruled(&self.page, &[], Some((300.0, 400.0)), &self.rules);
        b.finish()
    }
}

/// The text of every cell of a table, row by row (a covered cell is empty).
fn grid_text(t: &Table) -> Vec<Vec<String>> {
    t.rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|c| {
                    c.blocks
                        .iter()
                        .map(|b| b.text.clone())
                        .collect::<Vec<_>>()
                        .join("|")
                })
                .collect()
        })
        .collect()
}

const XS: [f32; 4] = [50.0, 130.0, 200.0, 270.0];
const YS: [f32; 4] = [100.0, 120.0, 140.0, 160.0];

/// A ruled table with a bold header row and numbers. The text of the first column nearly
/// touches the next column (the gap is under 1.2 letter heights), so only the rule tells them
/// apart.
fn priced() -> Sheet {
    let mut s = Sheet::default();
    s.grid(&XS, &YS);
    s.put("Item", 54.0, 105.0, true)
        .put("Qty", 134.0, 105.0, true)
        .put("Price", 204.0, 105.0, true)
        .put("Wooden chairs x", 54.0, 125.0, false)
        .put("12", 134.0, 125.0, false)
        .put("34.50", 204.0, 125.0, false)
        .put("Round tables", 54.0, 145.0, false)
        .put("3", 134.0, 145.0, false)
        .put("120.00", 204.0, 145.0, false);
    s
}

#[test]
fn a_ruled_table_with_header_and_numbers_has_the_same_rows_and_cells() {
    let flow = priced().flow();
    assert_eq!(flow.blocks.len(), 1, "{:?}", flow.blocks);
    let Kind::Table(at) = flow.blocks[0].kind else {
        panic!("{:?}", flow.blocks);
    };
    let t = &flow.tables[at];
    assert_eq!(
        grid_text(t),
        vec![
            vec!["Item", "Qty", "Price"],
            vec!["Wooden chairs x", "12", "34.50"],
            vec!["Round tables", "3", "120.00"],
        ]
    );
    assert!(t.header && t.borders);
    assert_eq!(t.widths.len(), 3);
    assert!((t.widths[0] - 80.0).abs() < 0.1);
    assert!(
        t.rows
            .iter()
            .flatten()
            .all(|c| c.col_span == 1 && c.row_span == 1)
    );
}

#[test]
fn a_header_that_is_not_bold_is_no_header() {
    let mut s = Sheet::default();
    s.grid(&XS, &YS);
    for (r, y) in [105.0, 125.0, 145.0].into_iter().enumerate() {
        for (c, x) in [54.0, 134.0, 204.0].into_iter().enumerate() {
            s.put(&format!("r{r}c{c}"), x, y, false);
        }
    }
    let flow = s.flow();
    assert!(!flow.tables[0].header);
}

#[test]
fn a_frame_around_text_is_not_a_table() {
    let mut s = Sheet::default();
    s.grid(&[50.0, 270.0], &[100.0, 160.0]);
    s.put("A note in a box that is", 60.0, 110.0, false)
        .put("two lines long.", 60.0, 122.0, false);
    let flow = s.flow();
    assert!(flow.tables.is_empty());
    assert_eq!(flow.blocks.len(), 1);
}

#[test]
fn an_empty_grid_is_no_table() {
    let mut s = Sheet::default();
    s.grid(&XS, &YS);
    s.put("only one cell", 54.0, 105.0, false);
    let flow = s.flow();
    assert!(flow.tables.is_empty());
    assert_eq!(flow.blocks[0].text, "only one cell");
}

#[test]
fn missing_inner_rules_give_merged_cells() {
    let mut s = Sheet::default();
    // The header spans the last two columns: no vertical rule at 200 in the first row. The
    // first column covers two rows: no horizontal rule at 140 in it.
    for &y in &YS {
        if y == 140.0 {
            s.h(y, XS[1], XS[3]);
        } else {
            s.h(y, XS[0], XS[3]);
        }
    }
    s.v(XS[0], 100.0, 160.0)
        .v(XS[1], 100.0, 160.0)
        .v(XS[2], 120.0, 160.0)
        .v(XS[3], 100.0, 160.0);
    s.put("Name", 54.0, 105.0, true)
        .put("Sales", 134.0, 105.0, true)
        .put("North", 54.0, 125.0, false)
        .put("4", 134.0, 125.0, false)
        .put("5", 204.0, 125.0, false)
        .put("6", 134.0, 145.0, false)
        .put("7", 204.0, 145.0, false);
    let flow = s.flow();
    let t = &flow.tables[0];
    assert_eq!(t.rows.len(), 3);
    assert_eq!(t.rows[0].len(), 2);
    assert_eq!(t.rows[0][1].col_span, 2);
    assert_eq!((t.rows[1][0].row_span, t.rows[2][0].row_span), (2, 0));
    assert_eq!(
        grid_text(t),
        vec![
            vec!["Name", "Sales"],
            vec!["North", "4", "5"],
            vec!["", "6", "7"],
        ]
    );
}

#[test]
fn a_multi_line_cell_is_one_paragraph() {
    let mut s = Sheet::default();
    s.grid(&XS, &YS);
    s.put("Name", 54.0, 105.0, true)
        .put("Note", 134.0, 105.0, true)
        .put("Code", 204.0, 105.0, true)
        .put("Long text of", 134.0, 123.0, false)
        .put("a cell", 134.0, 133.0, false)
        .put("a", 54.0, 125.0, false)
        .put("b", 204.0, 125.0, false);
    let flow = s.flow();
    assert_eq!(flow.tables[0].rows[1][1].blocks.len(), 1);
    assert_eq!(
        flow.tables[0].rows[1][1].blocks[0].text,
        "Long text of a cell"
    );
}

#[test]
fn text_around_a_table_keeps_its_place() {
    let mut s = priced();
    s.put("Before the table", 50.0, 60.0, false)
        .put("After the table", 50.0, 190.0, false);
    let flow = s.flow();
    let kinds: Vec<Kind> = flow.blocks.iter().map(|b| b.kind).collect();
    assert_eq!(
        kinds,
        vec![Kind::Paragraph, Kind::Table(0), Kind::Paragraph],
        "{:?}",
        flow.blocks
    );
    assert_eq!(flow.blocks[0].text, "Before the table");
    assert_eq!(flow.blocks[2].text, "After the table");
}

/// The letters of everything the flow holds, sorted: nothing may be lost or doubled.
fn letters(flow: &Flow) -> Vec<char> {
    let mut all: Vec<char> = Vec::new();
    for b in &flow.blocks {
        all.extend(b.text.chars());
    }
    for c in flow.tables.iter().flat_map(|t| t.rows.iter().flatten()) {
        for b in &c.blocks {
            all.extend(b.text.chars());
        }
    }
    all.retain(|c| !c.is_whitespace());
    all.sort_unstable();
    all
}

#[test]
fn the_letters_are_the_same_with_and_without_the_detection() {
    let mut s = priced();
    s.put("Before the table", 50.0, 60.0, false)
        .put("After the table", 50.0, 190.0, false);
    let with = s.flow();
    s.rules.clear();
    let without = s.flow();
    assert!(!with.tables.is_empty());
    assert_eq!(letters(&with), letters(&without));
}

#[test]
fn running_headers_still_go_and_every_page_keeps_its_table() {
    let mut b = FlowBuilder::new();
    for n in 0..3 {
        let mut s = priced();
        s.put("Quarterly report", 50.0, 20.0, false).put(
            &format!("{}", n + 1),
            140.0,
            380.0,
            false,
        );
        b.add_page_ruled(&s.page, &[], Some((300.0, 400.0)), &s.rules);
    }
    let flow = b.finish();
    // No header of the page and no page number; the three parts are one table (#204).
    assert_eq!(flow.tables.len(), 1, "{:?}", flow.blocks);
    assert_eq!(flow.tables[0].rows.len(), 7);
    assert!(
        flow.blocks.iter().all(|b| matches!(b.kind, Kind::Table(_))),
        "{:?}",
        flow.blocks
    );
}

/// Rows of a table without rules: short cells, the first column left, the others right aligned.
fn bare() -> Sheet {
    let mut s = Sheet::default();
    let rows = [
        ("Region", "Q1", "Q2"),
        ("North", "120", "1450"),
        ("South", "98", "870"),
        ("West", "1500", "92"),
    ];
    for (i, (a, b, c)) in rows.iter().enumerate() {
        let y = 100.0 + i as f32 * 14.0;
        let right = |t: &str, edge: f32| edge - t.chars().count() as f32 * W;
        s.put(a, 50.0, y, i == 0)
            .put(b, right(b, 200.0), y, i == 0)
            .put(c, right(c, 280.0), y, i == 0);
    }
    s
}

#[test]
fn rows_whose_columns_line_up_are_a_table_without_borders() {
    let flow = bare().flow();
    assert_eq!(flow.blocks.len(), 1, "{:?}", flow.blocks);
    let t = &flow.tables[0];
    assert!(!t.borders && t.header);
    assert_eq!(
        grid_text(t),
        vec![
            vec!["Region", "Q1", "Q2"],
            vec!["North", "120", "1450"],
            vec!["South", "98", "870"],
            vec!["West", "1500", "92"],
        ]
    );
}

#[test]
fn two_rows_are_not_enough_for_a_table_without_rules() {
    let mut s = Sheet::default();
    s.put("Name", 50.0, 100.0, false)
        .put("Date", 200.0, 100.0, false)
        .put("Place", 50.0, 114.0, false)
        .put("Time", 200.0, 114.0, false);
    assert!(s.flow().tables.is_empty());
}

/// Two columns of a magazine article, set in lines of about 30 letters.
fn article(lines: &[&str]) -> Sheet {
    let mut s = Sheet::default();
    for (i, l) in lines.iter().enumerate() {
        let y = 100.0 + (i % 6) as f32 * 12.0;
        let x = if i < 6 { 40.0 } else { 230.0 };
        s.put(l, x, y, false);
    }
    s
}

#[test]
fn a_two_column_article_is_not_a_table() {
    let s = article(&[
        "The council met on Monday to",
        "discuss the new plan for the",
        "river bank and the bridge that",
        "has been closed since the",
        "spring. Several members said",
        "that the cost was too high.",
        "Others argued that waiting",
        "would only make it worse and",
        "that the town could not afford",
        "another winter without a",
        "safe crossing. A vote is",
        "expected before the end of May.",
    ]);
    let flow = s.flow();
    assert!(flow.tables.is_empty(), "{:?}", flow.blocks);
    assert_eq!(flow.blocks.len(), 2, "{:?}", flow.blocks);
    assert!(flow.blocks[0].text.starts_with("The council met"));
    assert!(flow.blocks[1].text.starts_with("Others argued"));
}

#[test]
fn short_lines_of_a_poem_in_two_columns_are_not_a_table() {
    let s = article(&[
        "the rain falls on the roof",
        "and the wind is in the trees",
        "while we wait for the morning",
        "to come over the hills and",
        "the river runs on to the sea",
        "carrying all the days away",
        "and nothing stays the same",
        "when the light begins to",
        "turn across the sleeping town",
        "and the birds start up again",
        "singing as they used to do",
        "before the world was loud",
    ]);
    assert!(s.flow().tables.is_empty());
}

#[test]
fn a_list_of_bullets_is_not_a_table() {
    let mut s = Sheet::default();
    for (i, item) in ["Apples", "Pears", "Plums", "Cherries"].iter().enumerate() {
        let y = 100.0 + i as f32 * 14.0;
        s.put("-", 50.0, y, false);
        s.put(item, 90.0, y, false);
    }
    let flow = s.flow();
    assert!(flow.tables.is_empty(), "{:?}", flow.blocks);
}

#[test]
fn a_contents_page_is_not_a_table() {
    let mut dotted = Sheet::default();
    let mut plain = Sheet::default();
    for (i, (t, p)) in [
        ("Intro", "1"),
        ("Methods", "4"),
        ("Results", "9"),
        ("End", "15"),
    ]
    .iter()
    .enumerate()
    {
        let y = 100.0 + i as f32 * 14.0;
        dotted.put(&format!("{t} ......."), 50.0, y, false);
        dotted.put(p, 250.0, y, false);
        plain.put(t, 50.0, y, false);
        plain.put(p, 250.0, y, false);
    }
    assert!(dotted.flow().tables.is_empty());
    assert!(plain.flow().tables.is_empty());
}

// ---------------------------------------------------------------------------------------------
// Writers

fn cell(text: &str, col_span: usize, row_span: usize) -> Cell {
    Cell {
        col_span,
        row_span,
        several_lines: false,
        blocks: if row_span == 0 || text.is_empty() {
            Vec::new()
        } else {
            vec![Block {
                kind: Kind::Paragraph,
                marker: String::new(),
                text: text.to_owned(),
                hyphen: false,
                runs: Vec::new(),
            }]
        },
    }
}

fn sample(borders: bool) -> Table {
    Table {
        rows: vec![
            vec![cell("Name <&>", 1, 2), cell("Sales", 2, 1)],
            vec![cell("", 1, 0), cell("A", 1, 1), cell("B", 1, 1)],
        ],
        widths: vec![100.0, 100.0, 100.0],
        header: true,
        borders,
    }
}

fn flow_of(tables: Vec<Table>) -> Flow {
    let blocks = (0..tables.len())
        .map(|i| Block {
            kind: Kind::Table(i),
            marker: String::new(),
            text: String::new(),
            hyphen: false,
            runs: Vec::new(),
        })
        .collect();
    Flow {
        blocks,
        tables,
        ..Flow::default()
    }
}

fn document_xml(flow: &Flow) -> String {
    let files = crate::update::unzip(&crate::textflow_write::docx(flow, "t").unwrap()).unwrap();
    let (_, data) = files
        .iter()
        .find(|(n, _)| n == "word/document.xml")
        .unwrap();
    String::from_utf8(data.clone()).unwrap()
}

#[test]
fn docx_writes_a_real_table_with_spans_borders_and_a_paragraph_after() {
    let xml = document_xml(&flow_of(vec![sample(true), sample(false)]));
    assert_eq!(xml.matches("<w:tbl>").count(), 2);
    assert!(xml.contains("<w:tblBorders>"));
    assert_eq!(xml.matches("<w:tblBorders>").count(), 1);
    assert!(xml.contains("<w:gridSpan w:val=\"2\"/>"));
    assert!(xml.contains("<w:vMerge w:val=\"restart\"/>"));
    assert!(xml.contains("<w:vMerge/>"));
    assert!(xml.contains("<w:trPr><w:tblHeader/></w:trPr>"));
    assert_eq!(xml.matches("<w:gridCol ").count(), 6);
    assert!(xml.contains(&xml_escape("Name <&>")));
    // A paragraph between two tables and after the last one, before the section properties.
    assert!(xml.contains("</w:tbl><w:p/><w:tbl>"));
    assert!(xml.contains("</w:tbl><w:p/><w:sectPr>"));
    // Every cell has a paragraph.
    assert_eq!(
        xml.matches("<w:tc>").count(),
        xml.matches("</w:tc>").count()
    );
    for part in xml.split("<w:tc>").skip(1) {
        let body = part.split("</w:tc>").next().unwrap();
        assert!(body.contains("<w:p>") || body.contains("<w:p/>"), "{body}");
    }
}

#[test]
fn rtf_and_html_write_the_table() {
    let flow = flow_of(vec![sample(true)]);
    let r = rtf(&flow);
    assert_eq!(r.matches("\\trowd").count(), 2);
    assert_eq!(r.matches("\\row").count(), 2);
    assert!(r.contains("\\trhdr") && r.contains("\\clvmgf") && r.contains("\\clvmrg"));
    assert!(r.contains("\\intbl") && r.contains("\\cell"));
    assert!(r.contains("\\clbrdrt"));
    let h = html(&flow, "t");
    assert!(h.contains("<table border=\"1\""));
    assert!(h.contains("colspan=\"2\"") && h.contains("rowspan=\"2\""));
    assert!(h.contains("<th rowspan=\"2\">Name &lt;&amp;&gt;</th>"));
    assert_eq!(h.matches("<tr>").count(), 2);
    // The covered cell is not written.
    assert_eq!(h.matches("<td>").count(), 2);
}

#[test]
fn a_table_without_borders_has_none() {
    let flow = flow_of(vec![sample(false)]);
    assert!(!document_xml(&flow).contains("tblBorders"));
    assert!(!rtf(&flow).contains("\\clbrdr"));
    assert!(!html(&flow, "t").contains("border="));
}

#[test]
fn a_wide_table_is_fitted_to_the_text_width() {
    let mut t = sample(true);
    t.widths = vec![400.0, 400.0, 400.0];
    let xml = document_xml(&flow_of(vec![t]));
    let total: i64 = xml
        .split("<w:gridCol w:w=\"")
        .skip(1)
        .map(|p| p.split('"').next().unwrap().parse::<i64>().unwrap())
        .sum();
    assert!(total <= (crate::textflow_write_pictures::AREA_WIDTH * 20.0) as i64 + 3);
}

#[path = "textflow_tables_more_tests.rs"]
mod more;
