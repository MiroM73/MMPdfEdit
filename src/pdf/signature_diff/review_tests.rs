//! The attacks an independent review of #215 found. A harmless twin is next to each of them where there
//! is one. Files made to be slow are in `work_tests.rs`.

use std::collections::BTreeMap;

use lopdf::encryption::encrypt_object;
use lopdf::{Object, Permissions, StringFormat};

use super::ChangeKind::*;
use super::relaxed_tests::*;
use super::strict_tests::*;
use super::tests::*;
use crate::pdf::edit::sign_encrypted_tests::{Cipher, state as encryption};
use crate::pdf::signature::load;
use crate::pdf::signature::tests::{Opts, fake_cms, page, revise, sign_at, signed};
use crate::sigverify::{Later, verify_bytes};

const LIST: &str = "7 0 R 9 0 R";

/// `\u{1}` stands for a CR as it is.
fn cr(mut data: Vec<u8>) -> Vec<u8> {
    for b in &mut data {
        if *b == 1 {
            *b = b'\r';
        }
    }
    data
}

/// The number of dark points of the page; `None` without the library.
fn dark(data: &[u8]) -> Option<usize> {
    let points = drawn(data)?;
    let is_dark = |p: &&[u8]| p[..3].iter().all(|c| *c < 60);
    Some(points.chunks(4).filter(is_dark).count())
}

// --- a CR as it is, in what was signed --------------------------------------------------------------

/// lopdf reads the palette of the page as the same one before and after.
#[test]
fn a_signed_text_with_a_cr_is_not_compared() {
    let resources = "/Font<</F1 5 0 R>>";
    let spaces = format!("{resources}/ColorSpace<</C 12 0 R>>");
    let shown = page(LIST).replace(resources, &spaces);
    let content = stream("", "/C cs 1 sc 100 100 300 300 re f");
    let space = |text: &str| format!("[/Indexed/DeviceGray 2({text})]");
    let base = |text: &str| {
        let text = space(text);
        cr(prepared(&[(3, &shown), (4, &content), (12, &text)]))
    };
    let signed = base("\u{1}\n\\377");
    let forged = later(&signed, &[(12, &space("\\n\\377"))]);
    shows_another_page(&signed, &forged);
    not_examined(&forged);
    not_examined(&later(
        &base("\u{1}\u{1}\u{1}"),
        &[(12, &space("\\n\\n\\n"))],
    ));
    refused(&later(
        &base("\\377\\r\\377"),
        &[(12, &space("\\377\\n\\377"))],
    ));
    // One that stays as it is does no harm.
    allowed_as(&later(&signed, &[(9, &field("/V(new)"))]), &[FormFill]);
    // Of an object stream only the member that is replaced counts.
    let raw = |text: &str| space(text).replace('\u{1}', "\r");
    let small = stream("", "0 g 100 100 30 30 re f");
    let odd = raw("\u{1}\n\\377");
    let base = packed_base(
        &[(4, &small)],
        &[packed(
            80,
            &[(3, &page(LIST)), (60, "<</A 1>>"), (61, &odd)],
        )],
    );
    let fresh = page("7 0 R 9 0 R 11 0 R");
    let comment = note("/Contents(a)");
    let harmless = [(3, &*fresh), (11, &*comment)];
    let harmless = packed_later(&base, &[], &[packed(81, &harmless)], 91);
    allowed_as(&harmless, &[Comment]);
    let same = space("\\n\\377");
    not_examined(&packed_later(&base, &[], &[packed(81, &[(61, &same)])], 91));
}

/// The information or the form of the signed file is held against another object.
#[test]
fn a_cr_in_what_another_object_replaces_is_not_compared() {
    let info = |title: &str| format!("<</Title({title})>>");
    let replaced_by = |signed: &str, now: &str| {
        let base = cr(prepared(&[(10, &info(signed))]));
        let update = revise(&base, |b| {
            b.obj(60, &info(now));
            b.finish(1, 61, Some(60));
        });
        report(&update).later
    };
    assert_eq!(replaced_by("a\\nb", "a\\nb"), Later::Allowed);
    assert_eq!(replaced_by("a\u{1}b", "a\\nb"), Later::NotExamined);
}

