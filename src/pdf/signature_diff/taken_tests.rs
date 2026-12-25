//! Files in which lopdf and PDFium take different objects for the signed field (#236), with and without
//! encryption.

use super::misread_tests::*;
use super::names_tests::{NEW, in_editor, sign, unclear};
use super::relaxed_tests::replaced;
use super::review2_tests::Encrypted;
use super::strict_tests::{packed, packed_base, packed_later};
use super::tests::*;
use crate::pdf::annot::Access;
use crate::pdf::signature::load;
use crate::pdf::signature::tests::page;

const LOCK: &str = "/Lock<</Type/SigFieldLock/Action/Include/Fields[(name)]>>";

fn sig(more: &str) -> String {
    format!(
        "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1)/V 8 0 R/Rect[72 600 272 650]/P 3 0 R/F 132{more}>>"
    )
}

/// A signed file whose field 7 locks the field 9, and the field 7 without the lock.
struct Case {
    base: Vec<u8>,
    free: String,
    locked: String,
    trailer: String,
}

/// Without encryption and with it. `more`: other objects of the base.
fn cases(more: &[(u32, &str)]) -> [Case; 2] {
    let made = |base, free, locked, trailer| Case {
        base,
        free,
        locked,
        trailer,
    };
    let locked = sig(LOCK);
    let plain = prepared(&[&[(7, &*locked)], more].concat());
    let e = Encrypted::new("");
    let secret = e.lock(&format!("/Fields[{}]", e.hex(7, b"name")));
    let named = e.field(&e.hex(9, b"name"), b"old");
    let base = e.signed(&[&[(7, &*secret), (9, &*named)], more].concat());
    let free = format!("{}>>", &secret[..secret.find("/Lock").unwrap()]);
    [
        made(plain, sig(""), locked, PLAIN.to_owned()),
        made(base, free, secret, e.trailer),
    ]
}

fn start_of(data: &[u8]) -> usize {
    let tail = String::from_utf8_lossy(&data[data.len() - 40..]).into_owned();
    let start = tail.split_whitespace().rev().nth(1).unwrap();
    start.parse().unwrap()
}

/// An update: what is written, and the rows `(number, index of what is written, or a free row)` as text.
fn update(case: &Case, written: &[&str], rows: &[(u32, Option<usize>)]) -> Vec<u8> {
    let mut data = case.base.clone();
    let places: Vec<usize> = written
        .iter()
        .map(|text| {
            let at = data.len();
            data.extend(format!("{text}\n").bytes());
            at
        })
        .collect();
    let rows = rows.iter().map(|(number, place)| match place {
        Some(index) => format!("{number} 1\n{:010} 00000 n \n", places[*index]),
        None => format!("{number} 1\n0000000000 65535 f \n"),
    });
    let rows = rows.collect::<String>();
    let start = data.len();
    let prev = start_of(&case.base);
    let end = format!(
        "xref\n{rows}trailer\n<</Size 200{}/Prev {prev}>>\nstartxref\n{start}\n%%EOF\n",
        case.trailer
    );
    data.extend(end.bytes());
    data
}

/// PDFium still finds the signature.
#[track_caller]
fn signed_for_pdfium(data: &[u8]) {
    if let Some(count) = signatures_in_pdfium(data) {
        assert_eq!(count, 1);
    }
}

#[test]
fn a_copy_by_the_row_of_another_number_opens_nothing() {
    for case in cases(&[]) {
        assert!(locked(&case.base));
        let copy = format!("7 0 obj\n{}\nendobj", case.free);
        // An update of the row itself is what every program takes.
        let own = update(&case, &[&copy], &[(7, Some(0))]);
        assert_eq!(in_editor(&own), (None, Access::Full));
        for header in [
            "7 0 obj",
            "7 0obj",
            "%a\n7%b\n0 obj",
            "7 1 obj",
            "007 0 obj",
        ] {
            let copy = copy.replace("7 0 obj", header);
            let data = update(&case, &[&copy], &[(20, Some(0))]);
            signed_for_pdfium(&data);
            let doc = load(&data, None).unwrap().doc;
            if header == "7 0 obj" {
                assert!(doc.get_dictionary((7, 0)).unwrap().get(b"Lock").is_err());
            }
            if doc.objects.range((7, 0)..=(7, 9)).count() == 1 && locked(&data) {
                // (lopdf does not read this header in an encrypted file.)
                continue;
            }
            unclear(&data);
        }
        // In a text of another object.
        let text = format!("21 0 obj\n<</X(\n{copy}\n)>>\nendobj");
        let mut data = update(&case, &[&text], &[(20, Some(0))]);
        let at = data.windows(9).rposition(|w| w == b"\n7 0 obj\n").unwrap() + 1;
        let row = at - "21 0 obj\n<</X(\n".len();
        data = replaced(&data, &format!("{row:010}"), format!("{at:010}").as_bytes());
        signed_for_pdfium(&data);
        unclear(&data);
        // The copy lies before the signed one, which is written again with a row of its own.
        let real = format!("7 0 obj\n{}\nendobj", case.locked);
        let data = update(&case, &[&copy, &real], &[(7, Some(1)), (20, Some(0))]);
        signed_for_pdfium(&data);
        unclear(&data);
    }
}

