//! Encrypted files in which lopdf does not see a lock that PDFium shows: an update without `/Encrypt` (#235)
//! and an object lopdf loses (#234).

use std::sync::atomic::{AtomicUsize, Ordering};

use pdfium_render::prelude::*;

use super::Source;
use super::names_tests::{EMPTY, NEW, in_editor, sign, unclear, with_empty};
use super::relaxed_tests::replaced;
use super::review_tests::cr;
use super::review2_tests::Encrypted;
use super::tests::*;
use crate::pdf::annot::{Access, Annot};
use crate::pdf::edit::sign::{SignError, places};
use crate::pdf::edit::{EditError, EditSession};
use crate::pdf::field_lock::{Blocked, DocumentLocks};
use crate::pdf::pdfium::{PdfiumBackend, lock_engine, shared};
use crate::pdf::signature::load;
use crate::siglost::{self, Lost};
use crate::sigverify::verify_bytes;

/// The names of the text fields on the first page as PDFium reads them; `None` without PDFium.
pub(super) fn in_pdfium(data: &[u8]) -> Option<Vec<String>> {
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

pub(super) fn locked(data: &[u8]) -> bool {
    matches!(in_editor(data), (Some(Blocked::Field { .. }), Access::View))
}

/// How many signatures PDFium finds.
pub(super) fn signatures_in_pdfium(data: &[u8]) -> Option<usize> {
    let _engine = lock_engine();
    PdfiumBackend::load().ok()?;
    let doc = shared().load_pdf_from_byte_slice(data, None).unwrap();
    Some(doc.signatures().len() as usize)
}

/// The file as if it had never been signed; every place stays.
fn unsigned(data: &[u8]) -> Vec<u8> {
    let data = replaced(data, "/V 8 0 R", b"        ");
    let data = replaced(&data, "/ByteRange", b"/ByteRangX");
    replaced(&data, "/Type/Sig", b"/Type/Sog")
}

/// Whether an empty signature field may be taken out.
fn removable(data: &[u8]) -> bool {
    let session = EditSession::load(data.to_vec(), None).unwrap();
    let mut found = session.annotations().into_iter();
    found.any(|l| matches!(l.annot, Annot::EmptySignature(_)))
}

/// The file is not opened for changes at all (#238), nor signed. The locks are unclear all the same, for
/// whoever reads them without asking for that.
#[track_caller]
pub(super) fn undecrypted(data: &[u8]) {
    let opened = EditSession::load(data.to_vec(), None);
    assert_eq!(opened.unwrap_err(), EditError::Undecrypted);
    assert_eq!(places(data, None).unwrap_err(), SignError::Encryption);
    for target in [NEW, EMPTY] {
        assert_eq!(sign(data, target).unwrap_err(), SignError::Encryption);
    }
    let doc = load(data, None).unwrap().doc;
    let source = Source::new(&doc, data);
    // (This is also what keeps an empty signature field from being taken out.)
    assert!(source.is_misread());
    let locks = DocumentLocks::read_from(&source);
    assert_eq!(locks.new_field(), Some(Blocked::Unclear));
    let widgets = doc.objects.iter().filter_map(|(id, object)| {
        let widget = object.as_dict().ok()?;
        widget.has(b"FT").then_some((*id, widget))
    });
    for (id, widget) in widgets {
        assert_eq!(locks.field(Some(id), widget), Some(Blocked::Unclear));
    }
}

/// The tables of an update.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Table {
    Classic,
    Stream,
    Hybrid,
}

const TABLES: [Table; 3] = [Table::Classic, Table::Stream, Table::Hybrid];
pub(super) const PLAIN: &str = "/Root 1 0 R";

