//! Tests of printing through the PDFium backend (Windows).

use super::tests::{MINIMAL_PDF, TempPdf, write_temp};
use super::*;
use crate::pdf::Tile;
#[cfg(windows)]
use crate::print::layout::Side;

/// The whole print path into a file through the "Microsoft Print to PDF" driver: two pages in,
/// two pages out, the red half of the page really drawn. Needs `pdfium.dll` and that driver
/// (a Windows feature); skipped where either is missing.
#[cfg(windows)]
#[test]
fn prints_into_a_pdf_through_the_print_driver() {
    use crate::print::{PrintSettings, Scaling};
    const DRIVER: &str = "Microsoft Print to PDF";
    let _engine = lock_engine();
    let path = write_temp("print-in", MINIMAL_PDF);
    let out = TempPdf::new("print-out");
    let aborted = TempPdf::new("print-abort");
    let mut backend = match PdfiumBackend::load() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("skipped, no PDFium: {e}");
            return;
        }
    };
    if !crate::pdf::winprint::list_printers()
        .iter()
        .any(|p| p == DRIVER)
    {
        eprintln!("skipped, no {DRIVER}");
        return;
    }
    backend.open(1, &path, None).unwrap();
    let settings = PrintSettings {
        printer: DRIVER.into(),
        devmode: Vec::new(),
        scaling: Scaling::Fit,
        sheet: Default::default(),
        annotations: true,
        auto_rotate: true,
        grey: false,
        ask_sides: false,
        job_name: "MM PdfEdit test".into(),
        output: Some(out.to_path_buf()),
    };
    backend.print_start_threaded(7, 1, &settings).unwrap();
    backend.print_side(7, &Side::single(Some(0))).unwrap();
    backend.print_side(7, &Side::single(Some(1))).unwrap();
    backend.print_end(7).unwrap();
    assert!(backend.engine.prints.is_empty());
    let info = backend.open(2, &out, None).unwrap();
    assert_eq!(info.pages.len(), 2);
    let (w, h) = (
        info.pages[0].width as u32 / 4,
        info.pages[0].height as u32 / 4,
    );
    let spec = RenderSpec {
        doc: 2,
        page: 0,
        width: w,
        height: h,
        tile: Tile { x: 0, y: 0, w, h },
        dark: Default::default(),
        revision: 0,
        turn: crate::pageview::Turn::R0,
    };
    let bitmap = backend.render(&spec).unwrap();
    let red = bitmap
        .rgba
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] < 80 && p[2] < 80)
        .count();
    assert!(
        red > 100,
        "the red half of the page was not printed ({red} red pixels)"
    );
    // An aborted job leaves nothing behind and no file.
    let settings = PrintSettings {
        output: Some(aborted.to_path_buf()),
        ..settings
    };
    backend.print_start_threaded(8, 1, &settings).unwrap();
    backend.print_side(8, &Side::single(Some(0))).unwrap();
    backend.print_abort(8);
    assert!(backend.engine.prints.is_empty());
}

