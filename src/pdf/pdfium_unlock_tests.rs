//! Entering the owner password of an open document (#172), through the engine. Skipped without
//! `pdfium.dll`.

use std::path::PathBuf;

use lopdf::Permissions;

use super::super::PdfiumBackend;
use super::*;
use crate::pdf::annot::{Annot, FreeText};
use crate::pdf::appearance::Font;
use crate::pdf::edit::tests::encrypted_with;
use crate::pdf::edit::{Change, PageOp, Security, clean_with, load_file};
use crate::pdf::pdfium::lock_engine;
use crate::pdf::text::TextRect;
use crate::pdf::{PdfBackend, Rights, UnlockError};

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let name = format!("mmpdfedit-unlock-{name}-{}.pdf", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn backend() -> Option<PdfiumBackend> {
    PdfiumBackend::load()
        .inspect_err(|e| eprintln!("skipped, no PDFium: {e}"))
        .ok()
}

/// Two pages, owner password "owner", open password `user` ("" = none).
fn protected(aes256: bool, user: &str, permissions: Permissions) -> Vec<u8> {
    encrypted_with(aes256, user, permissions, |_| {})
}

fn open_password(user: &str) -> Option<&str> {
    (!user.is_empty()).then_some(user)
}

fn font() -> Font {
    let fonts = eframe::egui::FontDefinitions::default();
    let bytes = fonts.font_data["Ubuntu-Light"]
        .font
        .as_ref()
        .as_ref()
        .to_vec();
    Font::new(Arc::new(bytes), 0).unwrap()
}

fn load(bytes: &[u8], password: &str) -> lopdf::Result<lopdf::Document> {
    lopdf::Document::load_mem_with_options(bytes, lopdf::LoadOptions::with_password(password))
}

fn add(text: &str) -> EditOp {
    EditOp::Apply {
        changes: vec![Change {
            key: None,
            after: Some(Annot::Text(FreeText {
                page: 0,
                rect: TextRect {
                    x0: 10.0,
                    y0: 10.0,
                    x1: 190.0,
                    y1: 40.0,
                },
                text: text.into(),
                font: font().name().into(),
                size: 16.0,
                color: [0; 3],
                fill: None,
                border: None,
                callout: None,
            })),
        }],
        fonts: vec![font()],
        author: String::new(),
    }
}

fn permissions_of(backend: &PdfiumBackend, doc: u64) -> Rights {
    crate::pdf::pdfium::rights_of(backend.engine.docs.get(&doc).unwrap().permissions())
}

/// The owner password, and only that, lifts the restrictions; a wrong password and the user
/// password leave the document as it is. RC4-free: AES-128 and AES-256, with and without a
/// password to open.
#[test]
fn only_the_owner_password_lifts_the_restrictions() {
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let forbidden = Permissions::all() - Permissions::PRINTABLE - Permissions::COPYABLE;
    let mut id = 0;
    for aes256 in [true, false] {
        for user in ["", "user"] {
            id += 1;
            let label = format!("aes256: {aes256}, user: {user:?}");
            let temp = Temp::new(&format!("owner{id}"), &protected(aes256, user, forbidden));
            let info = backend.open(id, &temp.0, open_password(user)).unwrap();
            assert!(!info.may_print && !info.may_copy, "{label}");
            assert!(!info.rights.all(), "{label}");
            let before = permissions_of(&backend, id);
            // Wrong, the user's (which opens the file, with the permissions it has) and none.
            for wrong in ["nope", "user", ""] {
                assert_eq!(
                    backend.unlock(id, wrong).unwrap_err(),
                    UnlockError::Password,
                    "{label}: {wrong:?}"
                );
                assert_eq!(permissions_of(&backend, id), before, "{label}: {wrong:?}");
                assert_eq!(
                    backend.sources[&id].password.as_deref(),
                    open_password(user)
                );
            }
            let rights = backend.unlock(id, "owner").unwrap();
            assert_eq!(rights, Rights::ALL, "{label}");
            assert_eq!(permissions_of(&backend, id), Rights::ALL, "{label}");
            assert_eq!(backend.engine.docs[&id].pages().len(), 2, "{label}");
            assert_eq!(
                backend.sources[&id].password.as_deref(),
                Some("owner"),
                "{label}"
            );
            // Rendering goes on.
            backend.render(&spec(id)).unwrap();
        }
    }
}

fn spec(doc: u64) -> crate::pdf::RenderSpec {
    crate::pdf::RenderSpec {
        doc,
        page: 1,
        width: 150,
        height: 100,
        tile: crate::pdf::Tile {
            x: 0,
            y: 0,
            w: 150,
            h: 100,
        },
        dark: crate::pdf::dark::Dark::Off,
        revision: 0,
        turn: crate::pageview::Turn::R0,
    }
}

/// With an edit session and unsaved changes: the changes, the session and the history stay, the
/// page operations that were refused work afterwards, and what is saved is as protected as the
/// file was.
#[test]
fn unlocking_keeps_the_session_and_its_changes() {
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let forbidden = Permissions::all() - Permissions::ASSEMBLABLE - Permissions::MODIFIABLE;
    let mut id = 10;
    for aes256 in [true, false] {
        for user in ["", "user"] {
            id += 1;
            let label = format!("aes256: {aes256}, user: {user:?}");
            let bytes = protected(aes256, user, forbidden);
            let temp = Temp::new(&format!("session{id}"), &bytes);
            let password = open_password(user);
            backend.open(id, &temp.0, password).unwrap();
            backend
                .edit_install(id, load_file(&temp.0, password).unwrap())
                .unwrap();
            backend.edit(id, &add("Ahoj žaba")).unwrap();
            let rotate = EditOp::Pages(PageOp::Rotate {
                pages: vec![0],
                quarters: 1,
            });
            assert_eq!(
                backend.edit(id, &rotate).unwrap_err(),
                EditError::PagesForbidden,
                "{label}"
            );
            assert_eq!(
                backend.unlock(id, "nope").unwrap_err(),
                UnlockError::Password
            );
            assert_eq!(
                backend.edit(id, &rotate).unwrap_err(),
                EditError::PagesForbidden,
                "{label}: a wrong password changes nothing"
            );
            backend.unlock(id, "owner").unwrap();
            // The change is still there, and the page operation works now.
            assert_eq!(backend.edits[&id].session.annotations().len(), 1, "{label}");
            backend.edit(id, &rotate).unwrap();
            assert_eq!(backend.edits[&id].session.annotations().len(), 1, "{label}");
            // The document on screen is the one with the session.
            assert_eq!(backend.engine.docs[&id].pages().len(), 2, "{label}");
            // Saved: still encrypted, still restricted; the user password still opens it.
            let snapshot = backend.snapshot(id).unwrap();
            assert_eq!(snapshot.password.as_ref().unwrap().0, "owner", "{label}");
            let mut saved = snapshot.base.read_all(0).unwrap();
            saved.extend_from_slice(&snapshot.tail);
            let reopened =
                load(&saved, password.unwrap_or("")).unwrap_or_else(|e| panic!("{label}: {e}"));
            let state = reopened.encryption_state.as_ref().expect(&label);
            assert!(
                !state.permissions().contains(Permissions::ASSEMBLABLE),
                "{label}"
            );
            // Save As, which writes the document again, keeps the encryption too.
            let copy = clean_with(&saved, Some("owner"), None, &Security::Keep)
                .unwrap_or_else(|e| panic!("{label}: {e:?}"))
                .bytes;
            let copy =
                load(&copy, password.unwrap_or("")).unwrap_or_else(|e| panic!("{label}: {e}"));
            let state = copy.encryption_state.as_ref().expect(&label);
            assert!(
                !state.permissions().contains(Permissions::ASSEMBLABLE),
                "{label}"
            );
            assert_eq!(copy.get_pages().len(), 2, "{label}");
        }
    }
}

/// A document without a session is read again from its file, but only while that is the file
/// that was opened.
#[test]
fn a_file_changed_on_disk_is_not_unlocked() {
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let forbidden = Permissions::all() - Permissions::PRINTABLE;
    let mut bytes = protected(true, "", forbidden);
    let temp = Temp::new("changed", &bytes);
    backend.open(30, &temp.0, None).unwrap();
    let before = permissions_of(&backend, 30);
    bytes.extend_from_slice(b"\n% longer\n");
    std::fs::write(&temp.0, &bytes).unwrap();
    assert_eq!(
        backend.unlock(30, "owner").unwrap_err(),
        UnlockError::Changed
    );
    assert_eq!(permissions_of(&backend, 30), before);
    assert_eq!(backend.sources[&30].password, None);
    // Not a document at all.
    assert_eq!(
        backend.unlock(31, "owner").unwrap_err(),
        UnlockError::Other(PdfError::NoSuchTarget)
    );
}

/// A document that is not restricted has nothing to unlock: the owner password is not the one
/// it was opened with only by chance, and a wrong one is refused as before.
#[test]
fn a_document_opened_with_the_owner_password_is_not_restricted() {
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let forbidden = Permissions::all() - Permissions::PRINTABLE;
    let temp = Temp::new("owner-open", &protected(true, "user", forbidden));
    let info = backend.open(40, &temp.0, Some("owner")).unwrap();
    assert!(info.rights.all());
    let info = backend.open(41, &temp.0, Some("user")).unwrap();
    assert!(!info.rights.all());
    assert_eq!(info.rights.denied(), ["unlock.denied.print"]);
}

/// The comments of a document are offered read-only while its permissions forbid changing them;
/// listed again after the owner password they can be changed.
#[test]
fn the_comments_are_listed_again_after_unlocking() {
    use crate::pdf::annot::Access;
    use lopdf::{Object, dictionary};
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let forbidden = Permissions::all() - Permissions::ANNOTABLE - Permissions::FILLABLE;
    let bytes = encrypted_with(true, "", forbidden, |doc| {
        let page = *doc.get_pages().values().next().unwrap();
        let note = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Highlight",
            "Rect" => vec![20.into(), 20.into(), 120.into(), 40.into()],
            "QuadPoints" => vec![
                20.into(), 40.into(), 120.into(), 40.into(),
                20.into(), 20.into(), 120.into(), 20.into(),
            ],
            "C" => vec![1.into(), 1.into(), 0.into()],
            "Contents" => Object::string_literal("note"),
        });
        let page = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
        page.set("Annots", vec![note.into()]);
    });
    let temp = Temp::new("listing", &bytes);
    backend.open(50, &temp.0, None).unwrap();
    let listing = || crate::pdf::edit::list_file(&temp.0, None).unwrap();
    let offered = backend.listed(50, listing()).unwrap();
    assert!(!offered.annots.is_empty());
    assert!(offered.annots.iter().all(|a| a.access == Access::View));
    backend.unlock(50, "owner").unwrap();
    let offered = backend.listed(50, listing()).unwrap();
    assert!(offered.annots.iter().all(|a| a.access == Access::Full));
}
