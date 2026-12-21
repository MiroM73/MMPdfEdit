//! The text flow (#121) of a real PDF read by PDFium: the acceptance test of Export to Word, a
//! two-column article whose content stream goes row by row.
use super::*;
use crate::textflow::{FlowBuilder, Kind};

/// A title, then two columns whose lines are written alternately (left, right, left, right ...).
fn article() -> Vec<u8> {
    let mut doc = document(1, 0);
    let font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let mut stream = String::from("BT /F1 24 Tf 60 150 Td (A Two Column Article Heading) Tj ET\n");
    let left = [
        "Left column first line of",
        "the opening paragraph of",
        "the article ends here.",
    ];
    let right = [
        "Right column first line of",
        "the second paragraph that",
        "ends in this column.",
    ];
    for i in 0..3 {
        let y = 110 - i * 12;
        stream.push_str(&format!(
            "BT /F1 10 Tf 40 {y} Td ({}) Tj ET\n",
            left[i as usize]
        ));
        stream.push_str(&format!(
            "BT /F1 10 Tf 170 {y} Td ({}) Tj ET\n",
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

#[test]
fn a_two_column_article_is_read_column_after_column() {
    let base = article();
    let path = std::env::temp_dir().join(format!("mmpdfedit-flow-{}.pdf", std::process::id()));
    std::fs::write(&path, &base).unwrap();
    let text = {
        let _engine = lock_engine();
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            let _ = std::fs::remove_file(&path);
            return;
        };
        backend.open(1, &path, None).unwrap();
        let text = backend.page_text(1, 0).unwrap();
        backend.close(1);
        text
    };
    let _ = std::fs::remove_file(&path);
    let mut builder = FlowBuilder::new();
    builder.add_page(&text);
    let flow = builder.finish();
    let blocks: Vec<(Kind, &str)> = flow
        .blocks
        .iter()
        .map(|b| (b.kind, b.text.as_str()))
        .collect();
    assert_eq!(blocks.len(), 3, "{blocks:?}");
    assert_eq!(
        blocks[0],
        (Kind::Heading(1), "A Two Column Article Heading")
    );
    assert_eq!(
        blocks[1].1,
        "Left column first line of the opening paragraph of the article ends here."
    );
    assert_eq!(
        blocks[2].1,
        "Right column first line of the second paragraph that ends in this column."
    );
}
