//! Signatures whose bytes are in a file that does not list them any more (#215).

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::pdf::signature::tests::{Builder, Opts, base};
use crate::siglost::Lost;

/// Appends a revision with this trailer (its `/Prev` and `/Size` are added) to a file with a
/// classic table.
fn with_trailer(data: &[u8], objects: &[(u32, &str)], trailer: &str) -> Vec<u8> {
    let mut b = Builder::resume(data.to_vec());
    for (number, body) in objects {
        b.obj(*number, body);
    }
    b.finish(1, 60, None);
    let at = b.data.windows(9).rposition(|w| w == b"/Root 1 0").unwrap();
    let end = b.data.len();
    let tail = String::from_utf8_lossy(&b.data[at..end]).into_owned();
    b.data.truncate(at);
    b.data
        .extend(tail.replace("/Root 1 0 R", trailer).into_bytes());
    b.data
}

fn encrypted_sample() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/signatures/signed_encrypted.pdf"
    );
    std::fs::read(path).unwrap()
}

fn found_on_opening(data: &[u8]) -> Option<Lost> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("mmpdfedit-lost-{}-{number}.pdf", std::process::id());
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, data).unwrap();
    let found = crate::siglost::in_file(&path, None);
    std::fs::remove_file(&path).unwrap();
    found
}

/// How many signatures the check lists, and how many it says are only in the bytes.
fn listed_and_lost(data: &[u8]) -> (usize, usize) {
    let (listed, lost) = match verify_bytes(data, None) {
        Ok(report) => (report.signatures.len(), Lost::Count(report.lost)),
        Err(VerifyError::WrongPassword { held } | VerifyError::Unreadable { held, .. }) => {
            (0, Lost::Unknown(held))
        }
        Err(e) => panic!("{e:?}"),
    };
    // The search after opening (#230) says the same.
    assert_eq!(found_on_opening(data), Some(lost));
    (listed, lost.told(listed))
}

#[test]
fn an_encrypted_file_that_loses_its_signature_says_so() {
    let data = encrypted_sample();
    assert_eq!(listed_and_lost(&data), (1, 0));
    let id = "/ID[<000102030405060708090A0B0C0D0E0F><000102030405060708090A0B0C0D0E0F>]";
    let other = id.replace("0001", "FF01");
    let lookup = |trailer: &str| listed_and_lost(&with_trailer(&data, &[(20, "null")], trailer));
    // The same trailer: the signature is there as before.
    assert_eq!(lookup(&format!("/Root 1 0 R/Encrypt 9 0 R{id}")), (1, 0));
    // Nothing can be decrypted any more.
    for trailer in [
        "/Root 1 0 R/Encrypt 9 0 R".to_owned(),
        format!("/Root 1 0 R/Encrypt 9 0 R{other}"),
        "/Root 1 0 R/Encrypt null".to_owned(),
    ] {
        assert_eq!(lookup(&trailer), (0, 1), "{trailer}");
    }
    // Read without decrypting: it is listed, as an invalid one.
    for trailer in ["/Root 1 0 R".to_owned(), format!("/Root 1 0 R{id}")] {
        let update = with_trailer(&data, &[(20, "null")], &trailer);
        let report = verify_bytes(&update, None).unwrap();
        assert_eq!((report.signatures.len(), report.lost), (1, 0), "{trailer}");
        assert_eq!(report.signatures[0].state, State::Invalid, "{trailer}");
    }
    // A password that does not open the file.
    let wrong = verify_bytes(&data, Some("wrong"));
    assert!(
        matches!(wrong, Ok(_) | Err(VerifyError::WrongPassword { held: 1 })),
        "{wrong:?}"
    );
}

#[test]
fn a_signature_the_document_forgets_is_counted() {
    let data = base(&Opts::default());
    let lost = |objects: &[(u32, &str)]| {
        listed_and_lost(&with_trailer(&data, objects, "/Root 1 0 R/Info 10 0 R"))
    };
    assert_eq!(lost(&[(20, "null")]), (1, 0));
    // The form is gone, its list is empty, the field is empty, its value is something else.
    let catalog = "<</Type/Catalog/Pages 2 0 R>>";
    let field = |value: &str| {
        format!(
            "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1){value}/Rect[72 600 272 650]/P 3 0 R/F 132>>"
        )
    };
    assert_eq!(lost(&[(1, catalog)]), (0, 1));
    assert_eq!(lost(&[(6, "<</Fields[]/SigFlags 3>>")]), (0, 1));
    assert_eq!(lost(&[(7, &field(""))]), (1, 1));
    assert_eq!(lost(&[(7, &field("/V<</Type/Sig>>"))]), (1, 1));
    // The whole file made anew by another program holds no signature any more.
    let mut anew = crate::pdf::signature::load(&data, None).unwrap().doc;
    let mut bytes = Vec::new();
    anew.catalog_mut().unwrap().remove(b"AcroForm");
    anew.save_to(&mut bytes).unwrap();
    assert_eq!(listed_and_lost(&bytes), (0, 0));
    // Unreadable altogether.
    let cut = [&data[..], b"\nstartxref\n5\n%%EOF\n"].concat();
    let (listed, held) = listed_and_lost(&cut);
    assert_eq!(listed + held, 1);
}

/// The first of two signatures disappears, the second one stays.
#[test]
fn one_of_several_signatures_that_is_gone_is_counted() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/signatures/signed_two.pdf"
    );
    let data = std::fs::read(path).unwrap();
    let report = verify_bytes(&data, None).unwrap();
    assert_eq!((report.signatures.len(), report.lost), (2, 0));
    let id = report.signatures[0].field_id.unwrap().0;
    let update = with_trailer(&data, &[(id, "<</FT/Sig/T(x)>>")], "/Root 1 0 R");
    let report = verify_bytes(&update, None).unwrap();
    assert_eq!((report.signatures.len(), report.lost), (2, 1));
    assert!(
        report
            .signatures
            .iter()
            .any(|s| s.state == State::NotSigned)
    );
}
