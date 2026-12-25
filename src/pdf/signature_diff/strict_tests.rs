//! What lopdf and PDFium would read differently (second and third review of #173), against files with
//! classic tables and with object streams, and the plain ones next to them.

use std::collections::BTreeMap;

use super::ChangeKind::*;
use super::strict::{Length, Lexer, MAX_NUMBER, RawCr, Value};
use super::tests::*;
use crate::pdf::signature::tests::{Opts, base, fake_cms, page, revise, sign_at, signed};
use crate::sigverify::Later;

pub(super) const BLACK: &str = "0 g 100 100 300 300 re f";

pub(super) fn stream(dict: &str, data: &str) -> String {
    let length = data.len();
    format!("<<{dict}/Length {length}>>\nstream\n{data}\nendstream")
}

/// The later part must lead to `NotExamined` or to `NotAllowed`.
#[track_caller]
pub(super) fn stopped(data: &[u8]) {
    let r = report(data);
    assert!(
        matches!(r.later, Later::NotExamined | Later::NotAllowed),
        "{:?} {:?}",
        r.later,
        r.changes
    );
}

// --- the reader itself ----------------------------------------------------------------------------

fn reads(text: &[u8]) -> bool {
    let mut lexer = Lexer::new(text, 0, RawCr::Nowhere);
    lexer.value().is_ok() && {
        lexer.skip_space();
        lexer.at == text.len()
    }
}

#[test]
fn only_plain_values_are_read() {
    for plain in [
        &b"<</A 1/B -2.5/C +.5/D 5./E[1 0 R 7 0 8 0 R]/F(a\\)(b)\\\\)/G<4 a>/H#20I true/J null>>"[..],
        b"[/A/B<<>>[]()<>]",
        b"[1 2 3 4 5 0 R]",
        b"/\xc3\xa9",
        b"<</A<</A<</A 1>>>>>>",
        b"-2147483647",
    ] {
        assert!(reads(plain), "{}", String::from_utf8_lossy(plain));
    }
    let long = |n: usize| format!("/{}", "a".repeat(n)).into_bytes();
    assert!(reads(&long(250)) && !reads(&long(255)));
    let nested = |n: usize| ["[".repeat(n), "]".repeat(n)].concat().into_bytes();
    assert!(reads(&nested(50)) && !reads(&nested(51)));
    for odd in [
        // Numbers.
        &b"0.-75"[..],
        b"0.9-",
        b"--1",
        b"+-1",
        b"1.2.3",
        b"1e5",
        b"-",
        b".",
        b"2147483648",
        b"00000000001",
        b"5R",
        // References.
        b"[04 0 R]",
        b"[4 00 R]",
        b"[0 0 R]",
        b"[4 65536 R]",
        b"[99999999 0 R]",
        b"[4 0 Rx]",
        b"[4 0 r]",
        // Names.
        b"/A\xff",
        b"/A\x80",
        b"/A\x0b",
        b"/A\x7f",
        b"/A#",
        b"/A#g0",
        b"/A#00",
        b"/",
        // Words.
        b"True",
        b"trueish",
        b"R",
        b"obj",
        b"{1}",
        // Dictionaries.
        b"<</A>>",
        b"<</A 1/A 1>>",
        b"<</A 1/#41 1>>",
        b"<<1/A>>",
        b"<</A 1 2>>",
        b"<</A null/A null>>",
        b"<</A 1> >",
        b"<</A[>>]",
        // Strings.
        b"(a",
        b"(a\\",
        b"(a\rb)",
        b"(a\\\rb)",
        b"<4x>",
        b"<41",
        // White space of others, comments.
        b"[1\xa02]",
        b"[1\x0b2]",
        b"[1 %\n2]",
    ] {
        assert!(!reads(odd), "{}", String::from_utf8_lossy(odd));
    }
}