#[test]
fn two_rows_for_one_object_lock_nothing_more() {
    for case in cases(&[]) {
        let copy = format!("7 0 obj\n{}\nendobj", case.locked);
        let data = update(&case, &[&copy], &[(7, Some(0)), (20, Some(0))]);
        // (A row for another number is unclear in an encrypted file already.)
        match load(&data, None).unwrap().doc.encryption_state {
            None => assert!(locked(&data)),
            Some(_) => unclear(&data),
        }
    }
}

#[test]
fn a_freed_field_is_still_locked() {
    for case in cases(&[]) {
        let data = update(&case, &[], &[(7, None)]);
        signed_for_pdfium(&data);
        assert!(!load(&data, None).unwrap().doc.has_object((7, 0)));
        unclear(&data);
        // Together with a copy.
        let copy = format!("7 0 obj\n{}\nendobj", case.free);
        let data = update(&case, &[&copy], &[(7, None), (20, Some(0))]);
        signed_for_pdfium(&data);
        unclear(&data);
        // A table that `table.rs` does not read, and PDFium does.
        let data = update(
            &case,
            &["20 0 obj\nnull\nendobj"],
            &[(20, Some(0)), (7, None)],
        );
        signed_for_pdfium(&data);
        unclear(&data);
    }
}

/// Lists and texts of the lock, the form and the names that are objects of their own.
#[test]
fn a_freed_part_of_the_form_is_not_overlooked() {
    let name = field("").replace("/T(name)", "/T 14 0 R");
    let lock = sig("/Lock 14 0 R");
    let list = "<</Fields 14 0 R/SigFlags 3>>";
    let rule = "<</Type/SigFieldLock/Action/All>>";
    for objects in [
        [(9, &*name), (14, "(name)"), (7, &sig(LOCK))],
        [(7, &*lock), (14, rule), (20, "null")],
        [(6, list), (14, "[7 0 R 9 0 R]"), (7, &sig(LOCK))],
    ] {
        let case = Case {
            base: prepared(&objects),
            free: String::new(),
            locked: String::new(),
            trailer: PLAIN.to_owned(),
        };
        assert_ne!(in_editor(&case.base).0, None);
        unclear(&update(&case, &[], &[(14, None)]));
    }
}

#[test]
fn ordinary_freed_objects_lock_nothing() {
    let list = page("7 0 R 9 0 R 13 0 R");
    let note = note("");
    // The comment 13 is freed and still listed, 14 is not used, 15 is a part of the structure, 5 is a font.
    let catalog = format!("<<{CATALOG}/StructTreeRoot 15 0 R>>");
    let more = [
        (1, &*catalog),
        (3, &*list),
        (13, &*note),
        (14, "<</FT/Sig/T(x)>>"),
        (15, "<</Type/StructTreeRoot>>"),
    ];
    let e = Encrypted::new("");
    let other = e.field(&e.hex(9, b"name"), b"old");
    let bases = [
        (prepared(&more), PLAIN.to_owned()),
        (
            e.signed(&[&more[..], &[(9, &other)]].concat()),
            e.trailer.clone(),
        ),
    ];
    for (base, trailer) in bases {
        let case = Case {
            base,
            free: String::new(),
            locked: String::new(),
            trailer,
        };
        assert_eq!(in_editor(&case.base), (None, Access::Full));
        let data = update(&case, &[], &[(5, None), (13, None), (14, None), (15, None)]);
        assert_eq!(in_editor(&data), (None, Access::Full));
        assert!(sign(&data, NEW).is_ok());
    }
}

/// The third case: no encryption, and a header lopdf does not know.
#[test]
fn an_odd_header_in_a_plain_file_is_not_overlooked() {
    let [case, _] = cases(&[]);
    for header in ["7 1 obj", "7. 0 obj", "7 -0 obj", "7 99999999999 obj"] {
        let real = format!("{header}\n{}\nendobj", case.locked);
        let data = update(&case, &[&real], &[(7, Some(0))]);
        signed_for_pdfium(&data);
        unclear(&data);
    }
    // An object nobody uses.
    let base = Case {
        base: prepared(&[]),
        ..case
    };
    let data = update(&base, &["20. 0 obj\n<<>>\nendobj"], &[(20, Some(0))]);
    assert_eq!(in_editor(&data), (None, Access::Full));
}

