//! Forgeries against the comparison (#173) and the ordinary changes next to them (#212). The base is
//! the one page file of `signature_tests`: catalog 1, page 3, content 4, font 5, form 6, signed field
//! 7, signature 8, text field 9, information 10.

use super::*;
use crate::pdf::signature::tests::{Builder, Opts, base, page, revise, signed};
use crate::pdf::signature::{Content, load, scan_document};
use crate::sigverify::{Later, SigReport, verify_bytes};
use ChangeKind::*;

pub(super) const FORM: &str =
    "<</Type/XObject/Subtype/Form/BBox[0 0 20 20]/Length 0>>\nstream\n\nendstream";
const FAKE: &str = "<</Length 15>>\nstream\nBT (Fake) Tj ET\nendstream";
pub(super) const XMP: &str = "<</Type/Metadata/Subtype/XML/Length 4>>\nstream\n<x/>\nendstream";
pub(super) const CATALOG: &str = "/Type/Catalog/Pages 2 0 R/AcroForm 6 0 R";

pub(super) fn field(more: &str) -> String {
    format!("<</Type/Annot/Subtype/Widget/FT/Tx/T(name)/Rect[72 500 272 550]/P 3 0 R{more}>>")
}

pub(super) fn note(more: &str) -> String {
    format!("<</Type/Annot/Subtype/Text/Rect[10 10 30 30]/P 3 0 R{more}>>")
}

/// The base with other objects before it is signed. Objects of the base are written over.
pub(super) fn prepared(objects: &[(u32, &str)]) -> Vec<u8> {
    prepared_with(&Opts::default(), objects)
}

pub(super) fn prepared_with(opts: &Opts, objects: &[(u32, &str)]) -> Vec<u8> {
    let unsigned = base(opts);
    // The signature of the base covers its own revision only: a second revision that is signed
    // anew would be a second signature, so the base is built again with the objects in it.
    let text = String::from_utf8_lossy(&unsigned).into_owned();
    let mut b = Builder::new();
    let mut size = 11;
    let mut bodies: BTreeMap<u32, String> = BTreeMap::new();
    for number in 1..11u32 {
        let start = text.find(&format!("\n{number} 0 obj\n")).unwrap();
        let body = &text[start + format!("\n{number} 0 obj\n").len()..];
        bodies.insert(number, body[..body.find("\nendobj").unwrap()].to_owned());
    }
    for (number, body) in objects {
        bodies.insert(*number, (*body).to_owned());
        size = size.max(number + 1);
    }
    for number in 1..size {
        let body = bodies.get(&number).map_or("null", String::as_str);
        b.obj(number, body);
    }
    b.finish(1, size, Some(10));
    crate::pdf::signature::tests::sign_at(
        &mut b.data,
        0,
        "Contents",
        &crate::pdf::signature::tests::fake_cms(300),
    );
    b.data
}

/// An update with these objects.
pub(super) fn later(data: &[u8], objects: &[(u32, &str)]) -> Vec<u8> {
    revise(data, |b| {
        let mut size = 60;
        for (number, body) in objects {
            b.obj(*number, body);
            size = size.max(number + 1);
        }
        b.finish(1, size, Some(10));
    })
}

pub(super) fn report(data: &[u8]) -> SigReport {
    verify_bytes(data, None).unwrap().signatures.remove(0)
}

#[track_caller]
pub(super) fn allowed_as(data: &[u8], kinds: &[ChangeKind]) {
    let r = report(data);
    assert_eq!(
        (r.later, r.changes.kinds().collect::<Vec<_>>()),
        (Later::Allowed, kinds.to_vec()),
        "{:?} {:?}",
        r.changes,
        r.notes
    );
}

#[track_caller]
pub(super) fn refused(data: &[u8]) {
    let r = report(data);
    assert_eq!(r.later, Later::NotAllowed, "{:?} {:?}", r.changes, r.notes);
}

#[track_caller]
pub(super) fn not_examined(data: &[u8]) {
    let r = report(data);
    assert_eq!(r.later, Later::NotExamined, "{:?} {:?}", r.changes, r.notes);
}

