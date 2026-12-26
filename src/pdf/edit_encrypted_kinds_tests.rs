//! Ordinary protected files of every kind are edited, kept, changed and removed.

use std::collections::BTreeMap;
use std::sync::Arc;

use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
use lopdf::{
    Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream, dictionary,
};

use super::tests::{document, note, saved, session, whole};
use super::*;
use crate::pdf::attach::{AttachedFile, Attachment};

const TITLE: &str = "TITLE-OF-THE-FILE";
const METADATA: &[u8] = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'/>";
const CONTENT: &[u8] = b"CONTENT-OF-THE-STREAM";

#[derive(Clone, Copy, Debug)]
enum Kind {
    Rc4,
    Aes128,
    Aes256,
    Aes256PlainMetadata,
}

const KINDS: [Kind; 4] = [
    Kind::Rc4,
    Kind::Aes128,
    Kind::Aes256,
    Kind::Aes256PlainMetadata,
];

/// A file with a title, an empty string, an empty stream and a stream the catalog names, protected
/// as `kind` says.
fn protected(kind: Kind) -> Vec<u8> {
    let (mut doc, state) = unprotected(kind);
    doc.encrypt(&state).unwrap();
    saved(doc)
}

/// The file of [`protected`] and what protects it.
fn unprotected(kind: Kind) -> (Document, EncryptionState) {
    let mut doc = document(2, 0);
    let info = doc.add_object(dictionary! {
        "Title" => Object::string_literal(TITLE),
        "Subject" => Object::string_literal(""),
    });
    doc.trailer.set("Info", info);
    let empty = doc.add_object(Stream::new(dictionary! {}, Vec::new()));
    let kept = doc.add_object(Stream::new(dictionary! {}, CONTENT.to_vec()));
    let metadata = doc.add_object(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        METADATA.to_vec(),
    ));
    let catalog = doc.catalog_mut().unwrap();
    catalog.set("Metadata", metadata);
    catalog.set("Kept", kept);
    catalog.set("Empty", empty);
    let id = Object::string_literal("0123456789abcdef");
    doc.trailer.set("ID", vec![id.clone(), id]);
    let aes128: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
    let aes256: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
    let std_cf = |filter| BTreeMap::from([(b"StdCF".to_vec(), filter)]);
    let state = match kind {
        Kind::Rc4 => EncryptionState::try_from(EncryptionVersion::V2 {
            document: &doc,
            owner_password: "owner",
            user_password: "user",
            key_length: 128,
            permissions: Permissions::all(),
        }),
        Kind::Aes128 => EncryptionState::try_from(EncryptionVersion::V4 {
            document: &doc,
            encrypt_metadata: true,
            crypt_filters: std_cf(aes128),
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: "owner",
            user_password: "user",
            permissions: Permissions::all(),
        }),
        Kind::Aes256 | Kind::Aes256PlainMetadata => {
            EncryptionState::try_from(EncryptionVersion::V5 {
                encrypt_metadata: matches!(kind, Kind::Aes256),
                crypt_filters: std_cf(aes256),
                file_encryption_key: &[7; 32],
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: "owner",
                user_password: "user",
                permissions: Permissions::all(),
            })
        }
    }
    .unwrap();
    (doc, state)
}

fn check(bytes: &[u8], password: Option<&str>, case: &str) {
    let (doc, _) = read_document(bytes, password).unwrap();
    assert_eq!(doc.get_pages().len(), 2, "{case}");
    let info = doc.trailer.get(b"Info").and_then(Object::as_reference);
    let info = doc.get_dictionary(info.unwrap()).unwrap();
    let title = info.get(b"Title").and_then(Object::as_str).unwrap();
    assert_eq!(title, TITLE.as_bytes(), "{case}");
    for (key, expected) in [(&b"Kept"[..], CONTENT), (b"Metadata", METADATA)] {
        let id = doc.catalog().unwrap().get(key).unwrap();
        let stream = doc.get_object(id.as_reference().unwrap()).unwrap();
        let stream = stream.as_stream().unwrap();
        let content = stream
            .decompressed_content()
            .unwrap_or_else(|_| stream.content.clone());
        assert_eq!(content, expected, "{case}");
    }
}

