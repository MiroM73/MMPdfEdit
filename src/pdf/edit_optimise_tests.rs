//! Optimise (#120): pictures with more dpi than asked for get smaller, everything the walk cannot
//! judge stays byte for byte, text and annotations stay, and the written file is read back.

use std::sync::atomic::Ordering;

use lopdf::{Dictionary, Document, Object, Stream, dictionary};

use super::tests::saved;
use super::*;
use crate::pdf::PdfBackend;
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};

const TEXT: &[u8] = b"BT /F1 12 Tf 10 180 Td (BODY-TEXT) Tj ET\n";
/// The picture is drawn 2 by 1 inch.
const DRAW: &[u8] = b"q 144 0 0 72 0 0 cm /Im Do Q\n";

/// A grey gradient with a little noise: what a scanned photograph looks like to the coders.
fn photo(w: usize, h: usize, components: usize) -> Vec<u8> {
    let mut seed = 7u32;
    let mut data = Vec::with_capacity(w * h * components);
    for y in 0..h {
        for x in 0..w {
            for c in 0..components {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let noise = (seed >> 16) % 9;
                data.push(((x / 3 + y / 2 + c * 40) as u32 + noise) as u8);
            }
        }
    }
    data
}

fn image(w: usize, h: usize, space: &str, bits: i64, data: Vec<u8>) -> Stream {
    let mut stream = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image",
            "Width" => w as i64, "Height" => h as i64,
            "ColorSpace" => space, "BitsPerComponent" => bits,
        },
        data,
    );
    stream.compress().unwrap();
    stream
}

fn grey_photo(w: usize, h: usize) -> Stream {
    image(w, h, "DeviceGray", 8, photo(w, h, 1))
}

/// A page of 300 x 200 pt that writes a line of text and draws `content` with the picture
/// `change` may add to (a mask, an annotation, …).
fn document_with(
    picture: Stream,
    content: &[u8],
    change: impl FnOnce(&mut Document, &mut Dictionary, lopdf::ObjectId),
) -> Document {
    let mut doc = Document::with_version("1.7");
    let root = doc.new_object_id();
    let image = doc.add_object(picture);
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let content = doc.add_object(Stream::new(dictionary! {}, [TEXT, content].concat()));
    let note = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text",
        "Rect" => vec![250.into(), 150.into(), 270.into(), 170.into()],
        "Contents" => Object::string_literal("NOTE"),
    });
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => root, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
        "Annots" => vec![note.into()],
        "Resources" => dictionary! {
            "Font" => dictionary! { "F1" => font },
            "XObject" => dictionary! { "Im" => image },
        },
    };
    change(&mut doc, &mut page, image);
    let page = doc.add_object(page);
    doc.objects.insert(
        root,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()] }.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    doc.trailer.set("Root", catalog);
    let id = Object::String(vec![7; 16], lopdf::StringFormat::Hexadecimal);
    doc.trailer.set("ID", vec![id.clone(), id]);
    doc
}

fn document(picture: Stream) -> Document {
    document_with(picture, DRAW, |_, _, _| {})
}

fn run(bytes: &[u8], options: Options) -> Vec<u8> {
    optimise(bytes, None, &options, &Security::Keep, &Progress::default())
        .unwrap()
        .unwrap()
        .bytes
}

use super::optimise::{Options, Preset, Progress};

fn load(bytes: &[u8]) -> Document {
    Document::load_mem(bytes).unwrap()
}

/// The pictures of a file, the largest first.
fn pictures(doc: &Document) -> Vec<&Stream> {
    let mut list: Vec<&Stream> = doc
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(&b"Image"[..]))
        .collect();
    list.sort_by_key(|s| std::cmp::Reverse(int(s, b"Width")));
    list
}

fn int(stream: &Stream, key: &[u8]) -> i64 {
    stream.dict.get(key).and_then(Object::as_i64).unwrap()
}

fn filter(stream: &Stream) -> &[u8] {
    stream
        .dict
        .get(b"Filter")
        .and_then(Object::as_name)
        .unwrap()
}