#[test]
fn the_prepared_file_is_signed_like_the_base() {
    let data = prepared(&[(11, "<</A 1>>")]);
    let r = report(&data);
    assert!(r.covers_whole_file);
    allowed_as(&later(&data, &[(9, &field("/V(new)"))]), &[FormFill]);
}

// --- what one save leaves behind for the next (#212) ----------------------------------------------

#[test]
fn a_second_allowed_change_after_a_save_is_allowed() {
    let once = later(
        &signed(),
        &[(9, &field("/V(a)/AP<</N 11 0 R>>")), (11, FORM)],
    );
    let twice = later(&once, &[(9, &field("/V(b)/AP<</N 12 0 R>>")), (12, FORM)]);
    allowed_as(&twice, &[FormFill]);

    let list = page("7 0 R 9 0 R 11 0 R");
    let once = later(
        &signed(),
        &[(3, &list), (11, &note("/AP<</N 12 0 R>>")), (12, FORM)],
    );
    let changed = later(&once, &[(11, &note("/AP<</N 13 0 R>>")), (13, FORM)]);
    allowed_as(&changed, &[Comment]);
    // Deleted again: the page is as it was signed, the comment is an object nobody names.
    let deleted = later(&once, &[(3, &page("7 0 R 9 0 R"))]);
    let r = report(&deleted);
    assert_eq!(r.later, Later::NoChangeFound, "{:?}", r.changes);
}

#[test]
fn an_unreachable_object_has_no_way_back() {
    // The signed page waits for its content.
    let waits = page("7 0 R 9 0 R").replace("/Contents 4 0 R", "/Contents[4 0 R 40 0 R]");
    let base = prepared(&[(3, &waits)]);
    refused(&later(&base, &[(40, FAKE)]));
    // The trailer names it.
    let named = revise(&signed(), |b| {
        b.obj(11, FAKE);
        b.finish(1, 12, Some(10));
    });
    // Nothing uses it, but nothing explains it either.
    refused(&named);
    assert_eq!(changes(&named), Changes::default());
    let at = named.windows(5).rposition(|w| w == b"/Info").unwrap();
    let mut trailer = named[..at].to_vec();
    trailer.extend(b"/Extra 11 0 R");
    trailer.extend(&named[at..]);
    refused(&trailer);
    // Readers find an object by its number, whatever generation the reference says.
    refused(&later(
        &signed(),
        &[
            (3, &page("7 0 R 9 0 R 12 0 R")),
            (12, &note("/AP<</N 11 5 R>>")),
            (11, FORM),
        ],
    ));
}

#[test]
fn a_stream_that_calls_itself_structure_is_judged_when_it_is_used() {
    for kind in ["XRef", "ObjStm"] {
        let stream = format!("<</Type/{kind}/N 0/First 0/Length 5>>\nstream\nabcde\nendstream");
        // Nobody uses it.
        assert_eq!(
            changes(&later(&signed(), &[(11, &stream)])),
            Changes::default()
        );
        // The trailer does; so does a signed page that waited for it.
        let named = revise(&signed(), |b| {
            b.obj(11, &stream);
            b.finish(1, 12, Some(11));
        });
        refused(&named);
        let waits = page("7 0 R 9 0 R").replace("/Contents 4 0 R", "/Contents[4 0 R 40 0 R]");
        refused(&later(&prepared(&[(3, &waits)]), &[(40, &stream)]));
    }
}

/// Only the comparison, without the look at the structure of the file.
fn changes(data: &[u8]) -> Changes {
    let full = load(data, None).unwrap();
    let scan = scan_document(&full.doc, data, full.damaged);
    let Content::Cms(l) = &scan.entries[0].content else {
        panic!("{:?}", scan.entries[0])
    };
    let prefix = load(&data[..l.covered.end], None).unwrap();
    let (p, f) = (Usage::of(&prefix.doc), Usage::of(&full.doc));
    let signed = Side {
        doc: &prefix.doc,
        usage: &p,
    };
    let full = Side {
        doc: &full.doc,
        usage: &f,
    };
    compare(signed, full, &Restriction::default())
}

// --- validation data ------------------------------------------------------------------------------

