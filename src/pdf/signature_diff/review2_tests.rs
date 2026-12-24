//! The second review of #215: texts of two different objects that only seem to be the same, in files
//! with and without encryption.

use lopdf::encryption::encrypt_object;
use lopdf::{EncryptionState, Object, Permissions, StringFormat};

use super::ChangeKind::*;
use super::relaxed_tests::*;
use super::review_tests::*;
use super::strict_tests::*;
use super::tests::*;
use crate::pdf::edit::sign_encrypted_tests::{Cipher, state as encryption};
use crate::pdf::field_lock::names_read_from;
use crate::pdf::signature::tests::{fake_cms, page, sign_at, signed};
use crate::pdf::signature::{field_tree, load};
use crate::sigverify::Later;

/// The page with the object as its list of annotations.
fn listed_in(id: u32) -> String {
    page("").replace("/Annots[]", &format!("/Annots {id} 0 R"))
}

/// The list with an annotation written directly into it.
fn list_with(more: &str) -> String {
    format!("[7 0 R 9 0 R<</Type/Annot/Rect[72 300 400 400]{more}>>]")
}

#[test]
fn a_list_of_annotations_is_held_against_the_one_before() {
    let free = |text: &str| {
        list_with(&format!(
            "/Subtype/FreeText/DA(/Helv 40 Tf 0 g)/Contents({text})"
        ))
    };
    let script = |text: &str| list_with(&format!("/Subtype/Link/A<</S/JavaScript/JS({text})>>"));
    let base = |list: &str| cr(prepared(&[(3, &listed_in(50)), (50, list)]));
    let moved = |signed: &str, now: &str| later(&base(signed), &[(3, &listed_in(60)), (60, now)]);
    // (`č`, and `\u{d0a}ab`)
    let (escaped, raw) = ("\\376\\377\\001\\015", "\\376\\377\\001\u{1}");
    assert_eq!(
        report(&moved(&free(escaped), &free(escaped))).later,
        Later::NoChangeFound
    );
    refused(&moved(&free(escaped), &free("\\376\\377\\001\\012")));
    for (signed, now) in [
        (free(raw), free("\\376\\377\\001\\012")),
        (free(raw), free(escaped).replace("\\015", "\n")),
        (
            free("\\376\\377\u{1}\n\\000a\\000b"),
            free("\\376\\377\\012\\000a\\000b"),
        ),
        (
            script("// approve\u{1}\napp.alert(1)"),
            script("// approve\\napp.alert(1)"),
        ),
    ] {
        not_examined(&moved(&signed, &now));
        // Now written into the page itself, and written over in its place.
        let direct = listed_in(50).replace("50 0 R", &now);
        not_examined(&later(&base(&signed), &[(3, &direct)]));
        not_examined(&later(&base(&signed), &[(50, &now)]));
    }
    // The list stays as it is: the CR does no harm.
    let filled = [(9, &*field("/V(new)"))];
    allowed_as(&later(&base(&free(raw)), &filled), &[FormFill]);
}

/// The roles of the old list are the same as before: another page still names it.
#[test]
fn a_list_another_page_keeps_is_held_against_the_new_one() {
    let list = |text: &str| {
        list_with(&format!("/Subtype/FreeText/Contents({text})")).replace("7 0 R 9 0 R", "")
    };
    let (raw, now) = (list("a\u{1}b"), list("a\\nb"));
    let base = cr(prepared(&[
        (2, "<</Type/Pages/Kids[3 0 R 20 0 R]/Count 2>>"),
        (20, &listed_in(50)),
        (21, "null"),
        (3, &page("7 0 R 9 0 R")),
        (50, &raw),
        (22, &listed_in(50)),
        (2, "<</Type/Pages/Kids[3 0 R 20 0 R 22 0 R]/Count 3>>"),
    ]));
    let same = later(&base, &[(9, &field("/V(new)"))]);
    allowed_as(&same, &[FormFill]);
    not_examined(&later(&base, &[(20, &listed_in(60)), (60, &now)]));
}