fn holds(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn every_kind_is_edited_kept_changed_and_removed() {
    for kind in KINDS {
        let base = protected(kind);
        check(&base, Some("user"), "base");

        let mut session = session(&base, Some("user"));
        session.apply(None, Some(note(0, "a note"))).unwrap();
        assert!(!session.tail().unwrap().text_readable, "{kind:?}");
        let edited = whole(&mut session);
        check(&edited, Some("user"), "edited");

        let kept = clean(&edited, Some("user"), None).unwrap().bytes;
        check(&kept, Some("user"), "kept");
        assert!(!holds(&kept, TITLE.as_bytes()), "{kind:?}");

        let new = Security::Change(SecurityChange {
            current_owner: "owner".into(),
            new: Some(NewSecurity {
                open: "new".into(),
                owner: "new-owner".into(),
                permissions: Permissions::all(),
            }),
        });
        let changed = clean_with(&edited, Some("user"), None, &new).unwrap().bytes;
        check(&changed, Some("new"), "changed");
        assert!(!holds(&changed, TITLE.as_bytes()), "{kind:?}");

        let remove = Security::Change(SecurityChange {
            current_owner: "owner".into(),
            new: None,
        });
        let removed = clean_with(&edited, Some("user"), None, &remove)
            .unwrap()
            .bytes;
        check(&removed, None, "removed");
    }
}

#[test]
fn pages_and_attached_files_go_into_a_protected_file() {
    for kind in KINDS {
        let base = protected(kind);
        let mut into = session(&base, Some("user"));
        let set = ImportSet::from_file(&base, Some("user"), &[0]).unwrap();
        into.apply_pages(&PageOp::Insert {
            set: set.into(),
            at: 1,
        })
        .unwrap();
        let file = Annot::Attachment(Attachment {
            page: 0,
            rect: super::tests::rect(10.0, 10.0, 30.0, 30.0),
            icon: Default::default(),
            color: [0, 0, 0],
            comment: String::new(),
            file: AttachedFile::New {
                name: "data.bin".into(),
                data: CONTENT.to_vec().into(),
            },
        });
        into.apply(None, Some(file)).unwrap();
        let bytes = whole(&mut into);
        let (doc, _) = read_document(&bytes, Some("user")).unwrap();
        assert_eq!(doc.get_pages().len(), 3, "{kind:?}");
    }
}

/// A crypt filter the file does not declare means nothing in a plain file.
#[test]
fn a_plain_file_keeps_being_rewritten_whatever_it_names() {
    let mut doc: Document = document(1, 0);
    let id = doc.add_object(Stream::new(
        dictionary! {
            "Filter" => "Crypt",
            "DecodeParms" => dictionary! { "Name" => "Other" },
        },
        CONTENT.to_vec(),
    ));
    doc.catalog_mut().unwrap().set("Kept", id);
    assert!(clean(&saved(doc), None, None).is_ok());
}

/// Some producers leave single strings unencrypted: they are read as they stand.
#[test]
fn strings_left_unencrypted_are_kept_and_protected_on_a_rewrite() {
    const IN_AN_OBJECT: &[u8] = b"LEFT-IN-AN-OBJECT";
    const IN_A_STREAM: &[u8] = b"LEFT-IN-A-STREAM-DICTIONARY";
    for kind in [Kind::Aes128, Kind::Aes256] {
        let (mut doc, state) = unprotected(kind);
        let object = doc.add_object(dictionary! { "Left" => "" });
        let stream = doc.add_object(Stream::new(dictionary! { "Left" => "" }, CONTENT.to_vec()));
        let catalog = doc.catalog_mut().unwrap();
        catalog.set("Object", object);
        catalog.set("Stream", stream);
        doc.encrypt(&state).unwrap();
        let plain = |text: &[u8]| Object::string_literal(text.to_vec());
        let dict = doc.get_object_mut(object).unwrap().as_dict_mut().unwrap();
        dict.set("Left", plain(IN_AN_OBJECT));
        let changed = doc.get_object_mut(stream).unwrap().as_stream_mut().unwrap();
        changed.dict.set("Left", plain(IN_A_STREAM));
        let base = saved(doc);

        let left = |bytes: &[u8], password: Option<&str>, case: &str| {
            check(bytes, password, case);
            let (doc, _) = read_document(bytes, password).unwrap();
            let catalog = doc.catalog().unwrap();
            let id = |key: &[u8]| catalog.get(key).unwrap().as_reference().unwrap();
            let object = doc.get_dictionary(id(b"Object")).unwrap();
            let stream = doc.get_object(id(b"Stream")).unwrap().as_stream().unwrap();
            for (dict, expected) in [(object, IN_AN_OBJECT), (&stream.dict, IN_A_STREAM)] {
                let text = dict.get(b"Left").and_then(Object::as_str).unwrap();
                assert_eq!(text, expected, "{kind:?} {case}");
            }
        };
        let hidden = |bytes: &[u8]| !holds(bytes, IN_AN_OBJECT) && !holds(bytes, IN_A_STREAM);
        left(&base, Some("user"), "base");

        let mut session = session(&base, Some("user"));
        session.apply(None, Some(note(0, "a note"))).unwrap();
        let edited = whole(&mut session);
        left(&edited, Some("user"), "edited");

        let kept = clean(&edited, Some("user"), None).unwrap().bytes;
        left(&kept, Some("user"), "kept");
        assert!(hidden(&kept), "{kind:?}");

        let new = Security::Change(SecurityChange {
            current_owner: "owner".into(),
            new: Some(NewSecurity {
                open: "new".into(),
                owner: "new-owner".into(),
                permissions: Permissions::all(),
            }),
        });
        let changed = clean_with(&edited, Some("user"), None, &new).unwrap().bytes;
        left(&changed, Some("new"), "changed");
        assert!(hidden(&changed), "{kind:?}");

        let remove = Security::Change(SecurityChange {
            current_owner: "owner".into(),
            new: None,
        });
        let removed = clean_with(&edited, Some("user"), None, &remove)
            .unwrap()
            .bytes;
        left(&removed, None, "removed");

        assert!(Source::open(&base, Some("user")).is_ok(), "{kind:?}");
    }
}

/// Some producers leave the XMP packet unencrypted without saying so.
#[test]
fn an_xmp_packet_stored_unencrypted_is_read_as_it_stands() {
    const PACKET: &[u8] = b"<?xpacket begin=''?><x:xmpmeta xmlns:x='adobe:ns:meta/'/>";
    let wide: Vec<u8> = [0xfe, 0xff]
        .into_iter()
        .chain(PACKET.iter().flat_map(|&b| [0, b]))
        .collect();
    let marked = [b"\xef\xbb\xbf\n ".as_slice(), PACKET].concat();
    for kind in [Kind::Aes128, Kind::Aes256] {
        for stored in [PACKET, &marked, &wide] {
            // (A length the cipher cannot have, so decrypting fails for certain.)
            let mut stored = stored.to_vec();
            if stored.len().is_multiple_of(16) {
                stored.push(b'\n');
            }
            let (mut doc, state) = unprotected(kind);
            let id = doc.catalog().unwrap().get(b"Metadata").unwrap();
            let id = id.as_reference().unwrap();
            doc.encrypt(&state).unwrap();
            let metadata = doc.get_object_mut(id).unwrap().as_stream_mut().unwrap();
            metadata.set_content(stored.clone());
            let base = saved(doc);

            let right = |bytes: &[u8], password: Option<&str>| {
                let (doc, _) = read_document(bytes, password).unwrap();
                let id = doc.catalog().unwrap().get(b"Metadata").unwrap();
                let metadata = doc.get_object(id.as_reference().unwrap()).unwrap();
                assert_eq!(metadata.as_stream().unwrap().content, stored, "{kind:?}");
            };
            let kept = clean(&base, Some("user"), None).unwrap().bytes;
            right(&kept, Some("user"));
            assert!(!holds(&kept, &stored), "{kind:?}");

            let new = Security::Change(SecurityChange {
                current_owner: "owner".into(),
                new: Some(NewSecurity {
                    open: "new".into(),
                    owner: "new-owner".into(),
                    permissions: Permissions::all(),
                }),
            });
            let changed = clean_with(&base, Some("user"), None, &new).unwrap().bytes;
            right(&changed, Some("new"));
            assert!(!holds(&changed, &stored), "{kind:?}");

            let remove = Security::Change(SecurityChange {
                current_owner: "owner".into(),
                new: None,
            });
            let removed = clean_with(&base, Some("user"), None, &remove)
                .unwrap()
                .bytes;
            right(&removed, None);
        }
    }
}