#[test]
fn a_stream_ends_where_it_says() {
    let of = |text: &str| {
        let mut lexer = Lexer::new(text.as_bytes(), 0, RawCr::Nowhere);
        let length = |number, _| (number == 7).then_some(3);
        let body = lexer.body(Length::Of(&length)).ok()?;
        Some(text[body.data?].to_owned())
    };
    let abc = Some("abc".to_owned());
    for plain in [
        "<</Length 3>>\nstream\nabc\nendstream\nendobj ",
        "<</Length 3>>stream\r\nabcendstream endobj ",
        "<</X<</Length 9>>/Length 7 0 R>>\nstream\nabc\r\nendstream\nendobj ",
    ] {
        assert_eq!(of(plain), abc, "{plain}");
    }
    for odd in [
        "<</X<</Length 3>>>>\nstream\nabc\nendstream\nendobj ",
        "<</Length 2>>\nstream\nabc\nendstream\nendobj ",
        "<</Length 3.0>>\nstream\nabc\nendstream\nendobj ",
        "<</Length -1>>\nstream\nabc\nendstream\nendobj ",
        "<</Length 8 0 R>>\nstream\nabc\nendstream\nendobj ",
        "<</Length 3>>\nstream\nabc\n%\nendstream\nendobj ",
        "<</Length 3>>\nstream\nabc\nendstreamendobj ",
        "<</Length 3>>\nstream abc\nendstream\nendobj ",
        "<</Length 3>>\nstream\nabc\nendstream\n5 0 obj ",
        "[/Length 3]\nstream\nabc\nendstream\nendobj ",
    ] {
        assert_eq!(of(odd), None, "{odd}");
    }
    // One that was replaced later: up to the first end.
    let text = "<</Length 8 0 R>>\nstream\nabc\nendstream\nendobj ".as_bytes();
    assert!(
        Lexer::new(text, 0, RawCr::Nowhere)
            .body(Length::Search)
            .is_ok()
    );
    // A chain of references is followed to different depths.
    let chain = Lexer::new(b"6 0 R endobj ", 0, RawCr::Nowhere).body(Length::Search);
    assert!(chain.is_err());
}

#[test]
fn a_dictionary_is_found_by_its_own_keys() {
    let value = Lexer::new(b"<</X<</Type/XRef>>/T#79pe/ObjStm/N 2>>", 0, RawCr::Nowhere).value();
    let value = value.unwrap_or(Value::Simple);
    assert!(value.is_type(b"ObjStm") && !value.is_type(b"XRef"));
    assert_eq!(value.get(b"N").and_then(Value::whole), Some(2));
}

// --- a file with object streams -------------------------------------------------------------------

/// An object stream: its list, the objects, and which numbers the table looks for in it.
pub(super) struct Packed {
    pub id: u32,
    pub list: String,
    pub body: String,
    pub members: Vec<u32>,
}

pub(super) fn packed(id: u32, objects: &[(u32, &str)]) -> Packed {
    let (mut list, mut body) = (String::new(), String::new());
    for (number, object) in objects {
        list += &format!("{number} {} ", body.len());
        body += object;
        body.push(' ');
    }
    let members = objects.iter().map(|o| o.0).collect();
    Packed {
        id,
        list,
        body,
        members,
    }
}

/// Objects, object streams and the cross-reference stream `xref` with both.
pub(super) fn write(
    data: &mut Vec<u8>,
    raw: &[(u32, &str)],
    packed: &[Packed],
    xref: u32,
    more: &str,
) {
    let mut entries: BTreeMap<u32, (u8, u32, u16)> = BTreeMap::new();
    for (number, body) in raw {
        entries.insert(*number, (1, data.len() as u32, 0));
        data.extend(format!("{number} 0 obj\n{body}\nendobj\n").bytes());
    }
    for p in packed {
        entries.insert(p.id, (1, data.len() as u32, 0));
        let dict = format!("/Type/ObjStm/N {}/First {}", p.members.len(), p.list.len());
        let body = stream(&dict, &format!("{}{}", p.list, p.body));
        data.extend(format!("{} 0 obj\n{body}\nendobj\n", p.id).bytes());
        for (place, member) in p.members.iter().enumerate() {
            entries.insert(*member, (2, p.id, place as u16));
        }
    }
    let start = data.len();
    entries.insert(xref, (1, start as u32, 0));
    let (mut index, mut rows) = (String::new(), Vec::new());
    for (number, (kind, a, b)) in &entries {
        index += &format!("{number} 1 ");
        rows.push(*kind);
        rows.extend(a.to_be_bytes());
        rows.extend(b.to_be_bytes());
    }
    let length = rows.len();
    let head = format!(
        "{xref} 0 obj\n<</Type/XRef/W[1 4 2]/Index[{index}]/Size 200/Root 1 0 R/Info 10 0 R{more}\
         /Length {length}>>\nstream\n"
    );
    data.extend(head.bytes());
    data.extend(&rows);
    data.extend(format!("\nendstream\nendobj\nstartxref\n{start}\n%%EOF\n").bytes());
}