fn size(stream: &Stream) -> (i64, i64) {
    (int(stream, b"Width"), int(stream, b"Height"))
}

/// The picture of the copy is the one of the input, byte for byte.
fn untouched(doc: Document, what: &str) {
    let before = saved(doc);
    let after = run(&before, Preset::Screen.options());
    let (old, new) = (load(&before), load(&after));
    let (old, new) = (pictures(&old), pictures(&new));
    assert_eq!(size(old[0]), size(new[0]), "{what}");
    assert_eq!(old[0].content, new[0].content, "{what}");
}

#[test]
fn a_picture_above_the_asked_dpi_is_made_smaller_and_text_and_notes_stay() {
    // 600 x 300 pixels on 2 x 1 inch: 300 dpi.
    let before = saved(document(grey_photo(600, 300)));
    let after = run(&before, Preset::Ebook.options());
    assert!(after.len() < before.len() / 2, "{}", after.len());
    let (old, new) = (load(&before), load(&after));
    let picture = pictures(&new)[0];
    assert_eq!(size(picture), (300, 150));
    assert_eq!(filter(picture), b"DCTDecode");
    assert_eq!(
        old.extract_text(&[1]).unwrap(),
        new.extract_text(&[1]).unwrap()
    );
    let page = *new.get_pages().get(&1).unwrap();
    assert_eq!(new.get_page_annotations(page).unwrap().len(), 1);
}

#[test]
fn a_picture_at_the_asked_dpi_keeps_its_size() {
    let before = saved(document(grey_photo(300, 150)));
    let after = run(&before, Preset::Ebook.options());
    assert_eq!(size(pictures(&load(&after))[0]), (300, 150));
}

#[test]
fn the_largest_use_decides_the_size() {
    let content = b"q 144 0 0 72 0 0 cm /Im Do Q q 288 0 0 144 0 0 cm /Im Do Q\n";
    let before = saved(document_with(grey_photo(600, 300), content, |_, _, _| {}));
    let after = run(&before, Preset::Ebook.options());
    assert_eq!(size(pictures(&load(&after))[0]), (600, 300));
}

#[test]
fn a_picture_inside_a_form_is_measured_with_the_matrices() {
    let doc = document_with(
        grey_photo(600, 300),
        b"q 2 0 0 2 0 0 cm /Fm Do Q\n",
        |doc, page, image| {
            let mut form = Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form",
                    "BBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
                    "Matrix" => vec![0.5.into(), 0.into(), 0.into(), 0.5.into(), 0.into(), 0.into()],
                    "Resources" => dictionary! { "XObject" => dictionary! { "Im" => image } },
                },
                DRAW.to_vec(),
            );
            form.compress().unwrap();
            let form = doc.add_object(form);
            let resources = page.get_mut(b"Resources").unwrap().as_dict_mut().unwrap();
            resources.set("XObject", dictionary! { "Fm" => form });
        },
    );
    // 2 x 0.5 = 1: 2 by 1 inch again.
    let after = run(&saved(doc), Preset::Ebook.options());
    assert_eq!(size(pictures(&load(&after))[0]), (300, 150));
}

#[test]
fn what_cannot_be_judged_stays_as_it_is() {
    untouched(
        document(image(600, 300, "DeviceCMYK", 8, photo(600, 300, 4))),
        "CMYK",
    );
    let mut keyed = grey_photo(600, 300);
    keyed.dict.set("Mask", vec![0.into(), 10.into()]);
    untouched(document(keyed), "colour key");
    untouched(
        document_with(grey_photo(600, 300), DRAW, |doc, _, image| {
            let mut mask = grey_photo(600, 300);
            mask.dict.set("Matte", vec![0.into()]);
            let mask = doc.add_object(mask);
            let picture = doc.get_object_mut(image).unwrap().as_stream_mut().unwrap();
            picture.dict.set("SMask", mask);
        }),
        "matte",
    );
    untouched(
        document_with(grey_photo(600, 300), DRAW, |doc, page, image| {
            let appearance = doc.add_object(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form",
                    "BBox" => vec![0.into(), 0.into(), 9.into(), 9.into()],
                    "Resources" => dictionary! { "XObject" => dictionary! { "Im" => image } },
                },
                b"/Im Do".to_vec(),
            ));
            let stamp = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Stamp",
                "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()],
                "AP" => dictionary! { "N" => appearance },
            });
            page.set("Annots", vec![stamp.into()]);
        }),
        "also in an appearance",
    );
    // Not drawn by the page at all.
    untouched(
        document_with(grey_photo(600, 300), b"", |_, _, _| {}),
        "not drawn",
    );
}

