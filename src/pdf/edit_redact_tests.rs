//! Redaction (#108): what is under an area is not in the new file, in no form, and the rest is
//! where it was. Text, marked content, forms and the whole file; pictures, paths and annotations
//! are in `edit_redact_more_tests.rs`, whole pages in `edit_redact_pages_tests.rs`.

use std::collections::BTreeSet;

use lopdf::{Dictionary, Document, Object, Stream, StringFormat, dictionary};

use super::redact::{
    Areas, Raster, RasterReason, Rasters, Redacted, Survey, apply, check, placed, strings, verify,
};
use super::tests::{encrypted_with, saved};
use super::*;

/// The text of most tests, in Courier 10 at (100, 700): six points for a character.
pub(super) const LINE: &str = "public SECRET after";

pub(super) fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> UserRect {
    UserRect { x0, y0, x1, y1 }
}

/// Exactly the word SECRET of [`LINE`].
pub(super) fn word() -> UserRect {
    rect(142.0, 697.0, 178.0, 708.0)
}

pub(super) fn on_first(area: UserRect) -> Areas {
    Areas::from([(0, vec![area])])
}

pub(super) fn literal(text: &str) -> Object {
    Object::string_literal(text)
}

pub(super) fn numbers(list: &[f64]) -> Object {
    Object::Array(list.iter().map(|v| Object::Real(*v)).collect())
}

pub(super) fn courier() -> Dictionary {
    dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier" }
}

pub(super) fn fonts() -> Dictionary {
    dictionary! { "Font" => dictionary! { "F1" => courier() } }
}

pub(super) fn stream(dict: Dictionary, content: impl Into<Vec<u8>>) -> Stream {
    Stream::new(dict, content.into())
}

/// A document under construction, with pages of 600 x 800.
pub(super) struct Builder {
    pub doc: Document,
    pub root: ObjectId,
    pub catalog: ObjectId,
    pub pages: Vec<ObjectId>,
}

impl Builder {
    pub fn new() -> Self {
        let mut doc = Document::with_version("1.7");
        let root = doc.add_object(dictionary! { "Type" => "Pages" });
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
        doc.trailer.set("Root", catalog);
        let id = Object::String(vec![5; 16], StringFormat::Hexadecimal);
        doc.trailer.set("ID", vec![id.clone(), id]);
        Builder {
            doc,
            root,
            catalog,
            pages: Vec::new(),
        }
    }

    pub fn page(&mut self, content: impl Into<Vec<u8>>, resources: Dictionary) -> ObjectId {
        let mut content = stream(dictionary! {}, content);
        content.compress().unwrap();
        let content = self.doc.add_object(content);
        let id = self.doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => self.root, "Contents" => content,
            "MediaBox" => numbers(&[0.0, 0.0, 600.0, 800.0]), "Resources" => resources,
        });
        self.pages.push(id);
        id
    }

    pub fn set(&mut self, id: ObjectId, key: &str, value: impl Into<Object>) {
        self.doc.get_dictionary_mut(id).unwrap().set(key, value);
    }

    pub fn finish(mut self) -> Document {
        let kids: Vec<Object> = self.pages.iter().map(|id| Object::Reference(*id)).collect();
        self.set(self.root, "Count", self.pages.len() as i64);
        self.set(self.root, "Kids", kids);
        self.doc
    }

    pub fn bytes(self) -> Vec<u8> {
        saved(self.finish())
    }
}

/// One page.
pub(super) fn single(content: impl Into<Vec<u8>>, resources: Dictionary) -> Vec<u8> {
    let mut builder = Builder::new();
    builder.page(content, resources);
    builder.bytes()
}

/// The contents of every stream and every string of a file.
fn everything(bytes: &[u8]) -> Vec<Vec<u8>> {
    fn texts(object: &Object, list: &mut Vec<Vec<u8>>) {
        match object {
            Object::String(text, _) => list.push(text.clone()),
            Object::Array(items) => items.iter().for_each(|o| texts(o, list)),
            Object::Dictionary(dict) => dict.iter().for_each(|(_, o)| texts(o, list)),
            Object::Stream(stream) => {
                stream.dict.iter().for_each(|(_, o)| texts(o, list));
                let plain = stream.get_plain_content();
                let plain = plain.unwrap_or_else(|_| stream.content.clone());
                // The text operands one after the other: a word may be cut into pieces.
                list.push(strings(&plain));
                list.push(plain);
            }
            _ => {}
        }
    }
    let mut list = vec![bytes.to_vec()];
    let doc = Document::load_mem(bytes).unwrap();
    doc.objects.values().for_each(|o| texts(o, &mut list));
    list
}

