//! The editor and *Sign Document* in an encrypted file whose names are written with a CR as it is (#230):
//! lopdf decrypts another letter, so they would take the wrong field for the locked one.

use std::time::SystemTime;

use lopdf::{Object, Permissions, dictionary};

use super::review_tests::cr;
use super::review2_tests::Encrypted;
use super::tests::*;
use crate::pdf::annot::{Access, Annot};
use crate::pdf::edit::EditSession;
use crate::pdf::edit::sign::{Prepared, SignError, SignSpec, Target, places, prepare};
use crate::pdf::edit::sign_encrypted_tests::{Cipher, protected, read};
use crate::pdf::field_lock::Blocked;
use crate::pdf::signature::load;
use crate::pdf::signature::tests::page;

/// What the editor says of the only text field, and whether it may be filled in.
fn in_editor(data: &[u8]) -> (Option<Blocked>, Access) {
    let session = EditSession::load(data.to_vec(), None).unwrap();
    let found = session
        .annotations()
        .into_iter()
        .find_map(|l| match l.annot {
            Annot::Field(field) => Some((field.design.locked.clone(), l.access)),
            _ => None,
        });
    found.expect("a text field")
}

fn sign(data: &[u8], target: Target) -> Result<Prepared, SignError> {
    let spec = SignSpec {
        target,
        name: String::new(),
        reason: String::new(),
        location: String::new(),
        contact: String::new(),
        time: SystemTime::UNIX_EPOCH,
        certify: None,
        look: None,
    };
    prepare(data, None, &spec, 1000)
}

const NEW: Target = Target::New {
    page: 0,
    rect: None,
};
const EMPTY: Target = Target::Field((13, 0));

/// The base with the empty signature field 13.
fn with_empty(e: &Encrypted, objects: &[(u32, &str)], more: &str) -> Vec<u8> {
    let empty =
        format!("<</Type/Annot/Subtype/Widget/FT/Sig/Rect[72 400 272 450]/P 3 0 R/F 4{more}>>");
    let list = page("7 0 R 9 0 R 13 0 R");
    let form = "<</Fields[7 0 R 9 0 R 13 0 R]/SigFlags 3>>";
    let mut all = vec![(3, &*list), (6, form), (13, &empty)];
    all.extend(objects);
    e.signed(&all)
}

#[test]
fn a_field_with_a_cr_in_its_encrypted_name_is_not_taken_for_a_free_one() {
    let e = Encrypted::new("");
    // The name is in the field, or an object of its own.
    for object in [9, 14] {
        let name = e.name_with_cr(object);
        let made = |action: &str, locked: &[u8], raw: &str| {
            let text = e.octal(object, &name, raw);
            let (t, own) = match object {
                9 => (&*text, "null"),
                _ => (" 14 0 R", &*text),
            };
            let lock = e.lock(&format!("/Fields[{}]", e.hex(7, locked)));
            let lock = lock.replace("/Include", action);
            e.signed(&[(7, &lock), (9, &e.field(t, b"old")), (14, own)])
        };
        let (blocked, access) = in_editor(&made("/Include", &name, "\\015"));
        assert!(
            matches!(blocked, Some(Blocked::Field { .. })),
            "{blocked:?}"
        );
        assert_eq!(access, Access::View);
        let (blocked, access) = in_editor(&made("/Include", b"other", "\\015"));
        assert_eq!((blocked, access), (None, Access::Full));
        let (blocked, access) = in_editor(&made("/Exclude", &name, "\\015"));
        assert_eq!((blocked, access), (None, Access::Full));
        for (action, locked) in [
            ("/Include", &name[..]),
            ("/Include", b"other"),
            ("/Exclude", b"x"),
        ] {
            let data = made(action, locked, "\u{1}");
            assert_eq!(in_editor(&data), (Some(Blocked::Unclear), Access::View));
            let found = places(&data, None).unwrap();
            assert_eq!(found.new_locked, Some(Blocked::Unclear));
            let refused = sign(&data, NEW).unwrap_err();
            assert_eq!(refused, SignError::Locked(Blocked::Unclear));
        }
    }
}

