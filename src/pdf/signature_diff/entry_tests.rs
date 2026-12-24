//! Entries that programs write along with a comment or with the value of a field (#215), and what a
//! forger could make of each of them.

use super::ChangeKind::*;
use super::relaxed_tests::shows_another_page;
use super::strict_tests::{BLACK, stream};
use super::tests::*;
use super::{ChangeKind, allowed};
use crate::pdf::signature::tests::{Opts, page, signed};
use crate::sigverify::Later;

const PLAIN: &str = "7 0 R 9 0 R";
const LIST: &str = "7 0 R 9 0 R 11 0 R";

fn tabs(annots: &str, tabs: &str) -> String {
    page(annots).replace("/Type/Page", &format!("/Type/Page{tabs}"))
}

// --- the tab order --------------------------------------------------------------------------------

#[test]
fn a_tab_order_comes_with_a_comment() {
    let comment = note("");
    let with =
        |list: &str, order: &str| later(&signed(), &[(3, &tabs(list, order)), (11, &comment)]);
    for order in ["/Tabs/R", "/Tabs/C", "/Tabs/S", "/Tabs/A", "/Tabs/W"] {
        allowed_as(&with(LIST, order), &[Comment]);
        // Without a comment on this page.
        refused(&with(PLAIN, order));
    }
    for odd in [
        "/Tabs/X",
        "/Tabs(S)",
        "/Tabs 4 0 R",
        "/Tabs[/S]",
        "/Tabs<</S 4 0 R>>",
    ] {
        refused(&with(LIST, odd));
    }
    // Taken away, and another entry beside it.
    let base = prepared(&[(3, &tabs(PLAIN, "/Tabs/S"))]);
    refused(&later(&base, &[(3, &page(LIST)), (11, &comment)]));
    let forged = tabs(LIST, "/Tabs/S").replace("4 0 R", "40 0 R");
    let black = stream("", BLACK);
    let forgery = later(&signed(), &[(3, &forged), (11, &comment), (40, &black)]);
    refused(&forgery);
    shows_another_page(&signed(), &forgery);
    // Something that is no comment was added to the page: a link, a signature field.
    let link = note("").replace("/Text", "/Link");
    refused(&later(
        &signed(),
        &[(3, &tabs(LIST, "/Tabs/S")), (11, &link)],
    ));
    let form = "<</Fields[7 0 R 9 0 R 11 0 R]/SigFlags 3>>";
    let sign = "<</Type/Annot/Subtype/Widget/FT/Sig/T(b)/Rect[9 9 99 99]/P 3 0 R>>";
    let objects = [(3, &*tabs(LIST, "/Tabs/S")), (6, form), (11, sign)];
    refused(&later(&signed(), &objects));
}

// --- what a field gets with its value ---------------------------------------------------------------

/// A look with this content, as wide as the field.
fn look(data: &str) -> String {
    stream("/Type/XObject/Subtype/Form/BBox[0 0 200 50]", data)
}

#[test]
fn a_field_may_become_printable_with_its_value() {
    let own = look("0 g 0 0 50 50 re f");
    let fill = |more: &str| {
        let filled = field(&format!("/V(new)/AP<</N 12 0 R>>{more}"));
        later(&signed(), &[(9, &filled), (12, &own)])
    };
    allowed_as(&fill("/F 4"), &[FormFill]);
    // Hidden, not shown, locked, ... or not a plain number.
    for flags in [
        "2", "6", "32", "36", "1", "0", "5", "132", "4.0", "13 0 R", "(4)", "null",
    ] {
        refused(&fill(&format!("/F {flags}")));
    }
    let hidden = fill("/F 2");
    shows_another_page(&fill("/F 4"), &hidden);
    // The same value.
    let same = field("/V(old)/AP<</N 12 0 R>>/F 4");
    refused(&later(&signed(), &[(9, &same), (12, &own)]));
    // A field that was hidden is not shown by it.
    let base = prepared(&[(9, &field("/V(old)/F 2"))]);
    let shown = later(&base, &[(9, &field("/V(new)/F 4"))]);
    refused(&shown);
    shows_another_page(&base, &shown);
    // The entry is not taken away.
    let base = prepared(&[(9, &field("/V(old)/F 4"))]);
    refused(&later(&base, &[(9, &field("/V(new)"))]));
    // The signed field, and an empty one that is signed.
    let signature =
        "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1)/V 8 0 R/Rect[72 600 272 650]/P 3 0 R";
    let base = prepared(&[(7, &format!("{signature}>>"))]);
    refused(&later(&base, &[(7, &format!("{signature}/F 4>>"))]));
}

