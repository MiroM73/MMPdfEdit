//! Tests of signing encrypted documents (#186): what of the update is in clear and what is not
//! (looked up in the raw bytes, not only through the parser), the permissions, and the encryptions
//! that are refused. PDFium, a second implementation, draws the results.

use std::collections::BTreeMap;
use std::sync::Arc;

use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
use lopdf::encryption::encrypt_object;
use lopdf::xref::{XrefEntry, XrefType};
use lopdf::{
    EncryptionState, EncryptionVersion, LoadOptions, Object, Permissions, Stream, StringFormat,
    Writer, dictionary,
};

use super::sign::*;
use super::sign_rights::{Forbidden, SignRights};
use super::sign_tests::{Fake, assert_signed_over, field, first_page, look, spec, visible};
use super::tests::{document, look as drawn, saved};
use super::*;
use crate::pdf::signature::{self, Content, SigEntry, Structure};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Cipher {
    /// 40 bits, security handler of revision 2.
    Rc4Short,
    Rc4,
    Aes128,
    Aes256,
}

/// The three of the acceptance criteria.
pub(super) const CIPHERS: [Cipher; 3] = [Cipher::Rc4, Cipher::Aes128, Cipher::Aes256];
pub(super) const OWNER: &str = "owner";

pub(crate) fn state(
    doc: &Document,
    cipher: Cipher,
    user: &str,
    permissions: Permissions,
) -> EncryptionState {
    let filters = |filter: Arc<dyn CryptFilter>| BTreeMap::from([(b"StdCF".to_vec(), filter)]);
    let name = b"StdCF".to_vec();
    let version = match cipher {
        Cipher::Rc4Short => EncryptionVersion::V1 {
            document: doc,
            owner_password: OWNER,
            user_password: user,
            permissions,
        },
        Cipher::Rc4 => EncryptionVersion::V2 {
            document: doc,
            owner_password: OWNER,
            user_password: user,
            key_length: 128,
            permissions,
        },
        Cipher::Aes128 => EncryptionVersion::V4 {
            document: doc,
            encrypt_metadata: true,
            crypt_filters: filters(Arc::new(Aes128CryptFilter)),
            stream_filter: name.clone(),
            string_filter: name,
            owner_password: OWNER,
            user_password: user,
            permissions,
        },
        Cipher::Aes256 => EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: filters(Arc::new(Aes256CryptFilter)),
            file_encryption_key: &[9; 32],
            stream_filter: name.clone(),
            string_filter: name,
            owner_password: OWNER,
            user_password: user,
            permissions,
        },
    };
    EncryptionState::try_from(version).unwrap()
}

/// A page with an empty signature field on it and a string in the catalog.
pub(super) fn form() -> Document {
    let mut doc = document(1, 0);
    let page = first_page(&doc);
    let empty = field(&mut doc, "Approval", "Sig");
    let annots = vec![Object::Reference(empty)];
    doc.get_dictionary_mut(page).unwrap().set("Annots", annots);
    let fields = vec![Object::Reference(empty)];
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let catalog = doc.get_dictionary_mut(root).unwrap();
    catalog.set("AcroForm", dictionary! { "Fields" => fields });
    catalog.set("Lang", Object::string_literal("sk-SK"));
    doc
}

/// [`form`] encrypted; with a cross-reference stream or a plain table.
pub(crate) fn protected(cipher: Cipher, user: &str, allowed: Permissions, modern: bool) -> Vec<u8> {
    let mut doc = form();
    let state = state(&doc, cipher, user, allowed);
    doc.encrypt(&state).unwrap();
    write(doc, modern)
}

pub(super) fn write(mut doc: Document, modern: bool) -> Vec<u8> {
    // (A new document of lopdf gets a cross-reference stream unless it is told otherwise.)
    doc.reference_table.cross_reference_type = if modern {
        XrefType::CrossReferenceStream
    } else {
        XrefType::CrossReferenceTable
    };
    let bytes = saved(doc);
    assert_eq!(has_table(&bytes), !modern);
    bytes
}

/// Whether the last cross-reference section is a plain table.
fn has_table(bytes: &[u8]) -> bool {
    let xref = read_start(bytes);
    bytes[xref..].starts_with(b"xref")
}