/// A form field prints with and without "Print annotations" (#41); a comment only with it. A
/// black text field and a yellow highlight are printed through "Microsoft Print to PDF" and the
/// result is looked at. Skipped without the driver or `pdfium.dll`.
#[cfg(windows)]
#[test]
fn form_fields_print_without_the_comments() {
    use crate::print::{PrintSettings, Scaling};
    const DRIVER: &str = "Microsoft Print to PDF";
    const FORM: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[5 0 R]>>>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Annots[5 0 R 7 0 R]>>endobj
5 0 obj<</Type/Annot/Subtype/Widget/FT/Tx/T(a)/V(x)/F 4/Rect[10 10 90 90]/AP<</N 6 0 R>>>>endobj
6 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 80 80]/Length 24>>stream
0 0 0 rg 0 0 80 80 re f
endstream
endobj
7 0 obj<</Type/Annot/Subtype/Highlight/F 4/Rect[110 10 190 90]/QuadPoints[110 90 190 90 110 10 190 10]/C[1 1 0]/AP<</N 8 0 R>>>>endobj
8 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 80 80]/Length 24>>stream
1 1 0 rg 0 0 80 80 re f
endstream
endobj
trailer<</Root 1 0 R/Size 9>>
";
    let _engine = lock_engine();
    let path = write_temp("print-form-in", FORM);
    let Ok(mut backend) = PdfiumBackend::load() else {
        return;
    };
    if !crate::pdf::winprint::list_printers()
        .iter()
        .any(|p| p == DRIVER)
    {
        eprintln!("skipped, no {DRIVER}");
        return;
    }
    backend.open(1, &path, None).unwrap();
    for (annotations, comment) in [(true, true), (false, false)] {
        let out = TempPdf::new(&format!("print-form-out-{annotations}"));
        let settings = PrintSettings {
            printer: DRIVER.into(),
            devmode: Vec::new(),
            scaling: Scaling::Fit,
            sheet: Default::default(),
            annotations,
            auto_rotate: true,
            grey: false,
            ask_sides: false,
            job_name: "MM PdfEdit test".into(),
            output: Some(out.to_path_buf()),
        };
        backend.print_start_threaded(9, 1, &settings).unwrap();
        backend.print_side(9, &Side::single(Some(0))).unwrap();
        backend.print_end(9).unwrap();
        assert!(backend.engine.print_copies.is_empty());
        let info = backend.open(2, &out, None).unwrap();
        let (w, h) = (
            info.pages[0].width as u32 / 4,
            info.pages[0].height as u32 / 4,
        );
        let spec = RenderSpec {
            doc: 2,
            page: 0,
            width: w,
            height: h,
            tile: Tile { x: 0, y: 0, w, h },
            dark: Default::default(),
            revision: 0,
            turn: crate::pageview::Turn::R0,
        };
        let bitmap = backend.render(&spec).unwrap();
        let count =
            |keep: &dyn Fn(&[u8]) -> bool| bitmap.rgba.chunks(4).filter(|p| keep(p)).count();
        let black = count(&|p| p[0] < 60 && p[1] < 60 && p[2] < 60);
        let yellow = count(&|p| p[0] > 200 && p[1] > 200 && p[2] < 80);
        assert!(black > 100, "annotations {annotations}: no field ({black})");
        assert_eq!(
            yellow > 100,
            comment,
            "annotations {annotations}: {yellow} yellow"
        );
        backend.close(2);
    }
}

/// The `DEVMODE` path: the driver's defaults are changed to landscape (`dmOrientation`), sent
/// back through the driver (the `DM_IN_BUFFER` round trip of the property box, without the
/// box) and used for the device context; the printed page is wider than high although the
/// source page is portrait and scaling is "actual size". Skipped without the driver / PDFium.
#[cfg(windows)]
#[test]
fn prints_with_a_devmode_from_the_driver() {
    use crate::print::{PrintSettings, Scaling};
    const DRIVER: &str = "Microsoft Print to PDF";
    let _engine = lock_engine();
    let path = write_temp("print-devmode-in", MINIMAL_PDF);
    let out = TempPdf::new("print-devmode");
    let Ok(mut backend) = PdfiumBackend::load() else {
        return;
    };
    if !crate::pdf::winprint::list_printers()
        .iter()
        .any(|p| p == DRIVER)
    {
        return;
    }
    let defaults = crate::pdf::winprint::printer_properties(DRIVER, &[], false)
        .expect("the driver returns its default DEVMODE");
    let mut devmode = defaults.clone();
    // DEVMODEW: dmFields (u32) at 72, dmOrientation (i16) at 76; DM_ORIENTATION = 1.
    devmode[72] |= 1;
    devmode[76..78].copy_from_slice(&2i16.to_le_bytes());
    let devmode = crate::pdf::winprint::printer_properties(DRIVER, &devmode, false)
        .expect("the driver accepts the changed DEVMODE");
    assert_eq!(i16::from_le_bytes([devmode[76], devmode[77]]), 2);
    backend.open(1, &path, None).unwrap();
    let settings = PrintSettings {
        printer: DRIVER.into(),
        devmode,
        scaling: Scaling::Actual,
        sheet: Default::default(),
        annotations: true,
        auto_rotate: false,
        grey: false,
        ask_sides: false,
        job_name: "MM PdfEdit devmode test".into(),
        output: Some(out.to_path_buf()),
    };
    backend.print_start_threaded(9, 1, &settings).unwrap();
    // Page 2 of the sample file is the landscape page turned by 90 degrees: portrait.
    backend.print_side(9, &Side::single(Some(1))).unwrap();
    backend.print_end(9).unwrap();
    let info = backend.open(2, &out, None).unwrap();
    let page = info.pages[0];
    assert!(
        page.width > page.height,
        "landscape was not applied: {page:?}"
    );
}

