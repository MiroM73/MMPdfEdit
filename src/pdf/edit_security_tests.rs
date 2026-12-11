//! Change and remove the security of a file (#19).

use lopdf::{Document, Object, Permissions};

use super::security::{Protection, protection};
use super::tests::{encrypted_with, saved, session, whole};
use super::*;

const SECRET: &str = "SECRET-IN-THE-INFO";

/// A plain two-page file with a string that must not be readable once the file is encrypted.
fn plain() -> Vec<u8> {
    let mut doc = super::tests::document(2, 0);
    let info = doc.add_object(lopdf::dictionary! { "Title" => Object::string_literal(SECRET) });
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
        let info = doc.add_object(lopdf::dictionary! { "Title" => Object::string_literal(SECRET) });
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