/// The fonts and encodings of the form are compared with those of another object; a look or a deleted
/// comment is not.
#[test]
fn only_what_is_compared_needs_certain_texts() {
    let fonts = |text: &str| format!("<</F1 5 0 R/F2<</Type/Font/X({text})>>>>");
    let moved = |key: &str, signed: &str, now: &str| {
        let form = |id: u32| {
            let list = format!("/{key} {id} 0 R");
            let list = if key == "Font" {
                list
            } else {
                format!("/Font 5 0 R{list}")
            };
            format!("<</Fields[7 0 R 9 0 R]/SigFlags 3/DR<<{list}>>>>")
        };
        let base = cr(prepared(&[(6, &form(20)), (20, signed)]));
        report(&later(&base, &[(6, &form(60)), (60, now)]))
    };
    let (raw, escaped) = (fonts("a\u{1}b"), fonts("a\\nb"));
    assert_eq!(moved("Font", &escaped, &escaped).later, Later::Allowed);
    assert_eq!(moved("Font", &raw, &escaped).later, Later::NotExamined);
    assert_ne!(moved("Encoding", &raw, &escaped).later, Later::Allowed);
    // The comment and the look of the field go; nobody asks what was in them.
    let list = page("7 0 R 9 0 R 11 0 R");
    let look = stream("/Type/XObject/Subtype/Form/BBox[0 0 9 9]/X(a\u{1}b)", "");
    let base = cr(prepared(&[
        (3, &list),
        (9, &field("/V(old)/AP<</N 12 0 R>>")),
        (11, &note("/Contents(a\u{1}b)/T(c\u{1}d)")),
        (12, &look),
    ]));
    let value = field("/V(new)/AP<</N 60 0 R>>");
    let update = [(3, &*page("7 0 R 9 0 R")), (9, &*value), (60, FORM)];
    allowed_as(&later(&base, &update), &[FormFill, Comment]);
}

/// The value of the field above, which is not written again.
#[test]
fn an_inherited_value_is_held_against_the_new_one() {
    let update = |signed: &str| {
        let above = format!("<</FT/Tx/T(group)/V({signed})/Kids[9 0 R]>>");
        let kid = |more: &str| {
            field(more)
                .replace("/FT/Tx/T(name)", "/Parent 20 0 R")
                .replace("/P 3 0 R", "/P 3 0 R/F 4")
        };
        let form = "<</Fields[7 0 R 20 0 R]/SigFlags 3>>";
        let base = cr(prepared(&[(6, form), (9, &kid("")), (20, &above)]));
        later(&base, &[(9, &kid("/V(a\\rb)"))])
    };
    allowed_as(&update("old"), &[FormFill]);
    not_examined(&update("a\u{1}b"));
}

/// A hidden time stamp may be added whatever is locked, but not with the name of a field that is there.
#[test]
fn a_time_stamp_takes_no_name_with_a_line_end() {
    let update = |signed: &str, name: &str| {
        let lock = "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1)/V 8 0 R/Rect[72 600 272 650]\
                    /P 3 0 R/F 132/Lock<</Type/SigFieldLock/Action/Include/Fields[(name)]>>>>";
        let other = field("/V(a)").replace("/T(name)", &format!("/T({signed})"));
        let base = cr(prepared(&[
            (3, &page("7 0 R 9 0 R 13 0 R")),
            (6, "<</Fields[7 0 R 9 0 R 13 0 R]/SigFlags 3>>"),
            (7, lock),
            (13, &other),
        ]));
        let stamp = format!(
            "<</Type/Annot/Subtype/Widget/FT/Sig/T({name})/V 41 0 R/Rect[0 0 0 0]/P 3 0 R/F 132>>"
        );
        let value = "<</Type/DocTimeStamp/Filter/Adobe.PPKLite/SubFilter/ETSI.RFC3161\
                     /Contents<00>/ByteRange[0 1 2 3]>>";
        let update = [
            (3, &*page("7 0 R 9 0 R 13 0 R 40 0 R")),
            (6, "<</Fields[7 0 R 9 0 R 13 0 R 40 0 R]/SigFlags 3>>"),
            (40, &*stamp),
            (41, value),
        ];
        later(&base, &update)
    };
    allowed_as(&update("a", "b"), &[TimeStamp]);
    refused(&update("a", "a"));
    refused(&update("a\u{1}b", "a\\rb"));
}