#[test]
fn a_soft_mask_keeps_its_size_and_the_picture_is_made_smaller() {
    let doc = document_with(grey_photo(600, 300), DRAW, |doc, _, image| {
        let mask = doc.add_object(grey_photo(600, 300));
        let picture = doc.get_object_mut(image).unwrap().as_stream_mut().unwrap();
        picture.dict.set("SMask", mask);
    });
    let after = load(&run(&saved(doc), Preset::Ebook.options()));
    let found = pictures(&after);
    assert_eq!((size(found[0]), size(found[1])), ((600, 300), (300, 150)));
    assert!(found[1].dict.has(b"SMask"));
}

/// Black and white like a scanned text: small round marks of irregular size and place, 1 = white.
fn scanned_text(w: usize, h: usize) -> Stream {
    let stride = w.div_ceil(8);
    let mut data = vec![0xFF; stride * h];
    let mut seed = 3u32;
    let mut next = |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (seed >> 16) % n
    };
    for _ in 0..w * h / 250 {
        let (cx, cy) = (next(w as u32) as i64, next(h as u32) as i64);
        let r = 2 + i64::from(next(4));
        for y in (cy - r).max(0)..(cy + r).min(h as i64) {
            for x in (cx - r).max(0)..(cx + r).min(w as i64) {
                if (x - cx).pow(2) + (y - cy).pow(2) < r * r {
                    data[y as usize * stride + x as usize / 8] &= !(0x80 >> (x % 8));
                }
            }
        }
    }
    image(w, h, "DeviceGray", 1, data)
}

#[test]
fn black_and_white_becomes_group_4_and_looks_the_same() {
    let _engine = lock_engine();
    // At the asked dpi: only the compression changes.
    let before = saved(document(scanned_text(597, 300)));
    let after = run(&before, Preset::Ebook.options());
    let new = load(&after);
    let picture = pictures(&new)[0];
    assert_eq!(filter(picture), b"CCITTFaxDecode");
    assert_eq!(size(picture), (597, 300));
    assert!(picture.content.len() < pictures(&load(&before))[0].content.len());
    let (Some(a), Some(b)) = (render(&before), render(&after)) else {
        return;
    };
    assert_eq!(a, b, "the pixels");
    assert!(a.iter().any(|&v| v < 100) && a.iter().any(|&v| v > 200));
}

/// The page as PDFium draws it, 4 pixels per point; `None` without the library.
fn render(bytes: &[u8]) -> Option<Vec<u8>> {
    let dir = crate::imagepdf::tests::temp_dir("optimise");
    let path = dir.join("doc.pdf");
    std::fs::write(&path, bytes).unwrap();
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return None;
    };
    backend.open(1, &path, None).unwrap();
    let bitmap = backend
        .render(&crate::pdf::RenderSpec {
            doc: 1,
            page: 0,
            width: 1200,
            height: 800,
            tile: crate::pdf::Tile {
                x: 0,
                y: 0,
                w: 1200,
                h: 800,
            },
            dark: crate::pdf::dark::Dark::Off,
            revision: 0,
            turn: crate::pageview::Turn::R0,
        })
        .unwrap();
    drop(backend);
    let _ = std::fs::remove_dir_all(&dir);
    Some(bitmap.rgba)
}

#[test]
fn a_smaller_picture_looks_about_the_same() {
    let _engine = lock_engine();
    let before = saved(document(image(
        600,
        300,
        "DeviceRGB",
        8,
        photo(600, 300, 3),
    )));
    let after = run(&before, Preset::Ebook.options());
    let (Some(a), Some(b)) = (render(&before), render(&after)) else {
        return;
    };
    let difference: u64 = a
        .iter()
        .zip(&b)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum();
    assert!(
        difference / (a.len() as u64) < 6,
        "{}",
        difference / a.len() as u64
    );
}