/// A document that is only in memory prints like one from a file (#136: the comment summary is
/// made in memory and printed from there). Three pages of a summary go through "Microsoft Print
/// to PDF" into a temp file; closing the document ends what belongs to it. Skipped without the
/// driver or `pdfium.dll`.
#[cfg(windows)]
#[test]
fn a_document_in_memory_prints_through_the_print_driver() {
    use crate::pdf::xfdf::{Entry, Labels};
    use crate::print::{PrintSettings, Scaling};
    use crate::summary_pdf::{Words, fallback_font, from_entries};
    const DRIVER: &str = "Microsoft Print to PDF";
    let _engine = lock_engine();
    let out = TempPdf::new("print-memory-out");
    let Ok(mut backend) = PdfiumBackend::load() else {
        return;
    };
    if !crate::pdf::winprint::list_printers()
        .iter()
        .any(|p| p == DRIVER)
    {
        eprintln!("skipped, no {DRIVER}");
        return;
    }
    let labels = Labels {
        title: "Comments".into(),
        page: "Page".into(),
        word: str::to_owned,
    };
    let words = Words {
        labels: &labels,
        document: "a.pdf",
        footer: |page, pages| format!("{page} / {pages}"),
    };
    let text = (0..150)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let entries = [Entry {
        page: 0,
        kind: "text",
        author: "Ján".into(),
        text,
        state_only: false,
        reply: false,
    }];
    let made = from_entries(&entries, &words, &fallback_font().unwrap()).unwrap();
    assert!(made.pages >= 3);
    let id = 1 << 48;
    let pages = backend
        .open_memory(id, &std::sync::Arc::new(made.bytes), None)
        .unwrap();
    assert_eq!(pages, made.pages);
    let settings = PrintSettings {
        printer: DRIVER.into(),
        devmode: Vec::new(),
        scaling: Scaling::Fit,
        sheet: Default::default(),
        annotations: false,
        auto_rotate: true,
        grey: false,
        ask_sides: false,
        job_name: "MM PdfEdit test".into(),
        output: Some(out.to_path_buf()),
    };
    backend.print_start_threaded(11, id, &settings).unwrap();
    for page in 0..pages {
        backend.print_side(11, &Side::single(Some(page))).unwrap();
    }
    backend.print_end(11).unwrap();
    assert!(backend.engine.prints.is_empty());
    let info = backend.open(2, &out, None).unwrap();
    assert_eq!(info.pages.len(), pages);
    // A job that is running when the document is closed is dropped with it.
    let closed = TempPdf::new("print-memory-closed");
    let settings = PrintSettings {
        output: Some(closed.to_path_buf()),
        ..settings
    };
    backend.print_start_threaded(12, id, &settings).unwrap();
    backend.close(id);
    assert!(backend.engine.prints.is_empty());
}

