//! What the independent review of #234 and #235 found: files PDFium reads another way than was thought.

use lopdf::xref::XrefEntry;

use super::misread_tests::*;
use super::names_tests::{NEW, in_editor, sign, unclear};
use super::review_tests::cr;
use super::review2_tests::Encrypted;
use super::tests::*;
use crate::pdf::annot::Access;
use crate::pdf::signature::load;

/// `(number, place, generation)`
type Row = (u32, usize, u16);

/// A classic table with these rows and its end, to be put after `data`; `shift`: how many bytes before it do not
/// count.
fn table(data: &[u8], shift: usize, rows: &[Row], trailer: &str) -> Vec<u8> {
    let rows = rows
        .iter()
        .map(|(number, at, generation)| format!("{number} 1\n{at:010} {generation:05} n \n"));
    let start = data.len() - shift;
    let rows = rows.collect::<String>();
    let text = format!("xref\n{rows}trailer\n<</Size 200{trailer}>>\nstartxref\n{start}\n%%EOF\n");
    text.into_bytes()
}

/// The place `startxref` names.
fn start_of(data: &[u8]) -> usize {
    let tail = String::from_utf8_lossy(&data[data.len() - 40..]).into_owned();
    let start = tail.split_whitespace().rev().nth(1).unwrap();
    start.parse().unwrap()
}

/// An update of the object `number` alone.
fn rewritten(e: &Encrypted, base: &[u8], number: u32, header: &str, body: &str) -> Vec<u8> {
    let mut data = base.to_vec();
    let row = (number, data.len(), 0);
    data.extend(format!("{header}\n{body}\nendobj\n").bytes());
    let trailer = format!("{}/Prev {}", e.trailer, start_of(base));
    let end = table(&data, 0, &[row], &trailer);
    data.extend(end);
    data
}

#[test]
fn a_signed_field_with_an_odd_number_in_its_header_is_lost() {
    let e = Encrypted::new("");
    let lock = e.lock(&format!("/Fields[{}]", e.hex(7, b"name")));
    let named = e.field(&e.hex(9, b"name"), b"old");
    let base = e.signed(&[(7, &lock), (9, &named)]);
    assert!(locked(&rewritten(&e, &base, 7, "7 0 obj", &lock)));
    for header in [
        "7. 0 obj",
        "7 0. obj",
        "7 -0 obj",
        "7.5 0 obj",
        "7-1 0 obj",
        "7 99999999999 obj",
        "7 1 obj",
    ] {
        let data = rewritten(&e, &base, 7, header, &lock);
        if let Some(count) = signatures_in_pdfium(&data) {
            assert_eq!(count, 1, "{header}");
        }
        unclear(&data);
    }
    // Also the row of another number: PDFium may make the table anew.
    let base = e.signed(&[(9, &named)]);
    unclear(&rewritten(&e, &base, 20, "7. 0 obj", &lock));
}

/// The signed field in an object stream whose list says `7.` or `+7`, or whose own generation is not 0.
#[test]
fn an_object_stream_with_an_odd_list_is_not_overlooked() {
    let e = Encrypted::new("");
    let named = e.field(&e.hex(9, b"name"), b"old");
    let base = e.signed(&[(9, &named)]);
    let lock = e
        .lock("/Fields[(name)]")
        .replace(&e.hex(7, b"Sig1"), "(Sig1)");
    let made = |list: &str, generation: u8| {
        let mut data = base.clone();
        let of_70 = data.len();
        let content = e.cipher(70, format!("{list}{lock}").as_bytes());
        let (first, length) = (list.len(), content.len());
        let head = format!(
            "70 {generation} obj\n<</Type/ObjStm/N 1/First {first}/Length {length}>>\nstream\n"
        );
        data.extend(head.bytes());
        data.extend(content);
        data.extend(b"\nendstream\nendobj\n");
        let of_90 = data.len();
        let mut rows = Vec::new();
        for (kind, place, last) in [(2, 70, 0), (1, of_70, generation), (1, of_90, 0)] {
            rows.push(kind);
            rows.extend((place as u32).to_be_bytes());
            rows.push(last);
        }
        let head = format!(
            "90 0 obj\n<</Type/XRef/W[1 4 1]/Index[7 1 70 1 90 1]/Size 200{}/Prev {}/Length {}>>\nstream\n",
            e.trailer,
            start_of(&base),
            rows.len()
        );
        data.extend(head.bytes());
        data.extend(rows);
        let end = format!("\nendstream\nendobj\nstartxref\n{of_90}\n%%EOF\n");
        data.extend(end.bytes());
        data
    };
    assert!(locked(&made("7 0 ", 0)));
    for list in ["7. 0 ", "+7 0 ", "7-1 0 ", "7 0. "] {
        let data = made(list, 0);
        let doc = load(&data, None).unwrap().doc;
        // (lopdf knows the sign.)
        if doc.has_object((7, 0)) {
            assert!(locked(&data), "{list}");
            continue;
        }
        if let Some(count) = signatures_in_pdfium(&data) {
            assert_eq!(count, 1, "{list}");
        }
        unclear(&data);
    }
    unclear(&made("7 0 ", 1));
}