/// Whether a file has `needle` anywhere: as it is, as UTF-16 or in hexadecimal, in the raw bytes,
/// in a decompressed stream or in a string.
pub(super) fn reveals(bytes: &[u8], needle: &[u8]) -> bool {
    let wide: Vec<u8> = needle.iter().flat_map(|b| [0, *b]).collect();
    let hex = |text: &[u8]| -> Vec<u8> {
        let text: String = text.iter().map(|b| format!("{b:02X}")).collect();
        text.into_bytes()
    };
    let forms = [needle.to_vec(), hex(needle), hex(&wide), wide];
    everything(bytes).iter().any(|text| {
        let upper = text.to_ascii_uppercase();
        forms.iter().any(|form| {
            let found = |text: &[u8]| text.windows(form.len()).any(|w| w == &form[..]);
            found(text) || found(&upper)
        })
    })
}

/// Redacts, and checks what holds for every result: nothing is left in the areas, a second look
/// says the same as the first, and redacting again finds nothing.
pub(super) fn redacted(bytes: &[u8], areas: &Areas) -> Redacted {
    redacted_with(bytes, areas, &Rasters::new())
}

pub(super) fn redacted_with(bytes: &[u8], areas: &Areas, rasters: &Rasters) -> Redacted {
    let survey = check(bytes, None, areas).unwrap();
    let done = apply(bytes, None, areas, rasters).unwrap();
    assert_eq!(survey.removed, done.removed);
    assert_eq!(
        survey.rasters.keys().copied().collect::<Vec<_>>(),
        done.rastered
    );
    assert_eq!(verify(&done.bytes, None, areas).unwrap(), []);
    done
}