pub(super) fn read_start(bytes: &[u8]) -> usize {
    let key = b"startxref\n";
    let at = bytes.windows(key.len()).rposition(|w| w == key).unwrap() + key.len();
    let digits = bytes[at..].iter().take_while(|b| b.is_ascii_digit());
    let digits: String = digits.map(|&b| b as char).collect();
    digits.parse().unwrap()
}

/// [`form`] as Acrobat writes it: the dictionaries packed in one encrypted object stream.
/// `pack`: which of the dictionaries.
pub(super) fn packed(cipher: Cipher, user: &str, pack: fn(&Dictionary) -> bool) -> Vec<u8> {
    let doc = form();
    let state = state(&doc, cipher, user, Permissions::all());
    let (container, encrypt, xref) = (doc.max_id + 1, doc.max_id + 2, doc.max_id + 3);
    let (mut head, mut body, mut inside) = (String::new(), Vec::new(), Vec::new());
    let mut alone = Vec::new();
    for (&id, object) in &doc.objects {
        if !object.as_dict().is_ok_and(pack) {
            alone.push((id.0, object.clone()));
            continue;
        }
        head.push_str(&format!("{} {} ", id.0, body.len()));
        Writer::write_object(&mut body, object).unwrap();
        body.push(b' ');
        inside.push(id.0);
    }
    let first = head.len() as i64;
    let content = [head.as_bytes(), &body].concat();
    let dict = dictionary! { "Type" => "ObjStm", "N" => inside.len() as i64, "First" => first };
    alone.push((container, Stream::new(dict, content).into()));
    let mut out = b"%PDF-1.7\n".to_vec();
    // (kind, second, third) of every row.
    let mut rows = vec![(0u8, 0u32, 0u16); xref as usize + 1];
    let mut put = |out: &mut Vec<u8>, number: u32, object: &Object| {
        rows[number as usize] = (1, out.len() as u32, 0);
        out.extend(format!("{number} 0 obj\n").bytes());
        Writer::write_object(out, object).unwrap();
        out.extend(b"\nendobj\n");
    };
    for (number, mut object) in alone {
        encrypt_object(&state, (number, 0), &mut object).unwrap();
        put(&mut out, number, &object);
    }
    put(&mut out, encrypt, &state.encode().unwrap().into());
    for (index, &number) in inside.iter().enumerate() {
        rows[number as usize] = (2, container, index as u16);
    }
    let at = out.len();
    rows[xref as usize] = (1, at as u32, 0);
    let mut table = Vec::new();
    for (kind, second, third) in rows {
        table.push(kind);
        table.extend(second.to_be_bytes());
        table.extend(third.to_be_bytes());
    }
    let mut dict = doc.trailer.clone();
    dict.set("Type", "XRef");
    dict.set("Size", i64::from(xref) + 1);
    dict.set("W", vec![1.into(), 4.into(), 2.into()]);
    dict.set("Encrypt", Object::Reference((encrypt, 0)));
    out.extend(format!("{xref} 0 obj\n").bytes());
    Writer::write_object(&mut out, &Stream::new(dict, table).into()).unwrap();
    out.extend(format!("\nendobj\nstartxref\n{at}\n%%EOF\n").bytes());
    out
}

pub(super) fn sign(
    bytes: &[u8],
    password: Option<&str>,
    spec: &SignSpec,
) -> Result<Vec<u8>, SignError> {
    let signer = Fake::new();
    seal(prepare(bytes, password, spec, signer.reserve())?, &signer)
}

pub(crate) fn read(bytes: &[u8], password: Option<&str>) -> Document {
    let options = LoadOptions::with_password(password.unwrap_or_default());
    Document::load_mem_with_options(bytes, options).unwrap()
}

pub(super) fn entries(bytes: &[u8], password: Option<&str>) -> Vec<SigEntry> {
    signature::scan(bytes, password).unwrap().entries
}

fn holds(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle)
}

/// Whether `value` can be read in `bytes`: as it is or as hex.
fn in_clear(bytes: &[u8], value: &[u8]) -> bool {
    let upper: String = value.iter().map(|b| format!("{b:02X}")).collect();
    holds(bytes, value)
        || holds(bytes, upper.as_bytes())
        || holds(bytes, upper.to_lowercase().as_bytes())
}