#[test]
fn a_lock_with_a_cr_in_an_encrypted_name_locks_every_field() {
    let e = Encrypted::new("");
    for object in [7, 14] {
        let name = e.name_with_cr(object);
        let made = |raw: &str| {
            let text = e.octal(object, &name, raw);
            let list = format!("[{text}]");
            let direct = format!("/Fields[{text}]");
            let rules = if object == 7 {
                vec![(&*direct, "null")]
            } else {
                vec![("/Fields[14 0 R]", &*text), ("/Fields 14 0 R", &list)]
            };
            let made = rules.iter().map(|(rule, other)| {
                let filled = e.field(&e.hex(9, &name), b"old");
                e.signed(&[(7, &e.lock(rule)), (9, &filled), (14, other)])
            });
            made.collect::<Vec<_>>()
        };
        for data in made("\\015") {
            let (blocked, _) = in_editor(&data);
            assert!(
                matches!(blocked, Some(Blocked::Field { .. })),
                "{blocked:?}"
            );
            assert_eq!(places(&data, None).unwrap().new_locked, None);
            assert!(sign(&data, NEW).is_ok());
        }
        for data in made("\u{1}") {
            assert_eq!(in_editor(&data), (Some(Blocked::Unclear), Access::View));
            let refused = sign(&data, NEW).unwrap_err();
            assert_eq!(refused, SignError::Locked(Blocked::Unclear));
        }
    }
}

/// The rule of the reference in the signature itself.
#[test]
fn the_rule_of_the_signature_has_no_cr_either() {
    let e = Encrypted::new("");
    let name = e.name_with_cr(15);
    let made = |raw: &str| {
        let rule = "<</TransformMethod/FieldMDP/TransformParams 15 0 R>>";
        let params = format!(
            "<</Type/TransformParams/V/1.2/Action/Include/Fields[{}]>>",
            e.octal(15, &name, raw)
        );
        let text = String::from_utf8_lossy(&prepared(&[])).into_owned();
        let value = &text[text.find("\n8 0 obj\n").unwrap() + 9..];
        let value = &value[..value.find("\nendobj").unwrap()];
        let value = value.replace("/Name(", &format!("/Reference[{rule}]/Name("));
        let filled = e.field(&e.hex(9, &name), b"old");
        e.signed(&[(8, &value), (9, &filled), (15, &params)])
    };
    let (blocked, _) = in_editor(&made("\\015"));
    assert!(
        matches!(blocked, Some(Blocked::Field { .. })),
        "{blocked:?}"
    );
    assert_eq!(in_editor(&made("\u{1}")).0, Some(Blocked::Unclear));
}

/// An empty signature field is not signed when its own rule would be copied with another name.
#[test]
fn the_own_lock_of_a_field_is_not_copied_with_a_cr() {
    let e = Encrypted::new("");
    for object in [13, 14, 16] {
        let name = e.name_with_cr(object);
        let made = |raw: &str| {
            let text = e.octal(object, &name, raw);
            let rule = |names: &str| format!("<</Action/Include/Fields {names}>>");
            let (lock, own, other) = match object {
                13 => (rule(&format!("[{text}]")), "null".into(), "null".into()),
                14 => (rule("[14 0 R]"), text, "null".into()),
                _ => (" 16 0 R".into(), "null".into(), rule(&format!("[{text}]"))),
            };
            let more = format!("/T{}/Lock{lock}", e.hex(13, b"Sig2"));
            with_empty(&e, &[(14, &own), (16, &other)], &more)
        };
        let good = made("\\015");
        let fields = places(&good, None).unwrap().fields;
        assert_eq!(fields.len(), 1);
        assert!(fields[0].lock.names(std::str::from_utf8(&name).unwrap()));
        let signed = sign(&good, EMPTY).unwrap().bytes;
        let doc = load(&signed, None).unwrap().doc;
        let field = doc.get_dictionary((13, 0)).unwrap();
        let value = field.get(b"V").unwrap().as_reference().unwrap();
        let value = format!("{:?}", doc.get_dictionary(value).unwrap());
        assert!(
            value.contains(std::str::from_utf8(&name).unwrap()),
            "{value}"
        );
        let raw = made("\u{1}");
        assert!(places(&raw, None).unwrap().fields.is_empty());
        assert_eq!(sign(&raw, EMPTY).unwrap_err(), SignError::FieldConstraints);
        // Nothing is locked yet.
        assert_eq!(in_editor(&raw), (None, Access::Full));
        assert!(sign(&raw, NEW).is_ok());
    }
}

