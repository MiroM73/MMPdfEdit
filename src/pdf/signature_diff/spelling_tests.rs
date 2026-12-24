//! The same value written in another way is not a new one (#230): the look of the field must not be written
//! over with it. PDFium draws the forgeries.

use super::ChangeKind::*;
use super::relaxed_tests::shows_another_page;
use super::review_tests::cr;
use super::review2_tests::Encrypted;
use super::strict_tests::*;
use super::tests::*;
use super::value::Values;
use super::work_tests::zip;
use crate::pdf::signature::load;

fn look(size: u32) -> String {
    let content = format!("0 g 0 0 {size} 50 re f");
    stream("/Type/XObject/Subtype/Form/BBox[0 0 200 50]", &content)
}

fn shown(value: &str) -> String {
    field(&format!("/V{value}/AP<</N 30 0 R>>/F 4"))
}

/// The signed file, and the one with another value and another look in the place of the old one.
fn exchanged(before: &str, after: &str, objects: &[(u32, &str)]) -> (Vec<u8>, Vec<u8>) {
    let (old, now) = (look(9), look(200));
    let was = shown(before);
    let mut all = vec![(9, &*was), (30, &old)];
    all.extend(objects);
    let base = cr(prepared(&all));
    let update = later(&base, &[(9, &shown(after)), (30, &now)]);
    (base, update)
}

#[track_caller]
fn same(before: &str, after: &str, objects: &[(u32, &str)]) {
    let (base, update) = exchanged(before, after, objects);
    refused(&update);
    shows_another_page(&base, &update);
}

#[track_caller]
fn other(before: &str, after: &str, objects: &[(u32, &str)]) {
    allowed_as(&exchanged(before, after, objects).1, &[FormFill]);
}

#[test]
fn a_text_in_another_encoding_is_the_same_value() {
    let spelled = [
        "(ab\\344)",
        "<6162E4>",
        "<FEFF0061006200E4>",
        "<EFBBBF6162C3A4>",
        "<FFFE61006200E400>",
        // (With the language in between.)
        "<FEFF0061001B0064006500440045001B006200E4>",
    ];
    for before in spelled {
        for after in spelled {
            same(before, after, &[]);
        }
        other(before, "(ab)", &[]);
        other(before, "<FEFF00610062010D>", &[]);
        other("(ab)", before, &[]);
    }
}

#[test]
fn a_list_of_other_objects_with_the_same_texts_is_the_same_value() {
    let objects = [
        (20, "(one)"),
        (21, "(two)"),
        (22, "<FEFF006F006E0065>"),
        (23, "(two)"),
        (24, "[20 0 R 21 0 R]"),
        (25, "[22 0 R 23 0 R]"),
        (26, "(three)"),
    ];
    let same = |before: &str, after: &str| same(before, after, &objects);
    let other = |before: &str, after: &str| other(before, after, &objects);
    same("[20 0 R 21 0 R]", "[22 0 R 23 0 R]");
    same("[20 0 R 21 0 R]", "[(one)(two)]");
    same("[(one)(two)]", " 25 0 R");
    same(" 24 0 R", " 25 0 R");
    same(" 20 0 R", " 22 0 R");
    same(" 20 0 R", "(one)");
    other("[20 0 R 21 0 R]", "[20 0 R 26 0 R]");
    other("[20 0 R 21 0 R]", "[20 0 R]");
    other(" 24 0 R", "[22 0 R 26 0 R]");
    other(" 24 0 R", "(one)");
}