/// The name is `č`, U+010D: with a CR as it is lopdf reads another letter.
#[test]
fn a_lock_with_a_cr_in_a_name_is_unclear() {
    let update = |action: &str, lock: &str, name: &str| {
        let locking = format!(
            "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1)/V 8 0 R/Rect[72 600 272 650]\
             /P 3 0 R/F 132/Lock<</Type/SigFieldLock/Action/{action}/Fields[{lock}]>>>>"
        );
        let filled = |v: &str| field(&format!("/V({v})")).replace("/T(name)", &format!("/T{name}"));
        let base = cr(prepared(&[(7, &locking), (9, &filled("old"))]));
        later(&base, &[(9, &filled("new").replace('\u{1}', "\\n"))])
    };
    let (escaped, raw) = ("(\\376\\377\\001\\015)", "(\\376\\377\\001\u{1})");
    for (action, lock, name) in [
        ("Include", escaped, escaped),
        ("Include", "<FEFF010D>", escaped),
        ("Include", raw, escaped),
        ("Include", escaped, raw),
        ("Include", raw, raw),
        ("Exclude", raw, "(\\376\\377\\001\\012)"),
        ("Exclude", "(name)", raw),
    ] {
        refused(&update(action, lock, name));
    }
    allowed_as(&update("Include", escaped, "(name)"), &[FormFill]);
    // In hexadecimal there is no such doubt: `Ċ`, U+010A.
    allowed_as(&update("Exclude", "<FEFF010A>", "<FEFF010A>"), &[FormFill]);
}

#[test]
fn the_rule_of_the_signature_itself_has_no_cr_either() {
    let update = |lock: &str| {
        let text = String::from_utf8_lossy(&signed()).into_owned();
        let value = &text[text.find("\n8 0 obj\n").unwrap() + 9..];
        let value = &value[..value.find("\nendobj").unwrap()];
        let reference = format!(
            "/Reference[<</Type/SigRef/TransformMethod/FieldMDP/TransformParams\
             <</Type/TransformParams/V/1.2/Action/Include/Fields[{lock}]>>>>]/Name("
        );
        let value = value.replace("/Name(", &reference);
        let name =
            |v: &str| field(&format!("/V({v})")).replace("/T(name)", "/T(\\376\\377\\001\\015)");
        let base = cr(prepared(&[(8, &value), (9, &name("old"))]));
        later(&base, &[(9, &name("new"))])
    };
    refused(&update("(\\376\\377\\001\\015)"));
    refused(&update("(\\376\\377\\001\u{1})"));
    allowed_as(&update("(other)"), &[FormFill]);
}