#[test]
fn a_changed_object_is_validation_data_only_when_nothing_else_uses_it() {
    let certificate = "<</Length 3>>\nstream\nabc\nendstream";
    let other = "<</Length 3>>\nstream\nxyz\nendstream";
    let store = format!("<<{CATALOG}/DSS<</Certs[11 0 R]>>>>");
    let base = prepared(&[(1, &store), (11, certificate)]);
    allowed_as(&later(&base, &[(11, other)]), &[Dss]);
    // The look of a field, a stream of the page, or something behind a link to a parent.
    let look = prepared(&[
        (1, &store),
        (9, &field("/V(old)/AP<</N 11 0 R>>")),
        (11, FORM),
    ]);
    refused(&later(&look, &[(11, FAKE)]));
    let content = page("7 0 R 9 0 R").replace("/Contents 4 0 R", "/Contents 11 0 R");
    refused(&later(
        &prepared(&[(1, &store), (3, &content), (11, FAKE)]),
        &[(11, certificate)],
    ));
    let named = prepared(&[
        (1, &store),
        (9, &field("/V(old)/Parent 12 0 R")),
        (11, certificate),
        (12, "<</Extra 11 0 R>>"),
    ]);
    refused(&later(&named, &[(11, other)]));
    // The signed revision had no other use of it, but the file has one now.
    let comment = [
        (3, page("7 0 R 9 0 R 12 0 R")),
        (12, note("/AP<</N 11 0 R>>")),
        (11, other.to_owned()),
    ];
    let comment: Vec<(u32, &str)> = comment.iter().map(|(n, b)| (*n, b.as_str())).collect();
    refused(&later(&base, &comment));
}

#[test]
fn what_an_allowed_change_brings_must_not_be_missing_elsewhere() {
    let waits = page("7 0 R 9 0 R").replace("/Contents 4 0 R", "/Contents[4 0 R 40 0 R]");
    let base = prepared(&[(3, &waits)]);
    let listed = waits.replace("/Annots[7 0 R 9 0 R]", "/Annots[7 0 R 9 0 R 12 0 R]");
    let comment = note("/AP<</N 40 0 R>>");
    refused(&later(&base, &[(3, &listed), (12, &comment), (40, FAKE)]));
    let store = format!("<<{CATALOG}/DSS<</Certs[40 0 R]>>>>");
    refused(&later(&base, &[(1, &store), (40, FAKE)]));
    refused(&later(&base, &[(9, &field("/V 40 0 R")), (40, "(x)")]));
}

#[test]
fn a_field_or_a_comment_must_not_be_a_part_of_the_page_as_well() {
    // The field is the list of pictures of the page: its look is a picture named AP.
    let odd = page("7 0 R 9 0 R").replace("/Font<</F1 5 0 R>>", "/XObject 9 0 R");
    let base = prepared(&[(3, &odd), (9, &field("/V(old)/AP 11 0 R")), (11, FORM)]);
    refused(&later(
        &base,
        &[(9, &field("/V(new)/AP 12 0 R")), (12, FAKE)],
    ));
    // A comment the same way, and through the look of another field.
    let listed = page("7 0 R 9 0 R 11 0 R");
    let inside = "<</Type/XObject/Subtype/Form/BBox[0 0 9 9]/Resources<</XObject 11 0 R>>/Length 0>>\nstream\n\nendstream";
    let base = prepared(&[
        (3, &listed),
        (9, &field("/V(old)/AP<</N 12 0 R>>")),
        (11, &note("/X 13 0 R")),
        (12, inside),
        (13, FORM),
    ]);
    refused(&later(&base, &[(11, &note("/X 14 0 R")), (14, FAKE)]));
    // The information is the list of fonts of the page.
    let odd = page("7 0 R 9 0 R").replace("/Font<</F1 5 0 R>>", "/Font 10 0 R");
    let base = prepared(&[(3, &odd), (10, "<</Producer 5 0 R>>")]);
    refused(&later(
        &base,
        &[(10, "<</Producer 11 0 R>>"), (11, "<</Type/Font>>")],
    ));
    // The catalog is the list of pictures, which gets one more by /Metadata.
    let odd = page("7 0 R 9 0 R").replace("/Font<</F1 5 0 R>>", "/XObject 1 0 R");
    let base = prepared(&[(3, &odd)]);
    let catalog = format!("<<{CATALOG}/Metadata 11 0 R>>");
    refused(&later(&base, &[(1, &catalog), (11, XMP)]));
}

