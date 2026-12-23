//! Hidden layers (#184): contents with hidden spans put around parts of them at random. The copy has to
//! look the same in PDFium, or be refused; a text in the span has to be gone.

use lopdf::{Dictionary, Document, Object, Stream, dictionary};

use super::hidden_tests::{LAYERS, Layered, TEXT, drawn, group, refs, try_clean};
use super::redact::lexer::Lexer;
use super::redact_tests::{form, reveals};
use super::*;

/// The same numbers every time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides as u64) as usize
    }
}

/// The operators of a content, each with its operands; `None`: it cannot be read, or has pictures
/// written into it.
fn operators(content: &[u8]) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
    let mut lexer = Lexer::new(content);
    let mut list = Vec::new();
    while let Some(op) = lexer.next_op().ok()? {
        if op.name == b"BI" {
            return None;
        }
        let mut text = Vec::new();
        op.write(content, &mut text);
        list.push((op.name, text));
    }
    Some(list)
}

/// Clip paths that are put around some of the spans.
const CLIPS: [&str; 3] = [
    "q 5 5 m 590 40 l 300 780 l h W n",
    "q 10 20 560 700 re W n",
    "q 40 40 m 560 90 l 500 760 l 70 640 l h W* n",
];

/// Puts hidden spans around some of the operators, a clip path around some of them, and moves of
/// their own (`cm`) between operators. A mark of the content may not be cut.
fn with_spans(list: &[(Vec<u8>, Vec<u8>)], dice: &mut Dice) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    let mut in_text = false;
    // A path is being made: a state or a matrix does not belong there.
    let mut in_path = false;
    let path_after = |open: bool, name: &[u8]| match name {
        b"m" | b"re" => true,
        b"n" | b"f" | b"F" | b"f*" | b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*" => false,
        _ => open,
    };
    while at < list.len() {
        let hide = dice.roll(3) == 0;
        let length = 1 + dice.roll(if hide { 9 } else { 14 });
        let mut end = (at + length).min(list.len());
        let mut open = 0i32;
        for (i, (name, _)) in list.iter().enumerate().take(end).skip(at) {
            match &name[..] {
                b"BMC" | b"BDC" => open += 1,
                b"EMC" => open -= 1,
                _ => {}
            }
            // Up to the first end that has its start before the span.
            if open < 0 {
                end = i.max(at + 1);
                break;
            }
        }
        let cut = open != 0 || list[at].0 == b"EMC";
        let hide = hide && !cut;
        // Around whole text objects only.
        let count = |name: &[u8]| list[at..end].iter().filter(|op| op.0 == name).count();
        let open = list[at..end]
            .iter()
            .fold(in_path, |open, op| path_after(open, &op.0));
        let apart = !in_text && !in_path && !open && count(b"BT") == count(b"ET");
        let clip = apart && dice.roll(5) == 0;
        if clip {
            out.extend_from_slice(CLIPS[dice.roll(CLIPS.len())].as_bytes());
            out.push(b'\n');
        }
        if hide {
            out.extend_from_slice(b"/OC /MMOff BDC\n");
            if dice.roll(4) == 0 {
                out.extend_from_slice(b"/Span <</ActualText (SECRETWORD)>> BDC EMC\n");
            }
        }
        for (name, text) in &list[at..end] {
            out.extend_from_slice(text);
            in_text = (in_text || name == b"BT") && name != b"ET";
            in_path = path_after(in_path, name);
            if !in_text && !in_path && dice.roll(7) == 0 {
                let step = [
                    "1 0 0 1 1.37 0.61 cm\n",
                    "1 0 0 1 -0.83 1.19 cm\n",
                    "1.01 0 0 1.01 0 0 cm\n",
                    "0.99 0.01 -0.01 0.99 0 0 cm\n",
                ];
                out.extend_from_slice(step[dice.roll(step.len())].as_bytes());
            }
        }
        if hide {
            out.extend_from_slice(b"EMC\n");
        }
        if clip {
            out.extend_from_slice(b"Q\n");
        }
        at = end;
    }
    out
}

/// How many values of the pages differ by more than a step of rounding.
fn difference(a: &[Vec<u8>], b: &[Vec<u8>]) -> usize {
    let pairs = a.iter().flatten().zip(b.iter().flatten());
    pairs.filter(|(a, b)| a.abs_diff(**b) > 2).count()
}