// --- encrypted files --------------------------------------------------------------------------------

/// Files with RC4: the encrypted text of an object can be written down by hand.
pub(super) struct Encrypted {
    state: EncryptionState,
    pub(super) handler: String,
    pub(super) trailer: String,
}

fn hex(bytes: &[u8]) -> String {
    let digits: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
    format!("<{digits}>")
}

impl Encrypted {
    pub(super) fn new(password: &str) -> Self {
        let mut doc = load(&signed(), None).unwrap().doc;
        let id = Object::String(b"0123456789abcdef".to_vec(), StringFormat::Hexadecimal);
        doc.trailer.set("ID", vec![id]);
        let state = encryption(&doc, Cipher::Rc4Short, password, Permissions::all());
        let mut handler = String::from("<<");
        for (key, value) in state.encode().unwrap().iter() {
            let value = match value {
                Object::Name(n) => format!("/{}", String::from_utf8_lossy(n)),
                Object::Integer(n) => format!(" {n}"),
                Object::String(s, _) => hex(s),
                other => panic!("{other:?}"),
            };
            handler += &format!("/{}{value}", String::from_utf8_lossy(key));
        }
        let id = hex(b"0123456789abcdef");
        Self {
            state,
            handler: handler + ">>",
            trailer: format!("/Encrypt 12 0 R/ID[{id}{id}]/Root 1 0 R"),
        }
    }

    fn cipher(&self, object: u32, text: &[u8]) -> Vec<u8> {
        let mut text = Object::String(text.to_vec(), StringFormat::Hexadecimal);
        encrypt_object(&self.state, (object, 0), &mut text).unwrap();
        text.as_str().unwrap().to_vec()
    }

    fn hex(&self, object: u32, text: &[u8]) -> String {
        hex(&self.cipher(object, text))
    }

    /// Written with octal numbers; `raw` stands for a CR.
    fn octal(&self, object: u32, text: &[u8], raw: &str) -> String {
        let text = self.cipher(object, text).into_iter().map(|b| match b {
            b'\r' => raw.to_owned(),
            b => format!("\\{b:03o}"),
        });
        format!("({})", text.collect::<String>())
    }

    /// A name with a letter that is a CR when it is encrypted for the object, and another letter as LF.
    fn name_with_cr(&self, object: u32) -> Vec<u8> {
        let key = self.cipher(object, &[0; 200]);
        let letter = |b: u8| (b ^ b'\r').is_ascii_alphabetic() && (b ^ b'\n').is_ascii_alphabetic();
        let at = key.iter().position(|b| letter(*b)).unwrap();
        let mut name = vec![b'a'; at + 1];
        name[at] = key[at] ^ b'\r';
        name
    }

    fn signed(&self, objects: &[(u32, &str)]) -> Vec<u8> {
        let mut objects = objects.to_vec();
        objects.push((12, &self.handler));
        let base = cr(prepared(&objects));
        let mut base = replaced(&base, "/Root 1 0 R", self.trailer.as_bytes());
        sign_at(&mut base, 0, "Contents", &fake_cms(300));
        assert!(report(&base).covers_whole_file);
        base
    }

    fn later(&self, base: &[u8], objects: &[(u32, &str)]) -> Vec<u8> {
        replaced(
            &later(base, objects),
            "/Root 1 0 R",
            self.trailer.as_bytes(),
        )
    }

    fn field(&self, name: &str, value: &[u8]) -> String {
        let value = self.hex(9, value);
        field(&format!("/V{value}")).replace("/T(name)", &format!("/T{name}"))
    }

