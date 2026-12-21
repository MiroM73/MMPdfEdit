use super::*;

#[test]
fn family_names_lose_prefix_and_style() {
    let f = |n: &str| font_family(n).unwrap_or_default();
    assert_eq!(f("ABCDEF+Arial-BoldMT"), "Arial");
    assert_eq!(f("Helvetica-Bold"), "Arial");
    assert_eq!(f("Times-Roman"), "Times New Roman");
    assert_eq!(f("TimesNewRomanPS-BoldItalicMT"), "Times New Roman");
    assert_eq!(f("TimesNewRoman,Bold"), "Times New Roman");
    assert_eq!(f("Courier-Oblique"), "Courier New");
    assert_eq!(f("CourierNewPSMT"), "Courier New");
    assert_eq!(f("ArialMT"), "Arial");
    assert_eq!(f("Arial Bold Italic"), "Arial");
    assert_eq!(f("Calibri"), "Calibri");
    assert_eq!(f("LiberationSans-Bold"), "Liberation Sans");
    assert_eq!(f("SegoeUI-Semibold"), "Segoe UI");
    assert_eq!(f("Cambria Math"), "Cambria Math");
    // Names that are not plain letters stay as they are.
    assert_eq!(f("CMR10"), "CMR10");
    assert_eq!(font_family(""), None);
    assert_eq!(font_family("ABCDEF+"), None);
}

#[test]
fn bold_and_italic_come_from_the_name() {
    assert!(name_is_bold("Arial-BoldMT"));
    assert!(name_is_bold("Helvetica-Black"));
    assert!(name_is_bold("SegoeUI-Semibold"));
    assert!(!name_is_bold("Arial"));
    assert!(name_is_italic("Times-Italic"));
    assert!(name_is_italic("Courier-BoldOblique"));
    assert!(name_is_italic("MinionPro-It"));
    assert!(!name_is_italic("Italiana-Regular"));
    assert!(!name_is_italic("Calibri"));
}

#[test]
fn a_colour_is_written_only_when_it_shows() {
    assert_eq!(visible_color([0, 0, 0]), None);
    assert_eq!(visible_color([30, 30, 30]), None);
    assert_eq!(visible_color([255, 255, 255]), None);
    assert_eq!(visible_color([240, 240, 240]), None);
    assert_eq!(visible_color([255, 0, 0]), Some([255, 0, 0]));
    assert_eq!(visible_color([0, 0, 128]), Some([0, 0, 128]));
    assert_eq!(visible_color([128, 128, 128]), Some([128, 128, 128]));
}

#[test]
fn the_cursor_walks_over_the_runs() {
    let bold = CharStyle {
        bold: true,
        ..CharStyle::default()
    };
    let mut runs = Vec::new();
    push_style(&mut runs, 2, CharStyle::default());
    push_style(&mut runs, 3, CharStyle::default());
    push_style(&mut runs, 5, bold.clone());
    assert_eq!(runs.len(), 2);
    let mut cursor = StyleCursor::new(&runs);
    assert_eq!(cursor.at(0), None);
    assert_eq!(cursor.at(2), Some(&CharStyle::default()));
    assert_eq!(cursor.at(4), Some(&CharStyle::default()));
    assert_eq!(cursor.at(5), Some(&bold));
    assert_eq!(cursor.at(9), Some(&bold));
}
