use super::*;
use crate::textflow::{Run, Style};

fn flow() -> Flow {
    Flow {
        blocks: vec![
            Block {
                kind: Kind::Heading(1),
                marker: String::new(),
                text: "Title & <more>".into(),
                hyphen: false,
                runs: Vec::new(),
            },
            Block {
                kind: Kind::Paragraph,
                marker: String::new(),
                text: " Žltý kôň {a\\b}\u{c} 😀".into(),
                hyphen: false,
                runs: Vec::new(),
            },
            Block {
                kind: Kind::Item,
                marker: "•".into(),
                text: "item".into(),
                hyphen: false,
                runs: Vec::new(),
            },
        ],
        empty_pages: 0,
        default_family: None,
        pictures: Vec::new(),
        tables: Vec::new(),
    }
}

#[test]
fn xml_text_is_escaped_and_cleaned() {
    assert_eq!(
        xml_escape("a<b>&\"c\u{c}\u{0}\u{fffe}d"),
        "a&lt;b&gt;&amp;&quot;cd"
    );
    assert_eq!(xml_escape("tab\tok"), "tab\tok");
}

#[test]
fn rtf_text_is_escaped() {
    assert_eq!(rtf_escape("a{b}\\c"), "a\\{b\\}\\\\c");
    assert_eq!(rtf_escape("ž"), "\\u382?");
    // Above U+7FFF the number is negative; beyond the BMP a pair of units.
    assert_eq!(rtf_escape("\u{20ac}"), "\\u8364?");
    assert_eq!(rtf_escape("\u{ff21}"), "\\u-223?");
    assert_eq!(rtf_escape("😀"), "\\u-10179?\\u-8704?");
    assert_eq!(rtf_escape("a\u{c}b"), "ab");
}

#[test]
fn html_has_headings_paragraphs_and_items() {
    let h = html(&flow(), "A <b>");
    assert!(h.contains("<title>A &lt;b&gt;</title>"));
    assert!(h.contains("<h1>Title &amp; &lt;more&gt;</h1>"));
    assert!(h.contains("<p class=\"item\">• item</p>"));
    assert!(!h.contains('\u{c}'));
}

#[test]
fn rtf_is_balanced() {
    let r = rtf(&flow());
    assert!(r.starts_with("{\\rtf1"));
    assert!(r.contains("\\b\\fs40 Title & <more>\\b0\\par"));
    let open = r.matches('{').count() - r.matches("\\{").count();
    let close = r.matches('}').count() - r.matches("\\}").count();
    assert_eq!(open, close);
}

#[test]
fn docx_is_a_zip_with_the_parts() {
    let bytes = docx(&flow(), "Title").unwrap();
    let files = crate::update::unzip(&bytes).unwrap();
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names[0], "[Content_Types].xml");
    for part in ["_rels/.rels", "word/document.xml", "word/styles.xml"] {
        assert!(names.contains(&part), "{part} missing in {names:?}");
    }
    let document = String::from_utf8(
        files
            .iter()
            .find(|(n, _)| n == "word/document.xml")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert!(document.contains("<w:pStyle w:val=\"Heading1\"/>"));
    assert!(document.contains("Title &amp; &lt;more&gt;"));
    assert!(document.contains(" Žltý kôň {a\\b} 😀"));
    assert!(!document.contains('\u{c}'));
    assert!(document.contains("<w:tab/>"));
    assert!(document.ends_with("</w:body></w:document>"));
}

#[test]
fn zip_round_trips_content_and_checks() {
    let big: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
    let bytes = zip(&[("a.txt", b"hello".to_vec()), ("dir/b.bin", big.clone())]).unwrap();
    let files = crate::update::unzip(&bytes).unwrap();
    assert_eq!(files[0], ("a.txt".to_owned(), b"hello".to_vec()));
    assert_eq!(files[1], ("dir/b.bin".to_owned(), big));
}

#[test]
fn every_format_writes() {
    for format in [WordFormat::Docx, WordFormat::Rtf, WordFormat::Html] {
        assert!(!format.write(&flow(), "t").unwrap().is_empty());
    }
    assert_eq!(WordFormat::Docx.extension(), "docx");
}

// ---------------------------------------------------------------------------------------------
// The look of the text (#194)

fn run(text: &str) -> Run {
    Run::plain(text)
}

/// A paragraph: plain, a bold word, an italic phrase in another family, a red word, a link, and
/// a heading; the document is set in Arial.
fn styled_flow() -> Flow {
    let bold = Run {
        text: "bold".into(),
        style: Style {
            bold: true,
            ..Style::default()
        },
        link: None,
    };
    let italic = Run {
        text: "italic & <phrase>".into(),
        style: Style {
            italic: true,
            family: Some("Courier New".into()),
            ..Style::default()
        },
        link: None,
    };
    let red = Run {
        text: "red".into(),
        style: Style {
            color: Some([255, 0, 0]),
            ..Style::default()
        },
        link: None,
    };
    let link = Run {
        text: "site".into(),
        style: Style::default(),
        link: Some("https://example.com/?a=1&b=\"2\"".into()),
    };
    let runs = vec![
        run("a "),
        bold,
        run(" "),
        italic,
        run(" "),
        red,
        run(" "),
        link.clone(),
        run(" and "),
        link,
    ];
    let text = runs.iter().map(|r| r.text.as_str()).collect::<String>();
    Flow {
        blocks: vec![
            Block {
                kind: Kind::Heading(3),
                marker: String::new(),
                text: "Head".into(),
                hyphen: false,
                runs: vec![run("Head")],
            },
            Block {
                kind: Kind::Paragraph,
                marker: String::new(),
                text,
                hyphen: false,
                runs,
            },
        ],
        empty_pages: 0,
        default_family: Some("Arial".into()),
        pictures: Vec::new(),
        tables: Vec::new(),
    }
}

