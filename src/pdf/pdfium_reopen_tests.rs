//! Tests of the caches, reopening, reading direction, page labels and moving a document.

use super::tests::{MINIMAL_PDF, TempPdf, write_temp};
use super::*;
use crate::pdf::Tile;

/// A scan-like file: `n` pages, each with its own 1700 x 2200 grey picture (run-length coded).
fn scan_pdf(n: usize) -> Vec<u8> {
    let (w, h) = (1700usize, 2200usize);
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    let mut obj = |out: &mut Vec<u8>, body: Vec<u8>| {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", offsets.len()).as_bytes());
        out.extend_from_slice(&body);
        out.extend_from_slice(b"\nendobj\n");
    };
    let kids: String = (0..n).map(|i| format!("{} 0 R ", 3 + i * 3)).collect();
    obj(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    obj(
        &mut out,
        format!("<< /Type /Pages /Kids [{kids}] /Count {n} >>").into_bytes(),
    );
    for i in 0..n {
        let page = 3 + i * 3;
        obj(
            &mut out,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 780] /Contents {} 0 R \
                     /Resources << /XObject << /Im {} 0 R >> >> >>",
                page + 1,
                page + 2
            )
            .into_bytes(),
        );
        let content = b"q 600 0 0 780 0 0 cm /Im Do Q".to_vec();
        let mut c = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        c.extend_from_slice(&content);
        c.extend_from_slice(b"\nendstream");
        obj(&mut out, c);
        let mut data = Vec::new();
        for y in 0..h {
            for run in 0..w.div_ceil(128) {
                let len = (w - run * 128).min(128);
                data.push((257 - len) as u8);
                data.push(((i * 7 + y / 40 * 3 + run * 13) % 256) as u8);
            }
        }
        let mut c = format!(
            "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /Filter /RunLengthDecode /Length {} >>\nstream\n",
            data.len()
        )
        .replace("\\n", "\n")
        .into_bytes();
        c.extend_from_slice(&data);
        c.extend_from_slice(b"\nendstream");
        obj(&mut out, c);
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes(),
    );
    for o in &offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// Measurement for issue #26 (run by hand): `PROBE_LIMIT_MB=0` leaves the trimming off, any
/// other value sets the limit. `cargo test probe_cache -- --ignored --nocapture` (a release run needs `pdfium.dll`
/// copied into `target/release/deps`).
#[test]
#[ignore]
fn probe_cache_growth() {
    let _engine = lock_engine();
    let path = TempPdf::new("probe-scan");
    let mut backend = PdfiumBackend::load().expect("PDFium");
    let limit_mb: u64 = std::env::var("PROBE_LIMIT_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    backend.engine.cache_limit = if limit_mb == 0 {
        u64::MAX
    } else {
        limit_mb << 20
    };
    let pages = 400;
    std::fs::write(&path, scan_pdf(pages)).unwrap();
    let mb = |b: u64| b as f64 / 1048576.0;
    println!(
        "file {:.0} MB, limit {limit_mb} MB",
        mb(path.metadata().unwrap().len())
    );
    let t0 = std::time::Instant::now();
    backend.open(1, &path, None).unwrap();
    println!(
        "open {:?}, memory {:.0} MB",
        t0.elapsed(),
        mb(process_memory().unwrap())
    );
    let mut slowest = std::time::Duration::ZERO;
    for p in 0..pages {
        let spec = RenderSpec {
            doc: 1,
            page: p,
            width: 1200,
            height: 1560,
            tile: Tile {
                x: 0,
                y: 0,
                w: 1200,
                h: 1560,
            },
            dark: Default::default(),
            revision: 0,
            turn: crate::pageview::Turn::R0,
        };
        let t = std::time::Instant::now();
        let bmp = backend.render(&spec).unwrap();
        slowest = slowest.max(t.elapsed());
        // The picture is not blank and the page is the one asked for.
        assert!(bmp.rgba.chunks(4).any(|px| px[0] != 255));
        if p % 25 == 24 {
            println!(
                "page {:3}: memory {:.0} MB, reopens {}",
                p + 1,
                mb(process_memory().unwrap()),
                backend.engine.reopens
            );
        }
    }
    println!("slowest render {slowest:?}");
    let t = std::time::Instant::now();
    let _ = backend
        .engine
        .pdfium
        .load_pdf_from_file(&path, None)
        .unwrap();
    println!("one load_pdf_from_file: {:?}", t.elapsed());
}

