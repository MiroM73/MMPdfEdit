//! False alarms that are none any more (#215). Next to every harmless file is what a forger could
//! make of the same opening; where the pages can be told apart, PDFium draws them.

use super::ChangeKind::*;
use super::strict_tests::*;
use super::tests::*;
use lopdf::{Object, Permissions};

use crate::pdf::edit::sign_encrypted_tests::{Cipher, state as encryption};
use crate::pdf::signature::load;
use crate::pdf::signature::tests::{page, revise, signed};
use crate::sigverify::{Later, SigReport, verify_bytes};

const LIST: &str = "7 0 R 9 0 R";

/// PDFium draws something else than for the signed file. (Without the library nothing is said.)
#[track_caller]
pub(super) fn shows_another_page(signed: &[u8], forged: &[u8]) {
    if let (Some(before), Some(after)) = (drawn(signed), drawn(forged)) {
        assert!(before != after, "the forgery shows nothing");
    }
}

#[track_caller]
fn shows_the_same_page(a: &[u8], b: &[u8]) {
    assert!(drawn(a) == drawn(b), "PDFium draws another page");
}

pub(super) fn replaced(data: &[u8], old: &str, new: &[u8]) -> Vec<u8> {
    let at = data.windows(old.len()).rposition(|w| w == old.as_bytes());
    let at = at.unwrap_or_else(|| panic!("{old}"));
    [&data[..at], new, &data[at + old.len()..]].concat()
}

// --- tables and streams of cross-references one after the other -----------------------------------

/// An update with a classic table that counts all objects of the files here.
fn by_table(data: &[u8], objects: &[(u32, &str)]) -> Vec<u8> {
    revise(data, |b| {
        for (number, body) in objects {
            b.obj(*number, body);
        }
        b.finish(1, 200, Some(10));
    })
}

pub(super) fn packed_signed() -> Vec<u8> {
    let black = stream("", BLACK);
    let small = stream("", "0 g 100 100 30 30 re f");
    packed_base(
        &[(4, &small), (40, &black)],
        &[packed(80, &[(3, &page(LIST)), (60, "<</A 1>>")])],
    )
}

/// The same page and form in a file with classic tables only.
pub(super) fn plain_signed() -> Vec<u8> {
    let small = stream("", "0 g 100 100 30 30 re f");
    prepared(&[(4, &small), (40, &stream("", BLACK))])
}

#[test]
fn a_classic_table_may_follow_a_stream_and_the_other_way_round() {
    let filled = |value: &str| field(&format!("/V({value})"));
    // What PDFium draws of the file must be the new value, as with one kind of table.
    let harmless = |data: &[u8], value: &str| {
        allowed_as(data, &[FormFill]);
        let usual = by_table(&plain_signed(), &[(9, &filled(value))]);
        shows_the_same_page(&usual, data);
    };
    // A table after a stream, a stream after that, and a table once more.
    let one = by_table(&packed_signed(), &[(9, &filled("new"))]);
    harmless(&one, "new");
    let two = packed_later(&one, &[], &[packed(81, &[(9, &filled("newer"))])], 91);
    harmless(&two, "newer");
    let three = by_table(&two, &[(9, &filled("newest")), (3, &page(LIST))]);
    harmless(&three, "newest");
    // A stream after a table.
    let one = packed_later(&plain_signed(), &[(9, &filled("new"))], &[], 91);
    harmless(&one, "new");
    let two = packed_later(
        &plain_signed(),
        &[],
        &[packed(81, &[(9, &filled("new"))])],
        91,
    );
    harmless(&two, "new");
    harmless(&by_table(&two, &[(9, &filled("newer"))]), "newer");
}

