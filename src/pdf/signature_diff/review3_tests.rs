//! The third review of #215: an object that was in the signed file already takes the place of another
//! one, and names of a new time stamp.

use super::ChangeKind::*;
use super::review_tests::*;
use super::strict_tests::*;
use super::tests::*;
use crate::pdf::signature::tests::page;
use crate::sigverify::Later;

/// The same text for lopdf, `RAW` another one for PDFium.
const PLAIN: &str = "\\376\\377\\012\\000a\\000b";
const RAW: &str = "\\376\\377\u{1}\n\\000a\\000b";

fn listed_in(id: u32) -> String {
    page("").replace("/Annots[]", &format!("/Annots {id} 0 R"))
}

fn list(fields: &str, more: &str) -> String {
    format!("[{fields}<</Type/Annot/Rect[72 300 400 400]{more}>>]")
}

fn free(text: &str) -> String {
    list(
        "7 0 R 9 0 R",
        &format!("/Subtype/FreeText/Contents({text})"),
    )
}

/// `update` gives the signed file and the file for a text of the object that takes the place.
fn takes_over(what: &str, later_is: Later, update: impl Fn(&str) -> Vec<u8>) {
    assert_eq!(report(&update(PLAIN)).later, later_is, "{what}");
    assert_eq!(report(&update(RAW)).later, Later::NotExamined, "{what}");
}

#[test]
fn a_signed_list_that_takes_over_is_held_against_the_old_one() {
    // Nothing uses the other list, or something does that nobody reads.
    for more in ["", "/PieceInfo<</X 55 0 R>>"] {
        takes_over(more, Later::NoChangeFound, |text| {
            let base = [
                (1, &*format!("<<{CATALOG}{more}>>")),
                (3, &listed_in(50)),
                (50, &free(PLAIN)),
                (55, &free(text)),
            ];
            later(&cr(prepared(&base)), &[(3, &listed_in(55))])
        });
    }
    takes_over("direct", Later::NoChangeFound, |text| {
        let direct = listed_in(50).replace("50 0 R", &free(PLAIN));
        let base = cr(prepared(&[(3, &direct), (55, &free(text))]));
        later(&base, &[(3, &listed_in(55))])
    });
    takes_over("script", Later::NoChangeFound, |text| {
        let link = |text: &str| {
            let action = format!("/Subtype/Link/A<</S/JavaScript/JS({text})>>");
            list("7 0 R 9 0 R", &action)
        };
        let base = [(3, &*listed_in(50)), (50, &link(PLAIN)), (55, &link(text))];
        later(&cr(prepared(&base)), &[(3, &listed_in(55))])
    });
    takes_over("another page", Later::NoChangeFound, |text| {
        let own = |text: &str| free(text).replace("7 0 R 9 0 R", "");
        let base = [
            (2, "<</Type/Pages/Kids[3 0 R 20 0 R 21 0 R]/Count 3>>"),
            (20, &*listed_in(50)),
            (21, &listed_in(55)),
            (50, &own(PLAIN)),
            (55, &own(text)),
        ];
        later(&cr(prepared(&base)), &[(20, &listed_in(55))])
    });
}

#[test]
fn a_signed_part_of_the_form_that_takes_over_is_held_against_the_old_one() {
    let form = |more: &str| format!("<</Fields[7 0 R 9 0 R]/SigFlags 3{more}>>");
    let resources = |fonts: &str, text: &str| {
        format!("<</Font<<{fonts}>>/ColorSpace<</C[/Indexed/DeviceGray 2({text})]>>>>")
    };
    let one = "/F1 5 0 R";
    for (fonts, kind) in [
        (one, Later::Allowed),
        ("/F1 5 0 R/F2 5 0 R", Later::Allowed),
    ] {
        takes_over(fonts, kind, |text| {
            let base = [
                (6, &*form("/DR 20 0 R")),
                (20, &resources(one, PLAIN)),
                (21, &resources(fonts, text)),
            ];
            later(&cr(prepared(&base)), &[(6, &form("/DR 21 0 R"))])
        });
    }
    takes_over("form", Later::NoChangeFound, |text| {
        let entry = |text: &str| form(&format!("/DA({text})"));
        let base = cr(prepared(&[(6, &entry(PLAIN)), (21, &entry(text))]));
        let catalog = format!("<<{CATALOG}>>").replace("6 0 R", "21 0 R");
        later(&base, &[(1, &catalog)])
    });
    // Behind a new object.
    takes_over("new resources", Later::Allowed, |text| {
        let own = |id: u32| format!("<</Font 5 0 R/Encoding {id} 0 R>>");
        let encoding = |text: &str| format!("<</E<</Type/Encoding/X({text})>>>>");
        let base = [
            (6, &*form(&format!("/DR{}", own(20)))),
            (20, &encoding(PLAIN)),
            (21, &encoding(text)),
        ];
        let fonts = "<</F1 5 0 R/F2 5 0 R>>";
        let now = own(21).replace("/Font 5 0 R", "/Font 61 0 R");
        let update = [(6, &*form("/DR 60 0 R")), (60, &now), (61, fonts)];
        let base = base.map(|(n, body)| (n, body.replace("/Font 5 0 R", "/Font<</F1 5 0 R>>")));
        let base: Vec<(u32, &str)> = base.iter().map(|(n, body)| (*n, &**body)).collect();
        later(&cr(prepared(&base)), &update)
    });
}

