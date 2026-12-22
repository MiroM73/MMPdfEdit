//! Tests of the PDFium backend: open, render, security, outline, text.

use super::*;
use crate::pdf::Tile;

/// Page 1: 200 x 100, left half red. Page 2: the same page rotated by 90 degrees.
pub(super) const MINIMAL_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R>>endobj
4 0 obj<</Length 36>>stream
1 0 0 rg 0 0 100 100 re f
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Rotate 90/Contents 4 0 R>>endobj
trailer<</Root 1 0 R/Size 6>>
%%EOF
";

/// A one-page file encrypted with the standard handler (RC4 40 bit); the user password is
/// "secret", the owner password "owner". The page has no content, so only the /O and /U
/// strings are encrypted.
const ENCRYPTED_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
4 0 obj<</Filter/Standard/V 1/R 2/P -4
/O<92FE0F4454AD4C9644693F33C07CB54F587DCE1E2682FE9ECEA6107A1EF630DD>
/U<A2D98DD93474875EC95C60445C51FE1DF35FFAAC7DA1BACA629058B1C08A8E39>>>endobj
trailer<</Root 1 0 R/Size 5/Encrypt 4 0 R/ID[<000102030405060708090A0B0C0D0E0F><000102030405060708090A0B0C0D0E0F>]>>
%%EOF
";

/// A form with an `/AcroForm /XFA` entry (#79); PDFium rebuilds the missing cross-reference table.
const XFA_PDF: &str = "%PDF-1.7
1 0 obj<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[]/XFA[(template) 5 0 R]>>>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]>>endobj
5 0 obj<</Length 6>>stream
<xdp/>
endstream endobj
trailer<</Root 1 0 R/Size 6>>
%%EOF
";

/// Needs `pdfium.dll` (skipped without it): an XFA form is recognised, a plain file is not.
#[test]
fn xfa_form_is_recognised() {
    let _engine = lock_engine();
    let mut backend = match PdfiumBackend::load() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("skipped, no PDFium: {e}");
            return;
        }
    };
    let xfa = write_temp("xfa", XFA_PDF);
    assert!(backend.open(1, &xfa, None).unwrap().xfa);
    let plain = write_temp("plain-xfa", MINIMAL_PDF);
    assert!(!backend.open(2, &plain, None).unwrap().xfa);
}

/// A one-page file with a form of the signature fields `fields` (the widgets are objects 5, 6,
/// ...); `signed` fields get a signature value, the others stay empty.
fn signature_form(fields: usize, signed: usize) -> String {
    let refs: Vec<String> = (0..fields).map(|i| format!("{} 0 R", 5 + i)).collect();
    let refs = refs.join(" ");
    let mut text = format!(
        "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[{refs}]/SigFlags 3>>>>endobj\n\
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Annots[{refs}]>>endobj\n"
    );
    for i in 0..fields {
        let value = if i < signed {
            "/V<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/adbe.pkcs7.detached\
/ByteRange[0 10 20 10]/Contents<0102030405060708>>>"
        } else {
            ""
        };
        text.push_str(&format!(
            "{} 0 obj<</Type/Annot/Subtype/Widget/FT/Sig/T(S{i})/Rect[10 10 90 40]/F 4{value}>>endobj\n",
            5 + i
        ));
    }
    text.push_str(&format!(
        "trailer<</Root 1 0 R/Size {}>>\n%%EOF\n",
        5 + fields
    ));
    text
}

