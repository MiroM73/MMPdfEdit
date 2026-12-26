//! Change and remove the security of a file (#19).

use std::collections::BTreeMap;
use std::sync::Arc;

use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
use lopdf::{Document, EncryptionState, EncryptionVersion, Object, Permissions, dictionary};

use super::security::{Protection, protection};
use super::tests::{encrypted_with, saved, session, whole};
use super::*;

const SECRET: &str = "SECRET-IN-THE-INFO";

/// A plain two-page file with a string that must not be readable once the file is encrypted.
fn plain() -> Vec<u8> {
    let mut doc = super::tests::document(2, 0);
    let info = doc.add_object(dictionary! { "Title" => Object::string_literal(SECRET) });
    doc.trailer.set("Info", info);
    saved(doc)
}

fn set(open: &str, owner: &str, permissions: Permissions) -> Security {
    Security::Change(SecurityChange {
        current_owner: String::new(),
        new: Some(NewSecurity {
            open: open.into(),
            owner: owner.into(),
            permissions,
        }),
    })
}

fn remove(owner: &str) -> Security {
    Security::Change(SecurityChange {
        current_owner: owner.into(),
        new: None,
    })
}

fn rewrite(
    bytes: &[u8],
    password: Option<&str>,
    security: &Security,
) -> Result<Vec<u8>, EditError> {
    clean_with(bytes, password, None, security).map(|c| c.bytes)
}