/// What can be coloured on a page, one kind per cell of 100 x 100 points, three in a row.
#[cfg(windows)]
const COLOURED: [(&str, &str); 12] = [
    ("fill", "1 0 0 rg 5 5 40 40 re f"),
    ("line", "0 0 1 RG 30 w 5 25 m 45 25 l S"),
    ("text", "1 0 0 rg BT /F 60 Tf 15 3 Td (I) Tj ET"),
    ("image", "40 0 0 40 5 5 cm /I Do"),
    ("jpeg", "40 0 0 40 5 5 cm /J Do"),
    ("indexed image", "40 0 0 40 5 5 cm /X Do"),
    ("shading", "5 5 40 40 re W n /H sh"),
    ("pattern", "/Pattern cs /P scn 5 5 40 40 re f"),
    ("cmyk", "0 1 1 0 k 5 5 40 40 re f"),
    ("image mask", "0 0 1 rg 40 0 0 40 5 5 cm /M Do"),
    ("soft mask", "40 0 0 40 5 5 cm /S Do"),
    // The comment of the page is here.
    ("comment", ""),
];

/// Objects that make PDFium print the whole page in another way: through a bitmap.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq)]
enum With {
    Nothing,
    Masks,
    Blending,
}

/// A page with all of [`COLOURED`], the two masks only with [`With::Masks`].
#[cfg(windows)]
fn coloured_page(with: With) -> Vec<u8> {
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 95)
        .encode(
            &[220, 20, 20].repeat(256),
            16,
            16,
            jpeg_encoder::ColorType::Rgb,
        )
        .unwrap();
    let image = |extra: &str| {
        format!("/Type/XObject/Subtype/Image/Width 16/Height 16/BitsPerComponent 8{extra}")
    };
    let mut content = String::new();
    for (n, (kind, what)) in COLOURED.iter().enumerate() {
        if !kind.ends_with(" mask") || with == With::Masks {
            let (x, y) = (n % 3 * 100, n / 3 * 100);
            content += &format!("q 2 0 0 2 {x} {y} cm {what} Q\n");
        }
    }
    if with == With::Blending {
        content += "q /G gs 0 1 0 rg 0 0 300 4 re f Q\n";
    }
    let stream = |dict: &str, data: &[u8]| {
        let mut out = format!("<<{dict}/Length {}>>stream\n", data.len()).into_bytes();
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream");
        out
    };
    let objects: Vec<Vec<u8>> = vec![
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 400]/Contents 4 0 R/Annots[13 0 R]/Resources<<\
          /Font<</F<</Type/Font/Subtype/Type1/BaseFont/Helvetica-Bold>>>>\
          /XObject<</I 5 0 R/J 6 0 R/X 7 0 R/M 8 0 R/S 9 0 R>>\
          /ExtGState<</G<</ca 0.5/BM/Multiply>>>>\
          /Shading<</H 11 0 R>>/Pattern<</P 12 0 R>>>>>>"
            .to_vec(),
        stream("", content.as_bytes()),
        stream(
            &image("/ColorSpace/DeviceRGB"),
            &[20, 20, 220].repeat(256),
        ),
        stream(&image("/ColorSpace/DeviceRGB/Filter/DCTDecode"), &jpeg),
        stream(
            &image("/ColorSpace[/Indexed/DeviceRGB 1<DC1414000000>]"),
            &[0; 256],
        ),
        stream(
            "/Type/XObject/Subtype/Image/ImageMask true/Width 8/Height 8/BitsPerComponent 1",
            &[0; 8],
        ),
        stream(
            &image("/ColorSpace/DeviceRGB/SMask 10 0 R"),
            &[220, 20, 20].repeat(256),
        ),
        stream(&image("/ColorSpace/DeviceGray"), &[200; 256]),
        b"<</ShadingType 2/ColorSpace/DeviceRGB/Coords[0 0 50 0]/Extend[true true]\
          /Function<</FunctionType 2/Domain[0 1]/C0[1 0 0]/C1[0 0 1]/N 1>>>>"
            .to_vec(),
        stream(
            "/Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 8 8]/XStep 8/YStep 8\
             /Resources<<>>",
            b"1 0 0 rg 0 0 7 7 re f",
        ),
        b"<</Type/Annot/Subtype/Highlight/F 4/Rect[210 310 290 390]/C[1 1 0]\
          /QuadPoints[210 390 290 390 210 310 290 310]/AP<</N 14 0 R>>>>"
            .to_vec(),
        stream(
            "/Type/XObject/Subtype/Form/BBox[0 0 40 40]",
            b"1 1 0 rg 0 0 40 40 re f",
        ),
    ];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    for (n, object) in objects.iter().enumerate() {
        pdf.extend_from_slice(format!("{} 0 obj\n", n + 1).as_bytes());
        pdf.extend_from_slice(object);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    pdf.extend_from_slice(b"trailer<</Root 1 0 R/Size 15>>\n");
    pdf
}