/// An earlier signature locks the field that is to be signed.
#[test]
fn a_locked_signature_field_with_a_cr_in_its_name_is_not_signed() {
    let e = Encrypted::new("");
    let name = e.name_with_cr(13);
    let made = |raw: &str| {
        let lock = e.lock(&format!("/Fields[{}]", e.hex(7, &name)));
        let more = format!("/T{}", e.octal(13, &name, raw));
        with_empty(&e, &[(7, &lock)], &more)
    };
    let blocked = |data: &[u8]| {
        let listed = places(data, None).unwrap().fields.remove(0).locked.unwrap();
        assert_eq!(
            sign(data, EMPTY).unwrap_err(),
            SignError::Locked(listed.clone())
        );
        listed
    };
    assert!(matches!(blocked(&made("\\015")), Blocked::Field { .. }));
    assert_eq!(blocked(&made("\u{1}")), Blocked::Unclear);
}

/// Only the names count: a CR in the other texts of the same objects changes nothing, nor one in a name
/// when no lock goes by names.
#[test]
fn a_cr_in_other_texts_locks_nothing() {
    let e = Encrypted::new("");
    let with_cr = |object: u32| e.octal(object, &e.name_with_cr(object), "\u{1}");
    let text = with_cr(9);
    let more = format!("/TU{text}/DA{text}/AA<</K<</S/ResetForm/Fields[{text}]>>>>>>");
    let own = |t: &str| {
        let own = field(&format!("/V{text}{more}"));
        own.replace(">>>>>>>>", ">>>>>>")
            .replace("/T(name)", &format!("/T{t}"))
    };
    let lock = e.lock(&format!("/Fields[{}]", e.hex(7, b"other")));
    let lock = lock.replace("/Rect", &format!("/TU{}/Rect", with_cr(7)));
    let named = own(&e.hex(9, b"name"));
    let data = e.signed(&[(7, &lock), (9, &named)]);
    assert_eq!(in_editor(&data), (None, Access::Full));
    assert!(sign(&data, NEW).is_ok());
    // The name of the field has nothing to do with a rule about all fields, or with none.
    let all = lock.replace("/Include", "/All");
    let unlocked = "<</Type/Annot/Subtype/Widget/FT/Sig/V 8 0 R/Rect[72 600 272 650]/P 3 0 R>>";
    let named = own(&text);
    let (blocked, _) = in_editor(&e.signed(&[(7, &all), (9, &named)]));
    assert!(
        matches!(blocked, Some(Blocked::Field { .. })),
        "{blocked:?}"
    );
    let data = e.signed(&[(7, unlocked), (9, &named)]);
    assert_eq!(in_editor(&data), (None, Access::Full));
}

/// An entry of the table for another object leads to a second object 14, which lopdf takes. The one at the
/// place of 14 is written well.
#[test]
fn an_object_from_another_place_is_not_certain() {
    let e = Encrypted::new("");
    let name = e.name_with_cr(14);
    let lock = e.lock(&format!("/Fields[{}]", e.hex(7, &name)));
    let made = |raw: &str| {
        let (own, second) = (e.octal(14, &name, "\\015"), e.octal(14, &name, raw));
        let field = e.field(" 14 0 R", b"old");
        e.signed(&[(7, &lock), (9, &field), (14, &own), (20, &second)])
    };
    let data = made("\u{1}");
    let (blocked, _) = in_editor(&data);
    assert!(
        matches!(blocked, Some(Blocked::Field { .. })),
        "{blocked:?}"
    );
    let at = data.windows(9).position(|w| w == b"\n20 0 obj").unwrap();
    let mut odd = data;
    odd[at + 1..at + 3].copy_from_slice(b"14");
    let read = load(&odd, None).unwrap().doc;
    let letters = read.objects[&(14, 0)].as_str().unwrap();
    assert_ne!(letters, name, "lopdf takes the object at its place");
    assert_eq!(in_editor(&odd), (Some(Blocked::Unclear), Access::View));
}