    /// The signature field with a lock.
    fn lock(&self, rule: &str) -> String {
        format!(
            "<</Type/Annot/Subtype/Widget/FT/Sig/T{}/V 8 0 R/Rect[72 600 272 650]/P 3 0 R/F 132\
             /Lock<</Type/SigFieldLock/Action/Include{rule}>>>>",
            self.hex(7, b"Sig1")
        )
    }
}

/// In an encrypted file the CR is in the encrypted bytes and gives any other letter. The name in the
/// lock may be in the field itself, in a list, or an object of its own.
#[test]
fn a_lock_with_a_cr_in_an_encrypted_name_is_not_examined() {
    let e = Encrypted::new("");
    for object in [7, 14] {
        let name = e.name_with_cr(object);
        let filled = |value: &[u8]| e.field(&e.hex(9, &name), value);
        let update = |raw: &str| {
            let text = e.octal(object, &name, raw);
            let list = format!("[{text}]");
            let rules: &[(&str, &str)] = &[("/Fields[14 0 R]", &text), ("/Fields 14 0 R", &list)];
            let direct = format!("/Fields[{text}]");
            let rules = if object == 7 {
                &[(&*direct, "null")]
            } else {
                rules
            };
            let made = rules.iter().map(|(rule, other)| {
                let base = [(7, &*e.lock(rule)), (9, &*filled(b"old")), (14, *other)];
                e.later(&e.signed(&base), &[(9, &filled(b"new"))])
            });
            made.collect::<Vec<_>>()
        };
        update("\\015").iter().for_each(|data| refused(data));
        update("\u{1}").iter().for_each(|data| not_examined(data));
    }
}

#[test]
fn a_field_with_a_cr_in_an_encrypted_name_of_its_own_object_is_not_examined() {
    let e = Encrypted::new("");
    let name = e.name_with_cr(14);
    let lock = e.lock(&format!("/Fields[{}]", e.hex(7, &name)));
    let update = |t: &str, own: &str| {
        let base = [(7, &*lock), (9, &*e.field(t, b"old")), (14, own)];
        e.later(&e.signed(&base), &[(9, &e.field(t, b"new"))])
    };
    let (escaped, raw) = (e.octal(14, &name, "\\015"), e.octal(14, &name, "\u{1}"));
    refused(&update(&e.hex(9, &name), "null"));
    refused(&update(" 14 0 R", &escaped));
    not_examined(&update(" 14 0 R", &raw));
    // A new signature field that takes its name from an object of the signed part.
    let sign = |own: &str| {
        let base = [(7, &*lock), (9, &*e.field("<00>", b"old")), (14, own)];
        let list = page("7 0 R 9 0 R 40 0 R");
        let new = "<</Type/Annot/Subtype/Widget/FT/Sig/T 14 0 R/Rect[9 9 99 99]/P 3 0 R>>";
        let form = "<</Fields[7 0 R 9 0 R 40 0 R]/SigFlags 3>>";
        e.later(&e.signed(&base), &[(3, &list), (6, form), (40, new)])
    };
    refused(&sign(&escaped));
    not_examined(&sign(&raw));
}

/// Every object on the way to a name in a lock, however the file is cut into objects.
#[test]
fn names_are_followed_through_all_objects() {
    let rule = "<</TransformMethod/FieldMDP/TransformParams 33 0 R>>";
    let data = prepared(&[
        (1, &format!("<<{CATALOG}/Perms 40 0 R>>")),
        (9, &field("/V 30 0 R/Lock 20 0 R")),
        (20, "<</Action/Include/Fields 21 0 R>>"),
        (21, "[22 0 R]"),
        (22, "(a)"),
        (30, "<</Type/Sig/Reference 31 0 R>>"),
        (31, "[32 0 R]"),
        (32, rule),
        (33, "<</Action/Include/Fields 34 0 R>>"),
        (34, "[35 0 R]"),
        (35, "(b)"),
        (40, "<</DocMDP 41 0 R>>"),
        (41, "<</Type/Sig/Reference[42 0 R]>>"),
        (42, "<</TransformMethod/DocMDP/TransformParams 43 0 R>>"),
        (43, "<</P 2>>"),
        (50, "(c)"),
    ]);
    let doc = load(&data, None).unwrap().doc;
    let found = names_read_from(&doc, &field_tree(&doc));
    for number in [1, 9, 20, 21, 22, 30, 31, 32, 33, 34, 35, 40, 41, 42, 43] {
        assert!(found.contains(&number), "{number}");
    }
    assert!(!found.contains(&50) && !found.contains(&4));
}

