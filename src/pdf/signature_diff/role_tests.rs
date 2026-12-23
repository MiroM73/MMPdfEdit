//! Objects that are two things at once, and objects the two readers do not both know (review of
//! #173): what is excused as a comment, a field or validation data must be nothing else. Numbers of
//! the objects as in `tests.rs`.

use super::ChangeKind::*;
use super::tests::*;
use crate::pdf::signature::tests::{Builder, Opts, base, fake_cms, page, revise, sign_at, signed};
use crate::sigverify::{Later, verify_bytes};

const LIST: &str = "7 0 R 9 0 R 11 0 R";
/// The signature of the base, which locks all fields.
const LOCKING: &str = "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1)/V 8 0 R/Rect[72 600 272 650]\
    /P 3 0 R/F 132/Lock<</Type/SigFieldLock/Action/All>>>>";

fn stream(dict: &str, data: &str) -> String {
    let length = data.len();
    format!("<<{dict}/Length {length}>>\nstream\n{data}\nendstream")
}

fn look(data: &str) -> String {
    stream("/Type/XObject/Subtype/Form/BBox[0 0 612 792]", data)
}

fn with_resources(annots: &str, more: &str) -> String {
    let font = "/Font<</F1 5 0 R>>";
    page(annots).replace(font, &format!("{font}{more}"))
}

/// Signs `objects` and applies `update`.
fn updated(objects: &[(u32, &str)], update: &[(u32, &str)]) -> Vec<u8> {
    later(&prepared(objects), update)
}

// --- unreadable for one of the readers -----------------------------------------------------------

#[test]
fn an_object_that_cannot_be_read_is_not_overlooked() {
    let waits = page("7 0 R 9 0 R").replace("/Contents 4 0 R", "/Contents[4 0 R 40 0 R]");
    let filled = field("/V(new)");
    for odd in ["/X +-1", "/X trueish", "/X 5 5", "/X<4 zz>"] {
        let (small, black) = (stream(odd, "0 g"), stream(odd, "0 g 9 9 300 300 re f"));
        let change = [(9, filled.as_str()), (40, black.as_str())];
        // The signed page waits for it, or it was there and is replaced.
        not_examined(&updated(&[(3, &waits)], &change));
        not_examined(&updated(&[(3, &waits), (40, &small)], &change));
    }
}

#[test]
fn a_table_with_another_generation_is_not_examined() {
    let filled = later(&signed(), &[(9, &field("/V(new)"))]);
    let at = filled
        .windows(10)
        .rposition(|w| w == b" 00000 n \n")
        .unwrap();
    let mut other = filled.clone();
    other[at + 5] = b'1';
    not_examined(&other);
}

// --- two roles -----------------------------------------------------------------------------------

#[test]
fn validation_data_must_not_be_drawn() {
    let store = |more: &str| format!("<<{CATALOG}{more}/DSS 11 0 R>>");
    for level in [None, Some(1), Some(2)] {
        let opts = Opts {
            docmdp: level,
            perms: level.is_some(),
            ..Opts::default()
        };
        let perms = level.map_or("", |_| "/Perms<</DocMDP 8 0 R>>");
        let store = store(perms);
        let of = |resources: &str, content: &str, first: &str, second: &str| {
            let (page, content) = (
                with_resources("7 0 R 9 0 R", resources),
                stream("", content),
            );
            let objects = [(1, &*store), (3, &*page), (4, &*content), (11, first)];
            refused(&later(&prepared_with(&opts, &objects), &[(11, second)]));
        };
        let (white, black) = (look("0 g"), look("0 g 100 100 300 300 re f"));
        of("/XObject 1 0 R", "/DSS Do", &white, &black);
        of("/ExtGState 1 0 R", "/DSS gs", "<</ca 1>>", "<</ca 0>>");
        of("/Properties 1 0 R", "/OC/DSS BDC", "<</A 1>>", "<</A 2>>");
    }
    // Nothing but validation data.
    let base = [(1, &*store("")), (11, "<</VRI 12 0 R>>"), (12, "<</A 1>>")];
    allowed_as(&updated(&base, &[(12, "<</A 2>>")]), &[Dss]);
}