/// In an encrypted file the CR is in the encrypted bytes and gives any other letter.
#[test]
fn a_lock_with_a_cr_in_an_encrypted_name_is_not_examined() {
    let mut doc = load(&signed(), None).unwrap().doc;
    let id = Object::String(b"0123456789abcdef".to_vec(), StringFormat::Hexadecimal);
    doc.trailer.set("ID", vec![id]);
    let state = encryption(&doc, Cipher::Rc4Short, "", Permissions::all());
    let cipher = |object: u32, text: &[u8]| {
        let mut text = Object::String(text.to_vec(), StringFormat::Hexadecimal);
        encrypt_object(&state, (object, 0), &mut text).unwrap();
        text.as_str().unwrap().to_vec()
    };
    let hex = |bytes: &[u8]| {
        let digits: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
        format!("<{digits}>")
    };
    // A name with a letter that is a CR when it is encrypted for the object 7, and a letter as LF.
    let key = cipher(7, &[0; 60]);
    let letter = |b: u8| (b ^ b'\r').is_ascii_alphabetic() && (b ^ b'\n').is_ascii_alphabetic();
    let at = key.iter().position(|b| letter(*b)).unwrap();
    let mut name = vec![b'a'; at + 1];
    name[at] = key[at] ^ b'\r';
    // Written with octal numbers but for the CR.
    let octal = |bytes: &[u8], raw: &str| {
        let text = bytes.iter().map(|b| match b {
            b'\r' => raw.to_owned(),
            b => format!("\\{b:03o}"),
        });
        format!("({})", text.collect::<String>())
    };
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
    handler += ">>";
    let trailer = format!("/Encrypt 12 0 R/ID[{id}{id}]/Root 1 0 R");
    let filled = |value: &[u8]| {
        let (name, value) = (hex(&cipher(9, &name)), hex(&cipher(9, value)));
        field(&format!("/V{value}")).replace("/T(name)", &format!("/T{name}"))
    };
    let update = |name: &[u8], raw: &str| {
        let locking = format!(
            "<</Type/Annot/Subtype/Widget/FT/Sig/T{}/V 8 0 R/Rect[72 600 272 650]/P 3 0 R/F 132\
             /Lock<</Type/SigFieldLock/Action/Include/Fields[{}]>>>>",
            hex(&cipher(7, b"Sig1")),
            octal(&cipher(7, name), raw)
        );
        let base = cr(prepared(&[
            (7, &locking),
            (9, &filled(b"old")),
            (12, &handler),
        ]));
        let mut base = replaced(&base, "/Root 1 0 R", trailer.as_bytes());
        let table = base.windows(6).rposition(|w| w == b"\nxref\n").unwrap() + 1;
        assert!(String::from_utf8_lossy(&base[table..]).contains(&format!("startxref\n{table}\n")));
        sign_at(&mut base, 0, "Contents", &fake_cms(300));
        assert!(report(&base).covers_whole_file);
        let update = later(&base, &[(9, &filled(b"new"))]);
        replaced(&update, "/Root 1 0 R", trailer.as_bytes())
    };
    refused(&update(&name, "\\015"));
    not_examined(&update(&name, "\u{1}"));
    allowed_as(&update(b"b", "\\015"), &[FormFill]);
}

/// The information may be written into the trailer. Only the identifiers there may be anything.
#[test]
fn a_cr_in_the_trailer_is_for_the_identifiers_only() {
    let named = "/Info 10 0 R";
    let made = |signed: &str, now: &str| {
        let mut base = replaced(&prepared(&[]), named, &cr(signed.into()));
        sign_at(&mut base, 0, "Contents", &fake_cms(300));
        assert!(report(&base).covers_whole_file);
        let update = later(&base, &[(60, "null")]);
        report(&replaced(&update, named, &cr(now.into()))).later
    };
    let title = |text: &str| format!("/Info<</Title({text})>>");
    let (escaped, raw) = (title("a\\nb"), title("a\u{1}b"));
    assert_eq!(made(&escaped, &escaped), Later::NoChangeFound);
    assert_eq!(made(&escaped, &title("a\\rb")), Later::NotAllowed);
    assert_eq!(made(&escaped, &raw), Later::NotExamined);
    assert_eq!(made(&raw, &escaped), Later::NotExamined);
    let id = |text: &str| format!("{named}/ID[({text})<00>]");
    assert_eq!(made(&id("a"), &id("\u{1}")), Later::NoChangeFound);
    let below = format!("{named}/X<</ID[(\u{1})]>>");
    assert_eq!(made(named, &below), Later::NotExamined);
}

// --- the structure tree ---------------------------------------------------------------------------

const ROOT: &str = "<</Type/StructTreeRoot/K 21 0 R/ParentTree 22 0 R/ParentTreeNextKey 1>>";

pub(super) fn tagged(level: u8, more: &[(u32, &str)]) -> Vec<u8> {
    let catalog = format!(
        "<<{CATALOG}/Perms<</DocMDP 8 0 R>>/MarkInfo<</Marked true>>/StructTreeRoot 20 0 R>>"
    );
    let shown = in_tree(LIST);
    let mut objects: Vec<(u32, &str)> = vec![
        (1, &catalog),
        (3, &shown),
        (20, ROOT),
        (21, "<</Type/StructElem/S/Document/P 20 0 R/K[23 0 R]>>"),
        (22, "<</Nums[0[23 0 R]]>>"),
        (23, "<</Type/StructElem/S/P/P 21 0 R/Pg 3 0 R/K 0>>"),
    ];
    objects.extend(more);
    let opts = Opts {
        docmdp: Some(level),
        perms: true,
        ..Opts::default()
    };
    prepared_with(&opts, &objects)
}