/// A program that does not write a CR as `\r`: what is not compared does no harm.
#[test]
fn an_encrypted_file_with_cr_everywhere_can_be_filled_in() {
    let e = Encrypted::new("");
    let with_cr = |object: u32| e.octal(object, &e.name_with_cr(object), "\u{1}");
    let list = page("7 0 R 9 0 R 11 0 R 13 0 R 15 0 R");
    let other = |object: u32| {
        let text = with_cr(object);
        field(&format!("/V{text}/TU{text}/DA{text}")).replace("/T(name)", &format!("/T{text}"))
    };
    let objects = [
        (3, list.clone()),
        (
            6,
            format!(
                "<</Fields[7 0 R 9 0 R 13 0 R 15 0 R]/SigFlags 3/DA{}>>",
                with_cr(6)
            ),
        ),
        (9, e.field(&e.hex(9, b"name"), b"old")),
        (10, format!("<</Title{}>>", with_cr(10))),
        (11, note(&format!("/Contents{}", with_cr(11)))),
        (13, other(13)),
        (15, other(15)),
    ];
    let objects: Vec<(u32, &str)> = objects.iter().map(|(n, b)| (*n, b.as_str())).collect();
    let base = e.signed(&objects);
    let filled = e.field(&e.hex(9, b"name"), b"new");
    let more = list.replace("15 0 R]", "15 0 R 60 0 R]");
    let comment = note(&format!("/Contents{}", e.hex(60, b"a")));
    let update = [(9, &*filled), (3, &*more), (60, &*comment)];
    allowed_as(&e.later(&base, &update), &[FormFill, Comment]);
    // The comment is taken out.
    let gone = list.replace(" 11 0 R", "");
    allowed_as(&e.later(&base, &[(3, &gone)]), &[Comment]);
}

// --- harmless files ---------------------------------------------------------------------------------

/// Validation data and a time stamp over it, as PAdES programs add them.
#[test]
fn validation_data_is_allowed_at_every_level() {
    let data = "<</Length 3>>\nstream\nabc\nendstream";
    let catalog = |more: &str| {
        format!(
            "<<{CATALOG}/Perms<</DocMDP 8 0 R>>/MarkInfo<</Marked true>>/StructTreeRoot 20 0 R{more}>>"
        )
    };
    let store = "<</Type/DSS/Certs[61 0 R]/OCSPs[62 0 R]/CRLs[63 0 R]/VRI 64 0 R>>";
    let related = "<</0123456789ABCDEF0123456789ABCDEF01234567<</Cert[61 0 R]/OCSP[62 0 R]\
                   /TU(D:20261224120000Z)>>>>";
    for level in [1, 2, 3] {
        let update = [
            (1, &*catalog("/DSS 60 0 R")),
            (60, store),
            (61, data),
            (62, data),
            (63, data),
            (64, related),
        ];
        let once = later(&tagged(level, &[]), &update);
        allowed_as(&once, &[Dss]);
        // One more certificate in a store of its own.
        let grown = store.replace("61 0 R]", "61 0 R 71 0 R]");
        let update = [(1, &*catalog("/DSS 70 0 R")), (70, &*grown), (71, data)];
        allowed_as(&later(&once, &update), &[Dss]);
    }
}