#[test]
fn random_spans_change_no_pixel() {
    const PARTS: [&str; 34] = [
        "q",
        "Q",
        "q 1 0 0 1 9 5 cm",
        "0.9 0.1 0 0.9 3 3 cm",
        "1 0 0 rg",
        "0 0 1 RG",
        "4 w",
        "[6 2] 0 d",
        "50 60 200 100 re f",
        "80 300 90 90 re S",
        "20 20 400 500 re W n",
        "9 9 300 300 re W* f",
        "100 400 m 300 450 l 250 600 l h B",
        "BT /F1 18 Tf 60 500 Td (Some words) Tj ET",
        "BT /F1 12 Tf 2 Tc 60 200 Td (One) Tj (two) Tj 0 -14 Td (three) Tj T* (four) ' ET",
        "BT /F1 14 Tf 0.9 0.2 0 1 60 350 Tm [(ab) -200 (cd)] TJ 120 Tz (ef) Tj ET",
        "/Logo Do",
        "/Half gs",
        "/Full gs",
        "/Pattern cs /Tiles scn 200 200 150 150 re f",
        "0.5 g",
        "/OC /On BDC 300 30 60 60 re f EMC",
        "BT 3 Tr /F1 9 Tf 9 9 Td (unseen) Tj ET 0 Tr",
        "BT /F1 16 Tf 20 TL 60 700 Td (aa) Tj 3 1 (bb cc) \" (dd) Tj ET",
        // Every letter with a move of its own.
        "BT /F1 15 Tf 70 420.5 Td (l) Tj 9.03 0 Td (e) Tj 8.97 0 Td (t) Tj 9.1 0.4 Td (t) Tj 0 -17 TD
         (e) Tj T* (r) Tj 9 0 Td (s) Tj ET",
        "BT /F1 15 Tf 1 0 0.1 1 90 610 Tm (m) Tj 1 0 0.1 1 99.3 610 Tm (a) Tj 9.2 0 Td (t) Tj T* (r) Tj
         3 Tr 5 5 Td (i) Tj 0 Tr 9 0 Td (x) Tj ET",
        "q 1 0 0 1 320 520 cm BT /F1 15 Tf (g) Tj ET 1 0 0 1 9.4 0 cm BT /F1 15 Tf (l) Tj ET Q",
        // Clip paths that end, ones that do not, and text that cuts.
        "q 90 90 m 400 120 l 250 500 l h W n 0.8 0.9 0.3 rg 0 0 600 800 re f Q",
        "30 40 m 560 40 l 560 760 l 30 760 l W n",
        "q BT /F1 90 Tf 100 300 Td 7 Tr (Cut) Tj ET 0.2 0.2 0.9 rg 0 0 600 800 re f Q",
        // Marks that say what is in them.
        "/Span <</MCID 1 /ActualText (Logo)>> BDC /Logo Do EMC",
        "/Figure <</MCID 2 /ActualText (SECRETWORD)>> BDC /Mixed Do EMC",
        "BT 5 Ts 90 Tz /F1 13 Tf 300 200 Td (up) Tj 0 Ts (down) Tj 100 Tz ET",
        "7 w 1 J 0.2 0.7 0.7 RG 40 600 m 500 640 l S",
    ];
    let one = [1.0, 0.0, 0.0, 1.0, 40.0, 40.0];
    let mut dice = Dice(184);
    let (mut same, mut refused) = (0, 0);
    for round in 0..120 {
        let content: String = (0..14)
            .map(|_| PARTS[dice.roll(PARTS.len())])
            .collect::<Vec<_>>()
            .join("\n");
        let mut content = with_spans(&operators(content.as_bytes()).unwrap(), &mut dice);
        // States left open at the end are nobody's business here.
        content.extend_from_slice(b"/OC /MMOff BDC BT /F1 9 Tf (SECRETWORD) Tj ET EMC\n");
        let mut l = Layered::new();
        let mut properties = l.properties();
        properties.set("MMOff", l.off);
        let mut own = l.resources();
        own.set("Properties", properties.clone());
        let logo = with_spans(
            &operators(b"q 0.3 0.7 0.3 rg 0 0 70 70 re f 5 w 0 0 m 70 70 l S BT /F1 9 Tf (Logo) Tj (x) Tj ET Q").unwrap(),
            &mut dice,
        );
        let logo = form(&one, Some(own.clone()), &String::from_utf8(logo).unwrap());
        let logo = l.b.doc.add_object(logo);
        let mixed =
            "0.6 0.1 0.6 rg 200 0 50 50 re f /OC /MMOff BDC BT /F1 9 Tf (SECRETWORD) Tj ET EMC";
        let mixed = l.b.doc.add_object(form(&one, Some(own.clone()), mixed));
        let tiles = l.b.doc.add_object(Stream::new(
            dictionary! { "Type" => "Pattern", "PatternType" => 1, "PaintType" => 1, "TilingType" => 1,
            "BBox" => vec![0.into(), 0.into(), 20.into(), 20.into()], "XStep" => 20, "YStep" => 20,
            "Resources" => own },
            b"0 0.5 0.9 rg 0 0 11 11 re f".to_vec(),
        ));
        l.page(
            &String::from_utf8(content.clone()).unwrap(),
            dictionary! {
                "Properties" => properties,
                "XObject" => dictionary! { "Logo" => logo, "Mixed" => mixed },
                "Pattern" => dictionary! { "Tiles" => tiles },
                "ExtGState" => dictionary! {
                    "Half" => dictionary! { "ca" => Object::Real(0.5) },
                    "Full" => dictionary! { "ca" => 1 },
                },
            },
        );
        let file = l.bytes();
        for items in [LAYERS, &[Item::HiddenLayers, Item::HiddenText]] {
            match try_clean(&file, items) {
                Ok(new) => {
                    same += 1;
                    assert!(!reveals(&new, b"SECRETWORD"), "round {round}");
                    let Some(before) = drawn(&file) else {
                        return;
                    };
                    let after = drawn(&new).unwrap();
                    let differ = difference(&before, &after);
                    let text = String::from_utf8_lossy(&content);
                    assert_eq!(differ, 0, "round {round}, {items:?}\n{text}");
                }
                Err(EditError::Hidden(_)) => refused += 1,
                Err(e) => panic!("{e}"),
            }
        }
    }
    println!("{same} written, {refused} refused");
    assert!(same > 60, "{same} written, {refused} refused");
}

