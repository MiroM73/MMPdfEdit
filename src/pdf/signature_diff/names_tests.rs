//! The editor and *Sign Document* in an encrypted file whose names are written with a CR as it is (#230):
//! lopdf decrypts another letter, so they would take the wrong field for the locked one.

use std::time::SystemTime;

use lopdf::{Object, Permissions, dictionary};

use super::misread_tests::undecrypted;
use super::review_tests::cr;
use super::review2_tests::Encrypted;
use super::tests::*;
use crate::pdf::annot::{Access, Annot};
use crate::pdf::edit::sign::{Prepared, SignError, SignSpec, Target, places, prepare};
use crate::pdf::edit::sign_encrypted_tests::{Cipher, protected, read};
use crate::pdf::edit::{EditError, EditSession};
use crate::pdf::field_lock::{Blocked, lock_read_from, names_read_from};
use crate::pdf::signature::tests::page;
use crate::pdf::signature::{field_tree, load};
use crate::sigverify::Later;

/// What the editor says of the only text field, and whether it may be filled in.
pub(super) fn in_editor(data: &[u8]) -> (Option<Blocked>, Access) {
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

pub(super) fn sign(data: &[u8], target: Target) -> Result<Prepared, SignError> {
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

pub(super) const NEW: Target = Target::New {
    page: 0,
    rect: None,
};
pub(super) const EMPTY: Target = Target::Field((13, 0));

/// The base with the empty signature field 13.
pub(super) fn with_empty(e: &Encrypted, objects: &[(u32, &str)], more: &str) -> Vec<u8> {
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
    unclear(&odd);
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
    undecrypted(&data);
    let mut empty = empty;
    breaks(&mut empty);
    undecrypted(&empty);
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

// --- the review of #230 -----------------------------------------------------------------------------

/// Neither the editor nor the signer goes by the names of this file.
#[track_caller]
pub(super) fn unclear(data: &[u8]) {
    // An encrypted file whose table is odd is refused as a whole. No lock may be overlooked in it either.
    if EditSession::load(data.to_vec(), None).err() == Some(EditError::Undecrypted) {
        return undecrypted(data);
    }
    assert_eq!(in_editor(data), (Some(Blocked::Unclear), Access::View));
    let new = places(data, None).unwrap().new_locked;
    assert_eq!(new, Some(Blocked::Unclear));
    let refused = sign(data, NEW).unwrap_err();
    assert_eq!(refused, SignError::Locked(Blocked::Unclear));
}

/// The empty field 13 is neither offered nor signed.
#[track_caller]
fn not_offered(data: &[u8]) {
    let fields = places(data, None).unwrap().fields;
    assert!(fields.iter().all(|f| f.id != (13, 0)), "{fields:?}");
    assert_eq!(sign(data, EMPTY).unwrap_err(), SignError::FieldConstraints);
}

/// `9 0 obj 20 0 R endobj`: lopdf goes on to the object 20. The shape alone is refused, whatever is in there
/// (as the check of the signatures does it), so `\015` makes no difference.
#[test]
fn an_object_that_is_a_reference_itself_is_not_certain() {
    let e = Encrypted::new("");
    let name = e.name_with_cr(20);
    for raw in ["\u{1}", "\\015"] {
        let text = e.octal(20, &name, raw);
        let lock = e.lock(&format!("/Fields[{}]", e.hex(7, &name)));
        let filled = e.field(&text, b"old");
        let refers = " 20 0 R";
        // The field.
        unclear(&e.signed(&[(7, &lock), (9, refers), (20, &filled)]));
        // The signed field with the lock.
        let other = e.lock(&format!("/Fields[{text}]"));
        let plain = e.field(&e.hex(9, &name), b"old");
        unclear(&e.signed(&[(7, refers), (9, &plain), (20, &other)]));
        // The field above.
        let form = "<</Fields[7 0 R 21 0 R]/SigFlags 3>>";
        let above = format!("<</FT/Tx/T{text}/Kids[9 0 R]>>");
        let kid = field("").replace("/FT/Tx/T(name)", "/Parent 21 0 R");
        let objects = [
            (6, form),
            (7, &*lock),
            (9, &kid),
            (20, &above),
            (21, refers),
        ];
        unclear(&e.signed(&objects));
        // An empty signature field with a rule of its own.
        let empty = format!(
            "<</Type/Annot/Subtype/Widget/FT/Sig/Rect[72 400 272 450]/P 3 0 R/F 4/T{}\
             /Lock<</Action/Include/Fields[{text}]>>>>",
            e.hex(20, b"Sig2")
        );
        let objects = [
            (3, &*page("7 0 R 9 0 R 13 0 R")),
            (6, "<</Fields[7 0 R 9 0 R 13 0 R]/SigFlags 3>>"),
            (13, refers),
            (20, &empty),
        ];
        not_offered(&e.signed(&objects));
        // The catalog, with a certification written into it.
        let rule = "<</TransformMethod/FieldMDP/TransformParams<</Action/Include/Fields";
        let perms = format!("/Perms<</DocMDP<</Type/Sig/Reference[{rule}[{text}]>>>>]>>>>");
        let catalog = format!("<<{CATALOG}{perms}>>");
        unclear(&e.signed(&[(1, refers), (9, &plain), (20, &catalog)]));
    }
}

/// `count` references one after the other from the object 100 on, and `last` at their end.
fn chain(count: u32, last: &str) -> Vec<(u32, String)> {
    let next = (0..count - 1).map(|n| (100 + n, format!(" {} 0 R", 101 + n)));
    next.chain([(99 + count, last.to_owned())]).collect()
}

fn joined<'a>(objects: &[(u32, &'a str)], more: &'a [(u32, String)]) -> Vec<(u32, &'a str)> {
    let more = more.iter().map(|(n, body)| (*n, body.as_str()));
    objects.iter().copied().chain(more).collect()
}