/// Black and white (#253): the driver is told nothing (an empty `DEVMODE`, as if it ignored
/// `dmColor`), PDFium alone draws every kind of content without colour; without `grey` each of
/// them has its colour. Skipped without the driver or `pdfium.dll`.
#[cfg(windows)]
#[test]
fn black_and_white_prints_no_colour() {
    use crate::print::{PrintSettings, Scaling};
    const DRIVER: &str = "Microsoft Print to PDF";
    let _engine = lock_engine();
    let Ok(mut backend) = PdfiumBackend::load() else {
        return;
    };
    if !crate::pdf::winprint::list_printers()
        .iter()
        .any(|p| p == DRIVER)
    {
        eprintln!("skipped, no {DRIVER}");
        return;
    }
    for with in [With::Nothing, With::Masks, With::Blending] {
        let path = TempPdf::new("print-grey-in");
        std::fs::write(&path, coloured_page(with)).unwrap();
        backend.open(1, &path, None).unwrap();
        for grey in [false, true] {
            let out = TempPdf::new("print-grey-out");
            let settings = PrintSettings {
                printer: DRIVER.into(),
                devmode: Vec::new(),
                scaling: Scaling::Fit,
                sheet: Default::default(),
                annotations: true,
                auto_rotate: true,
                grey,
                ask_sides: false,
                job_name: "MM PdfEdit test".into(),
                output: Some(out.to_path_buf()),
            };
            backend.print_start_threaded(9, 1, &settings).unwrap();
            backend.print_side(9, &Side::single(Some(0))).unwrap();
            backend.print_end(9).unwrap();
            let page = backend.open(2, &out, None).unwrap().pages[0];
            let (w, h) = (page.width as u32, page.height as u32);
            let bitmap = backend
                .render(&RenderSpec {
                    doc: 2,
                    page: 0,
                    width: w,
                    height: h,
                    tile: Tile { x: 0, y: 0, w, h },
                    dark: Default::default(),
                    revision: 0,
                    turn: crate::pageview::Turn::R0,
                })
                .unwrap();
            let colour = |p: &[u8]| p[..3].iter().max().unwrap() - p[..3].iter().min().unwrap();
            if grey {
                let most = bitmap.rgba.chunks(4).map(colour).max().unwrap();
                assert!(most < 8, "{with:?}: colour is left ({most})");
            }
            // The page is centred on the paper and fills its width or height.
            let scale = (w as f32 / 300.0).min(h as f32 / 400.0);
            let corner = |size: u32, page: f32| (size as f32 - page * scale) / 2.0;
            for (n, (kind, _)) in COLOURED.iter().enumerate() {
                if kind.ends_with(" mask") && with != With::Masks {
                    continue;
                }
                // The middle of the cell; the rows go up from the bottom of the page.
                let x = corner(w, 300.0) + (n % 3 * 100 + 50) as f32 * scale;
                let y = corner(h, 400.0) + (400 - n / 3 * 100 - 50) as f32 * scale;
                let at = (y as usize * w as usize + x as usize) * 4;
                let pixel = &bitmap.rgba[at..at + 4];
                assert!(
                    pixel.iter().any(|v| *v < 235),
                    "{with:?}, grey {grey}: no {kind} {pixel:?}"
                );
                let expected = if grey { 0..8 } else { 100..255 + 1 };
                assert!(
                    expected.contains(&i32::from(colour(pixel))),
                    "{with:?}, grey {grey}: {kind} {pixel:?}"
                );
            }
            backend.close(2);
        }
        backend.close(1);
    }
}