fn docx_part(flow: &Flow, name: &str) -> String {
    let files = crate::update::unzip(&docx(flow, "t").unwrap()).unwrap();
    let (_, data) = files.into_iter().find(|(n, _)| n == name).unwrap();
    String::from_utf8(data).unwrap()
}

#[test]
fn docx_has_the_runs_in_schema_order_and_hyperlinks() {
    let flow = styled_flow();
    let document = docx_part(&flow, "word/document.xml");
    let rels = docx_part(&flow, "word/_rels/document.xml.rels");
    let styles = docx_part(&flow, "word/styles.xml");
    for xml in [&document, &rels, &styles] {
        roxmltree::Document::parse(xml).unwrap();
    }
    let doc = roxmltree::Document::parse(&document).unwrap();
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let runs: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name((w, "r")))
        .collect();
    let props = |n: &roxmltree::Node| -> Vec<String> {
        n.children()
            .find(|c| c.has_tag_name((w, "rPr")))
            .map(|p| {
                p.children()
                    .filter(|c| c.is_element())
                    .map(|c| c.tag_name().name().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    };
    let by_text = |t: &str| {
        runs.iter()
            .find(|r| {
                r.descendants()
                    .any(|n| n.has_tag_name((w, "t")) && n.text() == Some(t))
            })
            .unwrap_or_else(|| panic!("no run {t}"))
    };
    assert_eq!(props(by_text("bold")), ["b"]);
    assert_eq!(props(by_text("italic & <phrase>")), ["rFonts", "i"]);
    assert_eq!(props(by_text("red")), ["color"]);
    assert_eq!(props(by_text("site")), ["color", "u"]);
    assert!(props(by_text("a ")).is_empty());
    // Both links of the same address share one relationship.
    let ids: Vec<&str> = doc
        .descendants()
        .filter(|n| n.has_tag_name((w, "hyperlink")))
        .filter_map(|n| n.attribute((r_ns, "id")))
        .collect();
    assert_eq!(ids, ["rId2", "rId2"]);
    let rel_doc = roxmltree::Document::parse(&rels).unwrap();
    let rel = rel_doc
        .descendants()
        .find(|n| n.attribute("Id") == Some("rId2"))
        .unwrap();
    assert_eq!(
        rel.attribute("Target"),
        Some("https://example.com/?a=1&b=\"2\"")
    );
    assert_eq!(rel.attribute("TargetMode"), Some("External"));
    // The font of the document is the usual family.
    assert!(styles.contains("w:ascii=\"Arial\""));
    assert!(!styles.contains("Calibri"));
}

#[test]
fn rtf_has_fonts_colours_and_fields() {
    let r = rtf(&styled_flow());
    assert!(r.contains(
        "{\\fonttbl{\\f0\\fswiss\\fcharset0 Arial;}{\\f1\\fswiss\\fcharset0 Courier New;}}"
    ));
    assert!(r.contains("{\\colortbl;\\red255\\green0\\blue0;\\red5\\green99\\blue193;}"));
    assert!(r.contains("{\\b bold}"));
    assert!(r.contains("{\\f1\\i italic & <phrase>}"));
    assert!(r.contains("{\\cf1 red}"));
    assert!(r.contains(
        "{\\field{\\*\\fldinst HYPERLINK \"https://example.com/?a=1&b=%222%22\"}{\\fldrslt {\\cf2\\ul site}}}"
    ));
    let open = r.matches('{').count() - r.matches("\\{").count();
    let close = r.matches('}').count() - r.matches("\\}").count();
    assert_eq!(open, close);
    // A heading is bold by its paragraph formatting alone.
    assert!(r.contains("\\b\\fs26 Head\\b0\\par"));
}

#[test]
fn rtf_escapes_what_could_break_a_field() {
    let mut flow = styled_flow();
    flow.blocks[1].runs = vec![Run {
        text: "x".into(),
        style: Style::default(),
        link: Some("https://e.com/{a}\\b\"c".into()),
    }];
    let r = rtf(&flow);
    assert!(
        r.contains("HYPERLINK \"https://e.com/\\{a\\}\\\\b%22c\""),
        "{r}"
    );
}

#[test]
fn html_has_strong_em_span_and_links() {
    let h = html(&styled_flow(), "t");
    assert!(h.contains("font-family:'Arial',Calibri"));
    assert!(h.contains("<strong>bold</strong>"));
    assert!(
        h.contains(
            "<em><span style=\"font-family:'Courier New';\">italic &amp; &lt;phrase&gt;</span></em>"
        ),
        "{h}"
    );
    assert!(h.contains("<span style=\"color:#FF0000;\">red</span>"));
    assert!(h.contains("<a href=\"https://example.com/?a=1&amp;b=&quot;2&quot;\">site</a>"));
    assert!(h.contains("<h3>Head</h3>"));
}
