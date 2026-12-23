//! What the independent review of signing encrypted documents (#186) found: strings that lopdf does
//! not decrypt, passwords that are encoded in another way, unusual but valid files.

use std::collections::BTreeMap;
use std::sync::Arc;

use lopdf::encryption::crypt_filters::{
    Aes128CryptFilter, Aes256CryptFilter, CryptFilter, Rc4CryptFilter,
};
use lopdf::xref::XrefEntry;
use lopdf::{EncryptionState, EncryptionVersion, Object, Permissions, dictionary};

use super::sign::*;
use super::sign_encrypted_tests::{
    CIPHERS, Cipher, OWNER, check, encrypt_number, entries, existing, form, packed, protected,
    read, read_start, sign, state, with_look, write,
};
use super::sign_rights::SignRights;
use super::sign_tests::{assert_signed_over, field, first_page, spec, visible};
use super::tests::look as drawn;
use super::*;
use crate::pdf::signature::Content;

type Filters = BTreeMap<Vec<u8>, Arc<dyn CryptFilter>>;

fn filters(filter: impl CryptFilter + 'static) -> Filters {
    BTreeMap::from([(b"StdCF".to_vec(), Arc::new(filter) as _)])
}

fn name() -> Vec<u8> {
    b"StdCF".to_vec()
}

fn encrypted(mut doc: Document, state: &EncryptionState, modern: bool) -> Vec<u8> {
    doc.encrypt(state).unwrap();
    write(doc, modern)
}

/// Another last byte but one: only the padding of a short text changes, and only strict readers mind.
fn odd_padding(value: &mut Object) {
    match value {
        Object::String(bytes, _) => bytes[14] ^= 0x55,
        Object::Array(items) => items.iter_mut().for_each(odd_padding),
        Object::Dictionary(d) => d.iter_mut().for_each(|(_, o)| odd_padding(o)),
        _ => {}
    }
}

/// [`form`] with everything the update can take from: an array of annotations of its own that holds
/// a dictionary, a lock of its own, a form of its own. The ids: field, annotations, lock, names,
/// form, another field.
fn rich() -> (Document, [ObjectId; 6]) {
    let mut doc = form();
    let page = first_page(&doc);
    let approval = doc.get_dictionary(page).unwrap().get(b"Annots").unwrap();
    let approval = approval.as_array().unwrap()[0].as_reference().unwrap();
    let other = field(&mut doc, "Other", "Tx");
    let names = doc.add_object(vec![Object::string_literal("Other")]);
    let lock = doc.add_object(dictionary! {
        "Type" => "SigFieldLock", "Action" => "Include", "Fields" => names,
    });
    doc.get_dictionary_mut(approval).unwrap().set("Lock", lock);
    let inline = dictionary! {
        "Type" => "Annot", "Subtype" => "Text", "Contents" => Object::string_literal("Inline"),
        "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()],
    };
    let annots = doc.add_object(vec![
        Object::Reference(approval),
        Object::Reference(other),
        Object::Dictionary(inline),
    ]);
    doc.get_dictionary_mut(page).unwrap().set("Annots", annots);
    let fields = vec![Object::Reference(approval), Object::Reference(other)];
    let acroform = doc.add_object(dictionary! {
        "Fields" => fields, "DA" => Object::string_literal("/F 9 Tf"),
    });
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let catalog = doc.get_dictionary_mut(root).unwrap();
    catalog.set("AcroForm", acroform);
    (doc, [approval, annots, lock, names, acroform, other])
}

#[test]
fn what_was_not_decrypted_is_never_encrypted_again() {
    for cipher in [Cipher::Aes128, Cipher::Aes256] {
        let (doc, ids) = rich();
        let [approval, annots, lock, names, acroform, other] = ids;
        let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        let state = state(&doc, cipher, "", Permissions::all());
        let new = spec(visible());
        let field = spec(Target::Field(approval));
        // The object whose strings lopdf cannot decrypt; may a new field and the field be signed.
        for (broken, new_ok, field_ok) in [
            (None, true, true),
            // Not touched by any of them.
            (Some(other), true, true),
            (Some(lock), true, true),
            (Some(root), false, false),
            (Some(acroform), false, false),
            (Some(annots), false, true),
            (Some(approval), true, false),
            (Some(names), true, false),
        ] {
            let mut doc = doc.clone();
            doc.encrypt(&state).unwrap();
            if let Some(id) = broken {
                odd_padding(doc.get_object_mut(id).unwrap());
            }
            let base = write(doc, false);
            for (spec, ok) in [(&new, new_ok), (&field, field_ok)] {
                let result = sign(&base, None, spec);
                let case = format!("{cipher:?} {broken:?} of {ids:?} {:?}", spec.target);
                match result {
                    Ok(_) => assert!(ok, "{case}"),
                    // (A locked name that is no text any more can be refused before that.)
                    Err(SignError::FieldConstraints) if broken == Some(names) => {}
                    Err(e) => assert!(!ok && e == SignError::Encryption, "{case}: {e:?}"),
                }
            }
        }
    }
}