fn text(bytes: &[u8], needle: &str) -> bool {
    bytes
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

#[test]
fn open_and_owner_passwords_are_set() {
    let out = rewrite(&plain(), None, &set("heslo", "majitel", Permissions::all())).unwrap();
    assert!(!text(&out, SECRET), "the strings are encrypted");
    assert!(!text(&out, "heslo") && !text(&out, "majitel"));
    assert_eq!(read_document(&out, None).err(), Some(EditError::Encrypted));
    assert_eq!(
        read_document(&out, Some("zle")).err(),
        Some(EditError::WrongPassword)
    );
    for password in ["heslo", "majitel"] {
        let (doc, _) = read_document(&out, Some(password)).unwrap();
        assert_eq!(doc.get_pages().len(), 2);
        assert!(doc.was_encrypted());
    }
    // The owner's password is the owner's: the open password does not authorise a change.
    assert_eq!(
        rewrite(&out, Some("heslo"), &remove("heslo")).err(),
        Some(EditError::OwnerPassword)
    );
}

#[test]
fn restrictions_alone_leave_the_file_open() {
    let allowed = Permissions::all() - Permissions::PRINTABLE - Permissions::COPYABLE;
    let out = rewrite(&plain(), None, &set("", "majitel", allowed)).unwrap();
    let Protection {
        protected,
        permissions,
    } = protection(&out, None).unwrap();
    assert!(protected);
    assert!(!permissions.contains(Permissions::PRINTABLE));
    assert!(!permissions.contains(Permissions::COPYABLE));
    assert!(permissions.contains(Permissions::ANNOTABLE));
}

#[test]
fn restrictions_need_an_owner_password_of_their_own() {
    let allowed = Permissions::all() - Permissions::PRINTABLE;
    for (open, owner, permissions) in [
        ("", "", allowed),
        ("heslo", "", allowed),
        ("", "", Permissions::all()),
    ] {
        assert_eq!(
            rewrite(&plain(), None, &set(open, owner, permissions)).err(),
            Some(EditError::OwnerRequired),
            "{open:?} {owner:?}"
        );
    }
    // A password to open and nothing forbidden: it is also the owner's.
    let out = rewrite(&plain(), None, &set("heslo", "", Permissions::all())).unwrap();
    assert!(read_document(&out, Some("heslo")).is_ok());
}

#[test]
fn the_security_is_changed_and_removed_by_the_owner_only() {
    let base = encrypted_with(true, "user", Permissions::all(), |doc| {
        let info = doc.add_object(dictionary! { "Title" => Object::string_literal(SECRET) });
        doc.trailer.set("Info", info);
    });
    // The wrong password, and the user's, are refused.
    for current in ["", "nie", "user"] {
        assert_eq!(
            rewrite(&base, Some("user"), &remove(current)).err(),
            Some(EditError::OwnerPassword),
            "{current:?}"
        );
    }
    // Remove: the file is plain and still has its pages and text.
    let plain_out = rewrite(&base, Some("user"), &remove("owner")).unwrap();
    assert!(!text(&plain_out, "/Encrypt"));
    let (doc, _) = read_document(&plain_out, None).unwrap();
    assert!(!doc.was_encrypted());
    assert_eq!(doc.get_pages().len(), 2);
    assert!(text(&plain_out, SECRET), "the strings are readable again");
    // Change: the old passwords do not open the new file.
    let changed = rewrite(
        &base,
        Some("owner"),
        &Security::Change(SecurityChange {
            current_owner: "owner".into(),
            new: Some(NewSecurity {
                open: "nove".into(),
                owner: "nove-majitel".into(),
                permissions: Permissions::all(),
            }),
        }),
    )
    .unwrap();
    for old in ["user", "owner"] {
        assert_eq!(
            read_document(&changed, Some(old)).err(),
            Some(EditError::WrongPassword),
            "{old}"
        );
    }
    assert!(read_document(&changed, Some("nove")).is_ok());
}

#[test]
fn passwords_with_diacritics_and_unsaved_changes_survive() {
    // A comment typed into the file is part of the new file.
    let mut s = session(&plain(), None);
    s.apply(None, Some(super::tests::note(0, "POZNAMKA-ŽŤ")))
        .unwrap();
    let typed = whole(&mut s);
    let out = rewrite(
        &typed,
        None,
        &set("heslo-ščť", "majiteľ-ôä", Permissions::all()),
    )
    .unwrap();
    for password in ["heslo-ščť", "majiteľ-ôä"] {
        let (doc, _) = read_document(&out, Some(password)).unwrap();
        assert_eq!(doc.get_pages().len(), 2, "{password}");
    }
    let again = session(&out, Some("heslo-ščť"));
    assert_eq!(again.annotations().len(), 1);
    // The file the old password protected is rewritten, not appended to.
    let old = encrypted_with(true, "stare", Permissions::all(), |_| {});
    let change = Security::Change(SecurityChange {
        current_owner: "owner".into(),
        new: Some(NewSecurity {
            open: "nove".into(),
            owner: String::new(),
            permissions: Permissions::all(),
        }),
    });
    let out = rewrite(&old, Some("stare"), &change).unwrap();
    assert!(read_document(&out, Some("stare")).is_err());
}

#[test]
fn every_file_gets_a_key_of_its_own() {
    let a = rewrite(&plain(), None, &set("heslo", "", Permissions::all())).unwrap();
    let b = rewrite(&plain(), None, &set("heslo", "", Permissions::all())).unwrap();
    assert_ne!(a, b);
    let _: Document = read_document(&a, Some("heslo")).unwrap().0;
}

/// A file that opens without a password (restrictions only) still has an owner: lopdf decrypts it
/// at once, and the check must not be skipped for that reason.
#[test]
fn a_file_that_opens_without_a_password_is_changed_by_its_owner_only() {
    for aes256 in [true, false] {
        let base = encrypted_with(
            aes256,
            "",
            Permissions::all() - Permissions::ANNOTABLE,
            |_| {},
        );
        for current in ["", "nie", "user"] {
            assert_eq!(
                rewrite(&base, None, &remove(current)).err(),
                Some(EditError::OwnerPassword),
                "aes256: {aes256}, {current:?}"
            );
            assert_eq!(
                rewrite(&base, None, &set("nove", "majitel", Permissions::all())).err(),
                Some(EditError::OwnerPassword),
                "aes256: {aes256}"
            );
        }
        let out = rewrite(&base, None, &remove("owner")).unwrap();
        assert!(
            !protection(&out, None).unwrap().protected,
            "aes256: {aes256}"
        );
    }
    // The same file made here.
    let made = rewrite(
        &plain(),
        None,
        &set("", "majitel", Permissions::all() - Permissions::ANNOTABLE),
    )
    .unwrap();
    assert_eq!(
        rewrite(&made, None, &remove("")).err(),
        Some(EditError::OwnerPassword)
    );
    assert!(rewrite(&made, None, &remove("majitel")).is_ok());
}

#[test]
fn a_restriction_is_not_void_because_both_passwords_are_one() {
    let allowed = Permissions::all() - Permissions::PRINTABLE;
    assert_eq!(
        rewrite(&plain(), None, &set("same", "same", allowed)).err(),
        Some(EditError::OwnerRequired)
    );
    // Nothing forbidden: one password for both is fine.
    assert!(rewrite(&plain(), None, &set("same", "same", Permissions::all())).is_ok());
}

/// The owner password of a file that also has an open password reads the file like the open
/// password does (#172: an unlocked document is read again by the threads that list its comments,
/// extract its pages or check its signatures, with the owner password).
#[test]
fn the_owner_password_reads_a_file_like_the_open_password() {
    for aes256 in [true, false] {
        let base = encrypted_with(
            aes256,
            "user",
            Permissions::all() - Permissions::ANNOTABLE - Permissions::ASSEMBLABLE,
            |doc| {
                let info =
                    doc.add_object(dictionary! { "Title" => Object::string_literal(SECRET) });
                doc.trailer.set("Info", info);
            },
        );
        for password in ["user", "owner"] {
            let out = rewrite(&base, Some(password), &remove("owner")).unwrap();
            let (doc, _) = read_document(&out, None).unwrap();
            assert_eq!(doc.get_pages().len(), 2, "aes256: {aes256}, {password}");
            assert!(
                text(&out, SECRET),
                "aes256: {aes256}, {password}: the strings are readable"
            );
        }
        // The comments are listed, and the session is read, with either of them.
        for password in ["user", "owner"] {
            let (doc, _) = read_document(&base, Some(password)).unwrap();
            assert_eq!(doc.get_pages().len(), 2, "aes256: {aes256}, {password}");
            assert!(EditSession::load(base.clone(), Some(password)).is_ok());
        }
    }
}

fn flate(data: &[u8]) -> Vec<u8> {
    let mut stream = lopdf::Stream::new(lopdf::Dictionary::new(), data.to_vec());
    stream.compress().unwrap();
    assert!(stream.dict.has(b"Filter"), "the data packs");
    stream.content
}

/// A stream of its own, named by the catalog so that a rewrite keeps it.
fn with_stream(doc: &mut Document, key: &str, dict: lopdf::Dictionary, content: Vec<u8>) {
    let id = doc.add_object(lopdf::Stream::new(dict, content));
    doc.catalog_mut().unwrap().set(key, id);
}

fn kept_stream(bytes: &[u8], password: Option<&str>, key: &str) -> lopdf::Stream {
    let (doc, _) = read_document(bytes, password).unwrap();
    let id = doc.catalog().unwrap().get(key.as_bytes()).unwrap();
    let id = id.as_reference().unwrap();
    doc.get_object(id).unwrap().as_stream().unwrap().clone()
}

fn name(n: &str) -> Object {
    Object::Name(n.as_bytes().to_vec())
}

#[test]
fn a_packed_stream_with_filters_of_its_own_reads_back_after_the_protection_changes() {
    let data = b"0 0 m 10 10 l S ".repeat(20);
    let mut doc = super::tests::document(1, 0);
    let dict = dictionary! { "Filter" => vec![name("Crypt"), name("FlateDecode")] };
    with_stream(&mut doc, "Kept", dict, flate(&data));
    let protected = rewrite(&saved(doc), None, &set("heslo", "", Permissions::all())).unwrap();
    let plain = rewrite(&protected, Some("heslo"), &remove("heslo")).unwrap();
    for (bytes, password) in [(&protected, Some("heslo")), (&plain, None)] {
        let stream = kept_stream(bytes, password, "Kept");
        assert_eq!(stream.decompressed_content().unwrap(), data);
    }
}

/// A protected file with `default` as the filter of its streams, one stream that names the
/// protection and one that names none.
fn streams_of_their_own(default: &str) -> Vec<u8> {
    let mut doc = super::tests::document(1, 0);
    let named = dictionary! { "Name" => "StdCF" };
    let dict = dictionary! {
        "Filter" => vec![name("Crypt")],
        "DecodeParms" => vec![named.into()],
    };
    with_stream(&mut doc, "Protected", dict, b"THE-PROTECTED-ONE".to_vec());
    let dict = dictionary! { "Filter" => "Crypt" };
    with_stream(&mut doc, "Readable", dict, b"THE-READABLE-ONE".to_vec());
    protect(doc, default)
}

/// `doc` protected with the passwords `owner` and `user`; its streams get `default`.
fn protect(mut doc: Document, default: &str) -> Vec<u8> {
    let filter: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
    let state = EncryptionState::try_from(EncryptionVersion::V5 {
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), filter)]),
        file_encryption_key: &[7; 32],
        stream_filter: default.as_bytes().to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: "owner",
        user_password: "user",
        permissions: Permissions::all(),
    })
    .unwrap();
    doc.encrypt(&state).unwrap();
    saved(doc)
}

