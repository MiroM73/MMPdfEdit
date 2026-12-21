use super::*;

fn flow() -> Flow {
    Flow {
        blocks: vec![
            Block {
                kind: Kind::Heading(1),
                marker: String::new(),
                text: "Title & <more>".into(),
                hyphen: false,
            },
            Block {
                kind: Kind::Paragraph,
                marker: String::new(),
                text: " Žltý kôň {a\\b}\u{c} 😀".into(),
                hyphen: false,
            },
            Block {
                kind: Kind::Item,
                marker: "•".into(),
                text: "item".into(),
                hyphen: false,
            },
        ],
        empty_pages: 0,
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