/// The reasons why the first page needs a picture.
pub(super) fn reasons(bytes: &[u8], areas: &Areas) -> Vec<RasterReason> {
    let survey: Survey = check(bytes, None, areas).unwrap();
    let list = survey.rasters.get(&0).cloned().unwrap_or_default();
    if !list.is_empty() {
        assert_eq!(
            apply(bytes, None, areas, &Rasters::new()).unwrap_err(),
            EditError::NeedsPicture(vec![0])
        );
    }
    list.into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The glyphs outside of `areas` are where they were, and there are no others.
fn same_places(before: &[u8], after: &[u8], page: usize, areas: &[UserRect]) {
    let old = placed(before, page, areas);
    let new = placed(after, page, &[rect(-900.0, -900.0, -899.0, -899.0)]);
    assert!(!old.is_empty());
    assert_eq!(old.len(), new.len(), "{old:?} {new:?}");
    for (a, b) in old.iter().zip(&new) {
        assert_eq!(a.0, b.0);
        let off = (a.1.0 - b.1.0).hypot(a.1.1 - b.1.1);
        assert!(off < 1e-4, "{a:?} {b:?}");
    }
}

/// `content` on one page: the word goes, the rest keeps its place.
fn word_goes(content: &str) -> Vec<u8> {
    let before = single(content, fonts());
    assert!(reveals(&before, b"SECRET"), "{content}");
    let done = redacted(&before, &on_first(word()));
    assert_eq!(done.removed.characters, 6, "{content}");
    assert!(!reveals(&done.bytes, b"SECRET"), "{content}");
    for rest in ["public", "after"] {
        assert!(reveals(&done.bytes, rest.as_bytes()), "{content}");
    }
    same_places(&before, &done.bytes, 0, &[word()]);
    done.bytes
}

#[test]
fn a_word_goes_however_its_text_is_written() {
    for content in [
        format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET"),
        // Pieces with offsets, over several operators.
        "BT /F1 10 Tf 100 700 Td [(pub) 0 (lic S) -0.0 (E)] TJ (CRE) Tj [(T a) (ft)] TJ (er) Tj ET"
            .into(),
        "BT /F1 10 Tf 100 700 Td [(public ) 250 (SECRET) -250 ( after)] TJ ET".into(),
        // The next line and the operators that go there.
        format!("BT /F1 10 Tf 12 TL 100 712 Td (other line) Tj ({LINE}) ' (third) Tj ET"),
        format!("BT /F1 10 Tf 100 712 TD 0 -12 TD ({LINE}) Tj T* (third) Tj ET"),
        // The invisible text of a scan.
        format!("BT 3 Tr /F1 10 Tf 1 0 0 1 100 700 Tm ({LINE}) Tj ET"),
        // Hexadecimal and octal.
        "BT /F1 10 Tf 100 700 Td <7075626C6963205345435245542061667465> Tj (r) Tj ET".into(),
        "BT /F1 10 Tf 100 700 Td (public \\123\\105CRET after) Tj ET".into(),
        // The matrix: a scaled, moved page, the size in the text matrix, a matrix in the text.
        format!("q .5 0 0 .5 50 100 cm BT /F1 20 Tf 100 1200 Td ({LINE}) Tj ET Q"),
        format!("BT /F1 1 Tf 10 0 0 10 100 700 Tm ({LINE}) Tj ET"),
        format!("BT 1 0 0 1 100 0 cm /F1 10 Tf 0 700 Td ({LINE}) Tj ET"),
        // Turned upside down twice, by the size and by the matrix.
        format!("BT /F1 -10 Tf -1 0 0 -1 100 700 Tm ({LINE}) Tj ET"),
        // One `Q` too many, one too few; what they bring back.
        format!("Q q /F1 10 Tf BT 100 700 Td ({LINE}) Tj ET"),
        format!("/F1 10 Tf q /F1 30 Tf 5 Tc 50 Tz Q BT 100 700 Td ({LINE}) Tj ET q q"),
        // A comment is gone too.
        format!("BT /F1 10 Tf 100 700 Td ({LINE}) % SECRET\n Tj ET % SECRET"),
    ] {
        word_goes(&content);
    }
}

#[test]
fn spacing_stretching_and_rise_move_the_cells() {
    // 100 + 6 characters x (6 + 2) x 0.5 is where the seventh, the blank (and 5 more), starts.
    let content = format!("BT /F1 10 Tf 2 Tc 5 Tw 50 Tz 8 Ts 100 700 Td ({LINE}) Tj ET");
    let before = single(content, fonts());
    let start = 100.0 + 7.0 * 4.0 + 2.5;
    let area = rect(start, 707.0, start + 24.0, 716.0);
    let done = redacted(&before, &on_first(area));
    assert_eq!(done.removed.characters, 6);
    assert!(!reveals(&done.bytes, b"SECRET"));
    same_places(&before, &done.bytes, 0, &[area]);
    // The same by `"`, which sets both spacings for what follows.
    let content = format!("BT /F1 10 Tf 50 Tz 8 Ts 12 TL 100 712 Td 5 2 ({LINE}) \" (x y) Tj ET");
    let before = single(content, fonts());
    let done = redacted(&before, &on_first(area));
    assert!(!reveals(&done.bytes, b"SECRET") && reveals(&done.bytes, b"after"));
    same_places(&before, &done.bytes, 0, &[area]);
}

#[test]
fn text_in_every_direction() {
    for (matrix, area) in [
        // Upwards, downwards, mirrored, slanted by 45 degrees.
        ("0 1 -1 0 300 100", rect(290.0, 142.0, 303.0, 178.0)),
        ("0 -1 1 0 300 700", rect(297.0, 622.0, 308.0, 658.0)),
        ("-1 0 0 1 300 100", rect(222.0, 97.0, 258.0, 108.0)),
        (
            ".70710678 .70710678 -.70710678 .70710678 100 100",
            rect(130.5, 130.5, 224.0, 224.0),
        ),
    ] {
        let content = format!("BT /F1 10 Tf {matrix} Tm ({LINE}) Tj ET");
        let before = single(content, fonts());
        let done = redacted(&before, &on_first(area));
        assert!(!reveals(&done.bytes, b"SECRET"), "{matrix}");
        assert!(reveals(&done.bytes, b"publi"), "{matrix}");
        same_places(&before, &done.bytes, 0, &[area]);
    }
}

#[test]
fn an_offset_with_nothing_after_it_is_not_written() {
    let content = b"BT /F1 10 Tf 100 700 Td (public SECRET) Tj 0 -20 Td (next) Tj ET".to_vec();
    let done = redacted(&single(content, fonts()), &on_first(word()));
    let doc = Document::load_mem(&done.bytes).unwrap();
    let page = *doc.get_pages().values().next().unwrap();
    let content = String::from_utf8(doc.get_page_content(page)).unwrap();
    assert!(
        content.contains("[<7075626C696320>] TJ\n0 -20 Td"),
        "{content}"
    );
}

#[test]
fn a_word_cut_by_the_border_of_two_streams() {
    let mut builder = Builder::new();
    let page = builder.page("", fonts());
    let parts: Vec<Object> = [
        "q BT /F1 10 Tf 100 700 Td (public SEC)",
        "Tj (RET after)",
        "Tj ET Q",
    ]
    .iter()
    .map(|part| builder.doc.add_object(stream(dictionary! {}, *part)).into())
    .collect();
    builder.set(page, "Contents", parts);
    let before = builder.bytes();
    let done = redacted(&before, &on_first(word()));
    assert!(!reveals(&done.bytes, b"SEC") && !reveals(&done.bytes, b"RET"));
    same_places(&before, &done.bytes, 0, &[word()]);
}

/// A composite font; the codes are the characters plus 100.
fn wide_font(doc: &mut Document, encoding: &str) -> ObjectId {
    let widths: Vec<Object> = (0..200).map(|i| Object::from(400 + i % 7 * 50)).collect();
    let inner = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "Abc",
        "CIDSystemInfo" => dictionary! {
            "Registry" => literal("Adobe"), "Ordering" => literal("Identity"), "Supplement" => 0 },
        "W" => vec![100.into(), widths.into()],
    });
    doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Abc", "Encoding" => encoding,
        "DescendantFonts" => vec![Object::Reference(inner)],
    })
}