#[test]
fn a_page_that_is_its_own_resources_excuses_no_comment() {
    let function = |c: &str| note(&format!("/FunctionType 2/Domain[0 1]/N 1/C0[{c}]/C1[{c}]"));
    let (white, black) = (function("1 1 1"), function("0 0 0"));
    let content = stream("", "/Annots cs 1 scn 100 100 300 300 re f");
    let tint = |list: &str| {
        let list = format!("/Separation /X /DeviceRGB {list}");
        with_resources(&list, "/ColorSpace 3 0 R")
    };
    let page = tint("11 0 R 7 0 R 9 0 R");
    let base = [(3, &*page), (4, &*content), (11, &*white)];
    refused(&updated(&base, &[(11, &black)]));
    let before = tint("12 0 R 11 0 R 7 0 R 9 0 R");
    refused(&updated(&base, &[(3, &before), (12, &black)]));
}

#[test]
fn a_comment_that_is_something_else_too_is_no_comment() {
    let script = |s: &str| note(&format!("/S/JavaScript/JS({s})/URI({s})"));
    let (one, two) = (script("1"), script("2"));
    let listed = page(LIST);
    let link = page(&format!("{LIST} 12 0 R"));
    let annot = |rest: &str| format!("<</Type/Annot/Rect[9 9 99 99]{rest}>>");
    let link_to = annot("/Subtype/Link/A 11 0 R");
    let destination = annot("/Subtype/Link/Dest 11 0 R");
    let catalog = |more: &str| format!("<<{CATALOG}{more}>>");
    let on_page = |more: &str| listed.replace("/Type/Page", &format!("/Type/Page{more}"));
    let roles: Vec<(u32, String)> = vec![
        (12, link_to),
        (12, destination),
        (9, field("/AA<</F 11 0 R>>")),
        (9, field("/A 11 0 R")),
        (9, field("/OC 11 0 R")),
        (9, field("/MK 11 0 R")),
        (9, field("/AP 11 0 R")),
        (9, field("/Parent 11 0 R")),
        (9, field("/Parent 11 0 R").replace("Widget", "Popup")),
        (9, field("/V 11 0 R")),
        (9, field("/X 11 0 R")),
        (1, catalog("/OpenAction 11 0 R")),
        (1, catalog("/Names<</JavaScript<</Names[(a) 11 0 R]>>>>")),
        (1, catalog("/Dests<</a 11 0 R>>")),
        (1, catalog("/Dests<</S/SubmitForm/Fields 11 0 R>>")),
        (1, catalog("/Dests<</S/Hide/T 11 0 R/Pages 11 0 R>>")),
        (1, catalog("/OCProperties<</OCGs[11 0 R]>>")),
        (1, catalog("/StructTreeRoot 11 0 R")),
        (1, catalog("/Outlines<</First 11 0 R>>")),
        (1, catalog("/DSS 11 0 R")),
        (1, catalog("/Metadata 11 0 R")),
        (1, catalog("/ViewerPreferences 11 0 R")),
        (
            2,
            "<</Type/Pages/Kids[3 0 R]/Count 1/Resources 11 0 R>>".into(),
        ),
        (3, on_page("/AA<</O 11 0 R>>")),
        (3, on_page("/Trans 11 0 R")),
        (3, on_page("/Group 11 0 R")),
        (3, on_page("/B[11 0 R]")),
        (6, "<</Fields[7 0 R 9 0 R]/SigFlags 3/DR 11 0 R>>".into()),
        (6, "<</Fields[7 0 R 9 0 R]/SigFlags 3/XFA 11 0 R>>".into()),
        (7, LOCKING.replace("/Lock", "/Seen 11 0 R/Lock")),
    ];
    for (number, body) in &roles {
        let mut base = vec![(3, link.as_str()), (12, "null"), (11, &one)];
        base.retain(|(n, _)| n != number);
        base.push((*number, body));
        let r = report(&updated(&base, &[(11, &two)]));
        assert_eq!(r.later, Later::NotAllowed, "{body}: {:?}", r.changes);
    }
    // A comment that is only that.
    let base = [(3, listed.as_str()), (11, &one)];
    allowed_as(&updated(&base, &[(11, &two)]), &[Comment]);
}

