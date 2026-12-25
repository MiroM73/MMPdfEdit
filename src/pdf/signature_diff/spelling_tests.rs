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
    // (The value, both lists and every entry.)
    assert_eq!(differ(5000), (false, 5000 - 1003));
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

// --- the review of #230 -----------------------------------------------------------------------------

/// A form with many values in short streams, each filled in with a new one.
#[test]
fn many_values_in_streams_are_filled_in() {
    let numbers = 0..60u32;
    let ids = |from: u32| -> String {
        numbers
            .clone()
            .map(|n| format!("{} 0 R ", from + n))
            .collect()
    };
    let form = format!("<</Fields[7 0 R {}]/SigFlags 3>>", ids(100));
    let list = crate::pdf::signature::tests::page(&format!("7 0 R {}", ids(100)));
    let named = |n: u32, value: u32| {
        let more = format!("/V {value} 0 R/AP<</N {} 0 R>>/F 4", 300 + n);
        field(&more).replace("(name)", &format!("(f{n})"))
    };
    let mut before = vec![(3, list), (6, form), (9, "null".to_owned())];
    let mut after = Vec::new();
    for n in numbers.clone() {
        before.push((100 + n, named(n, 200 + n)));
        before.push((200 + n, stream("", &format!("old {n}"))));
        before.push((300 + n, look(9)));
        after.push((100 + n, named(n, 500 + n)));
        after.push((500 + n, stream("", &format!("new {n}"))));
        after.push((300 + n, look(100)));
    }
    let short = |all: &[(u32, String)]| -> Vec<u8> {
        let all: Vec<(u32, &str)> = all.iter().map(|(n, b)| (*n, b.as_str())).collect();
        prepared(&all)
    };
    let update: Vec<(u32, &str)> = after.iter().map(|(n, b)| (*n, b.as_str())).collect();
    allowed_as(&later(&short(&before), &update), &[FormFill]);
}

/// What unpacking costs is paid: what comes out, what goes in, and all of it when it goes wrong.
#[test]
fn streams_that_are_unpacked_again_and_again_have_a_bound() {
    use lopdf::{Document, Object, Stream, dictionary};
    const MOST: usize = (1 << 20) / 16;
    let steps = |filter: Object, content: Vec<u8>, times: usize, left: usize| {
        let mut doc = Document::new();
        let id = doc.add_object(Stream::new(dictionary! { "Filter" => filter }, content));
        let list = Object::Array(vec![id.into(); times]);
        let mut values = Values {
            before: &doc,
            after: &doc,
            left,
        };
        assert!(!values.differ(&list, &list));
        left - values.left
    };
    let flate = || Object::Name(b"FlateDecode".to_vec());
    let plenty = 1_000_000_000;
    let long = zip(&vec![b'a'; (1 << 20) - 9]);
    assert!(steps(flate(), long.clone(), 2, plenty) > 3 * MOST);
    assert_eq!(steps(flate(), long, 5000, 5_000_000), 5_000_000);
    // Too long, and not packed at all.
    assert!(steps(flate(), zip(&vec![b'a'; 2 << 20]), 2, plenty) >= 2 * MOST);
    let picture = Object::Name(b"DCTDecode".to_vec());
    assert!(steps(picture, b"nothing".to_vec(), 2, plenty) >= 2 * MOST);
    // Long in the middle, and long before.
    let hex = || Object::Name(b"ASCIIHexDecode".to_vec());
    let blanks = vec![b' '; 1 << 19];
    assert!(steps(vec![flate(), hex()].into(), zip(&blanks), 2, plenty) > 2 * MOST);
    assert!(steps(hex(), blanks.clone(), 2, plenty) > MOST);
    // Rows that are not complete are left out.
    let mut doc = Document::new();
    let parms = dictionary! { "Predictor" => 12, "Columns" => 1 << 21 };
    let dict = dictionary! { "Filter" => flate(), "DecodeParms" => parms };
    let id = doc.add_object(Stream::new(dict, zip(&blanks)));
    let mut values = Values {
        before: &doc,
        after: &doc,
        left: plenty,
    };
    values.differ(&id.into(), &id.into());
    assert!(plenty - values.left > 2 * MOST);
    // A short one costs little.
    assert!(steps(flate(), zip(b"one"), 2, plenty) < 200);
}