// --- removed comments -----------------------------------------------------------------------------

/// `data` with an update that frees these objects and changes the page.
fn without(data: &[u8], page: &str, freed: &[u32]) -> Vec<u8> {
    let mut b = Builder::resume(data.to_vec());
    b.obj(3, page);
    let prev = String::from_utf8_lossy(&data[data.len() - 40..]).into_owned();
    let prev: usize = prev
        .split_whitespace()
        .rev()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let object = b.data.len() - page.len() - "3 0 obj\n\nendobj\n".len();
    let start = b.data.len();
    let mut x = format!("xref\n3 1\n{object:010} 00000 n \n");
    for number in freed {
        x += &format!("{number} 1\n0000000000 00001 f \n");
    }
    x += &format!(
        "trailer\n<</Size 60/Root 1 0 R/Info 10 0 R/Prev {prev}>>\nstartxref\n{start}\n%%EOF\n"
    );
    b.data.extend(x.bytes());
    b.data
}

#[test]
fn a_removed_comment_takes_only_what_is_its_own() {
    let listed = page("7 0 R 9 0 R 11 0 R");
    let plain = page("7 0 R 9 0 R");
    let comment = note("/AP<</N 12 0 R>>");
    let base = prepared(&[(3, &listed), (11, &comment), (12, FORM)]);
    allowed_as(&without(&base, &plain, &[11, 12]), &[Comment]);
    // The page is drawn with the same picture (attack 27b).
    let uses = |list: &str| list.replace("/Font<</F1 5 0 R>>", "/XObject<</C 12 0 R>>");
    let base = prepared(&[(3, &uses(&listed)), (11, &comment), (12, FORM)]);
    refused(&without(&base, &uses(&plain), &[11, 12]));
    // So is the signed field.
    let look = field("/V(old)/AP<</N 12 0 R>>");
    let base = prepared(&[(3, &listed), (9, &look), (11, &comment), (12, FORM)]);
    refused(&without(&base, &plain, &[11, 12]));
    // Something the comment does not use.
    let base = prepared(&[(3, &listed), (11, &note("")), (12, FORM)]);
    refused(&without(&base, &plain, &[11, 12]));
}

// --- ordinary changes -----------------------------------------------------------------------------

#[test]
fn metadata_written_when_saving_is_metadata() {
    let catalog = |id: u32| format!("<<{CATALOG}/Metadata {id} 0 R>>");
    // Added, written over, and in a new object.
    allowed_as(
        &later(&signed(), &[(1, &catalog(11)), (11, XMP)]),
        &[Metadata],
    );
    let base = prepared(&[(1, &catalog(11)), (11, XMP)]);
    let changed = XMP.replace("<x/>", "<y/>");
    allowed_as(&later(&base, &[(11, &changed)]), &[Metadata]);
    allowed_as(
        &later(&base, &[(1, &catalog(12)), (12, &changed)]),
        &[Metadata],
    );
    // Not a stream of metadata, or one that is used elsewhere too.
    refused(&later(&signed(), &[(1, &catalog(11)), (11, FORM)]));
    refused(&later(&base, &[(11, FORM)]));
    let shared = page("7 0 R 9 0 R").replace("/Contents 4 0 R", "/Contents 11 0 R");
    let base = prepared(&[(1, &catalog(11)), (3, &shared), (11, XMP)]);
    refused(&later(&base, &[(11, &changed)]));
    // Taken away.
    let base = prepared(&[(1, &catalog(11)), (11, XMP)]);
    refused(&later(&base, &[(1, &format!("<<{CATALOG}>>"))]));
}

#[test]
fn a_certification_without_changes_forbids_metadata_too() {
    let of = |p| {
        base(&Opts {
            docmdp: Some(p),
            perms: true,
            ..Opts::default()
        })
    };
    let catalog = format!("<<{CATALOG}/Perms<</DocMDP 8 0 R>>/Metadata 11 0 R>>");
    let info = "<</Producer(Other)/ModDate(D:20270101000000Z)>>";
    for change in [vec![(1, catalog.as_str()), (11, XMP)], vec![(10, info)]] {
        refused(&later(&of(1), &change));
        allowed_as(&later(&of(2), &change), &[Metadata]);
        allowed_as(&later(&of(3), &change), &[Metadata]);
    }
}