/// Places that only name an annotation or a page: tagged files, links and buttons have them.
#[test]
fn being_named_is_no_second_role() {
    let listed = page(LIST);
    let catalog = format!(
        "<<{CATALOG}/StructTreeRoot 12 0 R/OpenAction[3 0 R/Fit]/Names<</Dests<</Names[(a)\
         [3 0 R/Fit]]>>/Pages<</Names[(p)3 0 R]>>>>/Outlines<</First 14 0 R/Last 14 0 R>>>>"
    );
    let base = [
        (1, catalog.as_str()),
        (3, &listed),
        (6, "<</Fields[7 0 R 9 0 R]/SigFlags 3/CO[9 0 R]>>"),
        (9, &field("/V(old)/AA<</F<</S/Hide/T[11 0 R 9 0 R]>>>>")),
        (11, &note("/Contents(a)/Popup 15 0 R")),
        (12, "<</Type/StructTreeRoot/K 13 0 R>>"),
        (
            13,
            "<</S/Annot/P 12 0 R/Pg 3 0 R/K[<</Type/OBJR/Obj 11 0 R/Pg 3 0 R>><</Type/OBJR/Obj 9 0 R>>]>>",
        ),
        (
            14,
            "<</Title(x)/A<</S/GoTo/D[3 0 R/XYZ 0 0 0]>>/SE 13 0 R/Next 16 0 R>>",
        ),
        (
            15,
            "<</Type/Annot/Subtype/Popup/Rect[0 0 9 9]/Parent 11 0 R>>",
        ),
        (16, "<</Title(y)/A<</S/ResetForm/Fields[9 0 R]>>>>"),
    ];
    let more = page(&format!("{LIST} 20 0 R"));
    let update = [
        (3, more.as_str()),
        (9, &field("/V(new)/AA<</F<</S/Hide/T[11 0 R 9 0 R]>>>>")),
        (11, &note("/Contents(b)/Popup 15 0 R")),
        (
            15,
            "<</Type/Annot/Subtype/Popup/Rect[0 0 8 8]/Parent 11 0 R>>",
        ),
        (20, &note("/IRT 11 0 R")),
    ];
    allowed_as(&updated(&base, &update), &[FormFill, Comment]);
    // The same entries in a list of pictures are no notes about a place.
    for resources in [
        "/XObject<</Type/OBJR/Obj 11 0 R>>",
        "/XObject<</S/Hide/T 11 0 R>>",
        "/XObject<</Subtype/Popup/Parent 11 0 R>>",
        "/XObject<</PieceInfo<</P 11 0 R>>>>",
        "/ColorSpace<</A[3 0 R/Fit]>>",
    ] {
        let odd = with_resources(LIST, resources);
        let base = [(3, odd.as_str()), (11, &look("0 g"))];
        let comment = note("").replace(">>", "/BBox[0 0 9 9]/Length 0>>\nstream\n\nendstream");
        let base = [base[0], (11, comment.as_str())];
        refused(&updated(
            &base,
            &[(11, &comment.replace("/BBox", "/X 1/BBox"))],
        ));
    }
}

#[test]
fn a_locked_field_takes_nothing_from_a_comment() {
    let form = "<</Fields[7 0 R 9 0 R]/SigFlags 3/NeedAppearances true>>";
    for (link, before, after) in [
        ("/Parent 11 0 R", "/V(100)", "/V(900)"),
        ("/OC 11 0 R/V(x)", "/F 2", "/F 2/VE[/Not 5 0 R]"),
    ] {
        let (text, before, after) = (field(link), note(before), note(after));
        let page = page(LIST);
        let base = [
            (3, &*page),
            (6, form),
            (7, LOCKING),
            (9, &*text),
            (11, &*before),
        ];
        refused(&updated(&base, &[(11, &after)]));
    }
}