#[test]
fn keeping_the_protection_keeps_what_each_stream_says_about_itself() {
    for default in ["Identity", "StdCF"] {
        let base = streams_of_their_own(default);
        let again = rewrite(&base, Some("user"), &Security::Keep).unwrap();
        for bytes in [&base, &again] {
            assert!(!text(bytes, "THE-PROTECTED-ONE"), "{default}");
            assert!(text(bytes, "THE-READABLE-ONE"), "{default}");
            for (key, content) in [
                ("Protected", "THE-PROTECTED-ONE"),
                ("Readable", "THE-READABLE-ONE"),
            ] {
                let stream = kept_stream(bytes, Some("user"), key);
                assert_eq!(stream.content, content.as_bytes(), "{default} {key}");
            }
        }
    }
}

/// Replace Pages with *Keep the comments* copies within one file.
#[test]
fn a_comment_kept_over_replaced_pages_keeps_what_its_streams_say() {
    let look = b"0 0 m 10 10 l S % THE-LOOK-OF-A-COMMENT";
    let mut doc = super::tests::document(1, 0);
    let named = dictionary! { "Name" => "StdCF" };
    let appearance = doc.add_object(lopdf::Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
            "Filter" => vec![name("Crypt")], "DecodeParms" => vec![named.into()],
        },
        look.to_vec(),
    ));
    let comment = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Square",
        "Rect" => vec![10.into(), 10.into(), 20.into(), 20.into()],
        "AP" => dictionary! { "N" => appearance },
    });
    let page = doc.get_pages()[&1];
    let page = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    page.set("Annots", vec![comment.into()]);
    let base = protect(doc, "Identity");
    assert!(!text(&base, "THE-LOOK"));

    let blank = saved(super::tests::document(1, 0));
    let mut set = ImportSet::from_file(&blank, None, &[0]).unwrap();
    let mut s = session(&base, Some("user"));
    let current = whole(&mut s);
    let source = Source::open(&current, Some("user")).unwrap();
    set.adopt_annotations(&source, &[Some(0)]);
    s.apply_pages(&PageOp::Replace {
        targets: vec![(0, 0)],
        set: Arc::new(set),
    })
    .unwrap();
    let bytes = whole(&mut s);
    assert!(!text(&bytes, "THE-LOOK"));
    let (doc, _) = read_document(&bytes, Some("user")).unwrap();
    let page = doc.get_dictionary(doc.get_pages()[&1]).unwrap();
    let annot = page.get(b"Annots").unwrap().as_array().unwrap()[0]
        .as_reference()
        .unwrap();
    let ap = doc.get_dictionary(annot).unwrap().get(b"AP").unwrap();
    let id = ap.as_dict().unwrap().get(b"N").unwrap();
    let id = id.as_reference().unwrap();
    assert_eq!(
        doc.get_object(id).unwrap().as_stream().unwrap().content,
        look
    );
}