/// A blank side is a page of its own without anything on it, and the start of a job tells how
/// many sides are printed: this driver prints on one, also when the settings ask for two (#253).
/// Skipped without the driver or `pdfium.dll`.
#[cfg(windows)]
#[test]
fn a_blank_side_is_an_empty_page() {
    use crate::print::devmode::{self, Sides};
    use crate::print::{PrintSettings, Scaling};
    const DRIVER: &str = "Microsoft Print to PDF";
    let _engine = lock_engine();
    let Ok(mut backend) = PdfiumBackend::load() else {
        return;
    };
    if !crate::pdf::winprint::list_printers()
        .iter()
        .any(|p| p == DRIVER)
    {
        eprintln!("skipped, no {DRIVER}");
        return;
    }
    let support = crate::pdf::winprint::printer_support(DRIVER);
    assert_eq!((support.duplex, support.color), (Some(false), Some(true)));
    assert!(devmode::can_change(&support.defaults));
    let mut devmode = support.defaults;
    assert!(devmode::set_sides(&mut devmode, Sides::LongEdge));
    let path = write_temp("print-blank-in", MINIMAL_PDF);
    backend.open(1, &path, None).unwrap();
    for devmode in [devmode, Vec::new()] {
        let out = TempPdf::new("print-blank-out");
        let settings = PrintSettings {
            printer: DRIVER.into(),
            devmode,
            scaling: Scaling::Fit,
            sheet: Default::default(),
            annotations: true,
            auto_rotate: true,
            grey: false,
            ask_sides: true,
            job_name: "MM PdfEdit test".into(),
            output: Some(out.to_path_buf()),
        };
        let sides = backend.print_start_threaded(9, 1, &settings).unwrap();
        assert_eq!(sides, Sides::One);
        for page in [Some(0), None, Some(0)] {
            backend.print_side(9, &Side::single(page)).unwrap();
        }
        backend.print_end(9).unwrap();
        let info = backend.open(2, &out, None).unwrap();
        assert_eq!(info.pages.len(), 3);
        let (w, h) = (100, 100);
        let painted: Vec<bool> = (0..3)
            .map(|page| {
                let spec = RenderSpec {
                    doc: 2,
                    page,
                    width: w,
                    height: h,
                    tile: Tile { x: 0, y: 0, w, h },
                    dark: Default::default(),
                    revision: 0,
                    turn: crate::pageview::Turn::R0,
                };
                let bitmap = backend.render(&spec).unwrap();
                bitmap.rgba.iter().any(|v| *v < 250)
            })
            .collect();
        assert_eq!(painted, [true, false, true]);
        backend.close(2);
    }
    // A job that is cancelled after a blank side leaves nothing behind, and a structure shorter
    // than that of the driver is an error before the driver sees it, not a job with the defaults.
    let out = TempPdf::new("print-blank-abort");
    let mut settings = PrintSettings {
        printer: DRIVER.into(),
        devmode: Vec::new(),
        scaling: Scaling::Fit,
        sheet: Default::default(),
        annotations: true,
        auto_rotate: true,
        grey: false,
        ask_sides: false,
        job_name: "MM PdfEdit test".into(),
        output: Some(out.to_path_buf()),
    };
    backend.print_start_threaded(10, 1, &settings).unwrap();
    backend.print_side(10, &Side::single(None)).unwrap();
    backend.print_abort(10);
    assert!(backend.engine.prints.is_empty());
    assert!(backend.print_side(10, &Side::single(None)).is_err());
    settings.devmode = vec![0; 80];
    assert!(backend.print_start_threaded(11, 1, &settings).is_err());
}

/// What is on a page of [`chequered_page`] besides the plain cells.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Extra {
    Nothing,
    ImageMask,
    SoftMask,
    BothMasks,
    Blending,
}