#[test]
fn one_list_of_fields_and_annotations_is_refused() {
    let shared = page("X").replace("/Annots[X]", "/Annots 14 0 R");
    let form = "<</Fields 14 0 R/SigFlags 3>>";
    let twin = field("").replace("(name)", "(twin)");
    let base = [
        (3, &*shared),
        (6, form),
        (11, &*twin),
        (14, "[7 0 R 9 0 R 11 0 R]"),
    ];
    refused(&updated(&base, &[(14, "[7 0 R 11 0 R 9 0 R]")]));
    // Each list of its own in another order.
    let base = [
        (11, twin.as_str()),
        (6, "<</Fields 14 0 R/SigFlags 3>>"),
        base[3],
    ];
    refused(&updated(&base, &[(14, "[7 0 R 11 0 R 9 0 R]")]));
    allowed_as(
        &updated(
            &base,
            &[
                (14, "[7 0 R 9 0 R 11 0 R 15 0 R]"),
                (15, "<</FT/Sig/T(S2)>>"),
            ],
        ),
        &[Signature],
    );
}

#[test]
fn the_level_of_the_signed_revision_counts() {
    let opts = Opts {
        docmdp: Some(1),
        ..Opts::default()
    };
    let text = String::from_utf8_lossy(&base(&opts)).into_owned();
    let at = text.find("\n8 0 obj\n").unwrap() + 9;
    let sig = &text[at..at + text[at..].find("\nendobj").unwrap()];
    let from = sig.find("/Reference[").unwrap();
    let to = sig[from..].find(">>>>]").unwrap() + from + 5;
    let sig = format!("{}/Reference[11 0 R]{}", &sig[..from], &sig[to..]);
    let rule = |p: u8| {
        note(&format!(
            "/TransformMethod/DocMDP/TransformParams<</P {p}>>"
        ))
    };
    let base = prepared_with(&opts, &[(3, &page(LIST)), (8, &sig), (11, &rule(1))]);
    let filled = field("/V(new)");
    for update in [vec![(9, &*filled)], vec![(9, &*filled), (11, &rule(3))]] {
        let r = report(&later(&base, &update));
        assert_eq!((r.later, r.docmdp), (Later::NotAllowed, Some(1)));
    }
}

// --- new signature fields, fonts, looks -----------------------------------------------------------

#[test]
fn a_new_signature_field_must_not_act() {
    let form = "<</Fields[7 0 R 9 0 R 11 0 R]/SigFlags 3>>";
    let listed = page(LIST);
    let widget = |more: &str| {
        format!("<</Type/Annot/Subtype/Widget/FT/Sig/T(S2)/Rect[0 0 612 792]/P 3 0 R/F 4{more}>>")
    };
    let of = |body: &str, kid: &str| {
        let list = page("7 0 R 9 0 R 12 0 R");
        let page = if kid == "null" { &listed } else { &list };
        later(&signed(), &[(3, page), (6, form), (11, body), (12, kid)])
    };
    allowed_as(&of(&widget(""), "null"), &[Signature]);
    let kid = |more: &str| widget(&format!("/Parent 11 0 R{more}")).replace("/FT/Sig/T(S2)", "");
    let parent = "<</FT/Sig/T(S2)/Kids[12 0 R]>>";
    allowed_as(&of(parent, &kid("")), &[Signature]);
    for action in [
        "/A<</S/JavaScript/JS(app.alert\\(1\\))>>",
        "/AA<</PV<</S/JavaScript/JS(1)>>>>",
        "/A<</S/URI/URI(https://evil.example)>>",
        "/A<</S/Launch/F(calc.exe)>>",
        "/PA<</S/URI/URI(https://evil.example)>>",
        "/Dest[3 0 R/Fit]",
    ] {
        refused(&of(&widget(action), "null"));
        refused(&of(parent, &kid(action)));
        refused(&of(
            &parent.replace("/Kids", &format!("{action}/Kids")),
            &kid(""),
        ));
    }
    for other in ["Link", "Screen", "Movie"] {
        refused(&of(&widget("").replace("Widget", other), "null"));
    }
    // An existing comment or field below the new one.
    let base = prepared(&[(3, &page("7 0 R 9 0 R 13 0 R")), (13, &note(""))]);
    for kid in ["13 0 R", "9 0 R"] {
        let field = format!("<</FT/Sig/T(S2)/Kids[{kid}]>>");
        refused(&later(&base, &[(6, form), (11, &field)]));
    }
}

