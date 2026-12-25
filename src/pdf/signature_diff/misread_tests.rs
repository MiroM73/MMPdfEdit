//! Encrypted files in which lopdf does not see a lock that PDFium shows: an update without `/Encrypt` (#235).

use pdfium_render::prelude::*;

use super::Source;
use super::names_tests::{EMPTY, NEW, in_editor, sign, unclear, with_empty};
use super::relaxed_tests::replaced;
use super::review_tests::cr;
use super::review2_tests::Encrypted;
use super::tests::*;
use crate::pdf::annot::{Access, Annot};
use crate::pdf::edit::EditSession;
use crate::pdf::edit::sign::{SignError, places};
use crate::pdf::field_lock::{Blocked, DocumentLocks};
use crate::pdf::pdfium::{PdfiumBackend, lock_engine, shared};
use crate::pdf::signature::load;

/// The names of the text fields on the first page as PDFium reads them; `None` without PDFium.
fn in_pdfium(data: &[u8]) -> Option<Vec<String>> {
    let _engine = lock_engine();
    PdfiumBackend::load().ok()?;
    let doc = shared().load_pdf_from_byte_slice(data, None).unwrap();
    let page = doc.pages().get(0).unwrap();
    let fields = page.annotations().iter().filter_map(|a| {
        let field = a.as_form_field()?;
        (field.field_type() == PdfFormFieldType::Text).then(|| field.name().unwrap_or_default())
    });
    Some(fields.collect())
}

fn locked(data: &[u8]) -> bool {
    matches!(in_editor(data), (Some(Blocked::Field { .. }), Access::View))
}

/// The file as if it had never been signed; every place stays.
fn unsigned(data: &[u8]) -> Vec<u8> {
    let data = replaced(data, "/V 8 0 R", b"        ");
    let data = replaced(&data, "/ByteRange", b"/ByteRangX");
    replaced(&data, "/Type/Sig", b"/Type/Sog")
}

/// The tables of an update.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Table {
    Classic,
    Stream,
    Hybrid,
}

const TABLES: [Table; 3] = [Table::Classic, Table::Stream, Table::Hybrid];
const PLAIN: &str = "/Root 1 0 R";

/// An update that writes the unused object 20. `trailer`: that of the newest section, `second`: that of the
/// stream a hybrid table names.
fn updated(base: &[u8], table: Table, trailer: &str, second: &str) -> Vec<u8> {
    let tail = String::from_utf8_lossy(&base[base.len() - 40..]).into_owned();
    let prev = tail.split_whitespace().rev().nth(1).unwrap();
    let prev = format!("/Size 200/Prev {prev}");
    let mut data = base.to_vec();
    let of_20 = data.len();
    data.extend(b"20 0 obj\nnull\nendobj\n");
    let of_90 = data.len();
    let mut start = of_90;
    if table != Table::Classic {
        let mut rows = Vec::new();
        for place in [of_20, of_90] {
            rows.push(1);
            rows.extend((place as u32).to_be_bytes());
            rows.push(0);
        }
        let own = if table == Table::Stream {
            trailer
        } else {
            second
        };
        let head = format!(
            "90 0 obj\n<</Type/XRef/W[1 4 1]/Index[20 1 90 1]{own}{prev}/Length {}>>\nstream\n",
            rows.len()
        );
        data.extend(head.bytes());
        data.extend(rows);
        data.extend(b"\nendstream\nendobj\n");
    }
    if table != Table::Stream {
        start = data.len();
        let hybrid = match table {
            Table::Hybrid => format!("/XRefStm {of_90}"),
            _ => String::new(),
        };
        let text =
            format!("xref\n20 1\n{of_20:010} 00000 n \ntrailer\n<<{trailer}{prev}{hybrid}>>\n");
        data.extend(text.bytes());
    }
    data.extend(format!("startxref\n{start}\n%%EOF\n").bytes());
    data
}

/// A name of one letter that is a letter or a digit when it is encrypted for the objects 7 and 9, each time
/// another one: names nobody would call unclear.
fn letter(e: &Encrypted) -> Vec<u8> {
    let own = |object: u32, letter: u8| e.cipher(object, &[letter])[0];
    let fits = |b: &u8| {
        let (lock, field) = (own(7, *b), own(9, *b));
        lock != field && lock.is_ascii_alphanumeric() && field.is_ascii_alphanumeric()
    };
    let found = (b'0'..=b'z').filter(u8::is_ascii_alphanumeric).find(fits);
    vec![found.expect("a letter")]
}