/// Needs `pdfium.dll` (skipped without it): the hint of a signed document (#109, #199) counts the
/// signature fields that hold a signature; empty fields are counted apart (`signature_fields`),
/// and a plain file has neither.
#[test]
fn signed_documents_are_counted() {
    let _engine = lock_engine();
    let mut backend = match PdfiumBackend::load() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("skipped, no PDFium: {e}");
            return;
        }
    };
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/signatures");
    let signed = dir.join("signed_two.pdf");
    assert_eq!(backend.open(1, &signed, None).unwrap().signatures, 2);
    let one = dir.join("signed_selfsigned.pdf");
    assert_eq!(backend.open(2, &one, None).unwrap().signatures, 1);
    let plain = write_temp("plain-signatures", MINIMAL_PDF);
    assert_eq!(backend.open(3, &plain, None).unwrap().signatures, 0);
    let fixture = backend.open(4, &signed, None).unwrap();
    assert_eq!((fixture.signature_fields, fixture.signatures), (2, 2));
    let info = backend.open(5, &plain, None).unwrap();
    assert_eq!((info.signature_fields, info.signatures), (0, 0));

    // Only empty fields: listed as fields, but the document is not signed (#199).
    let empty = write_temp("sigform-empty", &signature_form(2, 0));
    let info = backend.open(6, &empty, None).unwrap();
    assert_eq!((info.signature_fields, info.signatures), (2, 0));
    // One signed, one empty.
    let mixed = write_temp("sigform-mixed", &signature_form(2, 1));
    let info = backend.open(7, &mixed, None).unwrap();
    assert_eq!((info.signature_fields, info.signatures), (2, 1));
}

/// Needs `pdfium.dll` (skipped without it): PDFium reads what #19 writes - the passwords of an
/// AES-256 file (also with diacritics), restrictions without a password (annotations forbidden), and a file without
/// security after Remove.
#[test]
fn pdfium_reads_the_security_that_was_set() {
    use crate::pdf::edit::{NewSecurity, Security, SecurityChange, clean_with};
    use lopdf::{Document, Permissions, dictionary};
    let _engine = lock_engine();
    let mut backend = match PdfiumBackend::load() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("skipped, no PDFium: {e}");
            return;
        }
    };
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
    });
    doc.objects.insert(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }.into(),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", root);
    let mut plain = Vec::new();
    doc.save_to(&mut plain).unwrap();
    let security = |current: &str, new: Option<(&str, &str, Permissions)>| {
        Security::Change(SecurityChange {
            current_owner: current.into(),
            new: new.map(|(open, owner, permissions)| NewSecurity {
                open: open.into(),
                owner: owner.into(),
                permissions,
            }),
        })
    };
    let make = |name: &str, bytes: &[u8]| {
        let path = TempPdf::new(name);
        std::fs::write(&path, bytes).unwrap();
        path
    };
    // Passwords to open.
    let locked = clean_with(
        &plain,
        None,
        None,
        &security("", Some(("heslo-ščť", "majiteľ", Permissions::all()))),
    )
    .unwrap()
    .bytes;
    let path = make("sec-locked", &locked);
    assert_eq!(
        backend.open(1, &path, None).unwrap_err(),
        PdfError::Password
    );
    assert_eq!(
        backend.open(2, &path, Some("zle")).unwrap_err(),
        PdfError::Password
    );
    assert_eq!(
        backend
            .open(3, &path, Some("heslo-ščť"))
            .unwrap()
            .pages
            .len(),
        1
    );
    assert_eq!(
        backend.open(4, &path, Some("majiteľ")).unwrap().pages.len(),
        1
    );
    // Restrictions only: opens without a password, copying is forbidden.
    let restricted = clean_with(
        &plain,
        None,
        None,
        &security(
            "",
            Some(("", "majitel", Permissions::all() - Permissions::ANNOTABLE)),
        ),
    )
    .unwrap()
    .bytes;
    let path = make("sec-restricted", &restricted);
    backend.open(5, &path, None).unwrap();
    let permissions = backend.engine.docs.get(&5).unwrap().permissions();
    assert!(!permissions.annotation_bit());
    assert!(permissions.assemble_bit());
    // Remove: no password, no restriction.
    let opened = clean_with(&restricted, None, None, &security("majitel", None))
        .unwrap()
        .bytes;
    let path = make("sec-removed", &opened);
    backend.open(6, &path, None).unwrap();
    let permissions = backend.engine.docs.get(&6).unwrap().permissions();
    assert!(permissions.annotation_bit());
    // Printing and copying (#81), also with AES-256: allowed by default, forbidden when
    // switched off, everything allowed again with the owner password.
    let no_print_copy = clean_with(
        &plain,
        None,
        None,
        &security(
            "",
            Some((
                "",
                "majitel",
                Permissions::all() - Permissions::PRINTABLE - Permissions::COPYABLE,
            )),
        ),
    )
    .unwrap()
    .bytes;
    let path = make("sec-no-print", &no_print_copy);
    let info = backend.open(7, &path, None).unwrap();
    assert!(!info.may_print && !info.may_copy);
    let info = backend.open(8, &path, Some("majitel")).unwrap();
    assert!(info.may_print && info.may_copy);
    let info = backend.open(9, &make("sec-plain", &plain), None).unwrap();
    assert!(info.may_print && info.may_copy);
}