#[test]
fn archive_changes_no_jpeg_and_loses_nothing() {
    let jpeg = crate::imagepdf::tests::rgb_jpeg(600, 300, [200, 30, 30], [30, 30, 200], None);
    let mut picture = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 600, "Height" => 300,
            "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "DCTDecode",
        },
        jpeg.clone(),
    );
    picture.allows_compression = false;
    let after = run(&saved(document(picture)), Preset::Archive.options());
    assert_eq!(pictures(&load(&after))[0].content, jpeg);
}

#[test]
fn pictures_that_are_the_same_are_kept_once() {
    let doc = document_with(grey_photo(100, 50), b"/Im Do /Im2 Do\n", |doc, page, _| {
        let twin = doc.add_object(grey_photo(100, 50));
        let resources = page.get_mut(b"Resources").unwrap().as_dict_mut().unwrap();
        let xobjects = resources
            .get_mut(b"XObject")
            .unwrap()
            .as_dict_mut()
            .unwrap();
        xobjects.set("Im2", twin);
    });
    let after = run(&saved(doc), Preset::Archive.options());
    assert_eq!(pictures(&load(&after)).len(), 1);
}

#[test]
fn metadata_and_thumbnails_go_only_when_asked() {
    let doc = || {
        document_with(grey_photo(100, 50), DRAW, |doc, page, _| {
            let thumb = doc.add_object(grey_photo(10, 10));
            page.set("Thumb", thumb);
            let info = doc.add_object(dictionary! { "Title" => Object::string_literal("T") });
            doc.trailer.set("Info", info);
        })
    };
    let kept = load(&run(&saved(doc()), Preset::Archive.options()));
    assert_eq!(pictures(&kept).len(), 2);
    assert!(kept.trailer.has(b"Info"));
    let gone = load(&run(&saved(doc()), Preset::Screen.options()));
    assert_eq!(pictures(&gone).len(), 1);
    assert!(!gone.trailer.has(b"Info"));
}

#[test]
fn an_encrypted_file_stays_encrypted_and_cancel_makes_nothing() {
    let bytes = super::tests::encrypted(true, "secret", lopdf::Permissions::all());
    let made = optimise(
        &bytes,
        Some("secret"),
        &Preset::Ebook.options(),
        &Security::Keep,
        &Progress::default(),
    )
    .unwrap()
    .unwrap();
    assert!(
        Document::load_mem(&made.bytes).unwrap().is_encrypted()
            || made.bytes.windows(8).any(|w| w == b"/Encrypt")
    );
    let progress = Progress::default();
    progress.cancel.store(true, Ordering::Relaxed);
    let bytes = saved(document(grey_photo(600, 300)));
    let options = Options::default();
    let made = optimise(&bytes, None, &options, &Security::Keep, &progress);
    assert!(made.unwrap().is_none());
}

#[test]
fn space_adds_up() {
    let bytes = saved(document(grey_photo(600, 300)));
    let found = space(&bytes, None).unwrap();
    assert_eq!(found.total, bytes.len() as u64);
    assert!(found.images > found.total / 2);
    assert!(found.content > 0);
    assert!(found.rest() > 0);
}

#[test]
fn metadata_stays_unfiltered() {
    let mut doc = document(grey_photo(100, 50));
    {
        let xmp = doc.add_object(Stream::new(
            dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
            "<x:xmpmeta>text</x:xmpmeta>".repeat(50).into_bytes(),
        ));
        let catalog = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        let catalog = doc.get_object_mut(catalog).unwrap().as_dict_mut().unwrap();
        catalog.set("Metadata", xmp);
    }
    let after = load(&run(&saved(doc), Preset::Archive.options()));
    let metadata = after
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .find(|s| s.dict.get(b"Type").and_then(Object::as_name).ok() == Some(b"Metadata"))
        .unwrap();
    assert!(!metadata.dict.has(b"Filter"));
}