/// `\u{10a}` and `\u{10d}`: for PDFium the field keeps its value, and only what it shows is another one.
#[test]
fn a_signed_value_that_takes_over_is_held_against_the_old_one() {
    let look = |size: u32| {
        let content = format!("0 g 0 0 {size} 50 re f");
        stream("/Type/XObject/Subtype/Form/BBox[0 0 200 50]", &content)
    };
    let (old, now) = (look(9), look(200));
    let text = |last: &str| format!("(\\376\\377\\001{last})");
    let update = |last: &str| {
        let value = |id: u32| field(&format!("/V {id} 0 R/AP<</N 30 0 R>>/F 4"));
        let base = [
            (9, &*value(20)),
            (20, &text("\\015")),
            (21, &text(last)),
            (30, &old),
        ];
        later(&cr(prepared(&base)), &[(9, &value(21)), (30, &now)])
    };
    refused(&update("\\015"));
    allowed_as(&update("\\012"), &[FormFill]);
    not_examined(&update("\u{1}"));
    // The new value is that of the field above, which is not written again.
    let update = |last: &str| {
        let above = format!("<</FT/Tx/T(group)/V{}/Kids[9 0 R]>>", text(last));
        let kid = |more: &str| {
            let look = format!("{more}/AP<</N 30 0 R>>/F 4");
            field(&look).replace("/FT/Tx/T(name)", "/Parent 20 0 R")
        };
        let own = kid(&format!("/V{}", text("\\015")));
        let form = "<</Fields[7 0 R 20 0 R]/SigFlags 3>>";
        let base = cr(prepared(&[(6, form), (9, &own), (20, &above), (30, &old)]));
        later(&base, &[(9, &kid("")), (30, &now)])
    };
    refused(&update("\\015"));
    allowed_as(&update("\\012"), &[FormFill]);
    not_examined(&update("\u{1}"));
}

/// A new comment and its element name objects with such texts, but nothing is held against them.
#[test]
fn what_a_new_comment_names_needs_no_certain_text() {
    let element = "<</Type/StructElem/S/Document/P 20 0 R/K[23 0 R]/Alt(a\u{1}b)>>";
    let part = "<</Type/StructElem/S/P/P 21 0 R/Pg 3 0 R/K 0/ActualText(a\u{1}b)>>";
    let root = "<</Type/StructTreeRoot/K 21 0 R/ParentTree 22 0 R/ParentTreeNextKey 1\
                /IDTree 24 0 R>>";
    let base = cr(tagged(
        3,
        &[
            (20, root),
            (21, element),
            (23, part),
            (24, "<</X(a\u{1}b)>>"),
        ],
    ));
    // (The element 21 is not written again: the tree gets a second one at its root.)
    let shown = page("7 0 R 9 0 R 31 0 R").replace("/Type/Page", "/Type/Page/StructParents 0");
    let new = GROWN[3].1.replace("/P 21 0 R", "/P 20 0 R");
    let grown = root
        .replace("/K 21 0 R", "/K[21 0 R 32 0 R]")
        .replace("NextKey 1", "NextKey 2");
    let comment = note("/StructParent 1/Contents(a)");
    let update = [
        (3, &*shown),
        (20, &grown),
        (22, GROWN[2].1),
        (31, &comment),
        (32, &new),
    ];
    allowed_as(&later(&base, &update), &[Comment]);
}

/// A hidden time stamp may be added whatever is locked, but only with a name of its own, and when it is
/// certain that no field has it.
#[test]
fn a_time_stamp_needs_a_name_nobody_has() {
    let update = |signed: &str, stamp: &str| {
        let lock = "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1)/V 8 0 R/Rect[72 600 272 650]\
                    /P 3 0 R/F 132/Lock<</Type/SigFieldLock/Action/Include/Fields[(name)]>>>>";
        let other = field("/V(a)").replace("/T(name)", signed);
        let base = cr(prepared(&[
            (3, &page("7 0 R 9 0 R 13 0 R")),
            (6, "<</Fields[7 0 R 9 0 R 13 0 R]/SigFlags 3>>"),
            (7, lock),
            (13, &other),
        ]));
        let stamp = format!(
            "<</Type/Annot/Subtype/Widget/FT/Sig{stamp}/V 41 0 R/Rect[0 0 0 0]/P 3 0 R/F 132>>"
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
    let (utf16, raw) = ("/T(\\376\\377\\001\\015)", "/T(\\376\\377\\001\u{1})");
    let utf8 = "/T(\\357\\273\\277\\304\\215)";
    allowed_as(&update("/T(a)", "/T(b)"), &[TimeStamp]);
    allowed_as(&update("/T(a)", utf8), &[TimeStamp]);
    allowed_as(&update(utf16, "/T(b)"), &[TimeStamp]);
    refused(&update("/T(a)", "/T(a)"));
    refused(&update(utf16, utf8));
    refused(&update(raw, utf8));
    // (One line end is another character for others.)
    refused(&update("/T(a)", "/T(a\\rb)"));
    for parent in ["/T(b)/Parent 13 0 R", "/Parent 13 0 R", "/Parent 9 0 R"] {
        refused(&update("/T(a)", parent));
    }
}