/// lopdf follows up to 128 references.
#[test]
fn a_name_behind_many_references_is_not_certain() {
    let e = Encrypted::new("");
    for count in [2, 33, 34, 40, 120] {
        let end = 99 + count;
        let name = e.name_with_cr(end);
        for raw in ["\u{1}", "\\015"] {
            let links = chain(count, &e.octal(end, &name, raw));
            let lock = e.lock(&format!("/Fields[{}]", e.hex(7, &name)));
            let named = e.field(" 100 0 R", b"old");
            let data = e.signed(&joined(&[(7, &lock), (9, &named)], &links));
            unclear(&data);
            let now = e.field(" 100 0 R", b"new");
            let checked = report(&e.later(&data, &[(9, &now)])).later;
            assert!(matches!(checked, Later::NotExamined | Later::NotAllowed));
            let lock = e.lock("/Fields[100 0 R]");
            let plain = e.field(&e.hex(9, &name), b"old");
            unclear(&e.signed(&joined(&[(7, &lock), (9, &plain)], &links)));
            let more = format!(
                "/T{}/Lock<</Action/Include/Fields[100 0 R]>>",
                e.hex(13, b"Sig2")
            );
            not_offered(&with_empty(&e, &joined(&[], &links), &more));
        }
    }
}

/// Giving up says so by itself, whatever the objects on the way look like.
#[test]
fn a_chain_that_is_not_followed_to_its_end_is_told() {
    let found = |count: u32| {
        let links = chain(count, "(name)");
        let named = field("").replace("/T(name)", "/T 100 0 R/Lock<</Fields[100 0 R]>>");
        let mut objects = vec![(9, &*named)];
        objects.extend(links.iter().map(|(n, body)| (*n, body.as_str())));
        let doc = load(&prepared(&objects), None).unwrap().doc;
        let all = names_read_from(&doc, &field_tree(&doc));
        (all.is_some(), lock_read_from(&doc, (9, 0)).is_some())
    };
    assert_eq!(found(20), (true, true));
    assert_eq!(found(40), (false, false));
    assert_eq!(found(120), (false, false));
}