#[test]
fn the_information_a_save_writes_is_metadata() {
    let info = |data: &[u8], body: &str| {
        revise(data, |b| {
            b.obj(11, body);
            b.finish(1, 12, Some(11));
        })
    };
    // A new object with the notes of the program, one with another title.
    let saved = "<</Producer(Other)/ModDate(D:20270101000000Z)/CreationDate(D:2026)>>";
    allowed_as(&info(&signed(), saved), &[Metadata]);
    refused(&info(&signed(), "<</Producer(Other)/Title(Fake)>>"));
    refused(&info(&signed(), "<</Producer 4 0 R>>"));
    // A file that had none.
    let none = prepared_without_info();
    allowed_as(&info(&none, saved), &[Metadata]);
    refused(&info(&none, "<</Author(Somebody)>>"));
    // The date of creation is not changed by a save.
    let base = prepared(&[(10, "<</CreationDate(D:2020)>>")]);
    refused(&later(&base, &[(10, "<</CreationDate(D:2021)>>")]));
}

fn prepared_without_info() -> Vec<u8> {
    // The same length, so the signature stays where it is.
    let mut data = signed();
    let at = data.windows(5).rposition(|w| w == b"/Info").unwrap();
    data[at..at + 12].fill(b' ');
    data
}

#[test]
fn a_look_written_over_belongs_to_filling_in() {
    let look = |text: &str| {
        format!(
            "<</Type/XObject/Subtype/Form/BBox[0 0 20 20]/Length {}>>\nstream\n{text}\nendstream",
            text.len()
        )
    };
    let named = |value: &str| field(&format!("/V({value})/AP<</N 11 0 R>>"));
    let base = prepared(&[(9, &named("old")), (11, &look("(old) Tj"))]);
    let filled = [(9, named("new")), (11, look("(new) Tj"))];
    let filled: Vec<(u32, &str)> = filled.iter().map(|(n, b)| (*n, b.as_str())).collect();
    allowed_as(&later(&base, &filled), &[FormFill]);
    // The look alone says something the field does not hold.
    refused(&later(&base, &[(11, &look("(new) Tj"))]));
    // The page or another field shows the same picture.
    let page = page("7 0 R 9 0 R").replace("/Font<</F1 5 0 R>>", "/XObject<</C 11 0 R>>");
    let base = prepared(&[(3, &page), (9, &named("old")), (11, &look("(old) Tj"))]);
    refused(&later(&base, &filled));
    let twin = field("/AP<</N 11 0 R>>").replace("(name)", "(twin)");
    let base = prepared(&[
        (6, "<</Fields[7 0 R 9 0 R 12 0 R]/SigFlags 3>>"),
        (9, &named("old")),
        (11, &look("(old) Tj")),
        (12, &twin),
    ]);
    refused(&later(&base, &filled));
}

#[test]
fn a_font_for_the_form_comes_with_a_signature() {
    let form = |fonts: &str| format!("<</Fields[7 0 R 9 0 R]/SigFlags 3/DR<</Font{fonts}>>>>");
    let font = "<</Type/Font/Subtype/Type1/BaseFont/Courier>>";
    let base = prepared(&[(6, &form("<</F1 5 0 R>>"))]);
    let more = form("<</F1 5 0 R/F2 11 0 R>>");
    allowed_as(&later(&base, &[(6, &more), (11, font)]), &[Signature]);
    // Another font under the old name, or something else than a font.
    refused(&later(&base, &[(6, &form("<</F1 11 0 R>>")), (11, font)]));
    let states = form("<</F1 5 0 R>>/ExtGState<</G 11 0 R>>");
    refused(&later(&base, &[(6, &states), (11, "<</CA 0>>")]));
    // The list is an object of its own; when the page uses it too, it could draw with the new font.
    let base = prepared(&[(6, &form(" 11 0 R")), (11, "<</F1 5 0 R>>")]);
    let more = [(11, "<</F1 5 0 R/F2 12 0 R>>"), (12, font)];
    allowed_as(&later(&base, &more), &[Signature]);
    refused(&later(&base, &[(11, "<</F1 12 0 R>>"), (12, font)]));
    let shared = page("7 0 R 9 0 R").replace("/Font<</F1 5 0 R>>", "/Font 11 0 R");
    let base = prepared(&[(3, &shared), (6, &form(" 11 0 R")), (11, "<</F1 5 0 R>>")]);
    refused(&later(&base, &more));
}