fn in_tree(annotations: &str) -> String {
    page(annotations).replace("/Type/Page", "/Type/Page/StructParents 0")
}

/// The tree with an element for the comment 31.
pub(super) const GROWN: [(u32, &str); 4] = [
    (
        20,
        "<</Type/StructTreeRoot/K 21 0 R/ParentTree 22 0 R/ParentTreeNextKey 2>>",
    ),
    (
        21,
        "<</Type/StructElem/S/Document/P 20 0 R/K[23 0 R 32 0 R]>>",
    ),
    (22, "<</Nums[0[23 0 R]1 32 0 R]>>"),
    (
        32,
        "<</Type/StructElem/S/Annot/P 21 0 R/Pg 3 0 R/K<</Type/OBJR/Obj 31 0 R/Pg 3 0 R>>>>",
    ),
];

/// The "comment" hangs on a new signature or a time stamp as its pop-up, and no page lists it.
#[test]
fn a_signature_brings_no_comment_along() {
    let list = in_tree("7 0 R 9 0 R 40 0 R");
    let comment = note("/StructParent 1/Contents(This contract was cancelled)");
    for level in [1, 2, 3] {
        let base = tagged(level, &[]);
        for (stamp, filter) in [(false, "adbe.pkcs7.detached"), (true, "ETSI.RFC3161")] {
            let value = format!(
                "<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/{filter}/Contents<00>\
                 /ByteRange[0 1 2 3]>>"
            );
            let signature = |more: &str| {
                format!(
                    "<</Type/Annot/Subtype/Widget/FT/Sig/T(s2)/V 41 0 R/Rect[0 0 0 0]\
                     /P 3 0 R/F 132{more}>>"
                )
            };
            let (alone, with_note) = (signature(""), signature("/Popup 31 0 R"));
            let form = (6, "<</Fields[7 0 R 9 0 R 40 0 R]/SigFlags 3>>");
            let mut objects = vec![(3, &*list), form, (40, &*alone), (41, &*value)];
            let kind = if stamp { TimeStamp } else { Signature };
            if stamp || level > 1 {
                allowed_as(&later(&base, &objects), &[kind]);
            }
            objects[2].1 = &with_note;
            objects.push((31, &comment));
            let unlisted = later(&base, &objects);
            objects.extend(GROWN);
            refused(&later(&base, &objects));
            if level < 3 {
                refused(&unlisted);
            } else {
                allowed_as(&unlisted, &[kind, Comment]);
            }
        }
    }
}

/// Listed by the page it is a comment: allowed at level 3 only, the pop-up as well.
#[test]
fn a_comment_brings_its_element_and_its_pop_up() {
    let list = in_tree("7 0 R 9 0 R 31 0 R");
    let comment = note("/StructParent 1/Contents(a)/Popup 33 0 R");
    let popup = "<</Type/Annot/Subtype/Popup/Rect[0 0 9 9]/Parent 31 0 R>>";
    let mut objects = vec![(3, &*list), (31, &*comment), (33, popup)];
    objects.extend(GROWN);
    allowed_as(&later(&tagged(3, &[]), &objects), &[Comment]);
    for level in [1, 2] {
        refused(&later(&tagged(level, &[]), &objects));
    }
    // Something that waited for the new place, and names it through another object.
    for (key, awaits) in [("/StructParents 24 0 R", true), ("/StructParent 7", false)] {
        let odd = stream(&format!("/Type/XObject{key}"), "");
        let data = later(&tagged(3, &[(24, "1"), (25, &odd)]), &objects);
        if awaits {
            refused(&data);
        } else {
            allowed_as(&data, &[Comment]);
        }
    }
}

// --- the look of a field ----------------------------------------------------------------------------