/// An update that writes the unused object 20. `trailer`: that of the newest section, `second`: that of the
/// stream a hybrid table names.
pub(super) fn updated(base: &[u8], table: Table, trailer: &str, second: &str) -> Vec<u8> {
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
pub(super) fn letter(e: &Encrypted) -> Vec<u8> {
    let own = |object: u32, letter: u8| e.cipher(object, &[letter])[0];
    let fits = |b: &u8| {
        let (lock, field) = (own(7, *b), own(9, *b));
        lock != field && lock.is_ascii_alphanumeric() && field.is_ascii_alphanumeric()
    };
    let found = (b'0'..=b'z').filter(u8::is_ascii_alphanumeric).find(fits);
    vec![found.expect("a letter")]
}

/// A signed file with a lock for the field 9.
pub(super) fn with_lock(e: &Encrypted, name: &[u8]) -> Vec<u8> {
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
            undecrypted(&data);
            // Also with another update after it.
            undecrypted(&updated(&data, table, trailer, trailer));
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
        // (It reads no object at all then.)
        undecrypted(&newest);
        // In an older trailer it is the same as an object.
        let data = updated(&base, table, PLAIN, PLAIN);
        if let Some(names) = in_pdfium(&data) {
            assert_eq!(names, [&*expected], "{table:?}");
        }
        undecrypted(&data);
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
    undecrypted(&data);
}

#[test]
fn an_empty_signature_field_is_neither_signed_nor_taken_out() {
    let e = Encrypted::new("");
    let base = with_empty(&e, &[], &format!("/T{}", e.hex(13, b"Sig2")));
    assert!(sign(&base, EMPTY).is_ok());
    let update = updated(&base, Table::Classic, PLAIN, PLAIN);
    undecrypted(&update);
    let unsigned = unsigned(&base);
    assert!(removable(&unsigned));
    // Also when there was never a signature.
    let opened = EditSession::load(updated(&unsigned, Table::Classic, PLAIN, PLAIN), None);
    assert_eq!(opened.unwrap_err(), EditError::Undecrypted);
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
    undecrypted(&damaged(&update));
    // What the word means in such a file is not certain, whether it is signed or not.
    let named = prepared(&[(14, "(/Encrypt 12 0 R)")]);
    undecrypted(&damaged(&named));
    let refused = sign(&damaged(&unsigned(&named)), NEW).unwrap_err();
    assert_eq!(refused, SignError::Encryption);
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

// --- objects lopdf loses (#234) ---------------------------------------------------------------------

/// How many signatures the search after opening and the check miss in the document.
fn missed(data: &[u8]) -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("mmpdfedit-misread-{}-{number}.pdf", std::process::id());
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, data).unwrap();
    let found = siglost::in_file(&path, None);
    std::fs::remove_file(&path).unwrap();
    let lost = verify_bytes(data, None).unwrap().lost;
    assert_eq!(found, Some(Lost::Count(lost)));
    lost
}

fn has(data: &[u8], number: u32) -> bool {
    load(data, None).unwrap().doc.has_object((number, 0))
}

/// The object with a text more: `endxxx`, which [`cut`] turns into the end of the object once the file is signed.
fn with_text(object: &str, text: &str) -> String {
    object.replacen("<<", &format!("<</X({text})"), 1)
}

fn cut(data: &[u8]) -> Vec<u8> {
    let mut data = data.to_vec();
    while let Some(at) = data.windows(6).position(|w| w == b"endxxx") {
        data[at..at + 6].copy_from_slice(b"endobj");
    }
    data
}

#[test]
fn a_lost_signature_field_locks_everything() {
    let e = Encrypted::new("");
    for rule in [format!("/Fields[{}]", e.hex(7, b"name")), String::new()] {
        let lock = e.lock(&rule);
        let lock = match rule.is_empty() {
            true => lock.replace("/Include", "/All"),
            false => lock,
        };
        let filled = e.field(&e.hex(9, b"name"), b"old");
        for text in ["endxxx", "a endxxx b", "\\(endxxx"] {
            let whole = e.signed(&[(7, &with_text(&lock, text)), (9, &filled)]);
            assert!(matches!(in_editor(&whole).0, Some(b) if b != Blocked::Unclear));
            assert!(has(&whole, 7) && missed(&whole) == 0);
            let data = cut(&whole);
            assert!(!has(&data, 7));
            assert!(signatures_in_pdfium(&data).is_none_or(|count| count == 1));
            unclear(&data);
            assert_eq!(missed(&data), 1);
        }
    }
}

/// The header of the object is written so that only a loose reader takes it for one.
#[test]
fn a_lost_field_with_an_odd_header_is_not_a_bad_row() {
    let e = Encrypted::new("");
    let lock = with_text(&e.lock("").replace("/Include", "/All"), "endxxx");
    let filled = e.field(&e.hex(9, b"name"), b"old");
    let data = cut(&e.signed(&[(7, &lock), (9, &filled)]));
    // (As long as before.)
    let data = replaced(&data, "\n7 0 obj\n<<", b"\n7 0%obj\n<<");
    let data = replaced(&data, "<</X(endobj)/Type/Annot", b"obj<</X(endobj)/T /A   ");
    assert!(signatures_in_pdfium(&data).is_none_or(|count| count == 1));
    // (With a comment in a header it is not certain either that there is one encryption only.)
    undecrypted(&data);
}