#[test]
fn a_font_for_a_locked_field_without_a_usable_look_is_refused() {
    let form = |font: &str| {
        format!(
            "<</Fields[7 0 R 9 0 R]/SigFlags 3/DA(/F9 24 Tf 0 g)/DR<</Font<</F1 5 0 R{font}>>>>>>"
        )
    };
    let font = "<</Type/Font/Subtype/Type1/BaseFont/ZapfDingbats>>";
    let of = |more: &str| {
        let text = field(&format!("/F 4/V(100){more}"));
        let base = [(6, &*form("")), (7, LOCKING), (9, &*text), (11, &*look(""))];
        updated(&base, &[(6, &form("/F9 13 0 R")), (13, font)])
    };
    for bare in [
        "",
        "/AP<<>>",
        "/AP<</N null>>",
        "/AP<</D 11 0 R>>",
        "/AP<</N 5 0 R>>",
        "/AP<</N<</Yes 11 0 R>>>>",
        "/Kids[]",
    ] {
        let r = report(&of(bare));
        assert_eq!(r.later, Later::NotAllowed, "{bare}: {:?}", r.changes);
    }
    allowed_as(&of("/AP<</N 11 0 R>>"), &[Signature]);
    let text = field("/AP<</N<</Yes 11 0 R>>>>/AS/Off").replace("/Tx", "/Btn");
    let base = [(6, &*form("")), (7, LOCKING), (9, &*text), (11, &*look(""))];
    let update = [(6, &*form("/F9 13 0 R")), (13, font)];
    allowed_as(&updated(&base, &update), &[Signature]);
}

#[test]
fn the_look_of_a_comment_may_be_written_over() {
    let comment = |text: &str| note(&format!("/Contents({text})/AP<</N 12 0 R>>"));
    let (a, b) = (look(""), look("0 g 0 0 1 1 re f"));
    let listed = page(LIST);
    let base = [(3, &*listed), (11, &*comment("a")), (12, &*a)];
    allowed_as(
        &updated(&base, &[(11, &comment("b")), (12, &b)]),
        &[Comment],
    );
    allowed_as(&updated(&base, &[(12, &b)]), &[Comment]);
    // The look of a link, or one that a page or another comment uses as well.
    let link = comment("a").replace("/Text", "/Link");
    refused(&updated(&[base[0], (11, &link), base[2]], &[(12, &b)]));
    let shared = with_resources(LIST, "/XObject<</C 12 0 R>>");
    refused(&updated(&[(3, &shared), base[1], base[2]], &[(12, &b)]));
    let twice = [
        (3, &*page(&format!("{LIST} 13 0 R"))),
        base[1],
        base[2],
        (13, &*comment("c")),
    ];
    refused(&updated(&twice, &[(12, &b)]));
}

// --- files made to be slow -------------------------------------------------------------------------

#[test]
fn long_names_and_many_fields_do_not_multiply() {
    let kids = |count: u32| -> String { (20..20 + count).map(|n| format!("{n} 0 R ")).collect() };
    let run = |objects: Vec<(u32, String)>| {
        let objects: Vec<(u32, &str)> = objects.iter().map(|(n, b)| (*n, b.as_str())).collect();
        let data = updated(&objects, &[(9, &field("/V(z)")), (30_000, "null")]);
        let start = std::time::Instant::now();
        let later = report(&data).later;
        // A second or two in a debug build.
        assert!(start.elapsed().as_secs() < 40, "{:?}", start.elapsed());
        later
    };
    let form = "<</Fields[7 0 R 9 0 R 11 0 R]/SigFlags 3>>".to_owned();
    let long = |count| {
        let (name, value) = ("a".repeat(300_000), "b".repeat(300_000));
        format!("<</FT/Tx/T({name})/V({value})/Kids[{}]>>", kids(count))
    };
    // Whether they are widgets, which share the name, or fields with one each: too much.
    for kid in ["<</Parent 11 0 R>>", "<</T(x)>>"] {
        let mut objects = vec![(6, form.clone()), (11, long(10_000))];
        objects.extend((20..10_020).map(|n| (n, kid.to_owned())));
        assert_eq!(run(objects), Later::NotExamined);
    }
    // Signature fields no page shows.
    let form = format!("<</Fields[7 0 R 9 0 R {}]/SigFlags 3>>", kids(20_000));
    let mut objects = vec![(6, form)];
    objects.extend((20..20_020).map(|n| (n, "<</FT/Sig>>".to_owned())));
    assert_eq!(run(objects), Later::Allowed);
}