/// The base with its page (and what else is asked for) in an object stream.
pub(super) fn packed_base(objects: &[(u32, &str)], inside: &[Packed]) -> Vec<u8> {
    let text = String::from_utf8_lossy(&base(&Opts::default())).into_owned();
    let mut bodies: BTreeMap<u32, String> = BTreeMap::new();
    for number in 1..11u32 {
        let start = format!("\n{number} 0 obj\n");
        let body = &text[text.find(&start).unwrap() + start.len()..];
        bodies.insert(number, body[..body.find("\nendobj").unwrap()].to_owned());
    }
    let (slot, space) = ("0".repeat(1200), " ".repeat(10));
    let value = format!(
        "<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/adbe.pkcs7.detached\
         /ByteRange[0 {space} {space} {space}]/Contents<{slot}>>>"
    );
    bodies.insert(8, value);
    for (number, body) in objects {
        bodies.insert(*number, (*body).to_owned());
    }
    let gone: Vec<u32> = inside.iter().flat_map(|p| p.members.clone()).collect();
    let raw: Vec<(u32, &str)> = bodies
        .iter()
        .filter(|(number, _)| !gone.contains(number))
        .map(|(number, body)| (*number, body.as_str()))
        .collect();
    let mut data = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    write(&mut data, &raw, inside, 90, "");
    sign_at(&mut data, 0, "Contents", &fake_cms(300));
    data
}

pub(super) fn packed_later(
    data: &[u8],
    raw: &[(u32, &str)],
    packed: &[Packed],
    xref: u32,
) -> Vec<u8> {
    let tail = String::from_utf8_lossy(&data[data.len() - 40..]).into_owned();
    let start = tail.split_whitespace().rev().nth(1).unwrap().to_owned();
    let mut data = data.to_vec();
    write(&mut data, raw, packed, xref, &format!("/Prev {start}"));
    data
}

#[test]
fn object_streams_are_read_by_place_and_number() {
    let shown = page("7 0 R 9 0 R");
    let forged = shown.replace("4 0 R", "40 0 R");
    let base = packed_base(&[], &[packed(80, &[(3, &shown)])]);
    allowed_as(
        &packed_later(&base, &[(9, &field("/V(new)"))], &[], 91),
        &[FormFill],
    );
    // Written again as it was, alone and with another object.
    let same = packed_later(&base, &[], &[packed(81, &[(3, &shown)])], 91);
    assert_eq!(report(&same).later, Later::NoChangeFound);
    let filled = field("/V(new)");
    let both = packed(81, &[(3, &shown), (9, &filled)]);
    allowed_as(&packed_later(&base, &[], &[both], 91), &[FormFill]);
    let black = stream("", BLACK);
    let with = |list: String, body: &str, members: &[u32]| {
        let odd = Packed {
            id: 81,
            list,
            body: body.to_owned(),
            members: members.to_vec(),
        };
        stopped(&packed_later(&base, &[(40, &black)], &[odd], 91));
    };
    let body = format!("{forged} {shown} ");
    let at = forged.len() + 1;
    // Characters only some programs take for white space (C1).
    for space in ["\u{b}", "\u{85}", "\u{a0}", "\u{2028}", "%\n", "/", "+"] {
        with(format!("3{space}{at} 60 0 "), &body, &[3, 60]);
        with(format!("3 {at}{space}60 0 "), &body, &[3, 60]);
        with(format!("60 0{space}3 {at} "), &body, &[60, 3]);
    }
    // Two of one number, another order, a gap, one that starts inside another, a needless zero.
    with(format!("3 0 3 {at} "), &body, &[3]);
    with(format!("3 {at} 60 0 "), &body, &[3, 60]);
    with(format!("3 {at} "), &body, &[3]);
    with(format!("60 0 3 {} ", at + 1), &body, &[60, 3]);
    with(format!("60 0 3 0{at} "), &body, &[60, 3]);
    with(format!("0 0 3 {at} "), &body, &[0, 3]);
    // An object that goes on, a word made of two objects, a reference, an object that is not named.
    with("3 0 ".into(), &format!("{shown} {forged} "), &[3]);
    with("60 0 61 1 ".into(), "12 ", &[60, 61]);
    with("60 0 ".into(), "40 0 R ", &[60]);
    let unnamed = Packed {
        members: vec![60],
        ..packed(81, &[(60, "<<>>"), (3, &forged)])
    };
    let mut listed = packed_later(&base, &[(40, &black)], &[unnamed], 91);
    let count = listed.windows(4).rposition(|w| w == b"/N 1").unwrap();
    listed[count + 3] = b'2';
    stopped(&listed);
    // An object stream becomes something else, or has another object.
    stopped(&packed_later(&base, &[(80, "<<>>")], &[], 91));
    let other = packed(80, &[(3, &forged)]);
    refused(&packed_later(&base, &[(40, &black)], &[other], 91));
    let again = packed_later(&base, &[], &[packed(80, &[(3, &shown)])], 91);
    assert_eq!(report(&again).later, Later::NoChangeFound);
}