/// Two fields with one signature, and only the one without a lock is left: every signed gap is listed.
#[test]
fn a_lost_field_that_shares_its_signature_is_not_overlooked() {
    let e = Encrypted::new("");
    let lock = e.lock(&format!("/Fields[{}]", e.hex(7, b"name")));
    let filled = e.field(&e.hex(9, b"name"), b"old");
    let lock = with_text(&lock, "endxxx");
    let more = format!("/T{}/V 8 0 R", e.hex(13, b"Sig2"));
    let whole = with_empty(&e, &[(7, &lock), (9, &filled)], &more);
    assert!(locked(&whole));
    let data = cut(&whole);
    assert!(!has(&data, 7) && has(&data, 13));
    assert_eq!(missed(&data), 0);
    unclear(&data);
}

/// Neither the field nor the signature is left, and an empty field might be taken out.
#[test]
fn no_empty_field_is_taken_out_when_the_signature_is_lost() {
    let e = Encrypted::new("");
    let text = String::from_utf8_lossy(&prepared(&[])).into_owned();
    let value = &text[text.find("\n8 0 obj\n").unwrap() + 9..];
    let value = &value[..value.find("\nendobj").unwrap()];
    let lock = with_text(&e.lock(""), "endxxx");
    let more = format!("/T{}", e.hex(13, b"Sig2"));
    let whole = with_empty(&e, &[(7, &lock), (8, &with_text(value, "endxxx"))], &more);
    let data = cut(&whole);
    assert!(!has(&data, 7) && !has(&data, 8));
    assert_eq!(missed(&data), 1);
    assert!(!removable(&data));
    let refused = sign(&data, EMPTY).unwrap_err();
    assert_eq!(refused, SignError::Locked(Blocked::Unclear));
    // Without the signature it may go, whatever is lost.
    let data = unsigned(&data);
    assert!(!has(&data, 7) && removable(&data));
    assert_eq!(in_editor(&data), (None, Access::Full));
    assert!(sign(&data, EMPTY).is_ok());
}

/// An update that puts the signed field 7 into the object stream 70, which is not packed. `inside` is what a
/// text of the field looks like when the stream is encrypted.
fn with_container(e: &Encrypted, base: &[u8], lock: &str, inside: &[u8]) -> Vec<u8> {
    let index = "7 0 ";
    let start = format!(
        "{index}{}",
        lock.replacen("<<", "<</X(", 1).split("/X(").next().unwrap()
    );
    let start = format!("{start}/X(");
    let rest = &lock[2..];
    // The key at every place, and where the text needs no backslash.
    let key = e.cipher(70, &[0; 2000]);
    let text = (0..400).find_map(|shift| {
        let at = start.len() + shift;
        let plain = inside.iter().zip(&key[at..]).map(|(b, k)| b ^ k);
        let plain: Vec<u8> = plain.collect();
        let odd = plain.iter().any(|b| b"()\\\r".contains(b));
        (!odd).then(|| [vec![b'a'; shift], plain].concat())
    });
    let content = [start.as_bytes(), &text.unwrap(), b")", rest.as_bytes()].concat();
    let content = e.cipher(70, &content);
    assert!(super::strict::contains(&content, inside));
    let tail = String::from_utf8_lossy(&base[base.len() - 40..]).into_owned();
    let prev = tail.split_whitespace().rev().nth(1).unwrap();
    let mut data = base.to_vec();
    let of_70 = data.len();
    let (first, length) = (index.len(), content.len());
    let head = format!("70 0 obj\n<</Type/ObjStm/N 1/First {first}/Length {length}>>\nstream\n");
    data.extend(head.bytes());
    data.extend(content);
    data.extend(b"\nendstream\nendobj\n");
    let of_90 = data.len();
    let mut rows = Vec::new();
    for (kind, place) in [(2, 70), (1, of_70), (1, of_90)] {
        rows.push(kind);
        rows.extend((place as u32).to_be_bytes());
        rows.push(0);
    }
    let head = format!(
        "90 0 obj\n<</Type/XRef/W[1 4 1]/Index[7 1 70 1 90 1]/Size 200{}/Prev {prev}/Length {}>>\nstream\n",
        e.trailer,
        rows.len()
    );
    data.extend(head.bytes());
    data.extend(rows);
    data.extend(format!("\nendstream\nendobj\nstartxref\n{of_90}\n%%EOF\n").bytes());
    data
}