/// A signed file with a lock for the field 9.
fn with_lock(e: &Encrypted, name: &[u8]) -> Vec<u8> {
    let lock = e.lock(&format!("/Fields[{}]", e.hex(7, name)));
    e.signed(&[(7, &lock), (9, &e.field(&e.hex(9, name), b"old"))])
}

#[test]
fn an_update_without_the_encryption_opens_no_locked_field() {
    let e = Encrypted::new("");
    let name = letter(&e);
    let base = with_lock(&e, &name);
    assert!(locked(&base));
    let expected = String::from_utf8(name).unwrap();
    for table in TABLES {
        let same = updated(&base, table, &e.trailer, &e.trailer);
        assert!(locked(&same), "{table:?}");
        for trailer in [PLAIN, &e.trailer.replace("/Encrypt 12 0 R", "")] {
            let data = updated(&base, table, trailer, trailer);
            // PDFium still decrypts it.
            if let Some(names) = in_pdfium(&data) {
                assert_eq!(names, [&*expected], "{table:?}");
            }
            unclear(&data);
            // Also with another update after it.
            unclear(&updated(&data, table, trailer, trailer));
        }
    }
}

/// The dictionary of the encryption in the trailer itself: lopdf does not know it.
#[test]
fn an_encryption_that_is_no_object_is_not_overlooked() {
    let e = Encrypted::new("");
    let name = letter(&e);
    let direct = e
        .trailer
        .replace("/Encrypt 12 0 R", &format!("/Encrypt{}", e.handler));
    let base = replaced(
        &with_lock(&e, &name),
        "/Encrypt 12 0 R",
        format!("/Encrypt{}", e.handler).as_bytes(),
    );
    let expected = String::from_utf8(name).unwrap();
    for table in TABLES {
        let newest = updated(&base, table, &direct, &direct);
        if let Some(names) = in_pdfium(&newest) {
            assert_eq!(names, [&*expected], "{table:?}");
        }
        // Then it reads no object at all: there is nothing to edit or sign.
        assert_eq!(places(&newest, None).unwrap_err(), SignError::Encryption);
        let session = EditSession::load(newest.clone(), None);
        assert!(session.is_ok_and(|s| s.annotations().is_empty()));
        let doc = load(&newest, None).unwrap().doc;
        let locks = DocumentLocks::read_from(&Source::new(&doc, &newest));
        assert_eq!(locks.new_field(), Some(Blocked::Unclear));
        // In an older trailer it is the same as an object.
        let data = updated(&base, table, PLAIN, PLAIN);
        if let Some(names) = in_pdfium(&data) {
            assert_eq!(names, [&*expected], "{table:?}");
        }
        unclear(&data);
    }
}

/// Only the second table of an update names the encryption.
#[test]
fn the_trailer_of_a_second_table_counts() {
    let e = Encrypted::new("");
    let name = letter(&e);
    let base = replaced(&with_lock(&e, &name), "/Encrypt 12 0 R", b"");
    let data = updated(&base, Table::Hybrid, PLAIN, &e.trailer);
    if let Some(names) = in_pdfium(&data) {
        assert_eq!(names, [String::from_utf8(name).unwrap()]);
    }
    unclear(&data);
}

#[test]
fn an_empty_signature_field_is_neither_signed_nor_taken_out() {
    let e = Encrypted::new("");
    let removable = |data: &[u8]| {
        let session = EditSession::load(data.to_vec(), None).unwrap();
        let mut found = session.annotations().into_iter();
        found.any(|l| matches!(l.annot, Annot::EmptySignature(_)))
    };
    let base = with_empty(&e, &[], &format!("/T{}", e.hex(13, b"Sig2")));
    assert!(sign(&base, EMPTY).is_ok());
    let update = updated(&base, Table::Classic, PLAIN, PLAIN);
    let found = places(&update, None).unwrap();
    assert!(!found.fields.is_empty());
    for field in found.fields {
        assert_eq!(field.locked, Some(Blocked::Unclear));
    }
    let refused = sign(&update, EMPTY).unwrap_err();
    assert_eq!(refused, SignError::Locked(Blocked::Unclear));
    let unsigned = unsigned(&base);
    assert!(removable(&unsigned));
    assert!(!removable(&updated(
        &unsigned,
        Table::Classic,
        PLAIN,
        PLAIN
    )));
}

