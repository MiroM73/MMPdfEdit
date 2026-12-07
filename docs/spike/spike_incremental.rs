//! Planning spike for #12 / #14: a FreeText annotation with a subset embedded font, appended as an
//! incremental update with lopdf, then opened and rendered by PDFium.
use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
use lopdf::{
    Dictionary, Document, EncryptionState, EncryptionVersion, IncrementalDocument, LoadOptions,
    Object, ObjectId, Permissions, SaveOptions, Stream, StringFormat, dictionary,
};
use pdfium_render::prelude::*;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

const TEXT: &str = "Čťľňĺŕôžšď ČŤĽŇĹŔÔŽŠĎ – príklad";

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn K32GetProcessMemoryInfo(p: isize, c: *mut [usize; 10], cb: u32) -> i32;
}
fn private_mb() -> usize {
    let mut c = [0usize; 10];
    // SAFETY: PROCESS_MEMORY_COUNTERS is 80 bytes on x64; the buffer is exactly that.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, 80) };
    c[7] / 1_048_576
}

fn utf16be(s: &str) -> Object {
    let mut b = vec![0xFE, 0xFF];
    for u in s.encode_utf16() {
        b.extend_from_slice(&u.to_be_bytes());
    }
    Object::String(b, StringFormat::Hexadecimal)
}

/// Adds a FreeText annotation with our own appearance to the first page.
fn annotate(
    inc: &mut IncrementalDocument,
    font: &[u8],
    y: f32,
) -> Result<(), Box<dyn std::error::Error>> {
    let face = ttf_parser::Face::parse(font, 0)?;
    let upem = f32::from(face.units_per_em());
    let mut mapper = subsetter::GlyphRemapper::new();
    let mut hex = String::new();
    let mut widths = BTreeMap::new();
    let mut uni = BTreeMap::new();
    for c in TEXT.chars() {
        let old = face.glyph_index(c).ok_or("missing glyph")?;
        let new = mapper.remap(old.0);
        hex += &format!("{new:04X}");
        let w = face.glyph_hor_advance(old).unwrap_or(0);
        widths.insert(new, (f32::from(w) * 1000.0 / upem).round() as i64);
        uni.insert(new, c);
    }
    let sub = subsetter::subset(font, 0, &mapper)?;
    println!("    font {} -> subset {} bytes", font.len(), sub.len());

    let d = &mut inc.new_document;
    let file = d.add_object(Stream::new(
        dictionary! { "Length1" => sub.len() as i64 },
        sub,
    ));
    let desc = d.add_object(dictionary! {
        "Type" => "FontDescriptor", "FontName" => "ABCDEF+Spike", "Flags" => 4,
        "FontBBox" => vec![0.into(), (-250).into(), 1000.into(), 900.into()],
        "ItalicAngle" => 0, "Ascent" => 900, "Descent" => -250, "CapHeight" => 700, "StemV" => 80,
        "FontFile2" => file,
    });
    let w: Vec<Object> = widths
        .iter()
        .flat_map(|(g, w)| {
            [
                Object::Integer(i64::from(*g)),
                Object::Array(vec![(*w).into()]),
            ]
        })
        .collect();
    let cid = d.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "ABCDEF+Spike",
        "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"),
            "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 },
        "FontDescriptor" => desc, "CIDToGIDMap" => "Identity", "W" => w,
    });
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n/CMapName /Adobe-Identity-UCS def /CMapType 2 def\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n",
    );
    cmap += &format!("{} beginbfchar\n", uni.len());
    for (g, c) in &uni {
        let mut b = [0u16; 2];
        let u: String = c
            .encode_utf16(&mut b)
            .iter()
            .map(|x| format!("{x:04X}"))
            .collect();
        cmap += &format!("<{g:04X}> <{u}>\n");
    }
    cmap += "endbfchar\nendcmap CMapName currentdict /CMap defineresource pop end end\n";
    let tu = d.add_object(Stream::new(Dictionary::new(), cmap.into_bytes()));
    let f = d.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "ABCDEF+Spike",
        "Encoding" => "Identity-H", "DescendantFonts" => vec![cid.into()], "ToUnicode" => tu,
    });
    let ap = d.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form",
        "BBox" => vec![0.into(), 0.into(), 300.into(), 30.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => f } } },
        format!("BT /F1 16 Tf 0 0 0 rg 4 10 Td <{hex}> Tj ET").into_bytes(),
    ));
    let annot = d.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "FreeText", "F" => 4,
        "Rect" => vec![20.into(), y.into(), 320.into(), (y + 30.0).into()],
        "Contents" => utf16be(TEXT), "DA" => Object::string_literal("/F1 16 Tf 0 0 0 rg"),
        "AP" => dictionary! { "N" => ap },
    });

    let page: ObjectId = *inc
        .get_prev_documents()
        .get_pages()
        .get(&1)
        .ok_or("no page")?;
    inc.opt_clone_object_to_new_document(page)?;
    let annots = inc
        .new_document
        .get_dictionary(page)?
        .get(b"Annots")
        .ok()
        .cloned();
    match annots {
        Some(Object::Reference(id)) => {
            inc.opt_clone_object_to_new_document(id)?;
            inc.new_document
                .get_object_mut(id)?
                .as_array_mut()?
                .push(annot.into());
        }
        other => {
            let mut list = match other {
                Some(Object::Array(a)) => a,
                _ => vec![],
            };
            list.push(annot.into());
            inc.new_document
                .get_object_mut(page)?
                .as_dict_mut()?
                .set("Annots", list);
        }
    }
    Ok(())
}