#[test]
fn a_field_may_get_a_text_style_with_its_value() {
    let own = look("0 g 0 0 50 50 re f");
    let style = "/DA(/Helv 12 Tf 0 g)";
    let fill = |more: &str| later(&signed(), &[(9, &field(more)), (12, &own)]);
    allowed_as(
        &fill(&format!("/V(new)/AP<</N 12 0 R>>{style}")),
        &[FormFill],
    );
    allowed_as(
        &fill(&format!("/V(new)/AP<</N 12 0 R>>/F 4{style}")),
        &[FormFill],
    );
    // Without a look of its own the reader writes the text in this style: here an invisible one.
    let unseen = fill("/V(new)/DA(/F1 12 Tf 3 Tr 1 g)");
    refused(&unseen);
    for odd in [
        "/V(new)/AP<<>>/DA(/F1 0 Tf 1 g)",
        "/V(new)/AP<</N<</On 12 0 R>>>>/DA(/F1 0 Tf 1 g)",
        "/V(old)/AP<</N 12 0 R>>/DA(/F1 0 Tf 1 g)",
        "/V(new)/AP<</N 12 0 R>>/DA 12 0 R",
        "/V(new)/AP<</N 12 0 R>>/DA/X",
    ] {
        refused(&fill(odd));
    }
    // It was there and is another one.
    let base = prepared(&[(9, &field("/V(old)/DA(/F1 12 Tf 0 g)"))]);
    let other = field("/V(new)/AP<</N 12 0 R>>/DA(/F1 12 Tf 1 g)");
    refused(&later(&base, &[(9, &other), (12, &own)]));
    // The field above: every widget would take it over, also one without a look.
    let above = |more: &str| format!("<</FT/Tx/T(name)/Kids[14 0 R 15 0 R]{more}>>");
    let widget = |more: &str| {
        format!("<</Type/Annot/Subtype/Widget/Parent 9 0 R/Rect[72 500 272 550]/P 3 0 R{more}>>")
    };
    let list = page("7 0 R 14 0 R 15 0 R");
    let base = prepared(&[
        (3, &list),
        (9, &above("/V(old)")),
        (14, &widget("")),
        (15, &widget("")),
    ]);
    let with_look = widget("/AP<</N 16 0 R>>");
    let first = |parent: &str, kid: &str| later(&base, &[(9, parent), (14, kid), (16, &own)]);
    allowed_as(&first(&above("/V(new)"), &with_look), &[FormFill]);
    refused(&first(&above(&format!("/V(new){style}")), &with_look));
    // One widget with a look of its own.
    let styled = widget(&format!("/AP<</N 16 0 R>>{style}/F 4"));
    allowed_as(&first(&above("/V(new)"), &styled), &[FormFill]);
    refused(&first(&above("/V(old)"), &styled));
}

#[test]
fn a_locked_field_gets_nothing_with_a_value() {
    let locking = "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1)/V 8 0 R/Rect[72 600 272 650]\
        /P 3 0 R/F 132/Lock<</Type/SigFieldLock/Action/All>>>>";
    let base = prepared(&[(7, locking)]);
    for more in ["/F 4", "/DA(/F1 12 Tf 0 g)"] {
        let filled = field(&format!("/V(new)/AP<</N 12 0 R>>{more}"));
        refused(&later(&base, &[(9, &filled), (12, FORM)]));
    }
}

// --- a comment in a tagged document -----------------------------------------------------------------

/// Catalog, structure tree 20, document 21, parent tree 22, a paragraph 23 on page 3.
fn tagged(opts: &Opts) -> Vec<u8> {
    let perms = if opts.perms {
        "/Perms<</DocMDP 8 0 R>>"
    } else {
        ""
    };
    let catalog = format!("<<{CATALOG}{perms}/MarkInfo<</Marked true>>/StructTreeRoot 20 0 R>>");
    prepared_with(
        opts,
        &[
            (1, &catalog),
            (3, &tabs(PLAIN, "/StructParents 0")),
            (20, ROOT),
            (21, DOCUMENT),
            (22, "<</Nums[0[23 0 R]]>>"),
            (23, PARAGRAPH),
        ],
    )
}