/// A table that was made anew says nothing certain about the places. (Such a file is only listed.)
#[test]
fn a_repaired_file_with_a_lock_is_unclear() {
    let e = Encrypted::new("");
    let lock = e.lock(&format!("/Fields[{}]", e.hex(7, b"other")));
    let mut data = e.signed(&[(7, &lock)]);
    let empty = e.signed(&[]);
    assert_eq!(places(&data, None).unwrap().new_locked, None);
    let breaks = |data: &mut Vec<u8>| {
        let at = data.windows(9).rposition(|w| w == b"startxref").unwrap();
        data[at + 10..at + 13].copy_from_slice(b"999");
        assert!(load(data, None).unwrap().damaged);
    };
    breaks(&mut data);
    let found = places(&data, None).unwrap();
    assert_eq!(found.new_locked, Some(Blocked::Unclear));
    let mut empty = empty;
    breaks(&mut empty);
    assert_eq!(places(&empty, None).unwrap().new_locked, None);
}

/// Files as this program writes them, with every encryption, with and without object streams.
#[test]
fn a_lock_in_an_ordinary_encrypted_file_is_read_as_before() {
    for cipher in [Cipher::Rc4, Cipher::Aes128, Cipher::Aes256] {
        for modern in [false, true] {
            let data = protected(cipher, "", Permissions::all(), modern);
            let doc = read(&data, None);
            let mut update = lopdf::IncrementalDocument::create_from(data.clone(), doc);
            let empty = places(&data, None).unwrap().fields.remove(0);
            update.opt_clone_object_to_new_document(empty.id).unwrap();
            let names = vec![
                Object::string_literal("a\rb"),
                Object::string_literal("other"),
            ];
            let lock = dictionary! { "Action" => "Include", "Fields" => names };
            let field = update.new_document.get_dictionary_mut(empty.id).unwrap();
            field.set("Lock", lock);
            let mut data = Vec::new();
            update.save_to(&mut data).unwrap();
            // (`a\rb` has a control character, so it is no certain name.)
            assert!(places(&data, None).unwrap().fields.is_empty());

            let doc = read(&data, None);
            let mut update = lopdf::IncrementalDocument::create_from(data, doc);
            update.opt_clone_object_to_new_document(empty.id).unwrap();
            let names = vec![Object::string_literal("other")];
            let lock = dictionary! { "Action" => "Include", "Fields" => names };
            let field = update.new_document.get_dictionary_mut(empty.id).unwrap();
            field.set("Lock", lock);
            let mut data = Vec::new();
            update.save_to(&mut data).unwrap();
            let signed = sign(&data, Target::Field(empty.id)).unwrap().bytes;
            let found = places(&signed, None).unwrap();
            assert_eq!(found.new_locked, None, "{cipher:?} {modern}");
            assert!(sign(&signed, NEW).is_ok(), "{cipher:?} {modern}");
        }
    }
}

/// Without encryption nothing is asked of the bytes: the name itself says it.
#[test]
fn a_file_without_encryption_is_read_as_before() {
    let lock = |name: &str| {
        format!(
            "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1)/V 8 0 R/Rect[72 600 272 650]/P 3 0 R\
             /F 132/Lock<</Type/SigFieldLock/Action/Include/Fields[{name}]>>>>"
        )
    };
    let free = cr(prepared(&[
        (7, &lock("(other)")),
        (9, &field("/TU(a\u{1}b)")),
    ]));
    assert_eq!(in_editor(&free), (None, Access::Full));
    let raw = cr(prepared(&[(7, &lock("(\\376\\377\\001\u{1})"))]));
    let (blocked, access) = in_editor(&raw);
    assert!(blocked.is_some() && access == Access::View);
}
