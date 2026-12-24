//! Tests of the number and date formats (#78).

use super::*;

fn number(decimals: usize, separators: u8, negative: u8, currency: &str, prepend: bool) -> Format {
    Format::Number(NumberFormat {
        decimals,
        separators,
        negative,
        currency: currency.into(),
        prepend,
    })
}

fn show(value: f64, format: &Format) -> (String, bool) {
    let Format::Number(number) = format else {
        panic!("not a number format");
    };
    format_number(value, number)
}

#[test]
fn numbers_are_read_with_one_mark_and_no_groups() {
    for (text, value) in [
        ("0", 0.0),
        ("12", 12.0),
        ("-12.5", -12.5),
        ("+3,25", 3.25),
        (".5", 0.5),
        ("7.", 7.0),
        (" 8 ", 8.0),
    ] {
        assert_eq!(number_of(text), Some(value), "{text}");
    }
    for text in [
        "", " ", "-", ".", "1,234.5", "1.2.3", "12a", "1 000", "1e3", "inf", "nan",
    ] {
        assert_eq!(number_of(text), None, "{text}");
    }
}

#[test]
fn numbers_are_written_with_the_separators_of_the_style() {
    for (style, text) in [
        (0, "1,234,567.50"),
        (1, "1234567.50"),
        (2, "1.234.567,50"),
        (3, "1234567,50"),
        (4, "1'234'567.50"),
    ] {
        assert_eq!(show(1_234_567.5, &number(2, style, 0, "", false)).0, text);
    }
    assert_eq!(show(100.0, &number(0, 0, 0, "", false)).0, "100");
    assert_eq!(show(1000.0, &number(0, 0, 0, "", false)).0, "1,000");
}

#[test]
fn negative_numbers_and_the_currency() {
    let money = |negative, prepend| number(2, 0, negative, "$", prepend);
    assert_eq!(show(-1.0, &money(0, true)), ("-$1.00".into(), false));
    assert_eq!(show(-1.0, &money(0, false)), ("-1.00$".into(), false));
    assert_eq!(show(-1.0, &money(1, true)), ("$1.00".into(), true));
    assert_eq!(show(-1.0, &money(2, true)), ("($1.00)".into(), false));
    assert_eq!(show(-1.0, &money(3, false)), ("(1.00$)".into(), true));
    assert_eq!(show(1.0, &money(3, false)), ("1.00$".into(), false));
    assert_eq!(show(5.0, &number(2, 3, 0, " €", false)).0, "5,00 €");
    // No negative zero.
    assert_eq!(show(-0.001, &money(2, true)), ("$0.00".into(), false));
}

#[test]
fn halves_are_rounded_away_from_zero_as_the_decimals_say() {
    let two = number(2, 1, 0, "", false);
    for (value, text) in [
        (2.675, "2.68"),
        (0.125, "0.13"),
        (-0.125, "-0.13"),
        (9.999, "10.00"),
        (0.004, "0.00"),
        (1e-9, "0.00"),
    ] {
        assert_eq!(show(value, &two).0, text, "{value}");
    }
    assert_eq!(show(0.5, &number(0, 1, 0, "", false)).0, "1");
    assert_eq!(show(99.5, &number(0, 1, 0, "", false)).0, "100");
}

fn date(text: &str, from: &str, to: &str) -> Option<String> {
    format_date(parse_date(text, from)?, to)
}

#[test]
fn dates_are_read_by_the_order_of_the_tokens() {
    for (text, pattern, to, result) in [
        ("1.5.2024", "dd.mm.yyyy", "dd.mm.yyyy", "01.05.2024"),
        ("1/5/2024", "dd.mm.yyyy", "yyyy-mm-dd", "2024-05-01"),
        ("24/12/26", "dd/mm/yy", "d mmmm yyyy", "24 December 2026"),
        ("12/31/49", "m/d/yy", "yyyy", "2049"),
        ("12/31/50", "m/d/yy", "yyyy", "1950"),
        ("20240229", "yyyymmdd", "dd.mm.yyyy", "29.02.2024"),
        ("3 May 2024", "d mmmm yyyy", "mmm d, yy", "May 3, 24"),
        ("Thu, 24 Dec 2026", "ddd, d mmm yyyy", "dddd", "Thursday"),
        (
            "2024-01-02 3:04 pm",
            "yyyy-mm-dd h:MM tt",
            "HH:MM:ss",
            "15:04:00",
        ),
        ("0:05", "H:MM", "h:MM t", "12:05 a"),
        ("23:59:58", "HH:MM:ss", "hh tt", "11 pm"),
        ("5/2024", "mm/yyyy", "d.m.yy", "1.5.24"),
        ("1.2.2024", "d mmmm yyyy", "d mmmm yyyy", "1 February 2024"),
    ] {
        assert_eq!(date(text, pattern, to).as_deref(), Some(result), "{text}");
    }
    for (text, pattern) in [
        ("29.2.2023", "dd.mm.yyyy"),
        ("31.4.2024", "dd.mm.yyyy"),
        ("1.13.2024", "dd.mm.yyyy"),
        ("0.1.2024", "dd.mm.yyyy"),
        ("1.1", "dd.mm.yyyy"),
        ("1.1.2024.5", "dd.mm.yyyy"),
        ("1.1.2024x", "dd.mm.yyyy"),
        ("1.1.202", "dd.mm.yyyy"),
        ("100.1.2024", "dd.mm.yyyy"),
        ("May 2024", "mm/yyyy"),
        ("13:00 pm", "h:MM tt"),
        ("24:00", "HH:MM"),
        ("", "dd.mm.yyyy"),
    ] {
        assert_eq!(parse_date(text, pattern), None, "{text} {pattern}");
    }
}

#[test]
fn only_the_tokens_of_acrobat_make_a_date_format() {
    for pattern in [
        "d.m.yyyy",
        "dd/mm/yy",
        "mmmm d, yyyy",
        "HH:MM:ss",
        "h:MM tt",
        "dddd",
    ] {
        assert!(date_format_is_known(pattern), "{pattern}");
    }
    for pattern in [
        "",
        "--",
        "dd.mm.yyy",
        "d of m",
        "DD.MM",
        "dd\\mm",
        "2024",
        "ddddd",
        "hhh",
        "Y",
    ] {
        assert!(!date_format_is_known(pattern), "{pattern}");
    }
}

#[test]
fn what_may_be_typed() {
    let point = number(2, 0, 0, "", false);
    let comma = number(2, 2, 0, "", false);
    for text in ["", "1", "-1.5", "+.5", "3."] {
        assert!(accepts(text, &point), "{text}");
    }
    for text in ["1,5", "1,000.5", "a", "-", ".", " 1", "1 "] {
        assert!(!accepts(text, &point), "{text}");
    }
    assert!(accepts("1,5", &comma) && accepts("1.5", &comma));
    assert!(!accepts("1.000,5", &comma));
    let date = Format::Date("dd.mm.yyyy".into());
    assert!(accepts("", &date) && accepts("1.2.2024", &date));
    assert!(!accepts("tomorrow", &date) && !accepts("30.2.2024", &date));
}