/// The colour of a cell of [`chequered_page`] (column from the left, row from the top).
#[cfg(windows)]
pub(super) fn cell_colour(column: usize, row: usize) -> [u8; 3] {
    [[255, 0, 0], [0, 255, 0], [0, 0, 255]][(column + 2 * row + row / 3) % 3]
}

/// A page full of coloured cells, 8 x 8. With masks the cell in the bottom right corner is an
/// image mask, the one in the top right corner an image with a soft mask.
#[cfg(windows)]
pub(super) fn chequered_page(width: usize, height: usize, extra: Extra) -> Vec<u8> {
    let (w, h) = (width as f32 / 8.0, height as f32 / 8.0);
    let mut content = String::new();
    for row in 0..8 {
        for column in 0..8 {
            let [r, g, b] = cell_colour(column, row).map(|v| v / 255);
            let (x, y) = (column as f32 * w, (7 - row) as f32 * h);
            let what = match (column, row, extra) {
                (7, 7, Extra::ImageMask | Extra::BothMasks) => {
                    format!("{w} 0 0 {h} {x} {y} cm /M Do")
                }
                (7, 0, Extra::SoftMask | Extra::BothMasks) => {
                    format!("{w} 0 0 {h} {x} {y} cm /S Do")
                }
                _ => format!("{x} {y} {w} {h} re f"),
            };
            content += &format!("q {r} {g} {b} rg {what} Q\n");
        }
    }
    if extra == Extra::Blending {
        content += "q /G gs 1 1 1 rg 0 0 5 5 re f Q\n";
    }
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let image = hex(&cell_colour(7, 0).repeat(64));
    format!(
        "%PDF-1.7
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 {width} {height}]/Contents 4 0 R/Resources<<\
/XObject<</M 5 0 R/S 6 0 R>>/ExtGState<</G<</ca 0.5/BM/Multiply>>>>>>>>endobj
4 0 obj<</Length {}>>stream
{content}
endstream endobj
5 0 obj<</Type/XObject/Subtype/Image/ImageMask true/Width 8/Height 8/BitsPerComponent 1\
/Filter/ASCIIHexDecode/Length 17>>stream
0000000000000000>
endstream endobj
6 0 obj<</Type/XObject/Subtype/Image/Width 8/Height 8/BitsPerComponent 8/ColorSpace/DeviceRGB\
/SMask 7 0 R/Filter/ASCIIHexDecode/Length {}>>stream
{image}>
endstream endobj
7 0 obj<</Type/XObject/Subtype/Image/Width 8/Height 8/BitsPerComponent 8/ColorSpace/DeviceGray\
/Filter/ASCIIHexDecode/Length 129>>stream
{}>
endstream endobj
trailer<</Root 1 0 R/Size 8>>
",
        content.len(),
        image.len() + 1,
        "ff".repeat(64),
    )
    .into_bytes()
}