/// Every string of an object, but `/Contents` of a signature.
fn strings<'a>(object: &'a Object, out: &mut Vec<&'a [u8]>) {
    let mut dict = |d: &'a Dictionary| {
        for (key, value) in d {
            if !(key == b"Contents" && d.has_type(b"Sig")) {
                strings(value, out);
            }
        }
    };
    match object {
        Object::String(s, _) => out.push(s),
        Object::Array(items) => items.iter().for_each(|o| strings(o, out)),
        Object::Dictionary(d) => dict(d),
        Object::Stream(s) => dict(&s.dict),
        _ => {}
    }
}

/// The last `/Encrypt` of the raw bytes: the number of its object.
pub(super) fn encrypt_number(bytes: &[u8]) -> String {
    let key = b"/Encrypt ";
    let at = bytes.windows(key.len()).rposition(|w| w == key).unwrap() + key.len();
    let digits = bytes[at..].iter().take_while(|b| b.is_ascii_digit());
    digits.map(|&b| b as char).collect()
}

/// Checks the update of a signature on the raw bytes; the entry of the signature.
pub(super) fn check(base: &[u8], out: &[u8], password: Option<&str>, spec: &SignSpec) -> SigEntry {
    assert!(out.starts_with(base), "the file is only extended");
    let tail = &out[base.len()..];
    assert_eq!(
        has_table(out),
        has_table(base),
        "the kind of the table stays"
    );
    // The texts, in every way they could be written.
    let date = super::write::pdf_date(spec.time);
    for text in [&spec.name, &spec.reason, &spec.location, &date] {
        let wide = super::write::utf16(text);
        assert!(!in_clear(tail, text.as_bytes()), "{text}");
        assert!(!in_clear(tail, wide.as_str().unwrap()), "{text}");
        assert!(!in_clear(tail, &wide.as_str().unwrap()[2..]), "{text}");
    }
    // Every string and stream of every object of the update.
    let doc = read(out, password);
    let mut seen = (0, 0);
    for (&number, entry) in &doc.reference_table.entries {
        let XrefEntry::Normal { offset, .. } = entry else {
            continue;
        };
        if (*offset as usize) < base.len() {
            continue;
        }
        let Some(object) = doc.objects.get(&(number, 0)) else {
            continue;
        };
        if object.type_name().is_ok_and(|t| t == b"XRef") {
            continue;
        }
        let mut found = Vec::new();
        strings(object, &mut found);
        for value in found.into_iter().filter(|v| v.len() > 3) {
            seen.0 += 1;
            // With its brackets: a name can have the same letters (/Identity).
            let hex: String = value.iter().map(|b| format!("{b:02X}")).collect();
            let literal = [b"(", value, b")"].concat();
            let clear = holds(tail, &literal) || holds(tail, hex.as_bytes());
            assert!(!clear, "{number}: {value:?}");
        }
        if let Object::Stream(s) = object {
            seen.1 += 1;
            assert!(s.content.len() > 8 && !holds(tail, &s.content), "{number}");
        }
    }
    assert!(seen.0 >= 5, "{seen:?}");
    assert_eq!(seen.1 > 0, spec.look.is_some(), "{seen:?}");
    // Encrypted as before: the same dictionary, which is not written again, and the same /ID.
    let number = encrypt_number(base);
    assert_eq!(encrypt_number(tail), number);
    assert!(!holds(tail, format!("\n{number} 0 obj").as_bytes()));
    let before = read(base, password);
    assert_eq!(
        doc.trailer.get(b"ID").unwrap(),
        before.trailer.get(b"ID").unwrap()
    );
    assert_eq!(doc.catalog().unwrap().get(b"Lang").unwrap(), &{
        Object::string_literal("sk-SK")
    });
    // The signature is the one that covers the whole file; its gap is the CMS in clear.
    let entry = entries(out, password)
        .into_iter()
        .find(|e| matches!(&e.content, Content::Cms(c) if c.covers_whole_file))
        .expect("a signature that covers the file");
    assert_signed_over(out, &entry);
    let Content::Cms(found) = &entry.content else {
        unreachable!()
    };
    let covered = found.covered;
    assert_eq!(covered.end, out.len());
    let hex: String = found.der.iter().map(|b| format!("{b:02X}")).collect();
    let gap = &out[covered.gap_start..covered.gap_end];
    assert!(gap.starts_with(format!("<{hex}00").as_bytes()) && gap.ends_with(b"0>"));
    assert_eq!(entry.name.as_deref(), Some(spec.name.as_str()));
    assert_eq!(entry.reason.as_deref(), Some(spec.reason.as_str()));
    assert_eq!(entry.location.as_deref(), Some(spec.location.as_str()));
    assert_eq!(entry.date.as_deref(), Some(date.as_str()));
    entry
}