/// Needs `pdfium.dll` (skipped without it): no password and a wrong one are reported as
/// `PdfError::Password`, the right one (user or owner) opens the file.
#[test]
fn encrypted_file_needs_its_password() {
    let _engine = lock_engine();
    let path = write_temp("enc", ENCRYPTED_PDF);
    let mut backend = match PdfiumBackend::load() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("skipped, no PDFium: {e}");
            return;
        }
    };
    assert_eq!(
        backend.open(1, &path, None).unwrap_err(),
        PdfError::Password
    );
    assert_eq!(
        backend.open(2, &path, Some("wrong")).unwrap_err(),
        PdfError::Password
    );
    assert_eq!(
        backend.open(3, &path, Some("secret")).unwrap().pages.len(),
        1
    );
    assert_eq!(
        backend.open(4, &path, Some("owner")).unwrap().pages.len(),
        1
    );
}

#[test]
fn open_and_render_a_minimal_file() {
    let _engine = lock_engine();
    let path = write_temp("test", MINIMAL_PDF);
    let mut backend = match PdfiumBackend::load() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("skipped, no PDFium: {e}");
            return;
        }
    };
    let info = backend.open(1, &path, None).unwrap();
    assert_eq!(info.pages.len(), 2);
    assert_eq!(
        info.pages[0],
        PageSize {
            width: 200.0,
            height: 100.0
        }
    );
    let whole = |doc, page, w, h| RenderSpec {
        doc,
        page,
        width: w,
        height: h,
        tile: Tile { x: 0, y: 0, w, h },
        dark: Default::default(),
        revision: 0,
        turn: crate::pageview::Turn::R0,
    };
    let bmp = backend.render(&whole(1, 0, 200, 100)).unwrap();
    assert_eq!((bmp.width, bmp.height), (200, 100));
    let px = |x: usize, y: usize| &bmp.rgba[(y * 200 + x) * 4..(y * 200 + x) * 4 + 4];
    assert_eq!(
        px(50, 50),
        [255, 0, 0, 255],
        "left half is red (RGBA order)"
    );
    assert_eq!(px(150, 50), [255, 255, 255, 255], "right half is white");
    // Night reading: white paper turns black, the red stays red.
    let night = backend
        .render(&RenderSpec {
            dark: Dark::Invert,
            ..whole(1, 0, 200, 100)
        })
        .unwrap();
    assert_eq!(&night.rgba[(50 * 200 + 50) * 4..][..4], [255, 0, 0, 255]);
    assert_eq!(&night.rgba[(50 * 200 + 150) * 4..][..4], [0, 0, 0, 255]);
    // The size is exactly what was asked for (the aspect ratio is not kept) ...
    let squashed = backend.render(&whole(1, 0, 200, 200)).unwrap();
    assert_eq!((squashed.width, squashed.height), (200, 200));
    // ... a tile is the same part of the picture as in the whole page ...
    let tile = Tile {
        x: 80,
        y: 10,
        w: 50,
        h: 40,
    };
    let part = backend
        .render(&RenderSpec {
            tile,
            ..whole(1, 0, 200, 100)
        })
        .unwrap();
    assert_eq!((part.width, part.height), (50, 40));
    for y in 0..40usize {
        for x in 0..50usize {
            assert_eq!(
                part.rgba[(y * 50 + x) * 4..(y * 50 + x) * 4 + 4],
                bmp.rgba[((y + 10) * 200 + x + 80) * 4..((y + 10) * 200 + x + 80) * 4 + 4],
                "tile pixel ({x}, {y})"
            );
        }
    }
    // ... a tile outside the page is refused ...
    let outside = Tile {
        x: 180,
        y: 0,
        w: 50,
        h: 40,
    };
    assert!(
        backend
            .render(&RenderSpec {
                tile: outside,
                ..whole(1, 0, 200, 100)
            })
            .is_err()
    );
    // ... and a rotated page reports its size after the rotation.
    assert_eq!(
        info.pages[1],
        PageSize {
            width: 100.0,
            height: 200.0
        }
    );
    assert_eq!(
        backend.render(&whole(1, 5, 10, 10)),
        Err(PdfError::NoSuchTarget)
    );
    backend.close(1);
    assert_eq!(
        backend.render(&whole(1, 0, 10, 10)),
        Err(PdfError::NoSuchTarget)
    );
}