fn wide(text: &str) -> Vec<u8> {
    text.bytes()
        .flat_map(|b| (u16::from(b) + 100).to_be_bytes())
        .collect()
}

#[test]
fn a_composite_font_is_rewritten_by_its_codes() {
    let hex: String = wide(LINE).iter().map(|b| format!("{b:02x}")).collect();
    let make = |encoding: &str| {
        let mut builder = Builder::new();
        let font = wide_font(&mut builder.doc, encoding);
        let resources = dictionary! { "Font" => dictionary! { "F1" => font } };
        let content = format!("BT /F1 10 Tf 3 Tw 100 700 Td <{hex}> Tj ET");
        builder.page(content, resources);
        builder.bytes()
    };
    let before = make("Identity-H");
    assert!(reveals(&before, &wide("SECRET")));
    // Where the word is, by the widths of the font.
    let width = |c: u8| f32::from(400 + u16::from(c) % 7 * 50) / 100.0;
    let x0 = 100.0 + b"public ".iter().map(|c| width(*c)).sum::<f32>();
    let x1 = x0 + b"SECRET".iter().map(|c| width(*c)).sum::<f32>();
    let area = rect(x0, 697.0, x1, 708.0);
    let done = redacted(&before, &on_first(area));
    assert_eq!(done.removed.characters, 6);
    assert!(!reveals(&done.bytes, &wide("SECRET")));
    assert!(reveals(&done.bytes, &wide("public")) && reveals(&done.bytes, &wide("after")));
    same_places(&before, &done.bytes, 0, &[area]);

    // Vertical writing and other encodings: a picture, but only when the text can be there.
    for encoding in ["Identity-V", "UniGB-UTF16-H"] {
        let file = make(encoding);
        assert_eq!(reasons(&file, &on_first(area)), [RasterReason::Font]);
    }
    let far = on_first(rect(100.0, 100.0, 200.0, 120.0));
    assert_eq!(
        reasons(&make("UniGB-UTF16-H"), &on_first(rect(5.0, 5.0, 6.0, 6.0))),
        []
    );
    assert_eq!(reasons(&before, &far), []);
}

#[test]
fn simple_fonts_with_and_without_widths() {
    let font = |dict: Dictionary| dictionary! { "Font" => dictionary! { "F1" => dict } };
    let widths: Vec<Object> = (32..256).map(|c| Object::from(300 + c % 5 * 100)).collect();
    let mut dict = dictionary! {
        "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "ABCDEF+Calibri",
        "Encoding" => "WinAnsiEncoding", "FirstChar" => 32, "LastChar" => 255, "Widths" => widths,
        // Nonsense, as some programs write it.
        "FontDescriptor" => dictionary! {
            "Type" => "FontDescriptor", "Ascent" => 0, "Descent" => 0, "Flags" => 32 },
    };
    // "Číslo" with codes above ASCII.
    let content = b"BT /F1 10 Tf 100 700 Td (a \xC8\xEDslo\xE1 b) Tj 0 -20 Td (c) Tj ET".to_vec();
    let before = single(content.clone(), font(dict.clone()));
    let width = |c: u8| f32::from(300 + u16::from(c) % 5 * 100) / 100.0;
    let x0 = 100.0 + width(b'a') + width(b' ');
    let x1 = x0
        + [0xC8, 0xED, b's', b'l', b'o', 0xE1]
            .map(width)
            .iter()
            .sum::<f32>();
    // Only the upper part of the letters: the cell is as high as a letter may be.
    let area = rect(x0, 706.0, x1, 712.0);
    let done = redacted(&before, &on_first(area));
    assert_eq!(done.removed.characters, 6);
    assert!(!reveals(&done.bytes, b"\xC8\xEDslo"));
    same_places(&before, &done.bytes, 0, &[area]);
    // A code without a width: nobody knows where the text after it is.
    dict.set("Widths", vec![Object::from(500); 10]);
    let file = single(content, font(dict));
    assert_eq!(reasons(&file, &on_first(area)), [RasterReason::Font]);
    assert_eq!(
        reasons(&file, &on_first(rect(100.0, 300.0, 200.0, 310.0))),
        []
    );
}

