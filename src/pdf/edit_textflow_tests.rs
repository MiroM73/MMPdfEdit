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

/// A page set in Helvetica (F1), bold (F2) and oblique (F3): a bold line at the size of the body
/// text, a paragraph with a bold word, an italic phrase and a red one, and a line with a link
/// annotation over its second word.
fn styled_page() -> Vec<u8> {
    let mut doc = document(1, 0);
    let font = |name: &str, doc: &mut lopdf::Document| {
        doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => name,
        })
    };
    let (f1, f2, f3) = (
        font("Helvetica", &mut doc),
        font("Helvetica-Bold", &mut doc),
        font("Helvetica-Oblique", &mut doc),
    );
    let stream = "BT /F2 10 Tf 40 150 Td (Background) Tj ET\n\
        BT /F1 10 Tf 40 130 Td (Plain text with a ) Tj /F2 10 Tf (bold) Tj /F1 10 Tf ( word and an ) Tj \
        /F3 10 Tf (italic phrase) Tj /F1 10 Tf ( in it,) Tj ET\n\
        BT /F1 10 Tf 40 118 Td (then a ) Tj 1 0 0 rg (red) Tj 0 g ( word and the text goes on) Tj ET\n\
        BT /F1 10 Tf 40 106 Td (until the paragraph ends here.) Tj ET\n\
        BT /F1 10 Tf 40 94 Td (Visit example.com for more.) Tj ET\n";
    let content = doc.add_object(Stream::new(Dictionary::new(), stream.as_bytes().to_vec()));
    let link = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![63.into(), 92.into(), 120.into(), 104.into()],
        "Border" => vec![0.into(), 0.into(), 0.into()],
        "A" => dictionary! {
            "S" => "URI",
            "URI" => Object::string_literal("https://example.com/?a=1&b=2"),
        },
    });
    let page = doc.page_iter().next().unwrap();
    let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    dict.set("Contents", content);
    dict.set("Annots", vec![Object::Reference(link)]);
    dict.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => f1, "F2" => f2, "F3" => f3 } },
    );
    saved(doc)
}

/// The text and the links of page 0 of `bytes`, `None` without PDFium.
fn read(bytes: &[u8]) -> Option<(crate::pdf::text::PageText, Vec<crate::pdf::links::PageLink>)> {
    let path = std::env::temp_dir().join(format!(
        "mmpdfedit-flow-style-{}-{:?}.pdf",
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
    let links = backend.page_links(1, 0).unwrap();
    backend.close(1);
    let _ = std::fs::remove_file(&path);
    Some((text, links))
}

#[test]
fn bold_italic_colour_and_links_of_a_real_page_reach_the_flow() {
    let Some((text, links)) = read(&styled_page()) else {
        return;
    };
    let mut builder = FlowBuilder::new();
    builder.add_page_with_links(&text, &links);
    let flow = builder.finish();
    let blocks: Vec<(Kind, &str)> = flow
        .blocks
        .iter()
        .map(|b| (b.kind, b.text.as_str()))
        .collect();
    // The bold line at body size is a heading; the rest is one paragraph and the link line.
    assert_eq!(blocks[0], (Kind::Heading(3), "Background"), "{blocks:?}");
    assert_eq!(flow.default_family.as_deref(), Some("Arial"));
    let paragraph = &flow.blocks[1];
    let find = |word: &str| {
        paragraph
            .runs
            .iter()
            .find(|r| r.text == word)
            .unwrap_or_else(|| panic!("no run {word:?} in {:?}", paragraph.runs))
    };
    assert!(find("bold").style.bold);
    assert!(find("italic phrase").style.italic);
    assert_eq!(find("red").style.color, Some([255, 0, 0]));
    assert!(
        paragraph
            .runs
            .iter()
            .filter(|r| r.text != "bold")
            .all(|r| !r.style.bold)
    );
    // Helvetica is the family of the document, so no run names it.
    assert!(paragraph.runs.iter().all(|r| r.style.family.is_none()));
    // The link covers `example.com` only.
    let last = flow.blocks.last().unwrap();
    let linked: Vec<&str> = last
        .runs
        .iter()
        .filter(|r| r.link.is_some())
        .map(|r| r.text.as_str())
        .collect();
    assert_eq!(linked, ["example.com"], "{:?}", last.runs);
    assert_eq!(
        last.runs.iter().find_map(|r| r.link.as_deref()),
        Some("https://example.com/?a=1&b=2")
    );
}

/// Times `read_page_text` on a page of about 4500 characters (`cargo test --release -- --ignored
/// --nocapture reading_the_styles_costs`): the styles must not make it much slower.
#[test]
#[ignore = "a measurement, not a check"]
fn reading_the_styles_costs() {
    let mut doc = document(1, 0);
    let f1 = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let f2 = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica-Bold",
    });
    let mut stream = String::new();
    // Two columns of 38 lines of 60 letters; lines closer than this would be taken for one.
    for i in 0..76 {
        let font = if i % 7 == 0 { "F2" } else { "F1" };
        stream.push_str(&format!(
            "BT /{font} 3.5 Tf {} {} Td (The quick brown fox jumps over the lazy dog and runs off) Tj ET\n",
            15 + (i / 38) * 140,
            183.0 - f64::from(i % 38) * 4.5
        ));
    }
    let content = doc.add_object(Stream::new(Dictionary::new(), stream.into_bytes()));
    let page = doc.page_iter().next().unwrap();
    let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    dict.set("Contents", content);
    dict.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => f1, "F2" => f2 } },
    );
    let bytes = saved(doc);
    let path = std::env::temp_dir().join(format!("mmpdfedit-flow-time-{}.pdf", std::process::id()));
    std::fs::write(&path, &bytes).unwrap();
    let _engine = lock_engine();
    let Ok(mut backend) = PdfiumBackend::load() else {
        return;
    };
    backend.open(1, &path, None).unwrap();
    let _ = backend.page_text(1, 0).unwrap();
    let runs = 40;
    for styled in [false, true, false, true] {
        let started = std::time::Instant::now();
        let mut chars = 0;
        for _ in 0..runs {
            let text = if styled {
                backend.page_text_styled(1, 0)
            } else {
                backend.page_text(1, 0)
            };
            chars = text.unwrap().chars.len();
        }
        eprintln!(
            "read_page_text styled={styled}: {chars} chars, {:?} per page",
            started.elapsed() / runs
        );
    }
    backend.close(1);
    let _ = std::fs::remove_file(&path);
}