const TAGGED_LIST: &str = "7 0 R 9 0 R 31 0 R";
const ROOT: &str = "<</Type/StructTreeRoot/K 21 0 R/ParentTree 22 0 R/ParentTreeNextKey 1>>";
const DOCUMENT: &str = "<</Type/StructElem/S/Document/P 20 0 R/K[23 0 R]>>";
const PARAGRAPH: &str = "<</Type/StructElem/S/P/P 21 0 R/Pg 3 0 R/K 0>>";
const ELEMENT: &str = "<</Type/StructElem/S/Annot/P 21 0 R/Pg 3 0 R\
    /K<</Type/OBJR/Obj 31 0 R/Pg 3 0 R>>>>";

/// The usual update with a comment and its element; `other` objects are written instead.
fn commented(base: &[u8], other: &[(u32, &str)]) -> Vec<u8> {
    let page = tabs(TAGGED_LIST, "/StructParents 0/Tabs/S");
    let comment = note("/StructParent 1/Contents(a)");
    let usual = [
        (3, &*page),
        (31, &*comment),
        (
            20,
            "<</Type/StructTreeRoot/K 21 0 R/ParentTree 22 0 R/ParentTreeNextKey 2>>",
        ),
        (
            21,
            "<</Type/StructElem/S/Document/P 20 0 R/K[23 0 R 32 0 R]>>",
        ),
        (22, "<</Nums[0[23 0 R]1 32 0 R]>>"),
        (32, ELEMENT),
    ];
    let of = |number: u32| other.iter().find(|o| o.0 == number).copied();
    let mut objects: Vec<(u32, &str)> = usual.iter().map(|o| of(o.0).unwrap_or(*o)).collect();
    let more = other.iter().filter(|o| usual.iter().all(|u| u.0 != o.0));
    objects.extend(more);
    later(base, &objects)
}

#[test]
fn a_comment_may_have_an_element_in_a_tagged_document() {
    let base = tagged(&Opts::default());
    allowed_as(&commented(&base, &[]), &[Comment]);
    // The same in other words.
    let bracketed = ELEMENT.replace("/K<<", "/K[<<").replace("R>>>>", "R>>]>>");
    allowed_as(&commented(&base, &[(32, &bracketed)]), &[Comment]);
    // Only as far as the signature allows comments.
    for (level, fine) in [(1, false), (2, false), (3, true)] {
        let base = tagged(&Opts {
            docmdp: Some(level),
            perms: true,
            ..Opts::default()
        });
        let r = report(&commented(&base, &[]));
        let expected = if fine {
            Later::Allowed
        } else {
            Later::NotAllowed
        };
        assert_eq!(r.later, expected, "{level}: {:?}", r.changes);
    }
    // Nodes of the parent tree with limits.
    let nodes = |second: &str| format!("<</Kids[25 0 R]{second}>>");
    let leaf = "<</Limits[0 0]/Nums[0[23 0 R]]>>";
    let catalog = format!("<<{CATALOG}/StructTreeRoot 20 0 R>>");
    let base = prepared(&[
        (1, &catalog),
        (3, &tabs(PLAIN, "/StructParents 0")),
        (20, ROOT),
        (21, DOCUMENT),
        (22, &nodes("")),
        (23, PARAGRAPH),
        (25, leaf),
    ]);
    let grown = |limits: &str| {
        let leaf = format!("<</Limits[{limits}]/Nums[0[23 0 R]1 32 0 R]>>");
        commented(&base, &[(22, &nodes("")), (25, &leaf)])
    };
    allowed_as(&grown("0 1"), &[Comment]);
    for odd in ["0 2", "1 1", "0", "0 1.0"] {
        refused(&grown(odd));
    }
}