#[test]
fn an_accent_without_a_width_goes_with_its_letter() {
    let dict = dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Xyz", "FirstChar" => 65,
        "Widths" => vec![600.into(), 0.into(), 600.into()],
    };
    let file = single(
        "BT /F1 10 Tf 100 700 Td (CCABCC) Tj ET",
        dictionary! { "Font" => dictionary! { "F1" => dict } },
    );
    let done = redacted(&file, &on_first(rect(112.0, 697.0, 118.0, 708.0)));
    let doc = Document::load_mem(&done.bytes).unwrap();
    let content = doc.get_page_content(doc.get_pages()[&1]);
    assert_eq!(strings(&content), b"CCCC");
}

#[test]
fn text_that_readers_place_differently_needs_a_picture() {
    let unusual = [RasterReason::Unusual];
    for (content, expected) in [
        ("/F1 10 Tf (public SECRET after) Tj", &unusual[..]),
        (
            "BT /F1 10 Tf 100 700 Td q 50 0 Td Q (SECRET) Tj ET",
            &[RasterReason::Font],
        ),
        (
            "BT /F1 10 Tf 100 700 Td 7 Tr (public SECRET after) Tj ET",
            &[RasterReason::ClipText],
        ),
        (
            "BT /F1 10 Tf 100 700 Td (public SECRET after) Tj ET foo",
            &unusual,
        ),
        (
            "BT /F1 10 Tf 100 700 Td (public SECRET after) Tj ET (",
            &[RasterReason::Unreadable],
        ),
        (
            "BT /F1 10 Tf 100 700 Td (a) Tj ET 0 0 m 1 1 l q 1 0 0 RG S Q",
            &unusual,
        ),
        (
            "BT /Nix 10 Tf 100 700 Td (SECRET) Tj ET",
            &[RasterReason::Font],
        ),
        // Text without a size.
        ("BT /F1 0 Tf 150 700 Td (SECRET) Tj ET", &unusual),
        (
            "/F1 BT 100 700 Td /G gs (SECRET) Tj ET",
            &[RasterReason::Font],
        ),
    ] {
        let mut resources = fonts();
        let state = dictionary! { "Font" => vec![courier().into(), 10.into()] };
        resources.set("ExtGState", dictionary! { "G" => state });
        let file = single(content, resources);
        assert_eq!(reasons(&file, &on_first(word())), expected, "{content}");
    }
}

#[test]
fn a_content_that_cannot_be_decoded_needs_a_picture() {
    let mut builder = Builder::new();
    let page = builder.page("", fonts());
    let dict = dictionary! { "Filter" => "JBIG2Decode" };
    let content = builder.doc.add_object(stream(dict, "BT (SECRET) Tj ET"));
    builder.set(page, "Contents", content);
    let file = builder.bytes();
    assert_eq!(
        reasons(&file, &on_first(word())),
        [RasterReason::Unreadable]
    );
    let rasters = Rasters::from([(
        0,
        Raster {
            width: 60,
            height: 80,
            rgb: vec![200; 60 * 80 * 3],
        },
    )]);
    let done = redacted_with(&file, &on_first(word()), &rasters);
    assert!(!reveals(&done.bytes, b"SECRET"));
}