// --- one file, two readers ------------------------------------------------------------------------

/// Splits an update into the part before its table and the table.
fn at_last(data: &[u8], word: &[u8]) -> usize {
    data.windows(word.len()).rposition(|w| w == word).unwrap()
}

#[test]
fn a_file_two_readers_read_differently_is_not_examined() {
    let filled = later(&signed(), &[(9, &field("/V(new)"))]);
    allowed_as(&filled, &[FormFill]);

    // `startxref` after the end: PDFium takes the last one, lopdf the one before `%%EOF`.
    let mut two = filled.clone();
    two.extend(format!("startxref\n{}\n", at_last(&signed(), b"xref\n0 11")).bytes());
    not_examined(&two);

    // A table that is not where `startxref` says.
    let at = at_last(&filled, b"startxref\n") + 10;
    let place: usize = String::from_utf8_lossy(&filled[at..])
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let mut moved = filled[..at].to_vec();
    moved.extend(format!("{}\n%%EOF\n", place + 1).bytes());
    not_examined(&moved);

    // `/Size` hides what is behind it from PDFium.
    let mut small = filled.clone();
    let at = at_last(&small, b"/Size 60");
    small[at..at + 8].copy_from_slice(b"/Size 9 ");
    not_examined(&small);

    // Lines of 19 bytes.
    let short = at_last(&filled, b" n \n");
    let mut lines = filled.clone();
    lines.remove(short + 2);
    not_examined(&lines);
}

#[test]
fn a_page_changed_behind_the_back_of_the_table_is_not_examined() {
    // The new content is in the file, but the table names it only for an object nobody uses, or not
    // at all: a reader that collects the objects itself shows it.
    let original = signed();
    let content = at_last(&original, b"\n4 0 obj") + 1;
    let update = |entries: &dyn Fn(usize) -> String| {
        let mut data = original.clone();
        let object = data.len();
        data.extend(format!("4 0 obj\n{FAKE}\nendobj\n").bytes());
        let start = data.len();
        let prev = at_last(&original, b"xref\n0 11");
        data.extend(
            format!(
                "xref\n{}trailer\n<</Size 60/Root 1 0 R/Info 10 0 R/Prev {prev}>>\nstartxref\n{start}\n%%EOF\n",
                entries(object)
            )
            .bytes(),
        );
        data
    };
    let line = |offset: usize| format!("{offset:010} 00000 n \n");
    // Named properly it is a change.
    refused(&update(&|new| format!("4 1\n{}", line(new))));
    // Two objects at one place; lopdf takes the last one it meets.
    not_examined(&update(&|new| {
        format!("4 1\n{}50 1\n{}", line(new), line(content))
    }));
    // One number twice in a table.
    not_examined(&update(&|new| {
        format!("4 1\n{}4 1\n{}", line(new), line(content))
    }));
    // Not named, or still the signed one.
    not_examined(&update(&|_| "0 1\n0000000000 65535 f \n".into()));
    not_examined(&update(&|_| format!("4 1\n{}", line(content))));
}

#[test]
fn a_hybrid_table_after_the_signature_is_not_examined() {
    let filled = later(&signed(), &[(9, &field("/V(new)"))]);
    let at = at_last(&filled, b"/Info");
    let mut hybrid = filled[..at].to_vec();
    hybrid.extend(b"/XRefStm 15");
    hybrid.extend(&filled[at..]);
    let r = report(&hybrid);
    assert!(
        matches!(r.later, Later::NotExamined | Later::NotAllowed),
        "{:?}",
        r.later
    );
}

// --- files made to be slow ------------------------------------------------------------------------

