//! [`operations`] reads an ordinary content as lopdf reads a whole one.

use super::*;

fn same(content: &[u8]) {
    let whole = Content::decode(content).map(|content| content.operations);
    let one_by_one: lopdf::Result<Vec<Operation>> = operations(content).collect();
    let text = String::from_utf8_lossy(&content[..content.len().min(80)]).into_owned();
    match (whole, one_by_one) {
        (Ok(a), Ok(b)) => assert_eq!(format!("{a:?}"), format!("{b:?}"), "{text}"),
        (Err(_), Err(_)) => {}
        (a, b) => panic!("{text}: {:?} {:?}", a.is_ok(), b.is_ok()),
    }
}

#[test]
fn ordinary_contents() {
    same(b"");
    same(b"q 1 0 0 1 10.5 -20 cm /Im Do Q % a comment\nBT /F1 12 Tf [(a\\)b)-20<4142>]TJ ET");
    same(b"/OC /x BDC << /A true /B null /C [/d (e) false] >> DP EMC");
    same(b"q BI /W 2 /H 1 /CS /G /BPC 8 ID ab EI Q");
    same(b"q BI /W 2 /H 1 /CS /G /BPC 8 /Meta 12 0 R ID ab EI Q");
    same(b"0 0 1 1re f 1 0 0RG true");
    // What ends the reading, and what cannot be read.
    same(b"q ] Q");
    same(b"q BI /W 2 ID");
}

/// Operators written right after their numbers are each counted by itself.
#[test]
fn many_operators_without_blanks_before_them() {
    let content = "1 0 0 1 0 0cm\n0 0m 1 1l S\n".repeat(100_000);
    let all: lopdf::Result<Vec<Operation>> = operations(content.as_bytes()).collect();
    assert_eq!(all.unwrap().len(), 400_000);
}

/// A long list of one operator, as of a whole line of letters placed one by one.
#[test]
fn a_long_list_is_read() {
    let content = format!("[{}] TJ", "(a)-10.5 ".repeat(20_000));
    same(content.as_bytes());
    assert_eq!(operations(content.as_bytes()).count(), 1);
}