#[test]
fn the_text_behind_the_text_goes_too() {
    let content = format!(
        "/P <</MCID 0>> BDC /Span <</ActualText (SECRET-INLINE) /MCID 1>> BDC \
         BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET EMC EMC \
         /Span /Named BDC BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET EMC \
         /Span <</ActualText (OTHER-INLINE)>> BDC BT /F1 10 Tf 100 600 Td (x) Tj ET EMC \
         /Note <</Alt (SECRET-POINT)>> DP \
         /OC /Layer BDC BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET EMC"
    );
    let mut builder = Builder::new();
    let named = builder
        .doc
        .add_object(dictionary! { "ActualText" => literal("SECRET-NAMED"), "MCID" => 2 });
    let layer = builder
        .doc
        .add_object(dictionary! { "Type" => "OCG", "Name" => literal("Hidden layer") });
    let mut resources = fonts();
    resources.set(
        "Properties",
        dictionary! { "Named" => named, "Layer" => layer },
    );
    // Another page names the properties too, but does not use them.
    let other = resources.clone();
    let page = builder.page(content, resources);
    builder.page("BT /F1 10 Tf 100 700 Td (other page) Tj ET", other);
    let shown = dictionary! { "OFF" => vec![Object::Reference(layer)] };
    let layers = dictionary! { "OCGs" => vec![Object::Reference(layer)], "D" => shown };
    builder.set(builder.catalog, "OCProperties", layers);

    // The structure tree: document > paragraph > span; another paragraph is not touched.
    let tree = builder.doc.new_object_id();
    let document = builder.doc.new_object_id();
    let paragraph = builder.doc.new_object_id();
    let text = |prefix: &str, name: &str| literal(&format!("{prefix}-{name}"));
    let span = builder.doc.add_object(dictionary! {
        "Type" => "StructElem", "S" => "Span", "P" => paragraph,
        "ActualText" => text("SECRET", "SPAN"), "K" => 1,
    });
    // Its page is the one of the mark, and the mark is written into the list.
    let mark = dictionary! { "Type" => "MCR", "Pg" => page, "MCID" => 2 };
    let figure = builder.doc.add_object(dictionary! {
        "Type" => "StructElem", "S" => "Figure", "P" => document,
        "Alt" => Object::String(b"\xFE\xFF\0S\0E\0C\0R\0E\0T\0-\0F".to_vec(), StringFormat::Literal),
        "K" => vec![Object::Dictionary(mark)],
        "A" => dictionary! { "O" => "Table", "Summary" => text("SECRET", "SUMMARY") },
    });
    let other = builder.doc.add_object(dictionary! {
        "Type" => "StructElem", "S" => "P", "P" => document, "Pg" => builder.pages[1],
        "ActualText" => text("OTHER", "PARAGRAPH"), "K" => 1,
    });
    builder.doc.objects.insert(
        paragraph,
        dictionary! {
            "Type" => "StructElem", "S" => "P", "P" => document, "Pg" => page,
            "T" => text("SECRET", "TITLE"), "E" => text("SECRET", "LONG"),
            "K" => vec![0.into(), span.into()],
        }
        .into(),
    );
    builder.doc.objects.insert(
        document,
        dictionary! {
            "Type" => "StructElem", "S" => "Document", "P" => tree,
            "ActualText" => text("SECRET", "DOCUMENT"),
            "K" => vec![paragraph.into(), figure.into(), other.into()],
        }
        .into(),
    );
    builder.doc.objects.insert(
        tree,
        dictionary! { "Type" => "StructTreeRoot", "K" => document }.into(),
    );
    builder.set(builder.catalog, "StructTreeRoot", tree);

    let before = builder.bytes();
    let done = redacted(&before, &on_first(word()));
    assert!(!reveals(&done.bytes, b"SECRET"));
    // The layer stays a layer, and what lost nothing keeps its texts.
    for rest in [
        "/OC /Layer BDC",
        "OTHER-INLINE",
        "OTHER-PARAGRAPH",
        "Hidden layer",
    ] {
        assert!(reveals(&done.bytes, rest.as_bytes()), "{rest}");
    }
    assert!(reveals(&done.bytes, b"/Span <</MCID 1>> BDC"));
    same_places(&before, &done.bytes, 0, &[word()]);
}

pub(super) fn form(matrix: &[f64], resources: Option<Dictionary>, content: &str) -> Stream {
    let mut dict = dictionary! {
        "Type" => "XObject", "Subtype" => "Form",
        "BBox" => numbers(&[0.0, 0.0, 600.0, 800.0]), "Matrix" => numbers(matrix),
        "PieceInfo" => dictionary! { "Other" => literal("SECRET-PIECE") },
    };
    if let Some(resources) = resources {
        dict.set("Resources", resources);
    }
    stream(dict, content)
}

