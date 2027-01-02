use super::*;

/// A column of one cell list: what each cell becomes, written with a point; `None` = text.
fn column(cells: &[&str]) -> Vec<Option<String>> {
    let parsed: Vec<Parsed> = cells.iter().map(|c| parse(c)).collect();
    let mut column = Column::default();
    parsed.iter().for_each(|p| column.add(p));
    parsed
        .into_iter()
        .map(|p| column.resolve(p).map(|n| n.written('.')))
        .collect()
}

fn one(cell: &str) -> Option<String> {
    column(&[cell]).remove(0)
}

#[track_caller]
fn is(cell: &str, value: &str) {
    assert_eq!(one(cell).as_deref(), Some(value), "{cell:?}");
}

#[track_caller]
fn text(cell: &str) {
    assert_eq!(one(cell), None, "{cell:?}");
}

#[test]
fn plain_numbers_and_signs() {
    is("0", "0");
    is("12", "12");
    is(" 12 ", "12");
    is("-12", "-12");
    is("\u{2212}12", "-12");
    is("0,5", "0.5");
    is("0.5", "0.5");
    is("-0,50", "-0.50");
    is("12,50", "12.50");
    is("1234,567", "1234.567");
    // A group cannot begin with a zero, so this is a decimal.
    is("0,125", "0.125");
    text("");
    text("-");
    text("abc");
    text("- 5");
    text("5-");
    text("5,");
    text(",5");
    text("1..5");
    text("1  000,5");
}

#[test]
fn grouping_and_decimal_separators() {
    is("1 234,50", "1234.50");
    is("1\u{a0}234,50", "1234.50");
    is("1\u{202f}234,50", "1234.50");
    is("1\u{2009}234,50", "1234.50");
    is("1.234,50", "1234.50");
    is("1,234.50", "1234.50");
    is("1'234.50", "1234.50");
    is("1\u{2019}234'567", "1234567");
    is("1.234.567", "1234567");
    is("1,234,567", "1234567");
    is("1 234,567", "1234.567");
    is("12 345 678,9", "12345678.9");
    text("1.234.56");
    text("12 34,5");
    text("1234 567,8");
    text("1 234.567,5");
    text("1,234 567");
    text("1.234,567.8");
    let n = parse("1 234,50");
    assert!(matches!(n, Parsed::Number { number, .. } if number.grouped));
}

#[test]
fn codes_phones_dates_and_other_things_stay_text() {
    text("007");
    text("0905 123 456");
    text("00421905123456");
    text("+421905123456");
    text("+5");
    text("421 905 123");
    text("1234567890123456");
    text("0,1234567890123456");
    is("123456789012345", "123456789012345");
    text("50 %");
    text("50%");
    text("12 EUR");
    text("€12");
    text("12.5.2026");
    text("2026-01-02");
    text("(5)");
    text("[5]");
    text("5 / 6");
    text("SK31 1200 0000 1987");
    text("=1+1");
}

#[test]
fn an_ambiguous_separator_needs_the_column_to_tell() {
    text("1,234");
    text("1.234");
    // The other cells show the comma as the decimal one.
    assert_eq!(column(&["1,234", "12,50"])[0].as_deref(), Some("1.234"));
    assert_eq!(column(&["1.234", "12,50"])[0].as_deref(), Some("1234"));
    assert_eq!(column(&["1,234", "12.50"])[0].as_deref(), Some("1234"));
    // Grouping tells too.
    assert_eq!(column(&["1,234", "1.234.567"])[0].as_deref(), Some("1.234"));
    // Cells that contradict each other tell nothing; each certain one stays a number.
    assert_eq!(
        column(&["1,234", "1,5", "2.5"]),
        [None, Some("1.5".into()), Some("2.5".into())]
    );
    // Two ambiguous cells do not decide each other.
    assert_eq!(column(&["1,234", "5,678"]), [None, None]);
}

#[test]
fn spaced_groups_are_amounts_only_with_evidence() {
    // Phone numbers: all of one length.
    assert_eq!(column(&["421 905 123", "421 911 456"]), [None, None]);
    // A decimal part in the column.
    assert_eq!(
        column(&["1 250", "3,50"]),
        [Some("1250".into()), Some("3.50".into())]
    );
    // Groupings of different lengths.
    assert_eq!(
        column(&["1 250", "12 500"]),
        [Some("1250".into()), Some("12500".into())]
    );
    // Small numbers have nothing to group; an extension beside a phone number is no evidence.
    assert_eq!(
        column(&["950", "1 250"]),
        [Some("950".into()), Some("1250".into())]
    );
    assert_eq!(column(&["421 905 123", "112"]), [None, Some("112".into())]);
}

#[test]
fn a_number_knows_how_long_it_is_shown() {
    let Parsed::Number { number, .. } = parse("-1 234 567,50") else {
        panic!();
    };
    assert_eq!(number.shown_len(), "-1 234 567,50".len());
    assert_eq!(number.written(','), "-1234567,50");
}