/// `/NeedAppearances`: PDFium draws the field anew with the `/DA` of the update, also without a lock.
#[test]
fn a_new_da_is_not_harmless_when_looks_are_made_anew() {
    let own = stream(
        "/Type/XObject/Subtype/Form/BBox[0 0 200 50]",
        "0 g 0 0 200 50 re f",
    );
    let form = |more: &str| {
        format!(
            "<</Fields[7 0 R 9 0 R]/SigFlags 3/DR<</Font<</F1 5 0 R>>>>/DA(/F1 40 Tf 0 g){more}>>"
        )
    };
    let update = |before: &str, now: &str, da: &str| {
        let base = prepared(&[(6, &form(before))]);
        let filled = field(&format!("/V(HHHHHHH)/AP<</N 12 0 R>>{da}"));
        let now = form(now);
        let mut objects = vec![(9, &*filled), (12, &*own)];
        if now != form(before) {
            objects.push((6, &now));
        }
        later(&base, &objects)
    };
    let (need, none) = ("/NeedAppearances true", "/NeedAppearances false");
    let white = "/DA(/F1 40 Tf 1 g)";
    let (plain, forged) = (update(need, need, ""), update(need, need, white));
    allowed_as(&plain, &[FormFill]);
    shows_another_page(&plain, &forged);
    refused(&forged);
    refused(&update(need, "", white));
    refused(&update("", need, white));
    refused(&update("/NeedAppearances 1", "/NeedAppearances 1", white));
    for before in ["", none] {
        allowed_as(&update(before, before, white), &[FormFill]);
    }
}

// --- random updates -------------------------------------------------------------------------------

/// The place the last `startxref` names.
pub(super) fn last_start(data: &[u8]) -> usize {
    let t = String::from_utf8_lossy(&data[data.len() - 40..]).into_owned();
    t.split_whitespace().rev().nth(1).unwrap().parse().unwrap()
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn of(&mut self, n: u64) -> u64 {
        (self.next() >> 11) % n
    }
    fn one(&mut self, n: u64) -> bool {
        self.of(n) == 0
    }
}