#[test]
fn a_form_is_rewritten_for_this_page_only() {
    let mut builder = Builder::new();
    // The inner form has no resources of its own: it uses those of the outer one.
    let inner = form(
        &[1.0, 0.0, 0.0, 1.0, 50.0, 0.0],
        None,
        &format!("BT /F1 10 Tf 50 600 Td ({LINE}) Tj ET"),
    );
    let inner = builder.doc.add_object(inner);
    let mut resources = fonts();
    resources.set("XObject", dictionary! { "In" => inner });
    let outer = form(
        &[1.0, 0.0, 0.0, 1.0, 0.0, 100.0],
        Some(resources),
        "q /In Do Q",
    );
    let outer = builder.doc.add_object(outer);
    let mut resources = fonts();
    // The name of a copy is taken.
    resources.set("XObject", dictionary! { "Fm" => outer, "MMRed1" => outer });
    builder.page("/Fm Do", resources.clone());
    builder.page("/Fm Do", resources);
    let before = builder.bytes();

    // Both pages: the old forms are drawn by nobody.
    let both = Areas::from([(0, vec![word()]), (1, vec![word()])]);
    let done = redacted(&before, &both);
    assert_eq!(done.removed.characters, 12);
    assert!(!reveals(&done.bytes, b"SECRET"));
    same_places(&before, &done.bytes, 1, &[word()]);

    // One page: the other one still shows it, and the first does not name the old forms.
    let done = redacted(&before, &on_first(word()));
    same_places(&before, &done.bytes, 0, &[word()]);
    same_places(&before, &done.bytes, 1, &[]);
    let alone = super::clean::clean(&done.bytes, None, Some(&[0])).unwrap();
    assert!(!reveals(&alone.bytes, b"SECRET"));
    let alone = super::clean::clean(&done.bytes, None, Some(&[1])).unwrap();
    assert!(reveals(&alone.bytes, b"SECRET"));
}

#[test]
fn the_same_form_twice_on_a_page() {
    let mut builder = Builder::new();
    let content = format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET");
    let fm = builder.doc.add_object(form(
        &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        Some(fonts()),
        &content,
    ));
    let resources = dictionary! { "XObject" => dictionary! { "Fm" => fm } };
    builder.page("/Fm Do q 1 0 0 1 0 -300 cm /Fm Do Q", resources);
    let before = builder.bytes();
    let done = redacted(&before, &on_first(word()));
    // The second use is not marked and stays whole.
    assert_eq!(done.removed.characters, 6);
    same_places(&before, &done.bytes, 0, &[word()]);
    let both = Areas::from([(0, vec![word(), rect(142.0, 397.0, 178.0, 408.0)])]);
    let done = redacted(&before, &both);
    assert_eq!(done.removed.characters, 12);
    assert!(!reveals(&done.bytes, b"SECRET"));
}

#[test]
fn resources_of_the_page_tree_do_not_keep_what_was_removed() {
    let mut builder = Builder::new();
    let content = format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET");
    let fm = builder.doc.add_object(form(
        &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        Some(fonts()),
        &content,
    ));
    let mut resources = fonts();
    resources.set("XObject", dictionary! { "Fm" => fm });
    let first = builder.page("/Fm Do", dictionary! {});
    let second = builder.page("BT /F1 10 Tf 100 700 Td (other page) Tj ET", dictionary! {});
    for page in [first, second] {
        let page = builder.doc.get_dictionary_mut(page).unwrap();
        page.remove(b"Resources");
    }
    builder.set(builder.root, "Resources", resources);
    // Other places that name the form: the tree of names, and a chain of references.
    let alias = builder.doc.add_object(Object::Reference(fm));
    let names = dictionary! { "AP" => dictionary! { "Names" => vec![literal("x"), alias.into()] } };
    builder.set(builder.catalog, "Names", names);
    let before = builder.bytes();
    let done = redacted(&before, &on_first(word()));
    assert!(!reveals(&done.bytes, b"SECRET"));
    same_places(&before, &done.bytes, 1, &[]);
}

#[test]
fn forms_in_a_circle_and_bombs_end() {
    let mut builder = Builder::new();
    let id = builder.doc.new_object_id();
    let mut resources = fonts();
    resources.set("XObject", dictionary! { "Me" => id });
    let me = form(
        &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        Some(resources.clone()),
        "/Me Do",
    );
    builder.doc.objects.insert(id, me.into());
    builder.page("/Me Do", resources);
    let file = builder.bytes();
    assert_eq!(reasons(&file, &on_first(word())), [RasterReason::FormLoop]);

    // Every form draws the next one ten times: 10^15 operators.
    let mut builder = Builder::new();
    let mut next = builder
        .doc
        .add_object(form(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], None, "q Q"));
    for _ in 0..15 {
        let resources = dictionary! { "XObject" => dictionary! { "N" => next } };
        let content = "/N Do ".repeat(10);
        let form = form(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], Some(resources), &content);
        next = builder.doc.add_object(form);
    }
    builder.page(
        "/N Do",
        dictionary! { "XObject" => dictionary! { "N" => next } },
    );
    let file = builder.bytes();
    assert_eq!(reasons(&file, &on_first(word())), [RasterReason::Limit]);
}