/// A page of 400 x 300 points; `pad` bytes of image data make big files.
fn base_doc(pages: usize, pad: usize) -> Document {
    let mut d = Document::with_version("1.7");
    let root_pages = d.new_object_id();
    let mut kids = Vec::new();
    for i in 0..pages {
        let img = d.add_object(Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 100, "Height" => (pad / 100).max(1) as i64,
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8 },
            vec![(i % 251) as u8; (pad / 100).max(1) * 100],
        ));
        let content = d.add_object(Stream::new(Dictionary::new(), b"0 0 1 1 re f".to_vec()));
        let page = d.add_object(dictionary! { "Type" => "Page", "Parent" => root_pages,
        "MediaBox" => vec![0.into(), 0.into(), 400.into(), 300.into()], "Contents" => content,
        "Resources" => dictionary! { "XObject" => dictionary! { "I" => img } } });
        kids.push(Object::Reference(page));
    }
    d.objects.insert(
        root_pages,
        Object::Dictionary(
            dictionary! { "Type" => "Pages", "Count" => pages as i64, "Kids" => kids },
        ),
    );
    let cat = d.add_object(dictionary! { "Type" => "Catalog", "Pages" => root_pages });
    d.trailer.set("Root", cat);
    let id = Object::String(vec![7; 16], StringFormat::Hexadecimal);
    d.trailer.set("ID", vec![id.clone(), id]);
    d
}

fn dark_pixels(doc: &PdfDocument) -> Result<usize, PdfiumError> {
    let page = doc.pages().get(0)?;
    let bmp = page.render_with_config(
        &PdfRenderConfig::new()
            .set_target_width(800)
            .render_annotations(true),
    )?;
    Ok(bmp.as_rgba_bytes().chunks(4).filter(|p| p[0] < 100).count())
}