/// A row of the table for an object nobody uses names a place beyond the end.
#[test]
fn a_place_beyond_the_end_of_the_file_is_no_panic() {
    let e = Encrypted::new("");
    let lock = e.lock(&format!("/Fields[{}]", e.hex(7, b"other")));
    let empty = format!(
        "/T{}/Lock<</Action/Include/Fields[{}]>>",
        e.hex(13, b"Sig2"),
        e.hex(13, b"other")
    );
    let beyond = |mut data: Vec<u8>| {
        let at = data.windows(9).position(|w| w == b"\n20 0 obj").unwrap() + 1;
        let row = format!("{at:010} 00000 n");
        let at = data.windows(row.len()).position(|w| w == row.as_bytes());
        data[at.unwrap()..][..10].copy_from_slice(b"0000999999");
        data
    };
    let named = e.field(&e.hex(9, b"name"), b"old");
    let data = e.signed(&[(7, &lock), (9, &named), (20, "null")]);
    assert_eq!(in_editor(&data), (None, Access::Full));
    let data = beyond(data);
    unclear(&data);
    report(&data);
    report(&e.later(&data, &[(9, &e.field(&e.hex(9, b"name"), b"new"))]));
    let data = with_empty(&e, &[(20, "null")], &empty);
    assert!(sign(&data, EMPTY).is_ok());
    undecrypted(&beyond(data));
}

/// lopdf leaves out what is before the first `%PDF-`, and all places move. A copy with well written names
/// before it must not be the one that is looked at.
#[test]
fn a_copy_before_the_header_is_not_looked_at() {
    let e = Encrypted::new("");
    let name = e.name_with_cr(9);
    let lock = e.lock(&format!("/Fields[{}]", e.hex(7, &name)));
    let made = |raw: &str| {
        // (As long as the other one.)
        let length = e.octal(9, &name, "\\015").len();
        let t = format!("{:<length$}", e.octal(9, &name, raw));
        e.signed(&[(7, &lock), (9, &e.field(&t, b"old"))])
    };
    let (good, raw) = (made("\\015"), made("\u{1}"));
    assert_eq!(good.len(), raw.len());
    assert!(matches!(in_editor(&good).0, Some(Blocked::Field { .. })));
    let mut data = good;
    data[4] = b'_';
    data.extend(&raw);
    let read = load(&data, None).unwrap().doc;
    let letters = read.get_dictionary((9, 0)).unwrap().get(b"T").unwrap();
    assert_ne!(letters.as_str().unwrap(), name);
    unclear(&data);
}

/// `(endobj)` in an encrypted file ends the object for lopdf, which then has no such field.
#[test]
fn a_file_with_a_lost_field_is_unclear() {
    let e = Encrypted::new("");
    let lock = e.lock(&format!("/Fields[{}]", e.hex(7, b"other")));
    let with = |text: &str| {
        let filled = e.field(&e.hex(9, b"name"), b"old");
        let filled = filled.replacen("<<", &format!("<</X({text})"), 1);
        e.signed(&[(7, &lock), (9, &filled)])
    };
    let whole = with("endxxx");
    assert!(load(&whole, None).unwrap().doc.has_object((9, 0)));
    assert_eq!(places(&whole, None).unwrap().new_locked, None);
    let data = with("endobj");
    assert!(!load(&data, None).unwrap().doc.has_object((9, 0)));
    let new = places(&data, None).unwrap().new_locked;
    assert_eq!(new, Some(Blocked::Unclear));
    let refused = sign(&data, NEW).unwrap_err();
    assert_eq!(refused, SignError::Locked(Blocked::Unclear));
}

/// How the update with the object stream names its objects.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Table {
    Stream,
    /// A classic table with `/XRefStm`; the member is only in the stream.
    Hybrid,
    /// The classic part says that the member is free.
    HybridFreed,
}