/// Files that were never encrypted, one of them with the word in a text.
#[test]
fn a_file_without_encryption_is_as_before() {
    let lock = |name: &str| {
        format!(
            "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1)/V 8 0 R/Rect[72 600 272 650]/P 3 0 R/F 132\
             /Lock<</Type/SigFieldLock/Action/Include/Fields[({name})]>>>>"
        )
    };
    let made = |name: &str| {
        cr(prepared(&[
            (7, &lock(name)),
            (14, "(/Encrypt 12 0 R)"),
            (20, "null"),
        ]))
    };
    for table in TABLES {
        let twice = |base: &[u8]| {
            let once = updated(base, table, PLAIN, PLAIN);
            updated(&once, table, PLAIN, PLAIN)
        };
        assert!(locked(&twice(&made("name"))), "{table:?}");
        let free = twice(&made("other"));
        assert_eq!(in_editor(&free), (None, Access::Full), "{table:?}");
        assert!(sign(&free, NEW).is_ok());
    }
}

/// A damaged file is not taken for an encrypted one, unless the word is there and a signature too.
#[test]
fn a_damaged_file_is_unclear_only_with_the_name_of_the_encryption() {
    let damaged = |data: &[u8]| {
        let at = data.windows(9).rposition(|w| w == b"startxref").unwrap();
        [&data[..at], b"startxref\n7\n%%EOF\n"].concat()
    };
    let new = |data: &[u8]| {
        assert!(load(data, None).unwrap().damaged);
        assert_eq!(sign(data, NEW).unwrap_err(), SignError::Damaged);
        places(data, None).unwrap().new_locked
    };
    let plain = prepared(&[(14, "null")]);
    assert_eq!(new(&damaged(&plain)), None);
    let e = Encrypted::new("");
    let base = with_lock(&e, &letter(&e));
    let update = updated(&base, Table::Classic, PLAIN, PLAIN);
    assert_eq!(new(&damaged(&update)), Some(Blocked::Unclear));
    // Without a signature there is nothing to lock.
    let named = prepared(&[(14, "(/Encrypt 12 0 R)")]);
    assert_eq!(new(&damaged(&named)), Some(Blocked::Unclear));
    assert_eq!(new(&damaged(&unsigned(&named))), None);
}

/// Places that lead in a circle end, and so do sections that lie in one another.
#[test]
fn a_chain_without_an_end_is_no_loop() {
    let base = prepared(&[(20, "null")]);
    let update = updated(&base, Table::Classic, PLAIN, PLAIN);
    let text = String::from_utf8_lossy(&update[update.len() - 40..]).into_owned();
    let start = text.split_whitespace().rev().nth(1).unwrap().to_owned();
    let at = update.windows(5).rposition(|w| w == b"/Prev").unwrap() + 6;
    let end = at + update[at..].iter().position(|b| *b == b'>').unwrap();
    let circle = [&update[..at], start.as_bytes(), &update[end..]].concat();
    assert!(super::table::any_encrypted(&circle, start.parse().unwrap()).is_err());
    let nested = 20_000;
    let mut data = b"%PDF-1.7\n".to_vec();
    for _ in 0..nested {
        // Every one is a text of the one before it, to its last byte.
        let at = data.len();
        let next = at + 60;
        let head = format!("1 0 obj<</Type/XRef/Size 9/Root 1 0 R/Prev {next}/X\\(");
        data.extend(format!("{head:<60}").bytes());
    }
    // (Beyond the place the last one names.)
    data.extend([b' '; 100]);
    data.extend(b")>>");
    data.extend(b"\nstartxref\n9\n%%EOF\n");
    let begun = std::time::Instant::now();
    assert!(super::table::any_encrypted(&data, 9).is_err());
    assert!(begun.elapsed().as_secs() < 10, "{:?}", begun.elapsed());
}