#[test]
fn an_older_revision_is_not_in_the_new_file() {
    let mut builder = Builder::new();
    let page = builder.page(
        format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj 0 -50 Td (OLD-SECRET) Tj ET"),
        fonts(),
    );
    let thumb = stream(dictionary! { "Width" => 1 }, "THUMB-SECRET");
    let thumb = builder.doc.add_object(thumb);
    builder.set(page, "Thumb", thumb);
    let base = builder.bytes();
    let mut doc = Document::load_mem(&base).unwrap();
    let mut update = lopdf::IncrementalDocument::create_from(base.clone(), doc.clone());
    let content = doc.get_page_contents(page)[0];
    update.opt_clone_object_to_new_document(content).unwrap();
    let new = stream(
        dictionary! {},
        format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET"),
    );
    update.new_document.objects.insert(content, new.into());
    let mut bytes = Vec::new();
    update.save_to(&mut bytes).unwrap();
    doc.objects.clear();
    assert!(bytes.starts_with(&base));
    let done = redacted(&bytes, &on_first(word()));
    for gone in ["SECRET", "OLD", "THUMB"] {
        assert!(!reveals(&done.bytes, gone.as_bytes()), "{gone}");
    }
    assert!(reveals(&done.bytes, b"public"));
    assert!(!done.bytes.windows(5).any(|w| w == b"/Prev"));
}

#[test]
fn an_encrypted_file_stays_encrypted() {
    let content = format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET");
    let bytes = encrypted_with(true, "user", lopdf::Permissions::PRINTABLE, |doc| {
        let page = doc.get_pages()[&1];
        let content = doc.add_object(stream(dictionary! {}, content));
        let page = doc.get_dictionary_mut(page).unwrap();
        page.set("Contents", content);
        page.set("Resources", fonts());
    });
    let areas = on_first(word());
    let wrong = check(&bytes, Some("wrong"), &areas).unwrap_err();
    assert_eq!(wrong, EditError::WrongPassword);
    let done = apply(&bytes, Some("user"), &areas, &Rasters::new()).unwrap();
    assert_eq!(done.removed.characters, 6);
    assert!(Document::load_mem(&done.bytes).unwrap().is_encrypted());
    assert_eq!(verify(&done.bytes, Some("user"), &areas).unwrap(), []);
    let state = super::security::protection(&done.bytes, Some("user")).unwrap();
    assert!(state.protected);
    assert_eq!(
        state.permissions,
        super::security::protection(&bytes, Some("user"))
            .unwrap()
            .permissions
    );
    let options = lopdf::LoadOptions::with_password("user");
    let doc = Document::load_mem_with_options(&done.bytes, options).unwrap();
    let text = doc.get_page_content(doc.get_pages()[&1]);
    assert_eq!(strings(&text), b"public  after");
}

#[test]
fn what_cannot_be_redacted_is_an_error_and_not_a_silent_pass() {
    let file = single(format!("BT /F1 10 Tf 100 700 Td ({LINE}) Tj ET"), fonts());
    for (areas, expected) in [
        (Areas::new(), EditError::Unchanged),
        (Areas::from([(0, vec![])]), EditError::Unchanged),
        (Areas::from([(7, vec![word()])]), EditError::NoSuchTarget),
        (
            on_first(rect(10.0, 10.0, 10.0, 20.0)),
            EditError::NoSuchTarget,
        ),
        (
            on_first(rect(f32::NAN, 10.0, 12.0, 20.0)),
            EditError::NoSuchTarget,
        ),
    ] {
        assert_eq!(check(&file, None, &areas).unwrap_err(), expected);
        assert_eq!(
            apply(&file, None, &areas, &Rasters::new()).unwrap_err(),
            expected
        );
    }
    // A table that had to be rebuilt.
    let at = file.windows(9).rposition(|w| w == b"startxref").unwrap();
    let mut damaged = file[..at].to_vec();
    damaged.extend_from_slice(b"startxref\n7\n%%EOF\n");
    let error = apply(&damaged, None, &on_first(word()), &Rasters::new()).unwrap_err();
    assert!(
        matches!(error, EditError::Damaged | EditError::Unreadable(_)),
        "{error:?}"
    );
    // The check finds what is there.
    let left = verify(&file, None, &on_first(word())).unwrap();
    assert_eq!(left[0].found.characters, 6);
}