/// Nothing of what a screen reader says about the signed page may change.
#[test]
fn an_element_of_a_comment_changes_nothing_else() {
    let base = tagged(&Opts::default());
    let odd = |number: u32, body: &str| refused(&commented(&base, &[(number, body)]));
    // The new element: another kind, a text to be read, page content, another parent, two things.
    for (old, new) in [
        ("/S/Annot", "/S/P"),
        ("/S/Annot", "/S/Annot/ActualText(paid)"),
        ("/S/Annot", "/S/Annot/Alt(paid)"),
        ("/S/Annot", "/S/Annot/A<</O/Layout>>"),
        ("/S/Annot", "/S/Annot/Lang(sk)"),
        ("/P 21 0 R", "/P 20 0 R"),
        ("/P 21 0 R", ""),
        ("/Pg 3 0 R/K", "/Pg 4 0 R/K"),
        ("/Type/OBJR", "/Type/MCR/MCID 0"),
        ("/Type/OBJR", ""),
        ("/Obj 31 0 R", "/Obj 9 0 R"),
        ("/Obj 31 0 R", "/Obj 4 0 R"),
        ("/K<<", "/K[0<<"),
    ] {
        let body = ELEMENT.replacen(old, new, 1).replace("[0<<", "[0 <<");
        assert_ne!(body, ELEMENT);
        let body = if body.contains("[0 <<") {
            body.replace("R>>>>", "R>>]>>")
        } else {
            body
        };
        odd(32, &body);
    }
    // The element above: another order, one that is gone, a text, not at the end, listed twice.
    for body in [
        "<</Type/StructElem/S/Document/P 20 0 R/K[32 0 R 23 0 R]>>",
        "<</Type/StructElem/S/Document/P 20 0 R/K[32 0 R]>>",
        "<</Type/StructElem/S/Document/P 20 0 R/K[23 0 R 32 0 R 32 0 R]>>",
        "<</Type/StructElem/S/Document/P 20 0 R/K[23 0 R 32 0 R 0]>>",
        "<</Type/StructElem/S/Document/P 20 0 R/K[23 0 R 32 0 R]/ActualText(paid)>>",
        "<</Type/StructElem/S/Artifact/P 20 0 R/K[23 0 R 32 0 R]>>",
        DOCUMENT,
    ] {
        odd(21, body);
    }
    // The root: what kinds mean, the next key.
    for more in ["/RoleMap<</P/Artifact>>", "/ClassMap<<>>", "/IDTree 32 0 R"] {
        odd(20, &ROOT.replace("Key 1", &format!("Key 2{more}")));
    }
    odd(20, &ROOT.replace("Key 1", "Key 1/X 1"));
    odd(20, &ROOT.replace("Key 1", "Key 0"));
    // The way back: an entry exchanged, one for the page, none, one of something else.
    for nums in [
        "0[32 0 R]1 32 0 R",
        "0[23 0 R]0 32 0 R",
        "0[23 0 R]2 32 0 R",
        "0[23 0 R]1[32 0 R]",
        "0[23 0 R]1 23 0 R",
        "0[23 0 R]1 32 0 R 2 32 0 R",
        "1 32 0 R 0[23 0 R]",
        "0[23 0 R]1",
        "0[23 0 R]",
    ] {
        odd(22, &format!("<</Nums[{nums}]>>"));
    }
    // An existing element beside it, and the comment without its place or with an action.
    odd(23, &PARAGRAPH.replace("/S/P", "/S/P/ActualText(paid)"));
    odd(31, &note(""));
    odd(31, &note("/StructParent 0"));
    odd(31, &note("/StructParent 1/A<</S/URI/URI(x)>>"));
    // Only an element, without a comment on the page.
    odd(3, &tabs(PLAIN, "/StructParents 0"));
    // A page that waited for the entry.
    let waiting = tabs(PLAIN, "/StructParents 1");
    let catalog = format!("<<{CATALOG}/StructTreeRoot 20 0 R>>");
    let objects = [
        (1, &*catalog),
        (3, &*waiting),
        (20, ROOT),
        (21, DOCUMENT),
        (22, "<</Nums[0[23 0 R]]>>"),
        (23, PARAGRAPH),
    ];
    let list = tabs(TAGGED_LIST, "/StructParents 1");
    refused(&commented(&prepared(&objects), &[(3, &list)]));
    // An element that is drawn as well.
    let both = tabs(TAGGED_LIST, "/StructParents 0").replace("4 0 R", "32 0 R");
    refused(&commented(&base, &[(3, &both)]));
}

/// The new openings never lead to a kind a level forbids.
#[test]
fn the_kinds_keep_their_levels() {
    let kinds: [(ChangeKind, [bool; 3]); 2] = [
        (Comment, [false, false, true]),
        (FormFill, [false, true, true]),
    ];
    for (kind, expected) in kinds {
        assert_eq!([1, 2, 3].map(|level| allowed(kind, Some(level))), expected);
    }
    let own = look("0 g");
    for level in 1..=3 {
        let base = prepared_with(
            &Opts {
                docmdp: Some(level),
                perms: true,
                ..Opts::default()
            },
            &[],
        );
        let filled = field("/V(new)/AP<</N 12 0 R>>/F 4/DA(/F1 12 Tf 0 g)");
        let fill = report(&later(&base, &[(9, &filled), (12, &own)])).later;
        assert_eq!(fill == Later::Allowed, level > 1, "{level}");
        let tabbed = later(&base, &[(3, &tabs(LIST, "/Tabs/S")), (11, &note(""))]);
        assert_eq!(
            report(&tabbed).later == Later::Allowed,
            level > 2,
            "{level}"
        );
    }
}