#[test]
fn a_text_in_a_stream_is_a_text() {
    let packed = |text: &str| {
        let hex: String = zip(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect();
        stream("/Filter[/ASCIIHexDecode/FlateDecode]", &format!("{hex}>"))
    };
    let (plain, small, wide) = (stream("", "one"), packed("one"), packed("other"));
    let long = packed(&"a".repeat(2 << 20));
    let longer = packed(&"a".repeat(3 << 20));
    let objects = [
        (20, &*plain),
        (21, &*small),
        (22, &*wide),
        (23, &*long),
        (24, &*longer),
    ];
    for (before, after) in [
        ("(one)", " 20 0 R"),
        (" 20 0 R", " 21 0 R"),
        (" 21 0 R", "(one)"),
    ] {
        same(before, after, &objects);
    }
    other(" 20 0 R", " 22 0 R", &objects);
    other("(one)", " 22 0 R", &objects);
    // Too long to be compared: nobody knows.
    same(" 23 0 R", " 24 0 R", &objects);
}

/// Buttons and numbers, and what does not end.
#[test]
fn other_values_are_compared_as_they_are() {
    other("/Off", "/Yes", &[]);
    other("(1)", "(2)", &[]);
    same(" 1", " 1.0", &[]);
    other(" 1", " 2", &[]);
    let loops = [
        (20, "[20 0 R]"),
        (21, "[21 0 R]"),
        (22, "[[22 0 R](a)]"),
        (23, "[[23 0 R](b)]"),
    ];
    same(" 20 0 R", " 21 0 R", &loops);
    other(" 22 0 R", " 23 0 R", &loops);
}

/// The object is the same one, and its text is another one: that is a change of its own.
#[test]
fn a_value_written_over_in_its_place_is_still_refused() {
    let base = prepared(&[(9, &shown(" 20 0 R")), (20, "(one)"), (30, &look(9))]);
    refused(&later(&base, &[(20, "(two)"), (30, &look(200))]));
}

/// `\u{10a}` and `\u{10d}` in a list: for lopdf another text, for PDFium the same.
#[test]
fn a_cr_in_a_list_that_is_compared_is_not_examined() {
    let text = |last: &str| format!("(\\376\\377\\001{last})");
    let (good, raw, other) = (text("\\015"), text("\u{1}"), text("\\012"));
    let update = |second: &str, before: &str, after: &str| {
        exchanged(before, after, &[(20, &good), (21, second)]).1
    };
    refused(&update(&good, "[20 0 R]", "[21 0 R]"));
    allowed_as(&update(&other, "[20 0 R]", "[21 0 R]"), &[FormFill]);
    not_examined(&update(&raw, "[20 0 R]", "[21 0 R]"));
    // The same objects in another order.
    let turned = ("[20 0 R 21 0 R]", "[21 0 R 20 0 R]");
    refused(&update(&good, turned.0, turned.1));
    not_examined(&update(&raw, turned.0, turned.1));
}

#[test]
fn the_same_value_in_an_encrypted_file_is_the_same() {
    let e = Encrypted::new("");
    let named = |value: &[u8]| {
        let field = e.field(&e.hex(9, b"name"), value);
        field.replace("/P 3 0 R", "/P 3 0 R/AP<</N 30 0 R>>/F 4")
    };
    let base = e.signed(&[(9, &named(b"one")), (30, &look(9))]);
    let update = |value: &[u8]| e.later(&base, &[(9, &named(value)), (30, &look(200))]);
    allowed_as(&update(b"two"), &[FormFill]);
    refused(&update(b"\xFE\xFF\0o\0n\0e"));
}

/// Entries that come along with a value (#215) do not come along with the same one.
#[test]
fn nothing_comes_along_with_the_same_value() {
    let base = prepared(&[(9, &field("/V(one)"))]);
    let update = |value: &str| later(&base, &[(9, &field(&format!("/V{value}/F 4")))]);
    allowed_as(&update("(two)"), &[FormFill]);
    refused(&update("<FEFF006F006E0065>"));
}

/// Two long lists for many fields end.
#[test]
fn the_work_has_a_bound() {
    let list = format!("[{}]", "(a)".repeat(1000));
    let data = prepared(&[(20, &list), (21, &list)]);
    let doc = load(&data, None).unwrap().doc;
    let (before, after) = (&doc.objects[&(20, 0)], &doc.objects[&(21, 0)]);
    let differ = |left: usize| {
        let mut values = Values {
            before: &doc,
            after: &doc,
            left,
        };
        (values.differ(before, after), values.left)
    };
    assert_eq!(differ(5000), (false, 5000 - 1001));
    assert_eq!(differ(100), (false, 0));
    // A list of the list of the list ...
    let wide = (40..48).map(|n| (n, format!("[{}]", format!("{} 0 R ", n + 1).repeat(50))));
    let mut wide: Vec<(u32, String)> = wide.collect();
    wide.push((48, "(a)".into()));
    let wide: Vec<(u32, &str)> = wide.iter().map(|(n, b)| (*n, b.as_str())).collect();
    let doc = load(&prepared(&wide), None).unwrap().doc;
    let mut values = Values {
        before: &doc,
        after: &doc,
        left: 100_000,
    };
    assert!(!values.differ(&doc.objects[&(40, 0)], &doc.objects[&(40, 0)]));
    assert_eq!(values.left, 0);
}