/// An update with the member `number` of the object stream 70 and the plain object 20.
fn with_member(
    e: &Encrypted,
    base: &[u8],
    (number, member): (u32, &str),
    plain: &str,
    table: Table,
) -> Vec<u8> {
    let tail = String::from_utf8_lossy(&base[base.len() - 40..]).into_owned();
    let prev = tail.split_whitespace().rev().nth(1).unwrap();
    let mut data = base.to_vec();
    let of_20 = data.len();
    data.extend(cr(format!("20 0 obj\n{plain}\nendobj\n").into_bytes()));
    let of_70 = data.len();
    let list = format!("{number} 0 ");
    let content = e.cipher(70, format!("{list}{member}").as_bytes());
    let (first, length) = (list.len(), content.len());
    let head = format!("70 0 obj\n<</Type/ObjStm/N 1/First {first}/Length {length}>>\nstream\n");
    data.extend(head.bytes());
    data.extend(content);
    data.extend(b"\nendstream\nendobj\n");
    let of_90 = data.len();
    let mut rows = Vec::new();
    for (kind, place) in [(2, 70), (1, of_20), (1, of_70), (1, of_90)] {
        rows.push(kind);
        rows.extend((place as u32).to_be_bytes());
        rows.push(0);
    }
    let trailer = format!("/Size 200/Info 10 0 R{}/Prev {prev}", e.trailer);
    let length = rows.len();
    let head = format!(
        "90 0 obj\n<</Type/XRef/W[1 4 1]/Index[{number} 1 20 1 70 1 90 1]{trailer}/Length {length}>>\nstream\n"
    );
    data.extend(head.bytes());
    data.extend(rows);
    data.extend(b"\nendstream\nendobj\n");
    let mut start = of_90;
    if table != Table::Stream {
        start = data.len();
        let free = match table {
            Table::HybridFreed => format!("{number} 1\n0000000000 65535 f \n"),
            _ => String::new(),
        };
        let used = [(20, of_20), (70, of_70), (90, of_90)];
        let used = used.map(|(n, at)| format!("{n} 1\n{at:010} 00000 n \n"));
        let used = used.concat();
        let text = format!("xref\n{free}{used}trailer\n<<{trailer}/XRefStm {of_90}>>\n");
        data.extend(text.bytes());
    }
    data.extend(format!("startxref\n{start}\n%%EOF\n").bytes());
    data
}

/// The member of an object stream is not encrypted by itself, but it may be only a reference to an object
/// that is.
#[test]
fn a_member_of_an_object_stream_that_is_a_reference_is_not_certain() {
    let e = Encrypted::new("");
    let name = e.name_with_cr(20);
    let lock = e.lock(&format!("/Fields[{}]", e.hex(7, &name)));
    let named = e.field(&e.hex(9, &name), b"old");
    let refers = |base: &[u8], number: u32, plain: &str, table: Table| {
        let data = with_member(&e, base, (number, "20 0 R"), plain, table);
        let doc = load(&data, None).unwrap().doc;
        assert_eq!(doc.objects[&(number, 0)], Object::Reference((20, 0)));
        assert!(doc.get_dictionary((number, 0)).is_ok());
        data
    };
    let base = e.signed(&[(7, &lock), (9, &named)]);
    // As locked by the shape as with a CR.
    for raw in ["\u{1}", "\\015"] {
        let text = e.octal(20, &name, raw);
        // The field.
        let filled = e.field(&text, b"old");
        for table in [Table::Stream, Table::Hybrid, Table::HybridFreed] {
            unclear(&refers(&base, 9, &filled, table));
        }
        // The signed field with the lock.
        let other = e.lock(&format!("/Fields[{text}]"));
        unclear(&refers(&base, 7, &other, Table::Stream));
        // An empty signature field with a rule of its own.
        let own = |t: &str, name: &str| {
            format!(
                "<</Type/Annot/Subtype/Widget/FT/Sig/Rect[72 400 272 450]/P 3 0 R/F 4/T{t}\
                 /Lock<</Action/Include/Fields[{name}]>>>>"
            )
        };
        let empty = own("(Sig2)", "(other)");
        let objects = [
            (3, &*page("7 0 R 9 0 R 13 0 R")),
            (6, "<</Fields[7 0 R 9 0 R 13 0 R]/SigFlags 3>>"),
            (13, "null"),
        ];
        let base = e.signed(&objects);
        // (A field that is a member itself is offered.)
        let whole = with_member(&e, &base, (13, &empty), "null", Table::Stream);
        let fields = places(&whole, None).unwrap().fields;
        assert!(fields.iter().any(|f| f.id == (13, 0)), "{fields:?}");
        let empty = own(&e.hex(20, b"Sig2"), &text);
        not_offered(&refers(&base, 13, &empty, Table::Stream));
    }
    // Members that hold the field locked nothing before, and do not now.
    let lock = e.lock(&format!("/Fields[{}]", e.hex(7, b"other")));
    let base = e.signed(&[(7, &lock), (9, &named)]);
    for table in [Table::Stream, Table::Hybrid] {
        let whole = with_member(&e, &base, (9, &field("/V(old)")), "null", table);
        assert_eq!(in_editor(&whole), (None, Access::Full), "{table:?}");
    }
}