pub(super) fn invisible() -> Target {
    Target::New {
        page: 0,
        rect: None,
    }
}

/// The empty field of the document.
pub(super) fn existing(bytes: &[u8], password: Option<&str>) -> Target {
    Target::Field(places(bytes, password).unwrap().fields[0].id)
}

pub(super) fn with_look(target: Target) -> SignSpec {
    let mut spec = spec(target);
    spec.look = Some(look(true));
    spec
}

#[test]
fn every_kind_of_signature_in_every_encryption() {
    let plain = write(form(), false);
    let shown = |bytes: &[u8], password: Option<&str>| drawn(bytes, password, 0);
    for cipher in CIPHERS {
        for user in ["heslo", ""] {
            for modern in [false, true] {
                let base = protected(cipher, user, Permissions::all(), modern);
                let password = Some(user).filter(|u| !u.is_empty());
                // (PDFium draws the widgets of a form in both pictures.)
                let before = shown(&base, password).map(|s| s.drawn);
                let mut certified = spec(visible());
                certified.certify = Some(2);
                let specs = [
                    with_look(visible()),
                    spec(invisible()),
                    with_look(existing(&base, password)),
                    certified,
                ];
                for (n, spec) in specs.iter().enumerate() {
                    let case = format!("{cipher:?} {user:?} {modern} {n}");
                    let out =
                        sign(&base, password, spec).unwrap_or_else(|e| panic!("{case} {e:?}"));
                    let entry = check(&base, &out, password, spec);
                    let field = if n == 2 { "Approval" } else { "Signature1" };
                    assert_eq!(entry.field, field, "{case}");
                    assert_eq!(entry.docmdp, spec.certify, "{case}");
                    // PDFium draws what it draws of the same signature in a file in clear.
                    let clear = sign(&plain, None, spec).unwrap();
                    let (Some(a), Some(b)) = (shown(&out, password), shown(&clear, None)) else {
                        continue;
                    };
                    assert_eq!((a.pages, a.annots), (b.pages, b.annots), "{case}");
                    assert!(a.bare == b.bare && a.drawn == b.drawn, "{case}");
                    assert_eq!(
                        Some(a.drawn.clone()) != before,
                        spec.look.is_some(),
                        "{case}"
                    );
                    // The owner's password opens it too, no password only what needs none.
                    assert!(shown(&out, Some(OWNER)).unwrap().drawn == a.drawn, "{case}");
                }
            }
        }
    }
}

/// The second signature is no reason to doubt the first one (#173).
#[track_caller]
fn assert_later_allowed(twice: &[u8], password: Option<&str>) {
    use crate::sigverify::{Later, verify_bytes};
    let report = verify_bytes(twice, password).unwrap();
    let all: Vec<_> = report
        .signatures
        .iter()
        .filter(|s| s.signed_end.is_some())
        .collect();
    let mut later: Vec<Later> = all.iter().map(|s| s.later).collect();
    later.sort_by_key(|l| *l != Later::Allowed);
    let notes: Vec<_> = all.iter().map(|s| &s.notes).collect();
    assert_eq!(later, [Later::Allowed, Later::Nothing], "{notes:?}");
}

#[test]
fn a_second_signature_after_the_first_one() {
    for cipher in CIPHERS {
        for modern in [false, true] {
            let base = protected(cipher, "heslo", Permissions::all(), modern);
            let password = Some("heslo");
            let once = sign(&base, password, &with_look(visible())).unwrap();
            // The second signer opened the file with the other password.
            let second = spec(invisible());
            let twice = sign(&once, Some(OWNER), &second).unwrap();
            check(&once, &twice, password, &second);
            let found = entries(&twice, password);
            let signed: Vec<_> = found
                .iter()
                .filter(|e| e.content != Content::Unsigned)
                .collect();
            assert_eq!(signed.len(), 2);
            for entry in signed {
                assert_signed_over(&twice, entry);
            }
            assert_later_allowed(&twice, password);
            // Nothing is left to save in a session of the result.
            let mut session = EditSession::load(twice, password).unwrap();
            assert!(session.tail().unwrap().bytes.is_empty());
        }
    }
}