#[test]
fn a_page_exchanged_by_the_other_kind_of_table_is_seen() {
    let filled = field("/V(new)");
    let forged = page(LIST).replace("4 0 R", "40 0 R");
    let packed_file = packed_signed();
    let plain_file = plain_signed();
    let by_stream =
        |data: &[u8], page: &str| packed_later(data, &[], &[packed(81, &[(3, page)])], 91);
    let with_table = |data: &[u8], page: &str| by_table(data, &[(3, page)]);
    // The page itself, by a table over an object stream and by an object stream over a table.
    for forgery in [
        with_table(&packed_file, &forged),
        by_stream(&plain_file, &forged),
    ] {
        refused(&forgery);
        let base = if forgery.starts_with(&packed_file) {
            &packed_file
        } else {
            &plain_file
        };
        shows_another_page(base, &forgery);
        // Hidden again by a second table: PDFium never takes an object back that a classic table
        // frees, and lopdf does.
        let freed = freeing(&forgery, &[3], &[(9, &filled)]);
        stopped(&freed);
    }
    // The newest table has the page as it was signed. PDFium shows that one, but the revision in between
    // does not explain what it left behind.
    let back = with_table(&by_stream(&plain_file, &forged), &page(LIST));
    refused(&back);
    shows_the_same_page(&plain_file, &back);
    // An entry with a higher generation in between makes PDFium keep the older object.
    let mut raised = with_table(&packed_file, &forged);
    let entry = raised.windows(10).rposition(|w| w == b" 00000 n \n");
    raised[entry.unwrap() + 5] = b'1';
    let kept = with_table(&raised, &page(LIST));
    stopped(&kept);
    shows_another_page(&packed_file, &kept);
    // A table and a stream of one revision.
    let both = replaced(
        &by_table(&packed_file, &[(9, &filled)]),
        "/Root 1 0 R",
        b"/Root 1 0 R/XRefStm 20",
    );
    stopped(&both);
    // The object stream itself is written over, by a table that says nothing of the page.
    let other = packed(80, &[(3, &forged), (60, "<</A 1>>")]);
    let body = stream(
        &format!("/Type/ObjStm/N 2/First {}", other.list.len()),
        &format!("{}{}", other.list, other.body),
    );
    let forgery = by_table(&packed_file, &[(80, &body), (9, &filled)]);
    stopped(&forgery);
    shows_another_page(&packed_file, &forgery);
    // A table that says there are fewer objects: PDFium leaves out what is in the object stream 80.
    // (It finds no page then and does not open the file.)
    stopped(&later(&packed_file, &[(9, &filled)]));
}

/// An update with a classic table that frees some objects.
fn freeing(data: &[u8], freed: &[u32], objects: &[(u32, &str)]) -> Vec<u8> {
    let update = by_table(data, objects);
    let table = update.windows(6).rposition(|w| w == b"\nxref\n").unwrap() + 6;
    let mut entries = String::new();
    for number in freed {
        entries += &format!("{number} 1\n0000000000 00001 f \n");
    }
    [&update[..table], entries.as_bytes(), &update[table..]].concat()
}

/// PDFium takes what the newest trailer lacks from the older ones. Encryption switched on in between
/// makes it "decrypt" the signed page.
#[test]
fn a_trailer_in_between_must_not_encrypt_the_file() {
    let small = stream("", "0 g 100 100 30 30 re f");
    let base = prepared(&[(4, &small)]);
    let id = b"0123456789abcdef".to_vec();
    let mut doc = load(&base, None).unwrap().doc;
    doc.trailer.set("ID", vec![Object::string_literal(id)]);
    let state = encryption(&doc, Cipher::Rc4Short, "", Permissions::all());
    // (As hex, `later` takes text.)
    let mut text = String::from("<<");
    for (key, value) in state.encode().unwrap().iter() {
        let value = match value {
            Object::Name(n) => format!("/{}", String::from_utf8_lossy(n)),
            Object::Integer(n) => format!(" {n}"),
            Object::String(s, _) => {
                let hex: String = s.iter().map(|b| format!("{b:02X}")).collect();
                format!("<{hex}>")
            }
            other => panic!("{other:?}"),
        };
        text += &format!("/{}{value}", String::from_utf8_lossy(key));
    }
    let handler = text + ">>";
    let id = "/ID[(0123456789abcdef)(0123456789abcdef)]";
    let once = later(&base, &[(9, &field("/V(a)")), (50, &handler)]);
    let once = replaced(
        &once,
        "/Root 1 0 R",
        format!("/Root 1 0 R/Encrypt 50 0 R{id}").as_bytes(),
    );
    let forgery = later(&once, &[(9, &field("/V(b)"))]);
    stopped(&forgery);
    shows_another_page(&base, &forgery);
}

// --- a CR in a text --------------------------------------------------------------------------------

/// `later` with the character `\u{1}` in the objects written as a CR.
fn with_cr(data: &[u8], objects: &[(u32, &str)]) -> Vec<u8> {
    let mut update = later(data, objects);
    for byte in &mut update[data.len()..] {
        if *byte == 1 {
            *byte = b'\r';
        }
    }
    update
}