fn run(
    name: &str,
    base: Vec<u8>,
    pw: Option<&str>,
    pdfium: &Pdfium,
    font: &[u8],
    out: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    println!("== {name}: {} bytes", base.len());
    let m0 = private_mb();
    let t = Instant::now();
    let opts = match pw {
        Some(p) => LoadOptions::with_password(p),
        None => LoadOptions::default(),
    };
    let prev = Document::load_mem_with_options(&base, opts)?;
    println!(
        "    lopdf load {:?}, +{} MB private",
        t.elapsed(),
        private_mb().saturating_sub(m0)
    );
    let before = {
        let d = pdfium.load_pdf_from_byte_slice(&base, pw)?;
        (
            d.pages().len(),
            d.pages().get(0)?.annotations().len(),
            dark_pixels(&d)?,
        )
    };
    let mut inc = IncrementalDocument::create_from(base.clone(), prev);
    annotate(&mut inc, font, 100.0)?;
    let t = Instant::now();
    let mut saved = Vec::new();
    inc.save_to(&mut saved)?;
    println!(
        "    save_to {:?}, tail {} bytes, prefix kept: {}",
        t.elapsed(),
        saved.len() - base.len(),
        saved.starts_with(&base)
    );
    std::fs::write(format!("{out}/{name}.pdf"), &saved)?;
    let d = pdfium.load_pdf_from_byte_slice(&saved, pw)?;
    let after = (
        d.pages().len(),
        d.pages().get(0)?.annotations().len(),
        dark_pixels(&d)?,
    );
    let contents = d
        .pages()
        .get(0)?
        .annotations()
        .iter()
        .last()
        .and_then(|a| a.contents());
    println!(
        "    pdfium (pages, annots, dark px) {before:?} -> {after:?}, contents ok: {}",
        contents.as_deref() == Some(TEXT)
    );
    if pw.is_some() {
        println!(
            "    without password: {:?}",
            pdfium.load_pdf_from_byte_slice(&saved, None).err()
        );
        println!(
            "    plain text of Contents in file: {}",
            saved.windows(6).any(|w| w == b"FEFF01")
        );
    }
    // a second update on top of the first one (edit again after Save)
    let opts = match pw {
        Some(p) => LoadOptions::with_password(p),
        None => LoadOptions::default(),
    };
    let prev = Document::load_mem_with_options(&saved, opts)?;
    let mut inc = IncrementalDocument::create_from(saved.clone(), prev);
    annotate(&mut inc, font, 200.0)?;
    let mut twice = Vec::new();
    inc.save_to(&mut twice)?;
    let d = pdfium.load_pdf_from_byte_slice(&twice, pw)?;
    println!(
        "    second update: annots {}, dark px {}",
        d.pages().get(0)?.annotations().len(),
        dark_pixels(&d)?
    );
    if name == "classic" {
        let page = d.pages().get(0)?;
        let bmp = page.render_with_config(
            &PdfRenderConfig::new()
                .set_target_width(900)
                .render_annotations(true),
        )?;
        let file = std::fs::File::create(format!("{out}/{name}.png"))?;
        let mut enc = png::Encoder::new(file, bmp.width() as u32, bmp.height() as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.write_header()?.write_image_data(&bmp.as_rgba_bytes())?;
    }
    Ok(())
}

/// The planned flow: lopdf keeps the base and its parsed form, PDFium reads base + tail through a
/// reader, every edit writes only the tail.
struct Composite {
    base: Arc<Vec<u8>>,
    tail: Vec<u8>,
    pos: u64,
}
impl std::io::Read for Composite {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let (p, n) = (self.pos as usize, self.base.len());
        let src = if p < n {
            &self.base[p..]
        } else {
            self.tail.get(p - n..).unwrap_or(&[])
        };
        let len = src.len().min(buf.len());
        buf[..len].copy_from_slice(&src[..len]);
        self.pos += len as u64;
        Ok(len)
    }
}
impl std::io::Seek for Composite {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        let end = (self.base.len() + self.tail.len()) as i64;
        self.pos = match to {
            std::io::SeekFrom::Start(v) => v,
            std::io::SeekFrom::End(v) => (end + v) as u64,
            std::io::SeekFrom::Current(v) => (self.pos as i64 + v) as u64,
        };
        Ok(self.pos)
    }
}
struct Skip {
    left: usize,
    out: Vec<u8>,
}
impl std::io::Write for Skip {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let s = self.left.min(b.len());
        self.left -= s;
        self.out.extend_from_slice(&b[s..]);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn flow(pdfium: &Pdfium, font: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let mut bytes = Vec::new();
    base_doc(470, 330_000).save_to(&mut bytes)?;
    let base = Arc::new(bytes);
    let m0 = private_mb();
    let t = Instant::now();
    let prev = Document::load_mem(&base)?;
    let mut inc = IncrementalDocument::create_from(base.to_vec(), prev);
    println!(
        "== flow: first edit setup {:?}, +{} MB private",
        t.elapsed(),
        private_mb() - m0
    );
    for i in 0..3 {
        let t = Instant::now();
        inc.new_document = Document::new_from_prev(inc.get_prev_documents());
        annotate(&mut inc, font, 100.0 + 40.0 * i as f32)?;
        let mut w = Skip {
            left: base.len(),
            out: Vec::new(),
        };
        inc.save_to(&mut w)?;
        let tail = w.out.len();
        let doc = pdfium.load_pdf_from_reader(
            Composite {
                base: base.clone(),
                tail: w.out,
                pos: 0,
            },
            None,
        )?;
        let n = doc.pages().get(0)?.annotations().len();
        let dark = dark_pixels(&doc)?;
        println!(
            "    edit {i}: {:?} to rendered page, tail {tail} bytes, annots {n}, dark px {dark}, +{} MB",
            t.elapsed(),
            private_mb() - m0
        );
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (dll, out) = (&args[0], &args[1]);
    let pdfium = Pdfium::new(Pdfium::bind_to_library(dll)?);
    let font = std::fs::read(r"C:\Windows\Fonts\calibri.ttf")?;

    if args.len() > 2 {
        // real files: only counts are printed, never contents
        let (mut ok, mut bad) = (0, 0);
        for path in std::fs::read_to_string(&args[2])?.lines() {
            let Ok(base) = std::fs::read(path) else {
                continue;
            };
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || -> Result<(), Box<dyn std::error::Error>> {
                    let pages = pdfium.load_pdf_from_byte_slice(&base, None)?.pages().len();
                    let annots = pdfium
                        .load_pdf_from_byte_slice(&base, None)?
                        .pages()
                        .get(0)?
                        .annotations()
                        .len();
                    let prev = Document::load_mem(&base)?;
                    let mut inc = IncrementalDocument::create_from(base.clone(), prev);
                    annotate(&mut inc, &font, 100.0)?;
                    let mut saved = Vec::new();
                    inc.save_to(&mut saved)?;
                    let d = pdfium.load_pdf_from_byte_slice(&saved, None)?;
                    let (p2, a2) = (d.pages().len(), d.pages().get(0)?.annotations().len());
                    if p2 != pages || a2 != annots + 1 {
                        return Err(format!("pages {pages}->{p2}, annots {annots}->{a2}").into());
                    }
                    Ok(())
                },
            ));
            match r {
                Ok(Ok(())) => ok += 1,
                Ok(Err(e)) => {
                    bad += 1;
                    println!("FAIL ({} bytes): {e}", base.len());
                }
                Err(_) => {
                    bad += 1;
                    println!("PANIC ({} bytes)", base.len());
                }
            }
        }
        println!("real files: {ok} ok, {bad} failed");
        return Ok(());
    }