#[test]
fn a_file_with_encrypted_object_streams() {
    for cipher in CIPHERS {
        let password = Some("heslo");
        let base = packed(cipher, "heslo", |_| true);
        assert!(!holds(&base, b"/Catalog"), "the catalog is packed");
        let before = drawn(&base, password, 0).map(|s| s.drawn);
        let second = spec(invisible());
        for spec in [with_look(visible()), spec(existing(&base, password))] {
            let out = sign(&base, password, &spec).unwrap();
            check(&base, &out, password, &spec);
            let twice = sign(&out, password, &second).unwrap();
            assert_later_allowed(&twice, password);
            if let Some(seen) = drawn(&out, password, 0) {
                assert_eq!(seen.pages, 1);
                assert_eq!(Some(seen.drawn) != before, spec.look.is_some());
            }
        }
    }
}

/// Encrypted strings are random bytes: whatever has to be escaped comes up sooner or later.
#[test]
fn the_texts_survive_any_ciphertext() {
    // (AES-128 has random initial vectors as well, and its key is faster to make.)
    let base = protected(Cipher::Aes128, "", Permissions::all(), false);
    for _ in 0..60 {
        let spec = spec(invisible());
        let out = sign(&base, None, &spec).unwrap();
        check(&base, &out, None, &spec);
    }
}

#[test]
fn the_permissions_decide_what_may_be_signed() {
    let (annotate, modify, fill) = (
        Permissions::ANNOTABLE,
        Permissions::MODIFIABLE,
        Permissions::FILLABLE,
    );
    let none = Permissions::all() - annotate - modify - fill;
    // Allowed bits; may a new field, an existing one, a certification (alone) be made.
    let table = [
        (none, false, false, false),
        (none | fill, false, true, false),
        (none | annotate, false, true, false),
        (none | modify, false, false, true),
        (none | annotate | fill, false, true, false),
        (none | modify | fill, false, true, true),
        (none | annotate | modify, true, true, true),
        (Permissions::all(), true, true, true),
    ];
    for cipher in CIPHERS {
        // (The key of AES-256 is slow to make on purpose.)
        let users: &[&str] = match cipher {
            Cipher::Aes256 => &["heslo"],
            _ => &["", "heslo"],
        };
        for &user in users {
            for (allowed, new_field, field, certify) in table {
                let base = protected(cipher, user, allowed, false);
                let password = Some(user).filter(|u| !u.is_empty());
                let rights = SignRights {
                    new_field,
                    field,
                    certify,
                };
                assert_eq!(places(&base, password).unwrap().rights, rights);
                assert_eq!(places(&base, Some(OWNER)).unwrap().rights, SignRights::ALL);
                let targets = [
                    (visible(), new_field, Forbidden::NewField),
                    (invisible(), new_field, Forbidden::NewField),
                    (existing(&base, password), field, Forbidden::Field),
                ];
                for (target, may, why) in targets {
                    for level in [None, Some(2)] {
                        let mut spec = spec(target.clone());
                        spec.certify = level;
                        let expected = if !may {
                            Some(SignError::Forbidden(why))
                        } else if level.is_some() && !certify {
                            Some(SignError::Forbidden(Forbidden::Certify))
                        } else {
                            None
                        };
                        let case = format!("{cipher:?} {user:?} {allowed:?} {target:?} {level:?}");
                        assert_eq!(sign(&base, password, &spec).err(), expected, "{case}");
                        assert!(sign(&base, Some(OWNER), &spec).is_ok(), "{case}");
                    }
                }
            }
        }
    }
}

