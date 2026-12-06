//! Throw-away spike for issue #1 (not part of the application).
//! Run: `cargo run --release --example spike` (needs `target/spike/pdfium.dll`).
use pdfium_render::prelude::*;
use std::time::Instant;

const OUT: &str = "target/spike";
const SLOVAK: &str = "Čťľňĺŕôžšď ČŤĽŇĹŔÔŽŠĎ – príklad";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let pdfium = Pdfium::new(Pdfium::bind_to_library(format!("{OUT}/pdfium.dll"))?);

    // --- 2. FreeText annotation with Slovak diacritics -------------------------------------
    let mut doc = pdfium.create_new_pdf()?;
    for _ in 0..3 {
        doc.pages_mut()
            .create_page_at_end(PdfPagePaperSize::a4())?;
    }
    {
        let mut page = doc.pages().get(0)?;
        let mut ann = page.annotations_mut().create_free_text_annotation(SLOVAK)?;
        ann.set_bounds(PdfRect::new_from_values(600.0, 50.0, 700.0, 500.0))?;
        println!("freetext created, contents={:?}", ann.contents());
    }
    doc.save_to_file(&format!("{OUT}/freetext.pdf"))?;
    let doc2 = pdfium.load_pdf_from_file(&format!("{OUT}/freetext.pdf"), None)?;
    let page = doc2.pages().get(0)?;
    for a in page.annotations().iter() {
        println!(
            "reloaded annotation: {:?} contents={:?}",
            a.annotation_type(),
            a.contents()
        );
    }
    page.render_with_config(&PdfRenderConfig::new().set_target_width(600))?
        .as_image()?
        .save(format!("{OUT}/freetext.png"))?;

    // --- 4. delete / move / import pages ----------------------------------------------------
    let mut d = pdfium.create_new_pdf()?;
    for _ in 0..4 {
        d.pages_mut().create_page_at_end(PdfPagePaperSize::a4())?;
    }
    d.pages().get(3)?.delete()?;
    println!("after delete: {} pages", d.pages().len());
    d.pages_mut().copy_pages_from_document(&doc2, "1-3", 1)?;
    println!("after import: {} pages", d.pages().len());

    // --- 6. AES-256 write with lopdf, open with PDFium + password --------------------------
    {
        use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
        use lopdf::{Document, EncryptionState, EncryptionVersion, Permissions};
        use std::collections::BTreeMap;
        use std::sync::Arc;
        let mut ld = Document::load(format!("{OUT}/freetext.pdf"))?;
        let mut key = [0u8; 32]; // spike only: the real code takes random bytes (OS RNG)
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        for (i, b) in key.iter_mut().enumerate() {
            *b = (n >> (i % 16 * 4)) as u8 ^ (i as u8).wrapping_mul(37);
        }
        let cf: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> =
            BTreeMap::from([(b"StdCF".to_vec(), Arc::new(Aes256CryptFilter) as _)]);
        let state = EncryptionState::try_from(EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: cf,
            file_encryption_key: &key,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: "owner",
            user_password: "heslo",
            permissions: Permissions::all(),
        })?;
        ld.encrypt(&state)?;
        ld.save(format!("{OUT}/enc.pdf"))?;
        let no_pw = pdfium.load_pdf_from_file(&format!("{OUT}/enc.pdf"), None);
        println!("enc open without password: {:?}", no_pw.err());
        let bad = pdfium.load_pdf_from_file(&format!("{OUT}/enc.pdf"), Some("zle"));
        println!("enc open wrong password: {:?}", bad.err());
        let ok = pdfium.load_pdf_from_file(&format!("{OUT}/enc.pdf"), Some("heslo"))?;
        let p = ok.pages().get(0)?;
        for a in p.annotations().iter() {
            println!("enc user pw -> annotation contents={:?}", a.contents());
        }
        let ow = pdfium.load_pdf_from_file(&format!("{OUT}/enc.pdf"), Some("owner"))?;
        println!("enc owner pw -> {} pages", ow.pages().len());
        // remove security: PDFium save of an opened encrypted doc (flags=0 drops encryption?)
        ok.save_to_file(&format!("{OUT}/dec.pdf"))?;
        let raw = std::fs::read(format!("{OUT}/dec.pdf"))?;
        println!(
            "PDFium re-save has /Encrypt: {}",
            raw.windows(8).any(|w| w == b"/Encrypt")
        );
    }

    // --- 3. incremental save through the raw binding (patched `handle()`) -------------------
    {
        use pdfium_render::bindings::FPDF_FILEWRITE;
        #[repr(C)]
        struct Writer {
            base: FPDF_FILEWRITE,
            out: Vec<u8>,
        }
        unsafe extern "C" fn write_block(
            this: *mut FPDF_FILEWRITE,
            data: *const std::os::raw::c_void,
            size: std::os::raw::c_ulong,
        ) -> std::os::raw::c_int {
            // SAFETY: `this` is the `base` field of a `Writer` (repr(C), first field).
            let w = unsafe { &mut *(this as *mut Writer) };
            let s = unsafe { std::slice::from_raw_parts(data as *const u8, size as usize) };
            w.out.extend_from_slice(s);
            1
        }
        let src = format!("{OUT}/freetext.pdf");
        let orig = std::fs::read(&src)?;
        let d = pdfium.load_pdf_from_file(&src, None)?;
        {
            let mut page = d.pages().get(1)?;
            let mut a = page.annotations_mut().create_free_text_annotation("incremental")?;
            a.set_bounds(PdfRect::new_from_values(600.0, 50.0, 700.0, 300.0))?;
        }
        let mut w = Writer {
            base: FPDF_FILEWRITE { version: 1, WriteBlock: Some(write_block) },
            out: Vec::new(),
        };
        // SAFETY: `w` outlives the call; the document handle is valid while `d` lives.
        let ok = unsafe {
            pdfium.bindings().FPDF_SaveAsCopy(d.handle(), &mut w.base, 1 /* FPDF_INCREMENTAL */)
        };
        println!(
            "incremental: ok={ok} orig={} new={} prefix_kept={}",
            orig.len(),
            w.out.len(),
            w.out.starts_with(&orig)
        );
        std::fs::write(format!("{OUT}/inc.pdf"), &w.out)?;
        let r = pdfium.load_pdf_from_file(&format!("{OUT}/inc.pdf"), None)?;
        for i in 0..2 {
            let n = r.pages().get(i)?.annotations().len();
            println!("inc.pdf page {i}: {n} annotations");
        }
    }

    // --- 1. timing of open + render of a big file (path from the argument) -----------------
    if let Some(p) = std::env::args().nth(1) {
        let t = Instant::now();
        let big = pdfium.load_pdf_from_file(&p, None)?;
        println!("open: {:?}, {} pages", t.elapsed(), big.pages().len());
        let t = Instant::now();
        let pg = big.pages().get(0)?;
        let bmp = pg.render_with_config(&PdfRenderConfig::new().set_target_width(1200))?;
        println!("render p1: {:?} {}x{}", t.elapsed(), bmp.width(), bmp.height());
    }
    Ok(())
}
