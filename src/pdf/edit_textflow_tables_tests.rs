//! Tables of the text flow (#195) in real PDFs read by PDFium: the rules of a page, the letters
//! and the Word file that comes out of them.
use super::*;
use crate::textflow::{FlowBuilder, Kind};
use crate::textflow_write::WordFormat;

/// A page (rotated by `rotate`) with a ruled table: a bold header row, text and numbers. The
/// horizontal rules are thin filled rectangles, the vertical ones stroked lines, and the whole is
/// drawn inside a form XObject moved by a matrix, so all the paths of the walk are met.
fn ruled(rotate: i64) -> Vec<u8> {
    let mut doc = document(1, rotate);
    let font = |name: &str, doc: &mut lopdf::Document| {
        doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => name,
        })
    };
    let (f1, f2) = (
        font("Helvetica", &mut doc),
        font("Helvetica-Bold", &mut doc),
    );
    let xs = [40, 120, 190, 260];
    let ys = [150, 130, 110, 90];
    // A path of two parts: the first one ends in a curve, so its straight piece (through the middle
    // of a column) is no rule, also not as a part of the second one.
    let mut rules =
        String::from("0.5 w 155 88 m 155 152 l 160 155 165 160 170 170 c 280 10 m 280 20 l S\n");
    for y in ys {
        rules.push_str(&format!("{} {} {} 0.6 re f\n", xs[0], y, xs[3] - xs[0]));
    }
    for x in xs {
        rules.push_str(&format!("0.5 w {x} {} m {x} {} l S\n", ys[3], ys[0] + 1));
    }
    let form = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
            "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 0.into(), 0.into()],
        },
        rules.into_bytes(),
    ));
    let mut stream = String::from("/Fm1 Do\n");
    let cells = [
        ("Item", "Qty", "Price", true),
        ("Wooden chairs", "12", "34.50", false),
        ("Round tables", "3", "120.00", false),
    ];
    for (i, (a, b, c, bold)) in cells.iter().enumerate() {
        let y = 136 - 20 * i as i32;
        let f = if *bold { "F2" } else { "F1" };
        for (x, t) in [(44, a), (124, b), (194, c)] {
            stream.push_str(&format!("BT /{f} 10 Tf {x} {y} Td ({t}) Tj ET\n"));
        }
    }
    let content = doc.add_object(Stream::new(Dictionary::new(), stream.into_bytes()));
    let page = doc.page_iter().next().unwrap();
    let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    dict.set("Contents", content);
    dict.set(
        "Resources",
        dictionary! {
            "Font" => dictionary! { "F1" => f1, "F2" => f2 },
            "XObject" => dictionary! { "Fm1" => form },
        },
    );
    saved(doc)
}

/// Rows of a table without rules (Helvetica, numbers aligned to the right by hand).
fn bare() -> Vec<u8> {
    let mut doc = document(1, 0);
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier",
    });
    let rows = [
        ("Region", "Q1", "Q2"),
        ("North", "120", "1450"),
        ("South", "98", "870"),
        ("West", "1500", "92"),
    ];
    let mut stream = String::new();
    for (i, (a, b, c)) in rows.iter().enumerate() {
        let y = 150 - 14 * i as i32;
        // Courier 10 pt: 6 points a letter, so the right edges are exact.
        let right = |t: &str, edge: i32| edge - 6 * t.len() as i32;
        stream.push_str(&format!(
            "BT /F1 10 Tf 40 {y} Td ({a}) Tj ET\nBT /F1 10 Tf {} {y} Td ({b}) Tj ET\nBT /F1 10 Tf {} {y} Td ({c}) Tj ET\n",
            right(b, 160),
            right(c, 250)
        ));
    }
    let content = doc.add_object(Stream::new(Dictionary::new(), stream.into_bytes()));
    let page = doc.page_iter().next().unwrap();
    let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    dict.set("Contents", content);
    dict.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    saved(doc)
}

/// Two columns of an article, the lines of both written alternately.
fn article() -> Vec<u8> {
    let mut doc = document(1, 0);
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let left = [
        "The council met on Monday to",
        "discuss the new plan for the",
        "river bank and the bridge that",
        "has been closed since the",
        "spring. Several members said",
        "that the cost was too high.",
    ];
    let right = [
        "Others argued that waiting",
        "would only make it worse and",
        "that the town could not afford",
        "another winter without a",
        "safe crossing. A vote is",
        "expected before the end of May.",
    ];
    let mut stream = String::new();
    for i in 0..6 {
        let y = 150 - 12 * i;
        stream.push_str(&format!(
            "BT /F1 10 Tf 30 {y} Td ({}) Tj ET\n",
            left[i as usize]
        ));
        stream.push_str(&format!(
            "BT /F1 10 Tf 200 {y} Td ({}) Tj ET\n",
            right[i as usize]
        ));
    }
    let content = doc.add_object(Stream::new(Dictionary::new(), stream.into_bytes()));
    let page = doc.page_iter().next().unwrap();
    let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    dict.set("Contents", content);
    dict.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    saved(doc)
}