/// Before revision 3 bit 9 says nothing (it is always set): the annotation bit decides.
#[test]
fn the_fill_bit_has_no_meaning_in_revision_2() {
    let allowed = Permissions::all() - Permissions::ANNOTABLE;
    let base = protected(Cipher::Rc4Short, "", allowed, false);
    let rights = places(&base, None).unwrap().rights;
    assert!(!rights.field && !rights.new_field);
    let spec = spec(existing(&base, None));
    assert_eq!(
        sign(&base, None, &spec),
        Err(SignError::Forbidden(Forbidden::Field))
    );
    let out = sign(&base, Some(OWNER), &spec).unwrap();
    check(&base, &out, None, &spec);
}

#[test]
fn a_wrong_or_missing_password_is_said() {
    for cipher in CIPHERS {
        let closed = protected(cipher, "heslo", Permissions::all(), false);
        let restricted = protected(cipher, "", Permissions::all(), false);
        for (base, password) in [(&closed, None), (&closed, Some("")), (&closed, Some("zle"))] {
            let error = prepare(base, password, &spec(visible()), 512).unwrap_err();
            assert_eq!(error, SignError::Password, "{cipher:?} {password:?}");
            assert_eq!(places(base, password).unwrap_err(), SignError::Password);
        }
        // A file that opens without a password is open, whatever was given.
        for password in ["", "zle"] {
            assert!(sign(&restricted, Some(password), &spec(visible())).is_ok());
        }
    }
    // An empty owner password makes nobody the owner.
    let mut doc = form();
    let state = EncryptionState::try_from(EncryptionVersion::V2 {
        document: &doc,
        owner_password: "",
        user_password: "",
        key_length: 128,
        permissions: Permissions::PRINTABLE,
    })
    .unwrap();
    doc.encrypt(&state).unwrap();
    let base = saved(doc);
    for password in [None, Some("")] {
        assert_eq!(
            places(&base, password).unwrap().rights,
            SignRights::default()
        );
    }
}

/// A file whose encryption dictionary is changed after everything was encrypted.
fn tampered(cipher: Cipher, change: impl FnOnce(&mut Dictionary)) -> Vec<u8> {
    let mut doc = form();
    let state = state(&doc, cipher, "", Permissions::all());
    doc.encrypt(&state).unwrap();
    let id = doc.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
    change(doc.get_dictionary_mut(id).unwrap());
    saved(doc)
}

#[test]
fn an_encryption_that_is_not_understood_is_refused() {
    fn name(key: &'static str, value: &'static str) -> Box<dyn FnOnce(&mut Dictionary)> {
        Box::new(move |d| d.set(key, value))
    }
    fn method(value: Option<&'static str>) -> Box<dyn FnOnce(&mut Dictionary)> {
        Box::new(move |d| {
            let filters = d.get_mut(b"CF").unwrap().as_dict_mut().unwrap();
            let filter = filters.get_mut(b"StdCF").unwrap().as_dict_mut().unwrap();
            match value {
                Some(value) => filter.set("CFM", value),
                None => {
                    filter.remove(b"CFM");
                }
            }
        })
    }
    fn without(key: &'static [u8]) -> Box<dyn FnOnce(&mut Dictionary)> {
        Box::new(move |d| {
            d.remove(key);
        })
    }
    for cipher in [Cipher::Aes128, Cipher::Aes256] {
        let other = if cipher == Cipher::Aes128 {
            "AESV3"
        } else {
            "AESV2"
        };
        let changes = [
            // (lopdf would write RC4 for a name it does not find.)
            name("StmF", "Other"),
            name("StrF", "Other"),
            name("StmF", "Identity"),
            name("StrF", "Identity"),
            without(b"StmF"),
            without(b"StrF"),
            without(b"CF"),
            method(Some("AESV9")),
            method(Some("None")),
            method(Some(other)),
            method(None),
        ];
        for (n, change) in changes.into_iter().enumerate() {
            let base = tampered(cipher, change);
            for password in [None, Some(OWNER)] {
                let error = prepare(&base, password, &spec(visible()), 512).unwrap_err();
                assert_eq!(error, SignError::Encryption, "{cipher:?} {n}");
                assert_eq!(places(&base, password).unwrap_err(), SignError::Encryption);
            }
        }
        // RC4 through a crypt filter belongs to version 4 only.
        let base = tampered(cipher, method(Some("V2")));
        let refused = prepare(&base, None, &spec(visible()), 512).err();
        assert_eq!(refused.is_none(), cipher == Cipher::Aes128);
    }
    // Another security handler, an unknown version, a dictionary in the trailer itself.
    for change in [name("Filter", "Adobe.PubSec"), without(b"V")] {
        let base = tampered(Cipher::Aes128, change);
        assert!(prepare(&base, None, &spec(visible()), 512).is_err());
    }
    let mut doc = form();
    let state = state(&doc, Cipher::Aes128, "", Permissions::all());
    doc.encrypt(&state).unwrap();
    doc.trailer.set("Encrypt", state.encode().unwrap());
    assert_eq!(
        prepare(&saved(doc), None, &spec(visible()), 512).unwrap_err(),
        SignError::Encryption
    );
}