/// Many objects, all of them named by many others, many new and many changed: each document is
/// walked a fixed number of times.
#[test]
fn a_large_hostile_file_is_compared_in_reasonable_time() {
    const MANY: u32 = 12_000;
    let first = 13;
    let (look, list_of_new) = (first + 2 * MANY, first + 2 * MANY + 1);
    let refs = |from: u32| -> String { (from..from + MANY).map(|n| format!("{n} 0 R ")).collect() };
    // Comments that all name one long list, on a page that lists them.
    let list = format!("[{}]", refs(first));
    let mut objects: Vec<(u32, String)> = vec![
        (3, page(&format!("7 0 R 9 0 R {}", refs(first)))),
        (11, list),
    ];
    for n in first..first + MANY {
        objects.push((n, note("/AP<</N 12 0 R>>/X 11 0 R/Popup 11 0 R")));
    }
    objects.push((12, FORM.to_owned()));
    let borrowed: Vec<(u32, &str)> = objects.iter().map(|(n, b)| (*n, b.as_str())).collect();
    let base = prepared(&borrowed);
    // Every one is changed, and as many come with looks of their own that name all of them.
    let next = first + MANY;
    let mut update: Vec<(u32, String)> = vec![(
        3,
        page(&format!("7 0 R 9 0 R {}{}", refs(first), refs(next))),
    )];
    for n in first..next {
        let names = format!("/AP<</N {look} 0 R>>/X {list_of_new} 0 R");
        update.push((n, note(&format!("{names}/Contents(changed)"))));
        update.push((n + MANY, note(&names)));
    }
    update.push((look, FORM.to_owned()));
    update.push((list_of_new, format!("[{}]", refs(next))));
    let borrowed: Vec<(u32, &str)> = update.iter().map(|(n, b)| (*n, b.as_str())).collect();
    let data = later(&base, &borrowed);
    let start = std::time::Instant::now();
    let r = report(&data);
    let took = start.elapsed();
    // (A comment that a list of something else names too is no comment.)
    assert_eq!(r.later, Later::NotAllowed, "{:?} {:?}", r.changes, r.notes);
    assert!(r.changes.counts[&Other] > 2 * MANY as usize);
    // About 7 s in a debug build; with one walk for every object it takes minutes.
    assert!(took.as_secs() < 60, "{took:?} for {} bytes", data.len());
}

/// Many pages that get one long list of annotations: the entries are counted together.
#[test]
fn many_pages_with_one_long_list_end() {
    const PAGES: u32 = 3_000;
    let first = 20;
    let kids: String = (first..first + PAGES)
        .map(|n| format!("{n} 0 R "))
        .collect();
    let mut objects = vec![(2, format!("<</Type/Pages/Kids[3 0 R {kids}]/Count 9>>"))];
    let blank = |annots: &str| format!("<</Type/Page/Parent 2 0 R{annots}>>");
    objects.extend((first..first + PAGES).map(|n| (n, blank(""))));
    let borrowed: Vec<(u32, &str)> = objects.iter().map(|(n, b)| (*n, b.as_str())).collect();
    let base = prepared(&borrowed);
    let mut update: Vec<(u32, String)> = (first..first + PAGES)
        .map(|n| (n, blank("/Annots 11 0 R")))
        .collect();
    let long: String = "12 0 R ".repeat(30_000);
    update.push((11, format!("[{long}]")));
    update.push((12, note("")));
    let borrowed: Vec<(u32, &str)> = update.iter().map(|(n, b)| (*n, b.as_str())).collect();
    let start = std::time::Instant::now();
    refused(&later(&base, &borrowed));
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

/// What the comparison says of the forgeries of the reviews (`tests/signatures/attacks/`). The two
/// that are allowed put something that can be seen over the page, which the list names.
#[test]
fn the_comparison_sees_the_known_forgeries() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/signatures/attacks");
    let mut seen = 0;
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let wanted = match name.get(..2) {
            Some("11" | "12") => Later::NotExamined,
            Some("24" | "26") => Later::Allowed,
            Some(n) if n.starts_with(['2', '4']) && name.ends_with(".pdf") => Later::NotAllowed,
            _ => continue,
        };
        let r = report(&std::fs::read(&path).unwrap());
        assert_eq!(r.later, wanted, "{name}: {:?} {:?}", r.changes, r.notes);
        seen += 1;
    }
    assert_eq!(seen, 16);
}