#[test]
fn a_new_object_may_hold_a_cr_in_a_text() {
    let list = page("7 0 R 9 0 R 11 0 R");
    let comment = note("/Contents(a\u{1}b)/AP<</N 12 0 R>>");
    let base = signed();
    let data = with_cr(&base, &[(3, &list), (11, &comment), (12, FORM)]);
    allowed_as(&data, &[Comment]);
    // In an object stream, too.
    let base = packed_signed();
    let body = comment.replace('\u{1}', "\r");
    let new = [(3, &*list), (11, &*body)];
    let data = packed_later(&base, &[(12, FORM)], &[packed(81, &new)], 91);
    allowed_as(&data, &[Comment]);
    // An encrypted file: the bytes of any text are arbitrary.
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/signatures/signed_encrypted.pdf"
    );
    let base = std::fs::read(path).unwrap();
    let list = page("7 0 R 11 0 R");
    let id = "/ID[<000102030405060708090A0B0C0D0E0F><000102030405060708090A0B0C0D0E0F>]";
    let update = |text: &str, id: &str| {
        let comment = note(&format!("/Contents({text})"));
        let data = with_cr(&base, &[(3, &list), (11, &comment)]);
        let trailer = format!("/Root 1 0 R/Encrypt 9 0 R{id}");
        replaced(&data, "/Root 1 0 R/Info 10 0 R", trailer.as_bytes())
    };
    allowed_as(&update("0123456789\u{1}abcde", id), &[Comment]);
    // The key is made of the identifier, so there it matters how it is read.
    let raw = id.replacen("<000102030405060708090A0B0C0D0E0F>", "(\\0\r)", 1);
    let r = verify_bytes(&update("a", &raw), None).unwrap();
    let fine = |s: &SigReport| !matches!(s.later, Later::NotExamined | Later::NotAllowed);
    assert!(!r.signatures.iter().any(fine), "{r:?}");
}

/// lopdf reads the CR as LF, so a signed object with another text would seem to be the same.
#[test]
fn a_changed_text_does_not_hide_behind_a_cr() {
    // The two grey values of an indexed colour are a text: 10 is not 13.
    let resources = "/Font<</F1 5 0 R>>";
    let shown = page(LIST).replace(resources, &format!("{resources}/ColorSpace<</C 12 0 R>>"));
    let content = stream("", "/C cs 0 sc 100 100 300 300 re f");
    let space = |text: &str| format!("[/Indexed/DeviceGray 1({text})]");
    let base = prepared(&[(3, &shown), (4, &content), (12, &space("\\n\\n"))]);
    let forgery = with_cr(&base, &[(12, &space("\u{1}\u{1}"))]);
    not_examined(&forgery);
    shows_another_page(&base, &forgery);
    // The same as a dictionary; a new object that is a part of the page; a text on its own.
    let comment = note("/Contents(\\n)");
    let list = page("7 0 R 9 0 R 11 0 R");
    let base = prepared(&[(3, &list), (11, &comment)]);
    not_examined(&with_cr(&base, &[(11, &note("/Contents(\u{1})"))]));
    let text = field("/V 14 0 R");
    stopped(&with_cr(&signed(), &[(9, &text), (14, "(a\u{1}b)")]));
    // The title: a new information that seems to be the old one.
    let info = |title: &str| format!("<</Title({title})>>");
    let base = prepared(&[(10, &info("a\\nb"))]);
    let other = revise(&base, |b| {
        b.obj(11, &info("a\u{1}b"));
        b.finish(1, 60, Some(11));
    });
    let other: Vec<u8> = other
        .iter()
        .map(|b| if *b == 1 { b'\r' } else { *b })
        .collect();
    not_examined(&other);
    // A continued line means the same for both.
    let continued = note("/Contents(a\\\u{1}b)");
    allowed_as(
        &with_cr(&signed(), &[(3, &list), (11, &continued)]),
        &[Comment],
    );
}

/// The name of a field decides whether a lock covers it. Here it is `č`, U+010D.
#[test]
fn a_locked_name_does_not_hide_behind_a_cr() {
    let locking = "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1)/V 8 0 R/Rect[72 600 272 650]\
        /P 3 0 R/F 132/Lock<</Type/SigFieldLock/Action/Include/Fields[(\\376\\377\\001\\015)]>>>>";
    let base = prepared(&[(7, locking)]);
    let form = "<</Fields[7 0 R 9 0 R 11 0 R]/SigFlags 3>>";
    let list = page("7 0 R 9 0 R 11 0 R");
    let new = |name: &str| {
        format!("<</Type/Annot/Subtype/Widget/FT/Sig/T {name}/Rect[9 9 99 99]/P 3 0 R>>")
    };
    let add = |field: &str, more: &str| {
        let objects = [(3, &*list), (6, form), (11, field), (12, more)];
        with_cr(&base, &objects)
    };
    allowed_as(&add(&new("(free)"), "null"), &[Signature]);
    refused(&add(&new("(\\376\\377\\001\\r)"), "null"));
    refused(&add(&new("(\\376\\377\\001\u{1})"), "null"));
    refused(&add(&new("12 0 R"), "(\\376\\377\\001\u{1})"));
}