    let mut classic = Vec::new();
    base_doc(1, 100).save_to(&mut classic)?;
    run("classic", classic, None, &pdfium, &font, out)?;

    let mut modern = Vec::new();
    base_doc(1, 100).save_with_options(
        &mut modern,
        SaveOptions::builder()
            .use_object_streams(true)
            .use_xref_streams(true)
            .build(),
    )?;
    run("objstm", modern, None, &pdfium, &font, out)?;

    for aes256 in [true, false] {
        let mut d = base_doc(1, 100);
        let key = [9u8; 32];
        let state = if aes256 {
            let cf: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> =
                BTreeMap::from([(b"StdCF".to_vec(), Arc::new(Aes256CryptFilter) as _)]);
            EncryptionState::try_from(EncryptionVersion::V5 {
                encrypt_metadata: true,
                crypt_filters: cf,
                file_encryption_key: &key,
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: "o",
                user_password: "heslo",
                permissions: Permissions::all(),
            })?
        } else {
            let cf: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> =
                BTreeMap::from([(b"StdCF".to_vec(), Arc::new(Aes128CryptFilter) as _)]);
            EncryptionState::try_from(EncryptionVersion::V4 {
                document: &d,
                encrypt_metadata: true,
                crypt_filters: cf,
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: "o",
                user_password: "heslo",
                permissions: Permissions::all(),
            })?
        };
        d.encrypt(&state)?;
        let mut bytes = Vec::new();
        d.save_to(&mut bytes)?;
        let name = if aes256 { "aes256" } else { "aes128" };
        if let Err(e) = run(name, bytes.clone(), Some("heslo"), &pdfium, &font, out) {
            println!("    FAIL: {e}");
        }
        if aes256 {
            if let Err(e) = run("aes256_owner_pw", bytes, Some("o"), &pdfium, &font, out) {
                println!("    FAIL: {e}");
            }
        }
    }

    let mut big = Vec::new();
    base_doc(470, 330_000).save_to(&mut big)?;
    run("big", big, None, &pdfium, &font, out)?;
    flow(&pdfium, &font)?;
    Ok(())
}