/// A page that does not start in the corner of the paper is printed whole, whatever is on it
/// (#257: with an image mask PDFium cut off the right and the bottom part). The page is looked at
/// after another page and a blank side too. Skipped without the driver or `pdfium.dll`.
#[cfg(windows)]
fn check_printed_whole(
    (width, height): (usize, usize),
    scaling: crate::print::Scaling,
    turned: bool,
) {
    use crate::print::{PrintSettings, Scaling};
    const DRIVER: &str = "Microsoft Print to PDF";
    let _engine = lock_engine();
    let Ok(mut backend) = PdfiumBackend::load() else {
        return;
    };
    if !crate::pdf::winprint::list_printers()
        .iter()
        .any(|p| p == DRIVER)
    {
        eprintln!("skipped, no {DRIVER}");
        return;
    }
    let mut wrong = Vec::new();
    for extra in [
        Extra::Nothing,
        Extra::ImageMask,
        Extra::SoftMask,
        Extra::BothMasks,
        Extra::Blending,
    ] {
        let case = format!("{width} x {height}, {scaling:?}, turned {turned}, {extra:?}");
        let path = TempPdf::new("print-centred-in");
        std::fs::write(&path, chequered_page(width, height, extra)).unwrap();
        backend.open(1, &path, None).unwrap();
        let out = TempPdf::new("print-centred-out");
        let settings = PrintSettings {
            printer: DRIVER.into(),
            devmode: Vec::new(),
            scaling,
            sheet: Default::default(),
            annotations: true,
            auto_rotate: turned,
            grey: false,
            ask_sides: false,
            job_name: "MM PdfEdit test".into(),
            output: Some(out.to_path_buf()),
        };
        backend.print_start_threaded(9, 1, &settings).unwrap();
        // The second page shows that the first one and a blank side leave nothing behind.
        for page in [Some(0), None, Some(0)] {
            backend.print_side(9, &Side::single(page)).unwrap();
        }
        backend.print_end(9).unwrap();
        let pages = backend.open(2, &out, None).unwrap().pages;
        assert_eq!(pages.len(), 3, "{case}");
        for page in [0, 2] {
            let (w, h) = (pages[page].width as u32, pages[page].height as u32);
            let bitmap = backend
                .render(&RenderSpec {
                    doc: 2,
                    page,
                    width: w,
                    height: h,
                    tile: Tile { x: 0, y: 0, w, h },
                    dark: Default::default(),
                    revision: 0,
                    turn: crate::pageview::Turn::R0,
                })
                .unwrap();
            let (pw, ph) = (width as f32, height as f32);
            let (shown_w, shown_h) = if turned { (ph, pw) } else { (pw, ph) };
            let fit = (w as f32 / shown_w).min(h as f32 / shown_h);
            let scale = if scaling == Scaling::Fit { fit } else { 1.0 };
            let mut missing = Vec::new();
            for row in 0..8 {
                for column in 0..8 {
                    // The middle of the cell from the top left corner of the page.
                    let x = (column as f32 + 0.5) * pw / 8.0;
                    let y = (row as f32 + 0.5) * ph / 8.0;
                    let (x, y) = if turned { (ph - y, x) } else { (x, y) };
                    let x = (w as f32 - shown_w * scale) / 2.0 + x * scale;
                    let y = (h as f32 - shown_h * scale) / 2.0 + y * scale;
                    if x < 2.0 || y < 2.0 || x > w as f32 - 3.0 || y > h as f32 - 3.0 {
                        continue;
                    }
                    let at = (y as usize * w as usize + x as usize) * 4;
                    let pixel = &bitmap.rgba[at..at + 3];
                    let near = |(a, b): (&u8, &u8)| a.abs_diff(*b) < 60;
                    if !pixel.iter().zip(&cell_colour(column, row)).all(near) {
                        missing.push((column, row));
                    }
                }
            }
            if !missing.is_empty() {
                wrong.push(format!("{case}, page {page}: {missing:?}"));
            }
        }
        backend.close(2);
        backend.close(1);
    }
    assert!(wrong.is_empty(), "cells are missing:\n{}", wrong.join("\n"));
}

/// A test of its own for every placement, so that they can run side by side in processes.
#[cfg(windows)]
mod printed_whole {
    use super::check_printed_whole;
    use crate::print::Scaling;

    #[test]
    fn on_wider_paper() {
        check_printed_whole((200, 400), Scaling::Fit, false);
    }

    #[test]
    fn on_higher_paper() {
        check_printed_whole((400, 200), Scaling::Fit, false);
    }

    #[test]
    fn turned() {
        check_printed_whole((400, 200), Scaling::Fit, true);
    }

    #[test]
    fn smaller_than_the_paper() {
        check_printed_whole((240, 320), Scaling::Shrink, false);
    }

    #[test]
    fn actual_size() {
        check_printed_whole((240, 320), Scaling::Actual, false);
    }

    #[test]
    fn larger_than_the_paper() {
        check_printed_whole((1000, 1200), Scaling::Actual, false);
    }
}