// --- white space before a table --------------------------------------------------------------------

/// `data` with `space` before its last table; `startxref` names the place before it.
fn space_before_the_table(data: &[u8], space: &[u8]) -> Vec<u8> {
    let at = data.windows(6).rposition(|w| w == b"\nxref\n").unwrap() + 1;
    let tail = String::from_utf8_lossy(&data[at..]).into_owned();
    let start = format!("startxref\n{at}\n");
    assert!(tail.contains(&start));
    [&data[..at], space, &data[at..]].concat()
}

#[test]
fn white_space_may_come_before_a_table() {
    let filled = later(&plain_signed(), &[(9, &field("/V(new)"))]);
    for space in [&b"\n"[..], b"\r\n", b" \0\t\x0c ", &[b' '; 40]] {
        let data = space_before_the_table(&filled, space);
        allowed_as(&data, &[FormFill]);
        shows_the_same_page(&filled, &data);
        // Followed by another revision, whose `/Prev` names the same place.
        let more = later(&data, &[(9, &field("/V(newer)"))]);
        allowed_as(&more, &[FormFill]);
        let usual = later(&filled, &[(9, &field("/V(newer)"))]);
        shows_the_same_page(&usual, &more);
    }
    // Nothing else, and nothing hidden there. 0x80 is white space for PDFium only.
    let forged = page(LIST).replace("4 0 R", "40 0 R");
    let hidden = format!("3 0 obj\n{forged}\nendobj\n");
    for odd in [&b"x "[..], b"\x80", b"1 ", b"\x0b", hidden.as_bytes()] {
        stopped(&space_before_the_table(&filled, odd));
    }
    // Two tables near one another: lopdf takes the next one when a place is a little wrong.
    let first = later(&plain_signed(), &[(3, &forged)]);
    let at = first.windows(6).rposition(|w| w == b"\nxref\n").unwrap() + 1;
    let table = String::from_utf8_lossy(&first[at..]).into_owned();
    let table = &table[..table.find("startxref").unwrap()];
    let two = later(&first, &[(3, &page(LIST))]);
    let two = replaced(&two, "\nxref\n", format!("\n{table}xref\n").as_bytes());
    stopped(&two);
}

// --- many saves -----------------------------------------------------------------------------------

/// The field filled in again in `saves` saves, each with a look of its own, on top of `objects`.
fn filled_again(base: &[u8], saves: u32) -> Vec<u8> {
    let mut data = base.to_vec();
    for i in 0..saves {
        let look = 200_000 + i;
        let value = field(&format!("/V(v{i})/AP<</N {look} 0 R>>"));
        data = later(&data, &[(9, &value), (look, FORM)]);
    }
    data
}

/// A form of a few MB that was saved again and again (it was "not examined" from about the 18th save on).
#[test]
fn many_saves_of_a_large_form_are_examined() {
    let heavy = stream("", &"0 g ".repeat(125_000));
    let streams: Vec<(u32, &str)> = (100..107).map(|n| (n, heavy.as_str())).collect();
    let base = prepared(&streams);
    let data = filled_again(&base, 40);
    allowed_as(&data, &[FormFill]);
    // One save of them that did something else is found.
    let drawn = page(LIST).replace("4 0 R", "100 0 R");
    let forged = [(3, &*drawn), (300_000, "<<>>")];
    let odd = later(&filled_again(&base, 20), &forged);
    let look = 300_001;
    let value = field(&format!("/V(z)/AP<</N {look} 0 R>>"));
    refused(&later(&odd, &[(3, &page(LIST)), (9, &value), (look, FORM)]));
}

/// Measures the check of a file that was filled in many times (run with `--release --ignored
/// --nocapture`).
#[test]
#[ignore = "a measurement"]
fn time_of_many_saves() {
    let heavy = stream("", &"0 g ".repeat(125_000));
    let many: Vec<(u32, String)> = (100..60_100)
        .map(|n| (n, format!("<</A {n}/B[1 2 3]/C(text {n})>>")))
        .collect();
    let many: Vec<(u32, &str)> = many.iter().map(|(n, b)| (*n, b.as_str())).collect();
    let streams: Vec<(u32, &str)> = (100..107).map(|n| (n, heavy.as_str())).collect();
    for (name, objects) in [
        ("small", &[][..]),
        ("streams", &streams),
        ("objects", &many),
    ] {
        let base = prepared(objects);
        for saves in [1, 50, 200] {
            let data = filled_again(&base, saves);
            let start = std::time::Instant::now();
            let r = report(&data);
            println!(
                "{name} {} bytes, {saves} saves: {:?} {:?}",
                data.len(),
                start.elapsed(),
                r.later
            );
        }
    }
}