/// Two pages; "Chapter 1" (page 1, with the section "Section" on page 2) and "Chapter 2"
/// (page 2, given by a go-to action instead of a destination).
const OUTLINE_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R/Outlines 6 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
6 0 obj<</Type/Outlines/First 7 0 R/Last 8 0 R/Count 3>>endobj
7 0 obj<</Title(Chapter 1)/Parent 6 0 R/Next 8 0 R/First 9 0 R/Last 9 0 R/Count 1/Dest[3 0 R/Fit]>>endobj
8 0 obj<</Title(Chapter 2)/Parent 6 0 R/Prev 7 0 R/A<</S/GoTo/D[5 0 R/Fit]>>>>endobj
9 0 obj<</Title(Section)/Parent 7 0 R/Dest[5 0 R/Fit]>>endobj
trailer<</Root 1 0 R/Size 10>>
%%EOF
";

/// The same, but the first chapter is its own next sibling (a cycle).
fn cyclic_outline_pdf() -> String {
    OUTLINE_PDF.replace("/Next 8 0 R/First", "/Next 7 0 R/First")
}

/// A file of a test in the temporary folder, removed when it goes out of scope, so a failing
/// test leaves nothing behind either. Declare it **before** the backend: locals are dropped
/// in reverse order, so the documents are closed by then.
pub(super) struct TempPdf(PathBuf);

impl TempPdf {
    /// The path only; the test (or the code under test) creates the file.
    pub(super) fn new(name: &str) -> Self {
        let file = format!("mmpdfedit-{name}-{}.pdf", std::process::id());
        let path = std::env::temp_dir().join(file);
        let _ = std::fs::remove_file(&path);
        Self(path)
    }
}