#[test]
fn a_cross_reference_stream_is_read_as_it_is_written() {
    let base = packed_base(&[], &[packed(80, &[(3, &page("7 0 R 9 0 R"))])]);
    let filled = packed_later(&base, &[(9, &field("/V(new)"))], &[], 91);
    allowed_as(&filled, &[FormFill]);
    let text = |old: &str, new: &str| {
        assert_eq!(old.len(), new.len());
        let at = filled.windows(old.len()).rposition(|w| w == old.as_bytes());
        let mut data = filled.clone();
        data[at.unwrap()..][..new.len()].copy_from_slice(new.as_bytes());
        stopped(&data);
    };
    text("/W[1 4 2]", "/W[4 1 2]");
    text("/W[1 4 2]", "/W[1 2 4]");
    text("/Type/XRef", "/Type/XReg");
    text("/Index[9 1 91 1 ]", "/Index[91 1 9 1 ]");
    text("/Size 200", "/Size 091");
    text("/Info 10 0 R", "/XRefStm 100");
}

/// PDFium and lopdf disagree about parameters that are a list while the filter is not, or the other
/// way round, and about references (fourth review of #173): rows with or without a predictor.
#[test]
fn a_filter_and_its_parameters_have_one_shape() {
    use std::io::Write;
    let zip = |data: &[u8]| {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(data).unwrap();
        z.finish().unwrap()
    };
    let base = packed_base(&[(30, "<</Predictor 12/Columns 7>>")], &[]);
    let tail = String::from_utf8_lossy(&base[base.len() - 40..]).into_owned();
    let prev = tail.split_whitespace().rev().nth(1).unwrap().to_owned();
    let update = |predicted: bool, how: &str| {
        let mut data = base.clone();
        let place = data.len() as u32;
        data.extend(format!("9 0 obj\n{}\nendobj\n", field("/V(new)")).bytes());
        let start = data.len() as u32;
        let mut rows = Vec::new();
        for at in [place, start] {
            // (The type of the row filter: none.)
            rows.extend(predicted.then_some(0));
            rows.push(1);
            rows.extend(at.to_be_bytes());
            rows.extend([0, 0]);
        }
        let rows = zip(&rows);
        let head = format!(
            "91 0 obj\n<</Type/XRef/W[1 4 2]/Index[9 1 91 1]/Size 100/Root 1 0 R/Info 10 0 R\
             /Prev {prev}{how}/Length {}>>\nstream\n",
            rows.len()
        );
        data.extend(head.bytes());
        data.extend(rows);
        data.extend(format!("\nendstream\nendobj\nstartxref\n{start}\n%%EOF\n").bytes());
        data
    };
    let parms = "<</Predictor 12/Columns 7>>";
    for (predicted, plain) in [
        (false, "/Filter/FlateDecode".to_owned()),
        (false, "/Filter[/FlateDecode]".to_owned()),
        (true, format!("/Filter/FlateDecode/DecodeParms{parms}")),
        (true, format!("/Filter[/FlateDecode]/DecodeParms[{parms}]")),
    ] {
        allowed_as(&update(predicted, &plain), &[FormFill]);
    }
    for odd in [
        format!("/Filter[/FlateDecode]/DecodeParms{parms}"),
        format!("/Filter/FlateDecode/DecodeParms[{parms}]"),
    ] {
        assert_eq!(
            report(&update(true, &odd)).later,
            Later::NotExamined,
            "{odd}"
        );
    }

    // The same function unpacks the object streams.
    let unpacked = |how: &str| {
        let text = format!("<<{how}>>");
        let dictionary = Lexer::new(text.as_bytes(), 0, RawCr::Nowhere)
            .value()
            .unwrap();
        super::table::unpacked(&dictionary, &zip(b"abc"), None)
    };
    for plain in [
        "/Filter/FlateDecode",
        "/Filter[/FlateDecode]",
        "/Filter/FlateDecode/DecodeParms<<>>",
        "/Filter[/FlateDecode]/DecodeParms[<</Predictor 1>>]",
    ] {
        assert_eq!(unpacked(plain).as_deref(), Ok(&b"abc"[..]), "{plain}");
    }
    for odd in [
        "/Filter/FlateDecode/DecodeParms 30 0 R",
        "/Filter[/FlateDecode]/DecodeParms[30 0 R]",
        "/Filter[/FlateDecode]/DecodeParms 30 0 R",
        "/Filter/FlateDecode/DecodeParms<</Predictor 30 0 R>>",
        "/Filter/FlateDecode/DecodeParms<</Predictor 12/Columns 7>>",
        "/Filter/FlateDecode/DecodeParms null",
        "/Filter[/FlateDecode]/DecodeParms[null]",
        "/Filter[/FlateDecode]/DecodeParms[]",
        "/Filter[/FlateDecode]/DecodeParms[<<>><<>>]",
        "/Filter[/FlateDecode/FlateDecode]",
        "/Filter[[/FlateDecode]]",
        "/Filter[]",
        "/Filter null",
        "/Filter 30 0 R",
        "/Filter/Fl",
        "/DecodeParms<<>>",
        "/Filter/FlateDecode/DP<<>>",
        "/Filter/FlateDecode/F(a)",
    ] {
        assert!(unpacked(odd).is_err(), "{odd}");
    }
}