/// Every signature has a revision of its own; after a bound the rest is not examined.
#[test]
fn many_signatures_in_a_large_file_end() {
    const OBJECTS: u32 = 30_000;
    let list: String = (100..100 + OBJECTS).map(|n| format!("{n} 0 R ")).collect();
    let mut objects = vec![(1, format!("<<{CATALOG}/X[{list}]>>"))];
    objects.extend((100..100 + OBJECTS).map(|n| (n, "<</A 1>>".to_owned())));
    let objects: Vec<(u32, &str)> = objects.iter().map(|(n, b)| (*n, b.as_str())).collect();
    let mut data = prepared(&objects);
    let (slot, space) = ("0".repeat(1200), " ".repeat(10));
    let mut fields = String::from("7 0 R 9 0 R");
    for i in 0..60 {
        let (field, value) = (40_000 + 2 * i, 40_001 + 2 * i);
        fields += &format!(" {field} 0 R");
        let start = data.len();
        data = revise(&data, |b: &mut Builder| {
            b.obj(6, &format!("<</Fields[{fields}]/SigFlags 3>>"));
            b.obj(field, &format!("<</FT/Sig/T(S{i})/V {value} 0 R>>"));
            b.obj(
                value,
                &format!(
                    "<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/adbe.pkcs7.detached\
                     /ByteRange[0 {space} {space} {space}]/Contents<{slot}>>>"
                ),
            );
            b.finish(1, 41_000, Some(10));
        });
        sign_at(&mut data, start, "Contents", &fake_cms(300));
    }
    let start = std::time::Instant::now();
    let signatures = verify_bytes(&data, None).unwrap().signatures;
    assert!(start.elapsed().as_secs() < 100, "{:?}", start.elapsed());
    let count = |later| signatures.iter().filter(|s| s.later == later).count();
    assert!(count(Later::Allowed) >= 8, "{}", count(Later::Allowed));
    assert!(count(Later::NotExamined) >= 10);
    assert_eq!(count(Later::Nothing), 1);
}

/// Files the program signed, among them one with a password for its owner.
#[test]
fn real_files_stay_allowed() {
    let sample = |name: &str| {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/signatures");
        std::fs::read(folder.join(name)).unwrap()
    };
    for name in ["signed_two.pdf", "signed_locked_two.pdf"] {
        let signatures = verify_bytes(&sample(name), None).unwrap().signatures;
        let later: Vec<Later> = signatures.iter().map(|s| s.later).collect();
        assert_eq!(later, [Later::Allowed, Later::Nothing], "{name}");
    }
    let data = sample("signed_encrypted.pdf");
    assert_eq!(report(&data).later, Later::Nothing);
    let trailer = data.windows(7).rposition(|w| w == b"trailer").unwrap();
    let mut text = String::from_utf8_lossy(&data[trailer..]).into_owned();
    let (at, prev) = (data.len(), text.split_whitespace().rev().nth(1).unwrap());
    text = text.replace("/Size 10", &format!("/Size 11/Prev {prev}"));
    text = text[..text.find("startxref").unwrap()].to_owned();
    let mut more = data;
    more.extend(format!("10 0 obj\nnull\nendobj\nxref\n10 1\n{at:010} 00000 n \n").bytes());
    let table = at + "10 0 obj\nnull\nendobj\n".len();
    more.extend(format!("{text}startxref\n{table}\n%%EOF\n").bytes());
    let r = report(&more);
    assert_eq!(
        r.later,
        Later::NoChangeFound,
        "{:?} {:?}",
        r.changes,
        r.notes
    );
}