impl std::ops::Deref for TempPdf {
    type Target = std::path::Path;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<std::path::Path> for TempPdf {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempPdf {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(super) fn write_temp(name: &str, text: &str) -> TempPdf {
    let path = TempPdf::new(name);
    std::fs::write(&path, text).unwrap();
    path
}

/// Needs `pdfium.dll` (skipped without it): the outline tree with pages, a document without an
/// outline, and a damaged outline with a cycle that must end.
#[test]
fn reads_the_outline() {
    let _engine = lock_engine();
    let path = write_temp("outline", OUTLINE_PDF);
    let plain = write_temp("plain", MINIMAL_PDF);
    let cyclic = write_temp("cyclic", &cyclic_outline_pdf());
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return;
    };
    backend.open(1, &path, None).unwrap();
    let outline = backend.outline(1).unwrap();
    let shape: Vec<(&str, Option<usize>, usize)> = outline
        .iter()
        .map(|i| (i.title.as_str(), i.page, i.children.len()))
        .collect();
    assert_eq!(
        shape,
        vec![("Chapter 1", Some(0), 1), ("Chapter 2", Some(1), 0)]
    );
    assert_eq!(outline[0].children[0].title, "Section");
    assert_eq!(outline[0].children[0].page, Some(1));
    assert_eq!(backend.outline(77), Err(PdfError::NoSuchTarget));

    backend.open(2, &plain, None).unwrap();
    assert_eq!(backend.outline(2).unwrap(), vec![]);

    backend.open(3, &cyclic, None).unwrap();
    assert!(backend.outline(3).unwrap().len() <= crate::pdf::MAX_OUTLINE_ITEMS);
}
/// Two pages with "Hello world" at (60, 100) on a MediaBox that does not start at 0, 0; the
/// second one rotated by 90 degrees.
fn text_pdf() -> String {
    let content = "BT /F1 20 Tf 60 100 Td (Hello world) Tj ET";
    let font = "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>";
    format!(
        "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[50 50 250 150]/Resources<</Font<</F1 {font}>>>>/Contents 4 0 R>>endobj
4 0 obj<</Length {}>>stream
{content}
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[50 50 250 150]/Rotate 90/Resources<</Font<</F1 {font}>>>>/Contents 4 0 R>>endobj
trailer<</Root 1 0 R/Size 6>>
%%EOF
",
        content.len()
    )
}

/// Needs `pdfium.dll` (skipped without it): the boxes of the characters are in the space of
/// the rotated page (top left, y down), also with a page box that does not start at 0, 0.
#[test]
fn page_text_boxes_follow_rotation_and_page_box() {
    let _engine = lock_engine();
    let path = write_temp("text", &text_pdf());
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return;
    };
    backend.open(1, &path, None).unwrap();
    let upright = backend.page_text(1, 0).unwrap();
    let text: String = upright.chars.iter().map(|c| c.ch).collect();
    assert!(text.starts_with("Hello world"), "{text:?}");
    assert_eq!(
        crate::pdf::text::find(&upright, "WORLD", Default::default()).len(),
        1
    );
    // "H": left edge 10 pt from the page edge, the baseline 50 pt from the top.
    let h = upright.chars[0].rect;
    assert!((h.x0 - 10.0).abs() < 2.0, "{h:?}");
    assert!(h.y0 > 25.0 && h.y1 < 58.0 && h.y1 > 45.0, "{h:?}");
    // The same page turned by 90 degrees clockwise: (x, y) becomes (100 - y, x).
    let turned = backend.page_text(1, 1).unwrap();
    let r = turned.chars[0].rect;
    assert!(
        (r.y0 - h.x0).abs() < 2.0 && (r.y1 - r.y0 - (h.x1 - h.x0)).abs() < 2.0,
        "{r:?}"
    );
    assert!(
        (r.x0 - (100.0 - h.y1)).abs() < 2.0 && (r.x1 - (100.0 - h.y0)).abs() < 2.0,
        "{r:?}"
    );
    assert_eq!(backend.page_text(1, 9), Err(PdfError::NoSuchTarget));
}

/// Needs `pdfium.dll` (skipped without it): what the search relies on for a word divided at
/// a line end.
#[test]
fn a_hyphen_at_a_line_end_is_reported_as_a_marker() {
    let _engine = lock_engine();
    let content = "BT /F1 20 Tf 60 150 Td (We concate-) Tj 0 -24 Td (nate a well-) Tj \
                       0 -24 Td (known fact.) Tj ET";
    let pdf = format!(
        "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 200]/Resources<</Font<</F1 \
<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>/Contents 4 0 R>>endobj
4 0 obj<</Length {}>>stream
{content}
endstream
endobj
trailer<</Root 1 0 R/Size 5>>
%%EOF
",
        content.len()
    );
    let path = write_temp("hyphen", &pdf);
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return;
    };
    backend.open(1, &path, None).unwrap();
    let page = backend.page_text(1, 0).unwrap();
    let text: String = page.chars.iter().map(|c| c.ch).collect();
    assert_eq!(text, "We concate\u{2}nate a well\u{2}known fact.");
    assert_eq!(
        page.text_between(0, usize::MAX),
        "We concate-\r\nnate a well-\r\nknown fact."
    );
    for query in ["concatenate", "well-known"] {
        let hits = crate::pdf::text::find(&page, query, Default::default());
        assert_eq!(hits.len(), 1, "{query}");
        let bars = page.line_rects(hits[0].start, hits[0].start + hits[0].len - 1);
        assert_eq!(bars.len(), 2, "{query}: highlighted on both lines");
    }
}