// --- the bytes between the objects ----------------------------------------------------------------

/// The base with a second page object that is not named, and an update that fills the field in.
pub(super) fn with_hidden() -> (Vec<u8>, String) {
    let forged = page("7 0 R 9 0 R").replace("4 0 R", "40 0 R");
    let small = stream("", "0 g 100 100 30 30 re f");
    let base = prepared(&[(4, &small), (40, &stream("", BLACK))]);
    (base, forged)
}

/// Puts `junk` before the table of the last update.
pub(super) fn before_the_table(data: &[u8], junk: &str) -> Vec<u8> {
    let table = data.windows(6).rposition(|w| w == b"\nxref\n").unwrap() + 1;
    let tail = String::from_utf8_lossy(&data[table..]).into_owned();
    let mut data = data[..table].to_vec();
    data.extend(junk.bytes());
    let start = data.len();
    let tail = &tail[..tail.find("startxref").unwrap()];
    data.extend(format!("{tail}startxref\n{start}\n%%EOF\n").bytes());
    data
}

#[test]
fn nothing_after_the_signature_is_skipped() {
    let (base, forged) = with_hidden();
    let filled = later(&base, &[(9, &field("/V(new)"))]);
    for harmless in ["", "\n \r\n", "% a comment\n", "%\u{e2}\u{e3}\n"] {
        allowed_as(&before_the_table(&filled, harmless), &[FormFill]);
    }
    let hidden = format!("3 0 obj\n{forged}\nendobj\n");
    let in_data = stream("", &hidden);
    for junk in [
        hidden.clone(),
        format!("60 0 obj\n{in_data}\nendobj\n"),
        // The length of something else (C2), a wrong one, none.
        format!("60 0 obj\n<</X<</Length 900>>/Length 0>>\nstream\n\nendstream\nendobj\n{hidden}"),
        format!("60 0 obj\n<</Length 9000>>\nstream\n\nendstream\nendobj\n{hidden}"),
        format!("60 0 obj\n<<>>\nstream\n\nendstream\nendobj\n{hidden}"),
        "endobj\n".into(),
        "junk\n".into(),
        "60 0 obj\n<<>>\n".into(),
        "60 0 obj\nendobj\n".into(),
        "060 0 obj\n<<>>\nendobj\n".into(),
        "60 0 obj\n<<>>\nendobj\n60 1 obj\n<<>>\nendobj\n".into(),
        "trailer\n<</Root 1 0 R/Size 60>>\n".into(),
        "startxref\n20\n%%EOF\n".into(),
        "% startxref\n".into(),
        "\u{b}\n".into(),
        "(".into(),
    ] {
        not_examined(&before_the_table(&filled, &junk));
    }
    // After the end.
    for junk in ["\n", " ", "%\n"] {
        allowed_as(&[&filled, junk.as_bytes()].concat(), &[FormFill]);
    }
    for junk in [&hidden, "x", "startxref\n20\n%%EOF\n"] {
        not_examined(&[&filled, junk.as_bytes()].concat());
    }
    not_examined(&[&filled, " ".repeat(5000).as_bytes()].concat());
}