/// The flow of page 0 of `bytes` as the export builds it; `None` without PDFium.
fn flow_of(bytes: &[u8]) -> Option<(crate::textflow::Flow, usize)> {
    let path = std::env::temp_dir().join(format!(
        "mmpdfedit-flow-tables-{}-{:?}.pdf",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::write(&path, bytes).unwrap();
    let _engine = lock_engine();
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        let _ = std::fs::remove_file(&path);
        return None;
    };
    backend.open(1, &path, None).unwrap();
    let text = backend.page_text_styled(1, 0).unwrap();
    let rules = backend.page_rules(1, 0).unwrap();
    backend.close(1);
    let _ = std::fs::remove_file(&path);
    let mut builder = FlowBuilder::new();
    builder.add_page_ruled(&text, &[], None, &rules);
    Some((builder.finish(), rules.len()))
}

#[test]
fn a_ruled_table_of_a_real_page_is_a_word_table() {
    // A page that is rotated shows its text turned (`TextDir::Down`), which the flow reads as
    // turned groups; tables are looked for in the text that runs to the right only.
    let rotate = 0;
    {
        let Some((flow, rules)) = flow_of(&ruled(rotate)) else {
            return;
        };
        // Four and four of the table, and the straight part of the path beside it.
        assert_eq!(rules, 9, "rotate {rotate}");
        assert_eq!(flow.blocks.len(), 1, "rotate {rotate}: {:?}", flow.blocks);
        let Kind::Table(at) = flow.blocks[0].kind else {
            panic!("{:?}", flow.blocks);
        };
        let t = &flow.tables[at];
        assert!(t.borders && t.header, "rotate {rotate}");
        let cells: Vec<Vec<String>> = t
            .rows
            .iter()
            .map(|r| r.iter().map(|c| c.blocks[0].text.clone()).collect())
            .collect();
        let expect = vec![
            vec!["Item", "Qty", "Price"],
            vec!["Wooden chairs", "12", "34.50"],
            vec!["Round tables", "3", "120.00"],
        ];
        assert_eq!(cells, expect);
        // The Word file read back has the same rows and cells.
        let bytes = WordFormat::Docx.write(&flow, "t").unwrap();
        let files = crate::update::unzip(&bytes).unwrap();
        let xml = String::from_utf8(
            files
                .iter()
                .find(|(n, _)| n == "word/document.xml")
                .unwrap()
                .1
                .clone(),
        )
        .unwrap();
        assert_eq!(xml.matches("<w:tr>").count(), 3);
        assert_eq!(xml.matches("<w:tc>").count(), 9);
        assert!(xml.contains("<w:tblHeader/>"));
        let texts: Vec<&str> = xml
            .split("<w:t xml:space=\"preserve\">")
            .skip(1)
            .map(|p| p.split("</w:t>").next().unwrap())
            .collect();
        assert_eq!(
            texts,
            [
                "Item",
                "Qty",
                "Price",
                "Wooden chairs",
                "12",
                "34.50",
                "Round tables",
                "3",
                "120.00"
            ]
        );
    }
}

#[test]
fn a_table_without_rules_of_a_real_page_is_found() {
    let Some((flow, rules)) = flow_of(&bare()) else {
        return;
    };
    assert_eq!(rules, 0);
    assert_eq!(flow.tables.len(), 1, "{:?}", flow.blocks);
    let t = &flow.tables[0];
    assert!(!t.borders);
    assert_eq!(t.rows.len(), 4);
    assert_eq!(t.rows[3][1].blocks[0].text, "1500");
}

#[test]
fn a_two_column_article_of_a_real_page_is_no_table() {
    let Some((flow, _)) = flow_of(&article()) else {
        return;
    };
    assert!(flow.tables.is_empty(), "{:?}", flow.blocks);
    // The left column is read first, whole, then the right one.
    assert!(flow.blocks[0].text.starts_with("The council met"));
    assert!(flow.blocks[0].text.ends_with("too high."));
    assert!(flow.blocks[1].text.starts_with("Others argued"));
}

// ---------------------------------------------------------------------------------------------
// Tables over a page break, horizontal rules only, cells of several lines, turned text (#204).

/// A page of Courier 10 pt (6 points a letter): text at PDF coordinates (y up), then thin filled
/// rectangles as rules `(x, y, width, height)`.
struct Page {
    texts: Vec<(i32, i32, &'static str, bool)>,
    rules: Vec<(i32, i32, i32, i32)>,
}

impl Page {
    fn content(&self) -> String {
        let mut out = String::new();
        for (x, y, w, h) in &self.rules {
            let (w, h) = (f64::from(*w).max(0.6), f64::from(*h).max(0.6));
            out.push_str(&format!("{x} {y} {w} {h} re f\n"));
        }
        for (x, y, t, bold) in &self.texts {
            let f = if *bold { "F2" } else { "F1" };
            out.push_str(&format!("BT /{f} 10 Tf {x} {y} Td ({t}) Tj ET\n"));
        }
        out
    }
}

/// A document of the content streams, its pages turned by `rotate`.
fn courier(contents: &[String], rotate: i64) -> Vec<u8> {
    let mut doc = document(contents.len(), rotate);
    let mut font = |name: &str| {
        doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => name,
        })
    };
    let (f1, f2) = (font("Courier"), font("Courier-Bold"));
    let pages: Vec<_> = doc.page_iter().collect();
    for (page, text) in pages.into_iter().zip(contents) {
        let content = doc.add_object(Stream::new(Dictionary::new(), text.clone().into_bytes()));
        let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
        dict.set("Contents", content);
        dict.set(
            "Resources",
            dictionary! { "Font" => dictionary! { "F1" => f1, "F2" => f2 } },
        );
    }
    saved(doc)
}