/// A list of one entry shows that entry, and null is no entry.
#[test]
fn a_list_of_one_entry_and_null_entries_are_no_other_value() {
    let objects = [
        (20, "(one)"),
        (21, "[20 0 R]"),
        (22, "null"),
        (23, "[(two)]"),
    ];
    let same = |before: &str, after: &str| {
        same(before, after, &objects);
        same_again(after, before, &objects);
    };
    fn same_again(before: &str, after: &str, objects: &[(u32, &str)]) {
        refused(&exchanged(before, after, objects).1);
    }
    same("(one)", "[(one)]");
    same("(one)", "[<FEFF006F006E0065>]");
    same("(one)", " 21 0 R");
    same("[(one)]", "[[20 0 R]]");
    same("(one)", "[(one)null]");
    same("[(one)(two)]", "[(one)(two)null 22 0 R 59 0 R]");
    same("[(one)(two)]", "[(one)[(two)]]");
    same("<</A(one)>>", "<</A(one)/B null/C 22 0 R>>");
    let other = |before: &str, after: &str| other(before, after, &objects);
    other("(one)", "[(two)]");
    other("(one)", " 23 0 R");
    other("(one)", "[(one)(two)]");
    other("(one)", "[null(one)]");
    other("[(one)(two)]", "[(one)null(two)]");
    other("<</A(one)>>", "<</A(one)/B(two)>>");
    other("<</A(one)/B(two)>>", "<</A(one)>>");
    // These stay other values, as documented.
    other("(one)", "/one");
    other("(1)", " 1");
    other("()", "[]");
    let nothing = field("/AP<</N 30 0 R>>/F 4");
    for empty in ["()", "[]"] {
        let base = prepared(&[(9, &nothing), (30, &look(9))]);
        let update = later(&base, &[(9, &shown(empty)), (30, &look(200))]);
        allowed_as(&update, &[FormFill]);
    }
}

#[test]
fn the_language_is_left_out_after_every_mark() {
    let spelled = [
        "(ab)",
        "<EFBBBF1B656E1B6162>",
        "<EFBBBF611B656E55531B62>",
        "<FEFF001B0065006E001B00610062>",
        "<FFFE1B0065006E001B0061006200>",
    ];
    for after in &spelled[1..] {
        same(spelled[0], after, &[]);
        other("(abc)", after, &[]);
    }
}

/// Every list that is opened and every reference that is followed is a step.
#[test]
fn lists_and_references_around_a_value_are_paid() {
    use lopdf::{Document, Object};
    let mut doc = Document::new();
    let mut at = Object::string_literal("a");
    for _ in 0..7 {
        for _ in 0..7 {
            at = doc.add_object(at).into();
        }
        at = Object::Array(vec![at]);
    }
    let steps = |object: &Object, other: &Object, left: usize| {
        let mut values = Values {
            before: &doc,
            after: &doc,
            left,
        };
        let differ = values.differ(object, other);
        (differ, left - values.left)
    };
    // One for the value, and on both sides 7 lists with 7 references each, some of them looked at twice.
    let (differ, one) = steps(&at, &at, 1_000_000);
    assert!(!differ && one > 2 * 7 * 8, "{one}");
    let other = Object::string_literal("b");
    let (differ, all) = steps(&at, &other, 1_000_000);
    assert!(differ && all > 7 * 8);
    // Too few steps: it is not told to be another value.
    assert_eq!(steps(&at, &other, all), (true, all));
    assert_eq!(steps(&at, &other, all - 1), (false, all - 1));
    // Many times the same one.
    let many = Object::Array(vec![at.clone(); 1000]);
    assert!(steps(&many, &many, 10_000_000).1 > 1000 * one);
    assert_eq!(steps(&many, &many, 5000), (false, 5000));
    // A long name.
    let name = Object::Name(vec![b'n'; 16_000]);
    assert!(steps(&name, &name, 1_000_000).1 > 2000);
}