/// Variants of the standard encryption that are rare, and none of them refused.
#[test]
#[allow(deprecated)]
fn every_variant_that_is_understood_is_signed() {
    let all = Permissions::all();
    let (owner_password, user_password) = (OWNER, "u");
    let mut bases = Vec::new();
    for encrypt_metadata in [true, false] {
        for crypt_filters in [filters(Aes128CryptFilter), filters(Rc4CryptFilter)] {
            let doc = form();
            let version = EncryptionVersion::V4 {
                document: &doc,
                encrypt_metadata,
                crypt_filters,
                stream_filter: name(),
                string_filter: name(),
                owner_password,
                user_password,
                permissions: all,
            };
            let state = EncryptionState::try_from(version).unwrap();
            bases.push(encrypted(doc, &state, false));
        }
        let version = EncryptionVersion::R5 {
            encrypt_metadata,
            crypt_filters: filters(Aes256CryptFilter),
            file_encryption_key: &[9; 32],
            stream_filter: name(),
            string_filter: name(),
            owner_password,
            user_password,
            permissions: all,
        };
        let state = EncryptionState::try_from(version).unwrap();
        bases.push(encrypted(form(), &state, true));
    }
    for key_length in [40, 64] {
        let doc = form();
        let version = EncryptionVersion::V2 {
            document: &doc,
            owner_password,
            user_password,
            key_length,
            permissions: all,
        };
        let state = EncryptionState::try_from(version).unwrap();
        bases.push(encrypted(doc, &state, false));
    }
    bases.push(protected(Cipher::Rc4Short, "u", all, false));
    for (n, base) in bases.iter().enumerate() {
        for spec in [with_look(visible()), spec(existing(base, Some("u")))] {
            let out = sign(base, Some("u"), &spec).unwrap_or_else(|e| panic!("{n}: {e:?}"));
            check(base, &out, Some("u"), &spec);
            if let Some(seen) = drawn(&out, Some("u"), 0) {
                assert_eq!(seen.pages, 1, "{n}");
            }
        }
    }
}

fn renumber(object: &mut Object, from: ObjectId, to: ObjectId) {
    match object {
        Object::Reference(r) if *r == from => *r = to,
        Object::Array(a) => a.iter_mut().for_each(|o| renumber(o, from, to)),
        Object::Dictionary(d) => d.iter_mut().for_each(|(_, o)| renumber(o, from, to)),
        Object::Stream(s) => s.dict.iter_mut().for_each(|(_, o)| renumber(o, from, to)),
        _ => {}
    }
}

/// The generation is a part of the key of an object.
#[test]
fn objects_of_a_later_generation() {
    for cipher in CIPHERS {
        for modern in [false, true] {
            let mut doc = form();
            for id in doc.objects.keys().copied().collect::<Vec<_>>() {
                let to = (id.0, 3);
                let object = doc.objects.remove(&id).unwrap();
                doc.objects.insert(to, object);
                doc.objects.values_mut().for_each(|o| renumber(o, id, to));
                doc.trailer
                    .iter_mut()
                    .for_each(|(_, o)| renumber(o, id, to));
            }
            let state = state(&doc, cipher, "u", Permissions::all());
            let base = encrypted(doc, &state, modern);
            let password = Some("u");
            for spec in [with_look(visible()), with_look(existing(&base, password))] {
                let out = sign(&base, password, &spec).unwrap();
                let doc = read(&out, password);
                let lang = doc.catalog().unwrap().get(b"Lang").unwrap();
                assert_eq!(lang.as_str().unwrap(), b"sk-SK");
                let found = entries(&out, password);
                let signed = found.iter().find(|e| e.content != Content::Unsigned);
                assert_signed_over(&out, signed.unwrap());
                if let (Some(a), Some(b)) = (drawn(&base, password, 0), drawn(&out, password, 0)) {
                    assert!(a.drawn != b.drawn, "{cipher:?} {modern}");
                }
            }
        }
    }
}

