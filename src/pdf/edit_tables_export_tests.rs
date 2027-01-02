//! The export of tables (#258) from a real PDF read by PDFium: two tables on two pages, one of
//! them with amounts written `1 234,50`, and a table that goes on over the page break.
use super::*;
use crate::tables_sheet::{Options, Separator, TableFormat, TablesError, export};
use crate::textflow::{Flow, FlowBuilder};

/// Pages with a ruled table each (Courier): where its second column starts, and its rows.
fn ruled_pages(pages: &[(i32, &[[&str; 2]])]) -> Vec<u8> {
    let mut doc = document(pages.len(), 0);
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier",
    });
    let ids: Vec<_> = doc.page_iter().collect();
    for (page, &(middle, rows)) in ids.into_iter().zip(pages) {
        let mut stream = String::new();
        let top = 170;
        let bottom = top - 20 * rows.len() as i32;
        for i in 0..=rows.len() as i32 {
            stream.push_str(&format!("40 {} 220 0.6 re f\n", top - 20 * i));
        }
        for x in [40, middle, 260] {
            stream.push_str(&format!("0.5 w {x} {bottom} m {x} {} l S\n", top + 1));
        }
        for (i, row) in rows.iter().enumerate() {
            let y = top - 14 - 20 * i as i32;
            for (x, t) in [(44, row[0]), (middle + 4, row[1])] {
                if !t.is_empty() {
                    stream.push_str(&format!("BT /F1 10 Tf {x} {y} Td ({t}) Tj ET\n"));
                }
            }
        }
        let content = doc.add_object(Stream::new(Dictionary::new(), stream.into_bytes()));
        let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
        dict.set("Contents", content);
        dict.set(
            "Resources",
            dictionary! { "Font" => dictionary! { "F1" => font } },
        );
    }
    saved(doc)
}

/// The flow of all pages as the export builds it; `None` without PDFium.
fn flow_of(bytes: &[u8], pages: usize) -> Option<Flow> {
    let path = std::env::temp_dir().join(format!(
        "mmpdfedit-tables-export-{}-{:?}.pdf",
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
    let info = backend.open(1, &path, None).unwrap();
    let mut builder = FlowBuilder::new();
    for page in 0..pages {
        let text = backend.page_text_styled(1, page).unwrap();
        let rules = backend.page_rules(1, page).unwrap();
        let size = info.pages.get(page).map(|s| (s.width, s.height));
        builder.add_page_ruled(&text, &[], size, &rules);
    }
    backend.close(1);
    let _ = std::fs::remove_file(&path);
    Some(builder.finish())
}

fn csv(flow: &Flow) -> Vec<String> {
    export(
        flow,
        Options {
            format: TableFormat::Csv,
            one_sheet: false,
            separator: Separator::Semicolon,
        },
    )
    .unwrap()
    .into_iter()
    .map(|o| String::from_utf8(o.bytes).unwrap())
    .collect()
}

#[test]
fn two_tables_of_a_pdf_become_two_sheets_with_numbers() {
    // The second table has columns of its own, so it does not go on the first one.
    let bytes = ruled_pages(&[
        (
            150,
            &[
                ["Item", "Price"],
                ["Chairs", "1 234,50"],
                ["Tables", "99,00"],
            ],
        ),
        (
            120,
            &[
                ["Code", "Phone"],
                ["007", "421 905 123"],
                ["=A1", "421 911 456"],
            ],
        ),
    ]);
    let Some(flow) = flow_of(&bytes, 2) else {
        return;
    };
    let files = csv(&flow);
    assert_eq!(files.len(), 2, "{files:?}");
    assert_eq!(
        files[0],
        "\u{feff}Item;Price\r\nChairs;1234,50\r\nTables;99,00\r\n"
    );
    assert_eq!(
        files[1],
        "\u{feff}Code;Phone\r\n007;421 905 123\r\n'=A1;421 911 456\r\n"
    );
    let xlsx = export(
        &flow,
        Options {
            format: TableFormat::Xlsx,
            one_sheet: false,
            separator: Separator::Semicolon,
        },
    )
    .unwrap();
    let parts = crate::update::unzip(&xlsx[0].bytes).unwrap();
    let sheet = |name: &str| {
        let bytes = &parts.iter().find(|(n, _)| n == name).unwrap().1;
        String::from_utf8(bytes.clone()).unwrap()
    };
    let first = sheet("xl/worksheets/sheet1.xml");
    assert!(first.contains("<v>1234.50</v>"), "{first}");
    assert!(first.contains("<v>99.00</v>"), "{first}");
    assert!(!sheet("xl/worksheets/sheet2.xml").contains("<v>"));
}

#[test]
fn a_table_over_a_page_break_is_one_table() {
    let bytes = ruled_pages(&[
        (150, &[["Item", "Price"], ["Chairs", "1,50"]]),
        (150, &[["Item", "Price"], ["Tables", "2,50"]]),
    ]);
    let Some(flow) = flow_of(&bytes, 2) else {
        return;
    };
    let files = csv(&flow);
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].contains("Chairs;1,50") && files[0].contains("Tables;2,50"));
}

#[test]
fn values_below_each_other_in_a_cell_are_not_one_number() {
    let mut doc =
        lopdf::Document::load_mem(&ruled_pages(&[(150, &[["a", "b"], ["c", ""]])])).unwrap();
    // Two lines close to each other in the empty cell.
    let page = doc.page_iter().next().unwrap();
    let mut content = doc.get_page_content(page);
    content.extend_from_slice(
        b"\nBT /F1 8 Tf 154 143 Td (100) Tj ET\nBT /F1 8 Tf 154 134 Td (200,50) Tj ET\n",
    );
    let content = doc.add_object(Stream::new(Dictionary::new(), content));
    let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    dict.set("Contents", content);
    let Some(flow) = flow_of(&saved(doc), 1) else {
        return;
    };
    let cell = &flow.tables[0].rows[1][1];
    assert!(cell.several_lines, "{cell:?}");
    let grid = crate::tables_sheet::grid(&flow.tables[0]);
    assert!(
        !grid
            .cells
            .iter()
            .any(|c| matches!(c.value, Some(crate::tables_sheet::Value::Number(_)))),
        "{grid:?}"
    );
}

#[test]
fn a_document_without_a_table_gives_no_file() {
    let Some(flow) = flow_of(&ruled_pages(&[(150, &[])]), 1) else {
        return;
    };
    let options = Options {
        format: TableFormat::Xlsx,
        one_sheet: false,
        separator: Separator::Semicolon,
    };
    assert_eq!(export(&flow, options), Err(TablesError::NoText));
}