#[test]
fn a_field_in_a_lost_or_cut_object_stream_is_not_overlooked() {
    let e = Encrypted::new("");
    let filled = e.field(&e.hex(9, b"name"), b"old");
    let base = e.signed(&[(9, &filled)]);
    // (The texts in there are not encrypted by themselves.)
    let lock = e
        .lock("/Fields[(name)]")
        .replace(&e.hex(7, b"Sig1"), "(Sig1)");
    let whole = with_container(&e, &base, &lock, b"endxxx");
    assert!(has(&whole, 7) && locked(&whole));
    // The stream is lost, or it is there with half of its data.
    for (inside, there) in [(&b"endobj"[..], false), (b"\nendstream\nendobj\n", true)] {
        let data = with_container(&e, &base, &lock, inside);
        assert_eq!((has(&data, 7), has(&data, 70)), (false, there));
        assert!(signatures_in_pdfium(&data).is_none_or(|count| count == 1));
        unclear(&data);
        assert_eq!(missed(&data), 1);
    }
}

/// `21 0 %endobj` and `R` in the next line is the number 21 for lopdf. (A field that is no dictionary is unclear without
/// `lost.rs`.)
#[test]
fn a_field_that_became_a_number_is_unclear() {
    let e = Encrypted::new("");
    let filled = e.field(&e.hex(9, b"name"), b"old");
    let lock = e.lock("").replace("/Include", "/All");
    let lock = lock.replace(&e.hex(7, b"Sig1"), &e.hex(21, b"Sig1"));
    let data = cut(&e.signed(&[(7, "21 0 %endxxx\nR"), (9, &filled), (21, &lock)]));
    let doc = load(&data, None).unwrap().doc;
    assert_eq!(doc.objects[&(7, 0)], lopdf::Object::Integer(21));
    unclear(&data);
}

/// The row for the unused object 20 leads somewhere else.
fn bad_row(data: &[u8], place: usize) -> Vec<u8> {
    let at = data.windows(9).position(|w| w == b"\n20 0 obj").unwrap() + 1;
    let row = format!("{at:010} 00000 n");
    replaced(data, &row, format!("{place:010} 00000 n").as_bytes())
}

#[test]
fn a_bad_row_matters_only_in_the_table() {
    let e = Encrypted::new("");
    let filled = e.field(&e.hex(9, b"name"), b"old");
    let base = e.signed(&[(9, &filled), (20, "null")]);
    let none = unsigned(&base);
    let end = base.len();
    // Into an object, beyond the end, the last byte.
    for place in [20, end + 100, end - 1] {
        for data in [bad_row(&base, place), bad_row(&none, place)] {
            assert!(!has(&data, 20), "{place}");
            // (PDFium may make the table anew, and find another encryption.)
            undecrypted(&data);
        }
    }
    // The same with an object that is only empty, and with a member its stream does not have.
    let empty = replaced(&base, "20 0 obj\nnull\nendobj", b"20 0 obj\nendobj     ");
    assert!(!has(&empty, 20));
    assert_eq!(in_editor(&empty), (None, Access::Full));
    let lock = e
        .lock("/Fields[(other)]")
        .replace(&e.hex(7, b"Sig1"), "(Sig1)");
    let member = with_container(&e, &base, &lock, b"endxxx");
    let member = replaced(&member, "/Index[7 1", b"/Index[20 1");
    assert!(!has(&member, 20) && has(&member, 70));
    assert_eq!(in_editor(&member), (None, Access::Full));
}

#[test]
fn a_lost_object_matters_only_next_to_a_signature() {
    let e = Encrypted::new("");
    let filled = e.field(&e.hex(9, b"name"), b"old");
    let base = e.signed(&[(9, &filled), (20, "<</X(endobj)>>")]);
    assert!(!has(&base, 20));
    unclear(&base);
    let data = unsigned(&base);
    assert!(!has(&data, 20));
    assert_eq!(in_editor(&data), (None, Access::Full));
    assert!(sign(&data, NEW).is_ok());
}

/// The table is made anew, which is no reason to lock anything by itself.
#[test]
fn a_rebuilt_encrypted_file_is_unclear() {
    let e = Encrypted::new("");
    let filled = e.field(&e.hex(9, b"name"), b"old");
    let field = e.lock("");
    let field = format!("{}>>", &field[..field.find("/Lock").unwrap()]);
    let base = e.signed(&[(7, &with_text(&field, "endxxx")), (9, &filled)]);
    let new = |data: &[u8], there: bool| {
        let data = [data, b"startxref\n7\n%%EOF\n"].concat();
        let read = load(&data, None).unwrap();
        assert!(read.damaged && read.doc.has_object((7, 0)) == there);
        undecrypted(&data);
    };
    new(&base, true);
    new(&cut(&base), false);
    // lopdf looks for objects at the start of a line only: no row names this one.
    let hidden = replaced(&base, "\n7 0 obj", b" 7 0 obj");
    new(&hidden, false);
}