/// A table whose trailer names a cross-reference stream (`/XRefStm`) with the packed objects.
#[test]
fn a_hybrid_file() {
    for cipher in CIPHERS {
        let password = Some("u");
        let mut base = packed(cipher, "u", |d| d.has(b"FT"));
        let stream = read_start(&base);
        let doc = read(&base, password);
        let number = encrypt_number(&base);
        let end = base.windows(9).rposition(|w| w == b"startxref").unwrap();
        base.truncate(end);
        let at = base.len();
        let entries = &doc.reference_table.entries;
        let size = entries.keys().max().unwrap() + 1;
        let mut table = format!("xref\n0 {size}\n");
        for n in 0..size {
            table.push_str(&match entries.get(&n) {
                Some(XrefEntry::Normal { offset, .. }) => format!("{offset:010} 00000 n \n"),
                _ => "0000000000 00000 f \n".to_owned(),
            });
        }
        let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap().0;
        table.push_str(&format!(
            "trailer\n<</Size {size}/Root {root} 0 R/Encrypt {number} 0 R/XRefStm {stream}\
             /ID[<07070707070707070707070707070707><07070707070707070707070707070707>]>>\n\
             startxref\n{at}\n%%EOF\n"
        ));
        base.extend(table.bytes());
        for spec in [with_look(visible()), with_look(existing(&base, password))] {
            let out = sign(&base, password, &spec).unwrap();
            check(&base, &out, password, &spec);
        }
    }
}

/// The rights of a file with `owner` and `user` when `given` is entered, for revision 4 and 6. The
/// permissions allow filling only.
fn rights(aes256: bool, owner: &str, user: &str, given: Option<&str>) -> SignRights {
    let doc = form();
    let permissions = Permissions::PRINTABLE | Permissions::FILLABLE;
    let version = if aes256 {
        EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: filters(Aes256CryptFilter),
            file_encryption_key: &[9; 32],
            stream_filter: name(),
            string_filter: name(),
            owner_password: owner,
            user_password: user,
            permissions,
        }
    } else {
        EncryptionVersion::V4 {
            document: &doc,
            encrypt_metadata: true,
            crypt_filters: filters(Aes128CryptFilter),
            stream_filter: name(),
            string_filter: name(),
            owner_password: owner,
            user_password: user,
            permissions,
        }
    };
    let state = EncryptionState::try_from(version).unwrap();
    let base = encrypted(doc, &state, false);
    places(&base, given).unwrap().rights
}

#[test]
fn passwords_that_are_encoded_in_another_way() {
    let restricted = SignRights {
        field: true,
        ..SignRights::default()
    };
    // Revision 4. (owner, user, given, is it the owner's)
    for (owner, user, given, all) in [
        ("heslo ä", "", "heslo ä", true),
        ("heslo š", "", "heslo š", true),
        // The bytes of "heslo ä" in UTF-8, as some programs store them.
        ("heslo Ã¤", "", "heslo ä", true),
        // Characters PDFDocEncoding does not have are never left out silently.
        ("heslo ", "", "heslo č", false),
        ("", "", "č", false),
        ("", "", "\u{1F929}", false),
        // An empty owner password: the user's opens the file and is not the owner's.
        ("", "u", "u", false),
        ("", "u", "", false),
        ("owner", "", "zle", false),
    ] {
        let expected = if all { SignRights::ALL } else { restricted };
        let found = rights(false, owner, user, Some(given));
        assert_eq!(found, expected, "R4 {owner:?} {user:?} {given:?}");
    }
    for (owner, user, given, all) in [
        ("heslo č", "", "heslo č", true),
        ("a b", "", "a\u{a0}b", true),
        ("", "u", "u", false),
        // (Nothing is left of a soft hyphen.)
        ("", "", "\u{ad}", false),
        ("x", "", "\u{1F929}", false),
    ] {
        let expected = if all { SignRights::ALL } else { restricted };
        let found = rights(true, owner, user, Some(given));
        assert_eq!(found, expected, "R6 {owner:?} {user:?} {given:?}");
    }
}