#[test]
fn files_without_a_signature_are_as_before() {
    for case in cases(&[]) {
        let base = replaced(&case.base, "/ByteRange", b"/ByteRangX");
        let base = replaced(&base, "/Type/Sig", b"/Type/Sog");
        let base = replaced(&base, "/V 8 0 R", b"        ");
        let case = Case { base, ..case };
        let free = case.free.replace("/V 8 0 R", "");
        let copy = format!("7 0 obj\n{free}\nendobj");
        for rows in [&[(20, Some(0))][..], &[(7, None)]] {
            let data = update(&case, &[&copy], rows);
            assert_eq!(in_editor(&data), (None, Access::Full), "{rows:?}");
        }
    }
}

/// A row with a higher generation in between: PDFium keeps the object of that row.
#[test]
fn an_object_with_a_higher_generation_stays_for_pdfium() {
    let [case, _] = cases(&[]);
    let real = format!("7 0 obj\n{}\nendobj", case.locked);
    let once = update(&case, &[&real], &[(7, Some(0))]);
    let at = once.windows(10).rposition(|w| w == b" 00000 n \n");
    let mut once = once;
    once[at.unwrap() + 5] = b'1';
    let copy = format!("7 0 obj\n{}\nendobj", case.free);
    let data = update(&Case { base: once, ..case }, &[&copy], &[(7, Some(0))]);
    signed_for_pdfium(&data);
    unclear(&data);
}

/// lopdf takes the last object of a number from the list, PDFium the one at the place the table says.
#[test]
fn a_number_twice_in_an_object_stream_is_unclear() {
    let (real, copy) = (sig(LOCK), sig(""));
    let base = packed_base(&[(7, &real)], &[packed(80, &[(60, "<<>>")])]);
    assert!(locked(&base));
    let good = packed_later(&base, &[], &[packed(81, &[(7, &copy)])], 91);
    assert_eq!(in_editor(&good), (None, Access::Full));
    let mut twice = packed(81, &[(7, &*real), (7, &*copy)]);
    twice.members = vec![7];
    let data = packed_later(&base, &[], &[twice], 91);
    signed_for_pdfium(&data);
    unclear(&data);
}

/// An object stream has an older copy, and lopdf cannot read the newer object.
#[test]
fn an_older_copy_in_an_object_stream_does_not_stand_in() {
    let (real, copy) = (sig(LOCK), sig(""));
    let base = packed_base(&[], &[packed(80, &[(7, &copy)])]);
    assert_eq!(in_editor(&base), (None, Access::Full));
    let good = packed_later(&base, &[(7, &real)], &[], 91);
    assert!(locked(&good));
    for body in [
        real.replace("/F 132", "/F 132 ]"),
        real.replace("/F 132", "/F --132"),
    ] {
        let data = packed_later(&base, &[(7, &body)], &[], 91);
        signed_for_pdfium(&data);
        unclear(&data);
    }
}

/// lopdf keeps `7 1 obj` next to the older member `7 0`, and `7 0 R` is the member.
#[test]
fn an_older_member_does_not_stand_in_for_another_generation() {
    let base = packed_base(&[], &[packed(80, &[(7, &sig(""))])]);
    let [case, _] = cases(&[]);
    let real = format!("7 1 obj\n{}\nendobj", case.locked);
    let data = update(&Case { base, ..case }, &[&real], &[(7, Some(0))]);
    let data = replaced(&data, " 00000 n ", b" 00001 n ");
    let doc = load(&data, None).unwrap().doc;
    assert!(doc.has_object((7, 0)) && doc.has_object((7, 1)));
    signed_for_pdfium(&data);
    unclear(&data);
}

#[test]
fn a_member_lopdf_does_not_find_in_the_list_is_not_overlooked() {
    let base = packed_base(&[], &[packed(80, &[(60, "<<>>")])]);
    let mut odd = packed(81, &[(7, &sig(LOCK))]);
    assert!(locked(&packed_later(
        &base,
        &[],
        &[packed(81, &[(7, &sig(LOCK))])],
        91
    )));
    odd.list = odd.list.replacen("7 ", "7. ", 1);
    let data = packed_later(&base, &[], &[odd], 91);
    assert!(!load(&data, None).unwrap().doc.has_object((7, 0)));
    signed_for_pdfium(&data);
    unclear(&data);
}