/// Real files: `MM_SANITIZE_DIR=<folder with PDFs> cargo test -q real_pages -- --ignored --nocapture`.
/// Every page gets hidden spans at random places; the copy has to look the same or be refused.
#[test]
#[ignore = "needs a folder of PDFs (MM_SANITIZE_DIR)"]
fn real_pages_with_random_spans_look_the_same() {
    let Some(dir) = std::env::var_os("MM_SANITIZE_DIR") else {
        return;
    };
    let mut bad = 0;
    for entry in std::fs::read_dir(dir).unwrap().filter_map(Result::ok) {
        let path = entry.path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let bytes = std::fs::read(&path).unwrap();
        let Ok((mut doc, false)) = read_document(&bytes, None) else {
            println!("{name}: not read");
            continue;
        };
        let off = group(&mut doc, "SECRETWORD");
        let config =
            dictionary! { "OCGs" => refs(&[off]), "D" => dictionary! { "OFF" => refs(&[off]) } };
        if doc.catalog().unwrap().has(b"OCProperties") {
            println!("{name}: has layers");
        }
        doc.catalog_mut().unwrap().set("OCProperties", config);
        let mut dice = Dice(7);
        let pages: Vec<ObjectId> = doc.get_pages().into_values().take(12).collect();
        for page in pages {
            let Some(list) = operators(&doc.get_page_content(page)) else {
                continue;
            };
            let mut content = with_spans(&list, &mut dice);
            content.extend_from_slice(b"/OC /MMOff BDC (SECRETWORD) Tj EMC\n");
            let content = doc.add_object(Stream::new(Dictionary::new(), content));
            let old = doc.get_dictionary(page).unwrap().clone();
            let own = inherited_raw(&doc, &old, b"Resources");
            let mut own = own
                .and_then(|o| parse::resolve(&doc, &o)?.as_dict().ok().cloned())
                .unwrap_or_default();
            let mut properties = parse::get(&doc, &own, b"Properties")
                .and_then(|o| o.as_dict().ok().cloned())
                .unwrap_or_default();
            properties.set("MMOff", off);
            own.set("Properties", properties);
            let page = doc.get_dictionary_mut(page).unwrap();
            page.set("Contents", content);
            page.set("Resources", own);
        }
        let file = super::tests::saved(doc);
        let start = std::time::Instant::now();
        let found = survey(&file, None).unwrap();
        let time = start.elapsed();
        let blocked = found.blocked(Item::HiddenText);
        println!(
            "{name}: hidden text {} {blocked:?}, {time:?}",
            found.count(Item::HiddenText)
        );
        match try_clean(&file, LAYERS) {
            Ok(new) => {
                assert!(!reveals(&new, b"SECRETWORD"), "{name}");
                assert!(drawn_pages(&file) == drawn_pages(&new));
                let (Some(a), Some(b)) = (drawn(&file), drawn(&new)) else {
                    return;
                };
                let pages: Vec<usize> = (0..a.len())
                    // One move instead of many is rounded in another way: the edge of a letter may
                    // be a little lighter or darker.
                    // A letter whose place is exactly at half a pixel can even go to the next pixel
                    // (seen once in 201 pages, moved by 0.0002 pt): check such a page by its numbers.
                    .filter(|&i| a[i].iter().zip(&b[i]).any(|(a, b)| a.abs_diff(*b) > 64))
                    .collect();
                bad += pages.len();
                println!("{name}: {} pages, not the same: {pages:?}", a.len());
            }
            Err(e) => println!("{name}: {e}"),
        }
        if found.count(Item::HiddenText) > 0 {
            let new = try_clean(&file, TEXT).unwrap();
            let (a, b) = (drawn(&file).unwrap(), drawn(&new).unwrap());
            println!(
                "{name}: without hidden text {} values differ",
                difference(&a, &b)
            );
        }
    }
    assert_eq!(bad, 0);
}

fn drawn_pages(bytes: &[u8]) -> usize {
    Document::load_mem(bytes).unwrap().get_pages().len()
}