/// Optimises a real file: `PROBE_PDF=book.pdf [PROBE_OUT=small.pdf] cargo test --release
/// probe_optimise -- --ignored --nocapture`. Prints sizes and times, checks that text and
/// annotations are the same.
#[test]
#[ignore]
fn probe_optimise() {
    let Some(path) = std::env::var_os("PROBE_PDF") else {
        return;
    };
    let bytes = std::fs::read(path).unwrap();
    let start = std::time::Instant::now();
    println!("{:?}", space(&bytes, None).unwrap());
    let progress = Progress::default();
    let options = Preset::Ebook.options();
    let made = optimise(&bytes, None, &options, &Security::Keep, &progress)
        .unwrap()
        .unwrap();
    println!(
        "{} -> {} bytes, {} pictures, {:?}",
        bytes.len(),
        made.bytes.len(),
        progress.total.load(Ordering::Relaxed),
        start.elapsed()
    );
    if let Some(out) = std::env::var_os("PROBE_OUT") {
        std::fs::write(out, &made.bytes).unwrap();
    }
    let (old, new) = (load(&bytes), load(&made.bytes));
    let (before, after) = (old.get_pages(), new.get_pages());
    assert_eq!(before.len(), after.len());
    for (number, page) in &before {
        assert_eq!(
            old.get_page_annotations(*page).map(|a| a.len()).ok(),
            new.get_page_annotations(after[number])
                .map(|a| a.len())
                .ok(),
            "annotations of page {number}"
        );
        assert_eq!(
            old.get_page_content(*page),
            new.get_page_content(after[number]),
            "content of page {number}"
        );
    }
}

/// #192: an optimised PDF/A-1 file gets no object or cross-reference streams and stays compressed.
#[test]
fn an_optimised_pdfa1_file_has_no_object_or_xref_streams() {
    let mut doc = document(grey_photo(1200, 1600));
    let xmp = b"<rdf:Description pdfaid:part=\"1\"/>".to_vec();
    let meta = doc.add_object(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        xmp,
    ));
    doc.catalog_mut().unwrap().set("Metadata", meta);
    use super::tests::{modern, xref_stream};
    for write in [saved, xref_stream, modern] {
        let out = run(&write(doc.clone()), Preset::Ebook.options());
        let has = |what: &str| out.windows(what.len()).any(|w| w == what.as_bytes());
        assert!(has("\nxref\n0 ") && !has("/ObjStm") && !has("/XRef"));
        assert!(has("pdfaid:part") && has("Decode"));
    }
}

#[test]
fn a_picture_drawn_large_on_a_page_with_a_filter_of_its_own_keeps_its_size() {
    let mut doc = document(grey_photo(600, 600));
    let first = doc.get_pages()[&1];
    let mut page = doc.get_dictionary(first).unwrap().clone();
    page.remove(b"Annots");
    // The second page draws it over 600 pt: 72 dpi.
    let mut large = Stream::new(
        dictionary! {},
        b"q 600 0 0 600 0 0 cm /Im Do Q\n".repeat(20),
    );
    large.compress().unwrap();
    let filters = ["Crypt", "FlateDecode"].map(|n| Object::Name(n.into()));
    large.dict.set("Filter", filters.to_vec());
    let content = doc.add_object(large);
    page.set("Contents", content);
    let second = doc.add_object(page);
    let root = doc.get_dictionary(second).unwrap().get(b"Parent").unwrap();
    let root = root.as_reference().unwrap();
    let pages = doc.get_object_mut(root).unwrap().as_dict_mut().unwrap();
    pages.set("Kids", vec![first.into(), second.into()]);
    pages.set("Count", 2);
    let bytes = saved(doc);
    let made = optimise(
        &bytes,
        None,
        &Preset::Screen.options(),
        &Security::Keep,
        &Progress::default(),
    )
    .unwrap();
    let out = made.map_or(bytes, |made| made.bytes);
    assert_eq!(size(pictures(&load(&out))[0]), (600, 600));
}