/// The flow of all `pages` of `bytes`; `None` without PDFium.
fn flow_of_all(bytes: &[u8], pages: usize) -> Option<crate::textflow::Flow> {
    let path = std::env::temp_dir().join(format!(
        "mmpdfedit-flow-tables-all-{}-{:?}.pdf",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::write(&path, bytes).unwrap();
    let _engine = lock_engine();
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        let _ = std::fs::remove_file(&path);
        return None;
    };
    backend.open(1, &path, None).unwrap();
    let mut builder = FlowBuilder::new();
    for page in 0..pages {
        let text = backend.page_text_styled(1, page).unwrap();
        let rules = backend.page_rules(1, page).unwrap();
        builder.add_page_ruled(&text, &[], Some((280.0, 180.0)), &rules);
    }
    backend.close(1);
    let _ = std::fs::remove_file(&path);
    Some(builder.finish())
}

fn cells(t: &crate::textflow::Table) -> Vec<Vec<String>> {
    t.rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|c| c.blocks.iter().map(|b| b.text.clone()).collect())
                .collect()
        })
        .collect()
}

/// A ruled table with a bold header and two rows, its top at `top`.
fn part(top: i32, rows: [[&'static str; 3]; 2]) -> Page {
    let xs = [40, 120, 190, 260];
    let mut page = Page {
        texts: Vec::new(),
        rules: Vec::new(),
    };
    for i in 0..4 {
        page.rules.push((xs[0], top - 20 * i, xs[3] - xs[0], 0));
    }
    for x in xs {
        page.rules.push((x, top - 60, 0, 60));
    }
    for (r, row) in [["Item", "Qty", "Price"], rows[0], rows[1]]
        .iter()
        .enumerate()
    {
        for (c, t) in row.iter().enumerate() {
            page.texts
                .push((xs[c] + 4, top - 14 - 20 * r as i32, t, r == 0));
        }
    }
    page
}

#[test]
fn a_table_over_a_page_break_of_a_real_document_is_one_in_every_format() {
    let pages = [
        part(90, [["Chair", "12", "34.50"], ["Table", "3", "120.00"]]),
        part(180, [["Lamp", "5", "9.90"], ["Desk", "1", "250.00"]]),
    ];
    let contents: Vec<String> = pages.iter().map(Page::content).collect();
    let Some(flow) = flow_of_all(&courier(&contents, 0), 2) else {
        return;
    };
    assert_eq!(flow.blocks.len(), 1, "{:?}", flow.blocks);
    assert_eq!(flow.tables.len(), 1);
    assert_eq!(flow.tables[0].rows.len(), 5, "{:?}", cells(&flow.tables[0]));
    assert_eq!(cells(&flow.tables[0])[3], ["Lamp", "5", "9.90"]);
    let docx = WordFormat::Docx.write(&flow, "t").unwrap();
    let files = crate::update::unzip(&docx).unwrap();
    let xml = String::from_utf8(
        files
            .iter()
            .find(|(n, _)| n == "word/document.xml")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert_eq!(xml.matches("<w:tbl>").count(), 1);
    assert_eq!(xml.matches("<w:tr>").count(), 5);
    assert_eq!(xml.matches(">Item<").count(), 1);
    let rtf = String::from_utf8(WordFormat::Rtf.write(&flow, "t").unwrap()).unwrap();
    assert_eq!(rtf.matches("\\trowd").count(), 5);
    let html = String::from_utf8(WordFormat::Html.write(&flow, "t").unwrap()).unwrap();
    assert_eq!(html.matches("<table").count(), 1);
    assert_eq!(html.matches("<tr>").count(), 5);
}

#[test]
fn horizontal_rules_of_a_real_page_make_a_table_with_wrapped_cells() {
    let page = Page {
        texts: vec![
            (34, 168, "Name", false),
            (100, 168, "What it does", false),
            (34, 148, "Alpha", false),
            (100, 148, "Reads the whole file and", false),
            (100, 136, "keeps a copy of each page", false),
            (34, 118, "Beta", false),
            (100, 118, "Writes it back when asked", false),
            (34, 100, "Gamma", false),
            (100, 100, "Does nothing at all yet", false),
        ],
        rules: vec![(30, 180, 230, 0), (30, 162, 230, 0), (30, 92, 230, 0)],
    };
    let Some(flow) = flow_of_all(&courier(&[page.content()], 0), 1) else {
        return;
    };
    assert_eq!(flow.tables.len(), 1, "{:?}", flow.blocks);
    assert_eq!(flow.blocks.len(), 1);
    assert_eq!(
        cells(&flow.tables[0]),
        [
            ["Name", "What it does"],
            [
                "Alpha",
                "Reads the whole file and keeps a copy of each page"
            ],
            ["Beta", "Writes it back when asked"],
            ["Gamma", "Does nothing at all yet"],
        ]
    );
}

#[test]
fn wrapped_cells_without_rules_of_a_real_page_make_a_table() {
    let rows: [(i32, [&str; 3], &str); 4] = [
        (170, ["Name", "What it does", "Price"], ""),
        (148, ["Alpha", "Reads the file", "12"], "and keeps it"),
        (118, ["Beta", "Writes it back", "7"], "when you ask"),
        (88, ["Gamma", "Does nothing", "150"], "at all yet"),
    ];
    let mut page = Page {
        texts: Vec::new(),
        rules: Vec::new(),
    };
    for (y, cells, more) in rows {
        for (x, t) in [30, 90, 220].into_iter().zip(cells) {
            page.texts.push((x, y, t, y == 170));
        }
        if !more.is_empty() {
            page.texts.push((90, y - 11, more, false));
        }
    }
    let Some(flow) = flow_of_all(&courier(&[page.content()], 0), 1) else {
        return;
    };
    assert_eq!(flow.tables.len(), 1, "{:?}", flow.blocks);
    assert_eq!(flow.blocks.len(), 1);
    assert_eq!(flow.tables[0].rows.len(), 4);
    assert_eq!(
        cells(&flow.tables[0])[2],
        ["Beta", "Writes it back when you ask", "7"]
    );
}

#[test]
fn a_turned_table_of_a_real_page_is_written_upright() {
    // The table is drawn turned by a quarter, the heading above it is not.
    let table = part(120, [["Chair", "12", "34.50"], ["Table", "3", "120.00"]]);
    let content = format!("q 0 1 -1 0 200 -60 cm\n{}Q\n", table.content());
    let Some(flow) = flow_of_all(&courier(&[content], 0), 1) else {
        return;
    };
    assert_eq!(flow.tables.len(), 1, "{:?}", flow.blocks);
    assert_eq!(flow.blocks.len(), 1, "{:?}", flow.blocks);
    let t = &flow.tables[0];
    assert!(t.borders && t.header);
    assert_eq!(
        cells(t),
        [
            ["Item", "Qty", "Price"],
            ["Chair", "12", "34.50"],
            ["Table", "3", "120.00"],
        ]
    );
    assert!((t.widths[0] - 80.0).abs() < 0.5, "{:?}", t.widths);
}

#[test]
fn a_ruled_table_of_a_rotated_real_page_is_found() {
    for rotate in [90, 180, 270] {
        let Some((flow, _)) = flow_of(&ruled(rotate)) else {
            return;
        };
        assert_eq!(flow.tables.len(), 1, "rotate {rotate}: {:?}", flow.blocks);
        let t = &flow.tables[0];
        assert_eq!(t.rows.len(), 3, "rotate {rotate}");
        assert_eq!(
            cells(t)[1],
            ["Wooden chairs", "12", "34.50"],
            "rotate {rotate}"
        );
    }
}
