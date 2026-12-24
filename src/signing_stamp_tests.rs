//! Signing a document with a time stamp (#173), from the request of the window to the checked bytes.

use super::tests::request;
use super::*;
use crate::pdf::edit::sign_encrypted_tests::{Cipher, protected};
use crate::pdf::edit::tests::{document, look, saved};
use crate::sign_win::tests::{Kind, test_signer};
use crate::sigverify_win::tests::TrustedRoot;
use crate::stamping_win::tests::{good, ok, serve};
use crate::timestamp::StampError;
use crate::timestamp_win::tests::Server;

fn stamped(
    bytes: &[u8],
    password: Option<&str>,
    request: &Request,
    signer: &dyn Signer,
) -> Result<(Vec<u8>, Checked), Failure> {
    let control = Control::default();
    signed(bytes, password, request, signer, "Person".into(), &control)
}

#[test]
fn documents_of_every_kind_are_signed_with_a_time_stamp() {
    let http = serve(Server::new, good);
    let first = test_signer("Person", Kind::Rsa);
    let second = test_signer("Second", Kind::Ecdsa);
    let _root = TrustedRoot::of(&[&first.certificate(), &second.certificate(), &http.cert]);
    let mut request = request(true);
    request.time_stamp = Some(http.url.clone());
    let locked = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/signatures/signed_locked_one.pdf"),
    )
    .unwrap();
    let all = lopdf::Permissions::all();
    for (base, password, certify, place) in [
        (saved(document(1, 0)), None, None, None),
        (saved(document(1, 0)), None, Some(2), None),
        (
            protected(Cipher::Aes256, "heslo", all, false),
            Some("heslo"),
            None,
            None,
        ),
        (
            protected(Cipher::Rc4, "heslo", all, true),
            Some("owner"),
            None,
            None,
        ),
        (locked.clone(), None, None, Some("Second")),
    ] {
        request.certify = certify;
        if let Some(name) = place {
            let places = crate::pdf::edit::sign::places(&base, password).unwrap();
            let field = places.fields.iter().find(|f| f.name == name).unwrap();
            request.place = Target::Field(field.id);
        }
        let (once, checked) = stamped(&base, password, &request, &first).unwrap();
        assert!(once.starts_with(&base));
        assert_eq!(checked.state, State::Valid);
        let stamp = checked.stamp.unwrap();
        assert!(stamp.proven, "{:?}", stamp.notes);
        if place.is_none() {
            // A second one leaves the first with its time stamp.
            request.certify = None;
            let (twice, _) = stamped(&once, password, &request, &second).unwrap();
            let report = sigverify::verify_bytes(&twice, password).unwrap();
            let found: Vec<_> = report
                .signatures
                .iter()
                .filter(|s| s.stamp.is_some())
                .collect();
            assert_eq!(found.len(), 2);
            assert_eq!(found[0].state, State::Extended);
            assert_eq!(found[0].later, Later::Allowed, "{:?}", found[0].changes);
            assert_eq!(found[1].state, State::Valid);
            if let Some(seen) = look(&twice, password, 0) {
                assert_eq!(seen.pages, 1);
            }
        }
    }
}

#[test]
fn no_document_is_made_when_the_time_stamp_fails() {
    let http = serve(Server::new, |_, _| ok(b"no"));
    let signer = test_signer("Person", Kind::Ecdsa);
    let base = saved(document(1, 0));
    let mut request = request(false);
    request.time_stamp = Some(http.url.clone());
    assert_eq!(
        stamped(&base, None, &request, &signer).unwrap_err(),
        Failure::Sign(SignError::TimeStamp(StampError::Unreadable))
    );
    // Without it nothing is asked, and the file is no larger than before.
    request.time_stamp = None;
    let (plain, checked) = stamped(&base, None, &request, &signer).unwrap();
    assert_eq!(checked.stamp, None);
    let room = 2 * signer.reserve() + 4096;
    assert!(plain.len() < base.len() + room);
}

/// With a real server: `MMPDFEDIT_TSA_URL=<address> MMPDFEDIT_SIGN_DUMP=<folder> cargo test -- --ignored
/// a_document_signed_with_a_real_time_stamp_server`. The certificate of the signer exists only in memory.
#[test]
#[ignore = "asks a server on the internet and writes files"]
fn a_document_signed_with_a_real_time_stamp_server() {
    let url = std::env::var("MMPDFEDIT_TSA_URL").expect("the address of a time stamp server");
    let dir = PathBuf::from(std::env::var_os("MMPDFEDIT_SIGN_DUMP").expect("a folder"));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, kind) in [("rsa", Kind::Rsa), ("ecdsa", Kind::Ecdsa)] {
        let signer = test_signer("MM PdfEdit Test", kind);
        let mut request = request(true);
        request.time_stamp = Some(url.clone());
        let base = saved(document(1, 0));
        let (out, checked) = stamped(&base, None, &request, &signer).unwrap();
        println!("{name}: {checked:?}");
        std::fs::write(dir.join(format!("stamped_{name}.pdf")), &out).unwrap();
    }
}

/// The same with the server of the tests, for a check with OpenSSL: also the certificates.
#[test]
#[ignore = "writes files"]
fn samples_of_time_stamped_signatures() {
    let dir = PathBuf::from(std::env::var_os("MMPDFEDIT_SIGN_DUMP").expect("a folder"));
    std::fs::create_dir_all(&dir).unwrap();
    let http = serve(Server::new, good);
    std::fs::write(dir.join("server.der"), &http.cert).unwrap();
    for (name, kind) in [("rsa", Kind::Rsa), ("ecdsa", Kind::Ecdsa)] {
        let signer = test_signer("MM PdfEdit Test", kind);
        let mut request = request(true);
        request.time_stamp = Some(http.url.clone());
        let (out, _) = stamped(&saved(document(1, 0)), None, &request, &signer).unwrap();
        std::fs::write(dir.join(format!("stamped_{name}.pdf")), &out).unwrap();
        std::fs::write(
            dir.join(format!("stamped_{name}.der")),
            signer.certificate(),
        )
        .unwrap();
    }
}