#[test]
fn keeps_the_document_when_the_file_changed_on_disk() {
    let _engine = lock_engine();
    let path = TempPdf::new("swap");
    let other = TempPdf::new("swap-new");
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return;
    };
    std::fs::write(&path, scan_pdf(2)).unwrap();
    backend.open(1, &path, None).unwrap();
    backend.engine.cache_limit = 0;
    backend.engine.min_pages = 1;
    // Another program replaces the file by one with a different page count.
    std::fs::write(&other, scan_pdf(3)).unwrap();
    std::fs::rename(&other, &path).unwrap();
    let spec = RenderSpec {
        doc: 1,
        page: 1,
        width: 100,
        height: 130,
        tile: Tile {
            x: 0,
            y: 0,
            w: 100,
            h: 130,
        },
        dark: Default::default(),
        revision: 0,
        turn: crate::pageview::Turn::R0,
    };
    backend.render(&spec).unwrap();
    assert_eq!(backend.engine.reopens, 0, "the old document is kept");
}

#[test]
fn reopens_the_document_when_the_caches_grew() {
    let _engine = lock_engine();
    let path = write_temp("cache", MINIMAL_PDF);
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return;
    };
    backend.open(1, &path, None).unwrap();
    let spec = RenderSpec {
        doc: 1,
        page: 0,
        width: 200,
        height: 100,
        tile: Tile {
            x: 0,
            y: 0,
            w: 200,
            h: 100,
        },
        dark: Default::default(),
        revision: 0,
        turn: crate::pageview::Turn::R0,
    };
    // The normal limit is far away: nothing is reopened.
    backend.render(&spec).unwrap();
    assert_eq!(backend.engine.reopens, 0);
    // A limit of zero reopens after every render (when the memory is measurable) and the
    // document keeps working.
    backend.engine.cache_limit = 0;
    backend.engine.min_pages = 1;
    for _ in 0..3 {
        let bmp = backend.render(&spec).unwrap();
        assert_eq!(&bmp.rgba[(50 * 200 + 50) * 4..][..4], [255, 0, 0, 255]);
    }
    if process_memory().is_some() {
        assert_eq!(backend.engine.reopens, 3);
    }
}

#[test]
fn direction_names() {
    assert!(is_right_to_left(b"R2L\0xx"));
    assert!(!is_right_to_left(b"L2R\0"));
    assert!(!is_right_to_left(b"\0"));
    assert!(!is_right_to_left(b"R2L2"));
}

#[test]
fn the_reading_direction_comes_with_the_document() {
    const R2L: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R/ViewerPreferences<</Direction/R2L>>>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
trailer<</Root 1 0 R/Size 4>>
";
    let _engine = lock_engine();
    let Ok(mut backend) = PdfiumBackend::load() else {
        return;
    };
    let book = write_temp("direction-r2l", R2L);
    assert!(backend.open(1, &book, None).unwrap().right_to_left);
    let plain = write_temp("direction-none", MINIMAL_PDF);
    assert!(!backend.open(2, &plain, None).unwrap().right_to_left);
}

/// #80: the labels of `/PageLabels` come with the document; a document without any (or with
/// only the plain numbers) has none.
#[test]
fn page_labels_come_with_the_document() {
    const LABELLED: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R/PageLabels<</Nums[0<</S/r>>2<</S/D/P(A-)>>]>>>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 4 0 R 5 0 R]/Count 3>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
4 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
trailer<</Root 1 0 R/Size 6>>
";
    let _engine = lock_engine();
    let Ok(mut backend) = PdfiumBackend::load() else {
        return;
    };
    let labelled = write_temp("labels", LABELLED);
    let info = backend.open(1, &labelled, None).unwrap();
    assert_eq!(info.labels, ["i", "ii", "A-1"]);
    let plain = write_temp("labels-none", MINIMAL_PDF);
    assert!(backend.open(2, &plain, None).unwrap().labels.is_empty());
}

/// Needs `pdfium.dll` (skipped without it): the file of an open document can be renamed
/// (Windows does not rename a file that is open), the document is read from the new place and
/// a target that exists is refused (#87).
#[test]
fn the_file_of_an_open_document_is_moved() {
    let _engine = lock_engine();
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return;
    };
    let from = write_temp("reloc-from", MINIMAL_PDF);
    let to = TempPdf::new("reloc-to");
    let other = write_temp("reloc-other", MINIMAL_PDF);
    backend.open(1, &from, None).unwrap();
    assert!(backend.relocate(1, &other).is_err());
    assert!(from.exists());
    let stamp = backend.relocate(1, &to).unwrap();
    assert_eq!(stamp, file_stamp(&to));
    assert!(!from.exists() && to.exists());
    // Still shown, now from the new file.
    let page = backend.outline(1).map(|o| o.len());
    assert_eq!(page, Ok(0));
    let props = backend.properties(1).unwrap();
    assert_eq!(props.file_size, Some(MINIMAL_PDF.len() as u64));
    assert_eq!(props.title, "");
    assert_eq!(backend.relocate(2, &from), Err(PdfError::NoSuchTarget));
}