/// The rows of a file.
fn rows_of(data: &[u8]) -> Vec<Row> {
    let doc = load(data, None).unwrap().doc;
    let entries = doc.reference_table.entries.iter();
    let rows = entries.filter_map(|(number, entry)| match entry {
        XrefEntry::Normal { offset, generation } => Some((*number, *offset as usize, *generation)),
        _ => None,
    });
    rows.collect()
}

/// A complete table that does not name the one before it, and that PDFium throws away: it takes the
/// encryption from any trailer of the file then.
#[test]
fn a_trailer_nobody_names_encrypts_the_file_too() {
    let e = Encrypted::new("");
    let name = letter(&e);
    let base = with_lock(&e, &name);
    let rows = rows_of(&base);
    let place = |number: u32| rows.iter().find(|r| r.0 == number).unwrap().1;
    let with = |rows: &[Row]| [&base[..], &table(&base, 0, rows, PLAIN)].concat();
    // The lowest number is not where the table says.
    let first = [&[(0, place(10), 0)], &rows[..]].concat();
    // The catalog is only at the place of another number.
    let mut catalog = rows.clone();
    catalog.iter_mut().find(|r| r.0 == 1).unwrap().1 = 0;
    catalog.push((40, place(1), 0));
    let catalog_elsewhere = catalog.clone();
    for rows in [first, catalog] {
        let data = with(&rows);
        if let Some(names) = in_pdfium(&data) {
            assert_eq!(names, [std::str::from_utf8(&name).unwrap()]);
        }
        undecrypted(&data);
    }
    // The table leaves the dictionary of the encryption out as well: PDFium finds it all the same.
    let mut without = catalog_elsewhere;
    without.retain(|r| r.0 != 12);
    let data = with(&without);
    if let Some(names) = in_pdfium(&data) {
        assert_eq!(names, [std::str::from_utf8(&name).unwrap()]);
    }
    undecrypted(&data);
    // By this table there is no page, which is why PDFium makes another one.
    let mut data = base.clone();
    let of_2 = data.len();
    data.extend(b"2 0 obj\n<</Type/Pages/Kids[]/Count 0>>\nendobj\n");
    let mut empty = rows.clone();
    empty.iter_mut().find(|r| r.0 == 2).unwrap().1 = of_2;
    let end = table(&data, 0, &empty, PLAIN);
    data.extend(end);
    undecrypted(&data);
    // A signed file with such a table that was never encrypted.
    let plain = prepared(&[(20, "null")]);
    let odd = [&[(0, 9, 0)], &rows_of(&plain)[..]].concat();
    let data = [&plain[..], &table(&plain, 0, &odd, PLAIN)].concat();
    assert_eq!(in_editor(&data), (None, Access::Full));
    assert!(sign(&data, NEW).is_ok());
}

/// `%PDF` and line feeds before the file, so that all places PDFium counts are others. The section it finds by
/// `startxref` is not the one lopdf finds.
#[test]
fn a_section_that_only_pdfium_finds_is_not_taken_for_the_table() {
    let e = Encrypted::new("");
    let name = letter(&e);
    let base = with_lock(&e, &name);
    let decoy = "xref\n0 1\n0000000000 65535 f \ntrailer\n<</Size 1/Root 1 0 R>>\n";
    let shift = decoy.len();
    let before = format!("{:\n<shift$}", "%PDF");
    let mut data = [before.as_bytes(), &base, decoy.as_bytes()].concat();
    let trailer = format!("{PLAIN}/Prev {}", start_of(&base));
    let place = rows_of(&base).iter().find(|r| r.0 == 10).unwrap().1;
    let end = table(&data, shift, &[(10, place, 0)], &trailer);
    data.extend(end);
    assert_eq!(&data[start_of(&data)..][..shift], decoy.as_bytes());
    if let Some(names) = in_pdfium(&data) {
        assert_eq!(names, [std::str::from_utf8(&name).unwrap()]);
    }
    undecrypted(&data);
}

/// Two whole files one after the other, with the same signature and only one with a lock. Every signed gap is
/// listed and nothing is lost.
#[test]
fn a_file_with_two_beginnings_is_unclear() {
    let e = Encrypted::new("");
    let encrypted = |rule: &str, name: &[u8]| {
        e.signed(&[(7, &e.lock(rule)), (9, &e.field(&e.hex(9, name), b"old"))])
    };
    let rule = |name: &[u8]| format!("/Fields[{}]", e.hex(7, name));
    let plain = |name: &str| {
        let lock = "/Lock<</Type/SigFieldLock/Action/Include/Fields[(aaaa)]>>";
        let field7 = format!(
            "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1)/V 8 0 R/Rect[72 600 272 650]/P 3 0 R{lock}>>"
        );
        let text = field("").replace("(name)", &format!("({name})"));
        cr(prepared(&[(7, &field7), (9, &text)]))
    };
    for (first, second) in [
        (
            encrypted(&rule(b"aaaa"), b"aaaa"),
            encrypted(&rule(b"aaaa"), b"bbbb"),
        ),
        (plain("aaaa"), plain("bbbb")),
    ] {
        assert_eq!(first.len(), second.len());
        assert!(locked(&first));
        assert_eq!(in_editor(&second), (None, Access::Full));
        let mut data = first;
        data[4] = b'_';
        data.extend(&second);
        if let Some(names) = in_pdfium(&data) {
            assert_eq!(names, ["aaaa"]);
        }
        unclear(&data);
    }
}
