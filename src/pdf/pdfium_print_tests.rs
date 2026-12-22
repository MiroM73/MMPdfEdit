//! Tests of printing through the PDFium backend (Windows).

use super::tests::{MINIMAL_PDF, TempPdf, write_temp};
use super::*;
use crate::pdf::Tile;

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
        annotations: true,
        auto_rotate: true,
        job_name: "MM PdfEdit test".into(),
        output: Some(out.to_path_buf()),
    };
    backend.print_start_threaded(7, 1, &settings).unwrap();
    backend.print_page(7, 0).unwrap();
    backend.print_page(7, 1).unwrap();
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
    backend.print_page(8, 0).unwrap();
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
            annotations,
            auto_rotate: true,
            job_name: "MM PdfEdit test".into(),
            output: Some(out.to_path_buf()),
        };
        backend.print_start_threaded(9, 1, &settings).unwrap();
        backend.print_page(9, 0).unwrap();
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
        annotations: true,
        auto_rotate: false,
        job_name: "MM PdfEdit devmode test".into(),
        output: Some(out.to_path_buf()),
    };
    backend.print_start_threaded(9, 1, &settings).unwrap();
    // Page 2 of the sample file is the landscape page turned by 90 degrees: portrait.
    backend.print_page(9, 1).unwrap();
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
        annotations: false,
        auto_rotate: true,
        job_name: "MM PdfEdit test".into(),
        output: Some(out.to_path_buf()),
    };
    backend.print_start_threaded(11, id, &settings).unwrap();
    for page in 0..pages {
        backend.print_page(11, page).unwrap();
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