/// PDFium throws the table away when a number is too large, and takes the last object it finds.
#[test]
fn no_number_makes_the_table_unusable() {
    let (base, forged) = with_hidden();
    let filled = field("/V(new)");
    let run = |number: u32, body: &str| {
        revise(&base, |b| {
            b.obj(9, &filled);
            b.obj(number, body);
            b.finish(1, number + 1, Some(10));
        })
    };
    allowed_as(&run(MAX_NUMBER, "null"), &[FormFill]);
    not_examined(&run(MAX_NUMBER + 1, "null"));
    not_examined(&run(100_000_000, "null"));
    stopped(&run(100_000_000, &forged));
    // The second page was there when the file was signed.
    let mut twice = prepared(&[(40, &stream("", BLACK)), (41, &forged)]);
    let at = twice.windows(8).position(|w| w == b"41 0 obj").unwrap();
    twice[at..at + 8].copy_from_slice(b" 3 0 obj");
    let update = revise(&twice, |b| {
        b.obj(9, &filled);
        b.obj(100_000_000, "null");
        b.finish(1, 100_000_001, Some(10));
    });
    stopped(&update);
}

/// One object that is read as the signed one, and as another by PDFium.
#[test]
fn an_object_has_one_reading() {
    let form = |matrix: &str| {
        let head =
            format!("/Type/XObject/Subtype/Form/BBox[0 0 612 792]/Matrix[{matrix} 0 0 1 0 0]");
        stream(&head, BLACK)
    };
    let resources = "/Font<</F1 5 0 R>>";
    let shown =
        page("7 0 R 9 0 R").replace(resources, &format!("{resources}/XObject<</X 12 0 R>>"));
    let base = prepared(&[(3, &shown), (12, &form("0.75"))]);
    let same = later(&base, &[(12, &form("0.75"))]);
    assert_eq!(report(&same).later, Later::NoChangeFound);
    for odd in ["0.-75", "0.7-5", "0.75-", "+0.75.0"] {
        stopped(&later(&base, &[(12, &form(odd))]));
    }
    let zeros = format!("/Contents {}4 0 R", "0".repeat(300));
    stopped(&later(
        &base,
        &[(3, &shown.replace("/Contents 4 0 R", &zeros))],
    ));
    let twice = shown.replace("/Contents 4 0 R", "/Contents 40 0 R/Contents 4 0 R");
    stopped(&later(&base, &[(3, &twice)]));
    // The signed object is the odd one: written again plainly it is another one for PDFium.
    let base = prepared(&[(3, &shown), (12, &form("0.-75"))]);
    stopped(&later(&base, &[(12, &form("0.75"))]));
    // An action that is hidden in the name.
    for name in ["A\u{ff}", "A\u{80}"] {
        let name: Vec<u8> = name.chars().map(|c| c as u8).collect();
        let list = page("7 0 R 9 0 R 11 0 R");
        let link = note("/QQ<</S/URI/URI(https://evil.example)>>");
        let mut data = later(&signed(), &[(3, &list), (11, &link)]);
        let at = data.windows(2).rposition(|w| w == b"QQ").unwrap();
        data[at..at + 2].copy_from_slice(&name);
        not_examined(&data);
    }
}