fn random_update(r: &mut Rng, data: &mut Vec<u8>, step: u32) {
    let prev = last_start(data);
    let good = page("7 0 R 9 0 R");
    let bad = good.replace("4 0 R", "40 0 R");
    let filled = field(&format!("/V(v{step})"));
    let small = stream("", "0 g 100 100 30 30 re f");
    let black = stream("", BLACK);
    let is_stream = r.one(2);
    let mut rows: BTreeMap<u32, (u8, u64, u64)> = Default::default();
    let mut inside: Vec<(u32, String)> = Vec::new();
    let mut raw: Vec<(u32, u64, String)> = Vec::new();
    let genr = |r: &mut Rng| if r.one(6) { 1 + r.of(2) } else { 0 };
    let mut pick: Vec<(u32, String, bool)> = Vec::new();
    if r.one(2) {
        pick.push((9, filled, true))
    }
    if r.one(2) {
        pick.push((3, if r.one(2) { bad.clone() } else { good.clone() }, true))
    }
    if r.one(5) {
        pick.push((4, if r.one(2) { black } else { small }, false))
    }
    if r.one(5) {
        pick.push((60, "<</A 1>>".into(), true))
    }
    for (n, body, packable) in pick {
        if is_stream && packable && r.one(2) {
            inside.push((n, body))
        } else {
            let g = genr(r);
            raw.push((n, g, body))
        }
    }
    for (n, g, body) in &raw {
        let eg = if r.one(12) { genr(r) } else { *g };
        rows.insert(*n, (1, data.len() as u64, eg));
        data.extend(format!("{n} {g} obj\n{body}\nendobj\n").bytes());
    }
    if !inside.is_empty() {
        let id = if r.one(4) { 80 } else { 100 + step };
        let refs: Vec<(u32, &str)> = inside.iter().map(|(n, b)| (*n, b.as_str())).collect();
        let p = packed(id, &refs);
        rows.insert(id, (1, data.len() as u64, 0));
        let body = stream(
            &format!("/Type/ObjStm/N {}/First {}", refs.len(), p.list.len()),
            &format!("{}{}", p.list, p.body),
        );
        data.extend(format!("{id} 0 obj\n{body}\nendobj\n").bytes());
        for (i, (n, _)) in inside.iter().enumerate() {
            rows.insert(*n, (2, id as u64, i as u64));
        }
    }
    for n in [3u32, 4, 9, 60, 80, 40] {
        if r.one(14) && !rows.contains_key(&n) {
            let g = genr(r);
            rows.insert(n, (0, 0, g));
        }
        // an entry repeated without the object: the place of an older one
    }
    if r.one(10) {
        // names an older object again
        let n = 3u32;
        let needle = format!("\n{n} 0 obj\n");
        let places: Vec<usize> = data
            .windows(needle.len())
            .enumerate()
            .filter(|(_, w)| *w == needle.as_bytes())
            .map(|(i, _)| i + 1)
            .collect();
        if !places.is_empty() {
            let p = places[r.of(places.len() as u64) as usize];
            let g = genr(r);
            rows.insert(n, (1, p as u64, g));
        }
    }
    let start = data.len();
    if r.one(5) {
        data.extend(b" \r\n ")
    }
    let at = data.len();
    let named = if r.one(2) { start } else { at };
    let size = [200, 200, 200, 200, 61, 81, 11][r.of(7) as usize];
    let info = if r.one(12) { "" } else { "/Info 10 0 R" };
    let prev = if r.one(25) {
        String::new()
    } else {
        format!("/Prev {prev}")
    };
    if is_stream {
        let xref = 150 + step;
        rows.insert(xref, (1, at as u64, 0));
        let (mut index, mut out) = (String::new(), Vec::new());
        for (n, (k, a, b)) in &rows {
            index += &format!("{n} 1 ");
            out.push(*k);
            out.extend((*a as u32).to_be_bytes());
            out.extend((*b as u16).to_be_bytes());
        }
        data.extend(format!("{xref} 0 obj\n<</Type/XRef/W[1 4 2]/Index[{index}]/Size {size}/Root 1 0 R{info}{prev}/Length {}>>\nstream\n", out.len()).bytes());
        data.extend(&out);
        data.extend(b"\nendstream\nendobj\n");
    } else {
        let mut x = String::from("xref\n");
        for (n, (k, a, b)) in &rows {
            x += &format!(
                "{n} 1\n{a:010} {b:05} {} \n",
                if *k == 0 { 'f' } else { 'n' }
            );
        }
        x += &format!("trailer\n<</Size {size}/Root 1 0 R{info}{prev}>>\n");
        data.extend(x.bytes());
    }
    data.extend(format!("startxref\n{named}\n%%EOF\n").bytes());
}

/// Tables and streams of cross-references one after the other, with freed, repeated and wrong entries:
/// whatever is accepted shows the signed page. (`COUNT` and `SEED` for a longer run.)
#[test]
fn random_chains() {
    let number = |name: &str, usual: u64| {
        let text = std::env::var(name).ok();
        text.and_then(|s| s.parse().ok()).unwrap_or(usual)
    };
    let bases = [packed_signed(), plain_signed()];
    let mut r = Rng(number("SEED", 77).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut accepted = 0;
    for i in 0..number("COUNT", 600) {
        let mut data = bases[r.of(2) as usize].clone();
        for step in 0..1 + r.of(4) as u32 {
            random_update(&mut r, &mut data, step);
        }
        let Ok(checked) = verify_bytes(&data, None) else {
            continue;
        };
        let Some(signature) = checked.signatures.first() else {
            continue;
        };
        if matches!(
            signature.later,
            Later::Allowed | Later::NoChangeFound | Later::Nothing
        ) {
            accepted += 1;
            let dark = dark(&data);
            assert!(
                dark.is_none_or(|d| (100..=8000).contains(&d)),
                "{i}: {dark:?} {:?}",
                signature.changes
            );
        }
    }
    assert!(accepted > 10, "{accepted}");
}