/// `/Contents` is in clear in an encrypted file too, so a gap that says something else is found.
#[test]
fn contents_that_differ_from_the_gap_are_found_in_an_encrypted_file() {
    for cipher in CIPHERS {
        let base = protected(cipher, "", Permissions::all(), false);
        let out = sign(&base, None, &spec(invisible())).unwrap();
        let entry = entries(&out, None)
            .into_iter()
            .find(|e| e.content != Content::Unsigned)
            .unwrap();
        let Content::Cms(found) = &entry.content else {
            panic!()
        };
        let id = entry.dict_id.unwrap().0;
        let c = found.covered;
        let good: String = found.der.iter().map(|b| format!("{b:02X}")).collect();
        let forged = "3003020101".to_owned();
        let doc = read(&out, None);
        let next = doc.max_id + 1;
        // The dictionary written again by hand, its range still at the gap of the old one.
        let again = |contents: &str, extra: &str| {
            let mut file = out.clone();
            let at = file.len();
            file.extend(
                format!(
                    "{id} 0 obj\n<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/ETSI.CAdES.detached\
                     /ByteRange[0 {} {} {}]/Contents {contents}>>\nendobj\n",
                    c.gap_start,
                    c.gap_end,
                    c.end - c.gap_end
                )
                .bytes(),
            );
            let second = file.len();
            file.extend(format!("{next} 0 obj\n{extra}\nendobj\n").bytes());
            let xref = file.len();
            file.extend(
                format!(
                    "xref\n{id} 1\n{at:010} 00000 n \n{next} 1\n{second:010} 00000 n \n\
                     trailer\n<</Size {}/Root {} 0 R/Encrypt {} 0 R/Prev {}\
                     /ID[<07070707070707070707070707070707><07070707070707070707070707070707>]>>\n\
                     startxref\n{xref}\n%%EOF\n",
                    next + 1,
                    doc.trailer.get(b"Root").unwrap().as_reference().unwrap().0,
                    encrypt_number(&out),
                    doc.xref_start,
                )
                .bytes(),
            );
            let found = entries(&file, None);
            let entry = found.iter().find(|e| e.dict_id == Some((id, 0))).unwrap();
            entry.content.clone()
        };
        let differ = Content::Invalid(Structure::ContentsDiffer);
        assert!(matches!(
            again(&format!("<{good}>"), "null"),
            Content::Cms(_)
        ));
        assert_eq!(again(&format!("<{forged}>"), "null"), differ, "{cipher:?}");
        // An object of its own is "decrypted" by the parser: nothing can be compared.
        let indirect = format!("{next} 0 R");
        assert!(matches!(
            again(&indirect, &format!("<{good}>")),
            Content::Cms(_)
        ));
    }
}

/// `StringFormat` of `/Contents` stays hexadecimal, so the gap is found in the raw bytes.
#[test]
fn the_gap_is_the_only_long_run_of_zeros() {
    let base = protected(Cipher::Rc4, "", Permissions::all(), true);
    let prepared = prepare(&base, None, &with_look(visible()), 512).unwrap();
    let gap = &prepared.bytes[prepared.gap.clone()];
    assert!(gap[1..gap.len() - 1].iter().all(|&b| b == b'0'));
    let doc = read(&prepared.bytes, None);
    let sig = doc.objects.values().find_map(|o| {
        let d = o.as_dict().ok()?;
        d.has_type(b"Sig").then_some(d)
    });
    assert_eq!(
        sig.unwrap().get(b"Contents").unwrap(),
        &Object::String(vec![0; 512], StringFormat::Hexadecimal)
    );
}