/// What PDFium draws of the first page; `None` without the library.
pub(super) fn drawn(data: &[u8]) -> Option<Vec<u8>> {
    use crate::pdf::pdfium::{PdfiumBackend, lock_engine};
    use crate::pdf::{PdfBackend, RenderSpec, Tile};
    let _engine = lock_engine();
    let mut backend = PdfiumBackend::load().ok()?;
    let name = format!("mmpdfedit-strict-{}.pdf", std::process::id());
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, data).unwrap();
    backend.open(1, &path, None).unwrap();
    let (width, height) = (306, 396);
    let tile = Tile {
        x: 0,
        y: 0,
        w: width,
        h: height,
    };
    let spec = RenderSpec {
        doc: 1,
        page: 0,
        width,
        height,
        tile,
        dark: crate::pdf::dark::Dark::Off,
        revision: 0,
        turn: crate::pageview::Turn::R0,
    };
    let pixels = backend.render(&spec).unwrap().rgba.to_vec();
    backend.close(1);
    let _ = std::fs::remove_file(path);
    Some(pixels)
}

/// Why all this: PDFium shows another page in these files, and none of them is "no change".
#[test]
fn a_page_that_is_drawn_differently_is_never_unchanged() {
    let (base, forged) = with_hidden();
    let Some(signed) = drawn(&base) else {
        eprintln!("skipped: no PDFium");
        return;
    };
    let shown = page("7 0 R 9 0 R");
    let same = later(&base, &[(3, &shown)]);
    assert_eq!(report(&same).later, Later::NoChangeFound);
    assert!(drawn(&same).as_ref() == Some(&signed));
    let zeros = shown.replace("/Contents 4", &format!("/Contents {}4", "0".repeat(300)));
    let trigger = revise(&base, |b| {
        b.obj(100_000_000, "<<>>");
        b.finish(1, 100_000_001, Some(10));
    });
    // Behind a stream whose `/Length` seems to reach over it.
    let hidden = format!(
        "60 0 obj\n<</X<</Length 900>>/Length 0>>\nstream\n\nendstream\nendobj\n\
         3 0 obj\n{forged}\nendobj\n"
    );
    for forgery in [
        later(&base, &[(3, &zeros)]),
        before_the_table(&trigger, &hidden),
    ] {
        assert!(drawn(&forgery).as_ref() != Some(&signed));
        stopped(&forgery);
    }
}

// --- the table ------------------------------------------------------------------------------------

#[test]
fn an_entry_of_the_table_leads_to_its_object() {
    let filled = later(&signed(), &[(9, &field("/V(new)"))]);
    let change = |old: &str, new: &str| {
        let at = filled.windows(old.len()).rposition(|w| w == old.as_bytes());
        let mut data = filled[..at.unwrap()].to_vec();
        data.extend(new.bytes());
        data.extend(&filled[at.unwrap() + old.len()..]);
        data
    };
    // (The identifiers are compared with nothing.)
    for text in ["/X(\\r)", "/ID[(\r)(\r\n)]"] {
        let new = format!("/Root 1 0 R{text}");
        allowed_as(&change("/Root 1 0 R", &new), &[FormFill]);
    }
    for text in ["/X(\r)", "/X(\\\r)", "/ID[(a)(a)]/X(\r)"] {
        stopped(&change("/Root 1 0 R", &format!("/Root 1 0 R{text}")));
    }
    for (old, new) in [
        ("/Root 1 0 R", "/Root 1 0 R/XRefStm 20"),
        ("/Root 1 0 R", "/Root 1 0 R/Root 1 0 R"),
        ("/Prev ", "/Prev -"),
        ("/Prev ", "/Prev 0."),
        ("/Prev ", "/Prev 9"),
        ("\nxref\n9 1\n", "\nxref\n09 1\n"),
        (" 00000 n \n", " 00000 n\n"),
        (" 00000 n \n", " 00001 n \n"),
        (" 00000 n \n", " 00000 f \n"),
        ("\n%%EOF", "\n5 %%EOF"),
        ("\n%%EOF", " 0 R\n%%EOF"),
        ("\n%%EOF", ""),
    ] {
        stopped(&change(old, new));
    }
}

// --- unused objects (#212) ------------------------------------------------------------------------

#[test]
fn an_unused_object_needs_a_revision_that_used_it() {
    let look = |n: u32| field(&format!("/V(a{n})/AP<</N {n} 0 R>>"));
    let once = later(&signed(), &[(9, &look(11)), (11, FORM)]);
    let second = later(&once, &[(9, &look(12)), (12, FORM)]);
    let third = later(&second, &[(9, &look(13)), (13, FORM)]);
    allowed_as(&third, &[FormFill]);
    // Never used; used by something that was not allowed; written again when nothing used it.
    let orphan = later(&once, &[(9, &look(12)), (12, FORM), (14, FORM)]);
    refused(&later(&orphan, &[(9, &look(13)), (13, FORM)]));
    let drawn = page("7 0 R 9 0 R").replace("/Contents 4 0 R", "/Contents 14 0 R");
    let forged = later(&signed(), &[(3, &drawn), (14, &stream("", BLACK))]);
    refused(&later(&forged, &[(3, &page("7 0 R 9 0 R"))]));
    refused(&later(&third, &[(11, &stream("", BLACK))]));
}

/// `/Length` as an object of its own: lopdf does not keep the reference.
#[test]
fn a_length_of_its_own_changes_with_its_stream() {
    let look = |data: &str| {
        stream("/Type/XObject/Subtype/Form/BBox[0 0 20 20]", data)
            .replace(&format!("/Length {}>>", data.len()), "/Length 12 0 R>>")
    };
    let shown = field("/V(a)/AP<</N 11 0 R>>");
    let filled = field("/V(b)/AP<</N 11 0 R>>");
    let base = prepared(&[(9, &shown), (11, &look("0 g")), (12, "3")]);
    let change = [(9, &*filled), (11, &*look("0 g 1 w")), (12, "7")];
    allowed_as(&later(&base, &change), &[FormFill]);
    // Only the number: the stream would be another one.
    stopped(&later(&base, &[(12, "2")]));
    // A new look with a new length.
    let new = field("/V(b)/AP<</N 14 0 R>>");
    let fresh = look("0 g 1 w").replace("12 0 R", "15 0 R");
    allowed_as(
        &later(&base, &[(9, &new), (14, &fresh), (15, "7")]),
        &[FormFill],
    );
}

// --- false alarms -----------------------------------------------------------------------------------

#[test]
fn what_other_programs_write_with_a_signature_or_a_comment() {
    let form = |more: &str| format!("<</Fields[7 0 R 9 0 R]/SigFlags 3/DR<<{more}>>>>");
    let base = prepared(&[(6, &form("/Font<</F1 5 0 R>>"))]);
    let font = "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding 12 0 R>>";
    let encoding = "<</Type/Encoding/Differences[24/breve]>>";
    let both = "/Font<</F1 5 0 R/Helv 11 0 R>>/Encoding<</PDFDocEncoding 12 0 R>>";
    let add = |dr: &str, second: &str| later(&base, &[(6, &form(dr)), (11, font), (12, second)]);
    allowed_as(&add(both, encoding), &[Signature]);
    refused(&add(both, &stream("", BLACK)));
    refused(&add("/Font<</F1 5 0 R>>/Encoding<</P 12 0 R>>", encoding));
    refused(&add(&both.replace("/Encoding<<", "/XObject<<"), encoding));

    let dated = |date: &str| {
        page("7 0 R 9 0 R 11 0 R").replace("/Type/Page", &format!("/Type/Page/LastModified{date}"))
    };
    let comment = note("");
    let with = |date: &str| later(&signed(), &[(3, &dated(date)), (11, &comment)]);
    allowed_as(&with("(D:20270101)"), &[Comment, Metadata]);
    refused(&with(" 4 0 R"));
    refused(&with("<</X 4 0 R>>"));
}

/// A table may name any place.
#[test]
fn a_reader_beyond_the_end_finds_nothing() {
    let text = b"1 0 obj";
    for at in [text.len(), text.len() + 1, 999_999, usize::MAX - 9] {
        let lexer = || Lexer::new(text, at, RawCr::Anywhere);
        assert!(lexer().header().is_err());
        assert!(lexer().value().is_err());
        assert!(lexer().digits().is_err());
        assert!(lexer().body(Length::Search).is_err());
        assert!(lexer().stream(&Value::Simple, Length::Search).is_err());
        assert!(super::table::section(text, at, RawCr::Anywhere).is_err());
    }
}
