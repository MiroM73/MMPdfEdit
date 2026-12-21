//! A realistic scan in the dark pages (issue #182): a page of real text (Helvetica from PDFium, several
//! sizes, a bold and a coloured heading, a caption, a page number, rules) with a noisy photo, rendered
//! at 200 dpi, compressed as a JPEG (ringing around the letters) and embedded as the ONE picture of a
//! page. Every test needs `pdfium.dll` and is skipped without it.

// The pixel slices of bitmaps are read in fours.
#![allow(clippy::chunks_exact_to_as_chunks)]

use super::dark_picture_tests::{near, open_rig, pdf, px, rgb_image};
use super::*;
use crate::pdf::dark::Dark;

/// The page in points.
const PW: usize = 595;
const PH: usize = 842;
/// Source resolution: 200 dpi.
const SRC: f32 = 200.0 / 72.0;

/// A deterministic noise source.
struct Noise(u32);
impl Noise {
    fn next(&mut self) -> i32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 24) as i32
    }
}

fn words(seed: u32, chars: usize) -> String {
    const W: [&str; 16] = [
        "report",
        "the",
        "of",
        "scanning",
        "and",
        "quarterly",
        "results",
        "were",
        "in",
        "line",
        "with",
        "market",
        "growth",
        "customers",
        "pdf",
        "a",
    ];
    let mut n = Noise(seed);
    let mut s = String::new();
    while s.len() < chars {
        let w = W[(n.next() % 16) as usize];
        if s.len() + w.len() + 1 > chars {
            break;
        }
        if !s.is_empty() {
            s.push(' ');
        }
        s += w;
    }
    s
}

/// One text line at (x, y); `tw` is extra word spacing (justified text).
fn line(font: &str, size: f32, x: f32, y: f32, tw: f32, text: &str) -> String {
    format!("BT /{font} {size} Tf {tw} Tw {x} {y} Td ({text}) Tj ET\n")
}

/// The photo of the page: an irregular outline, many colours, noise, dark areas and a detached dark
/// blob; white around it. 600 x 380 pixels.
fn photo_pixels() -> Vec<[u8; 3]> {
    let (w, h) = (600usize, 380usize);
    let mut n = Noise(99);
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = ((x as f32 - 300.0) / 270.0, (y as f32 - 190.0) / 165.0);
            let r = (dx * dx + dy * dy).sqrt();
            let angle = dy.atan2(dx);
            let edge = 1.0 + 0.12 * (5.0 * angle).sin() + 0.06 * (11.0 * angle).cos();
            let blob = ((x as f32 - 585.0).powi(2) + (y as f32 - 40.0).powi(2)).sqrt() < 12.0;
            if r > edge && !blob {
                out.push([255; 3]);
                continue;
            }
            let j = n.next() % 24 - 12;
            let dark = if x < 200 && y > 220 { 0.25 } else { 1.0 };
            let c = |v: f32| ((v * dark) as i32 + j).clamp(0, 255) as u8;
            let (fx, fy) = (x as f32, y as f32);
            out.push([
                c(110.0 + 90.0 * (fx / 60.0).sin()),
                c(120.0 + 80.0 * (fy / 45.0).cos()),
                c(130.0 + 100.0 * ((fx + fy) / 90.0).sin()),
            ]);
        }
    }
    out
}

/// The text areas of the page (left, top, right, bottom in points from the top left) and the photo.
const TEXT_AREAS: [(&str, f32, f32, f32, f32); 9] = [
    ("heading", 50.0, 32.0, 300.0, 58.0),
    ("coloured heading", 50.0, 62.0, 300.0, 84.0),
    ("10 pt justified", 50.0, 90.0, 545.0, 180.0),
    ("8 pt", 50.0, 190.0, 545.0, 240.0),
    ("12 pt", 50.0, 250.0, 545.0, 310.0),
    ("column", 365.0, 330.0, 545.0, 480.0),
    ("caption", 50.0, 525.0, 350.0, 538.0),
    ("10 pt below", 50.0, 540.0, 545.0, 640.0),
    ("page number", 280.0, 800.0, 320.0, 815.0),
];
/// The photo (points from the top left).
const PHOTO: (f32, f32, f32, f32) = (50.0, 332.0, 350.0, 522.0);

/// The source page as it is printed.
fn source_page() -> String {
    let mut c = String::new();
    c += "0 g\n";
    c += &line("F2", 22.0, 50.0, 790.0, 0.0, "Annual Report");
    c += "0.1 0.2 0.8 rg\n";
    c += &line("F2", 14.0, 50.0, 764.0, 0.0, "Section one the findings");
    c += "0 g 50 756 250 1 re f\n";
    for k in 0..6 {
        c += &line(
            "F1",
            10.0,
            50.0,
            736.0 - 13.0 * k as f32,
            3.4,
            &words(k + 1, 90),
        );
    }
    for k in 0..5 {
        c += &line(
            "F1",
            8.0,
            50.0,
            650.0 - 10.4 * k as f32,
            0.0,
            &words(k + 20, 120),
        );
    }
    for k in 0..4 {
        c += &line(
            "F1",
            12.0,
            50.0,
            588.0 - 15.6 * k as f32,
            0.0,
            &words(k + 40, 70),
        );
    }
    for k in 0..11 {
        c += &line(
            "F1",
            10.0,
            365.0,
            505.0 - 13.0 * k as f32,
            0.0,
            &words(k + 60, 30),
        );
    }
    c += "q 300 0 0 190 50 320 cm /Im0 Do Q\n";
    c += &line(
        "F3",
        9.0,
        50.0,
        311.0,
        0.0,
        "Figure one. A sample photograph.",
    );
    for k in 0..8 {
        c += &line(
            "F1",
            10.0,
            50.0,
            290.0 - 13.0 * k as f32,
            3.0,
            &words(k + 80, 90),
        );
    }
    c += "50 182 495 0.6 re f\n";
    for k in 0..3 {
        c += &line(
            "F1",
            8.0,
            50.0,
            170.0 - 10.4 * k as f32,
            0.0,
            &words(k + 100, 120),
        );
    }
    c += &line("F1", 10.0, 294.0, 30.0, 0.0, "12");
    pdf(
        &format!("0 0 {PW} {PH}"),
        "",
        "/XObject<</Im0 5 0 R>>/Font<</F1<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>/F2<</Type/Font/Subtype/Type1/BaseFont/Helvetica-Bold>>/F3<</Type/Font/Subtype/Type1/BaseFont/Helvetica-Oblique>>>>",
        &c,
        &[rgb_image(5, 600, 380, &photo_pixels(), None)],
    )
}

/// The scan: the source page rendered at 200 dpi, a little paper noise, JPEG at quality 80.
fn scan_jpeg() -> Option<(Vec<u8>, usize, usize)> {
    let mut rig = open_rig("real_source", &source_page())?;
    let (w, h) = (
        (PW as f32 * SRC).round() as u32,
        (PH as f32 * SRC).round() as u32,
    );
    let bitmap = rig.whole((w, h), Dark::Off);
    let mut n = Noise(5);
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for p in bitmap.rgba.chunks_exact(4) {
        let j = if p[0] > 240 { -(n.next() % 4) } else { 0 };
        rgb.extend(
            p[..3]
                .iter()
                .map(|&v| (i32::from(v) + j).clamp(0, 255) as u8),
        );
    }
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 80)
        .encode(&rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    Some((out, w as usize, h as usize))
}

/// The one-picture page that holds the scan.
fn scan_page() -> Option<String> {
    let (jpeg, w, h) = scan_jpeg()?;
    let data: String = jpeg.iter().map(|b| format!("{b:02X}")).collect::<String>() + ">";
    let image = format!(
        "5 0 obj<</Type/XObject/Subtype/Image/Width {w}/Height {h}/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter[/ASCIIHexDecode/DCTDecode]/Length {}>>stream\n{data}\nendstream\nendobj\n",
        data.len()
    );
    Some(pdf(
        &format!("0 0 {PW} {PH}"),
        "",
        "/XObject<</Im0 5 0 R>>",
        &format!("q {PW} 0 0 {PH} 0 0 cm /Im0 Do Q"),
        &[image],
    ))
}

fn luma(c: [u8; 3]) -> u32 {
    (u32::from(c[0]) * 3 + u32::from(c[1]) * 6 + u32::from(c[2])) / 10
}

fn dump(name: &str, b: &Bitmap) {
    if std::env::var_os("MM_INK_PNG").is_none() {
        return;
    }
    std::fs::create_dir_all("target/ink_png").unwrap();
    let file = std::fs::File::create(format!("target/ink_png/{name}.png")).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), b.width, b.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(&b.rgba)
        .unwrap();
}

/// The text of a JPEG scan is light on the dark page, block by block, and the photo keeps its pixels.
#[test]
fn the_text_of_a_jpeg_scan_is_readable_and_the_photo_keeps_its_pixels() {
    let _engine = lock_engine();
    let Some(doc) = scan_page() else { return };
    let Some(mut rig) = open_rig("real_scan", &doc) else {
        return;
    };
    for zoom in [1usize, 2] {
        let size = ((PW * zoom) as u32, (PH * zoom) as u32);
        let keep = rig.whole(size, Dark::KeepImages);
        let invert = rig.whole(size, Dark::Invert);
        let off = rig.whole(size, Dark::Off);
        dump(&format!("real_keep_{zoom}"), &keep);
        dump(&format!("real_off_{zoom}"), &off);
        let rect = |r: (f32, f32, f32, f32)| {
            let z = zoom as f32;
            (
                (r.0 * z) as usize,
                (r.1 * z) as usize,
                (r.2 * z) as usize,
                (r.3 * z) as usize,
            )
        };
        for (name, l, t, r, b) in TEXT_AREAS {
            let (x0, y0, x1, y1) = rect((l, t, r, b));
            let (mut text, mut dark) = (0, 0);
            for y in y0..y1 {
                for x in x0..x1 {
                    let o = px(&off, x, y);
                    // A pixel that is clearly ink on paper must be light now.
                    if luma(o) < 90 {
                        text += 1;
                        dark += usize::from(luma(px(&keep, x, y)) < 100);
                    }
                }
            }
            assert!(text > 8, "{name}: {text} ink pixels");
            assert!(
                dark * 20 <= text,
                "zoom {zoom}, {name}: {dark} of {text} ink pixels stay dark"
            );
            let _ = &invert;
        }
        // The photo: the pixels that are not white are the page on paper.
        let (x0, y0, x1, y1) = rect(PHOTO);
        let (mut total, mut same) = (0, 0);
        for y in y0..y1 {
            for x in x0..x1 {
                let o = px(&off, x, y);
                if o.iter().any(|&v| v < 235) {
                    total += 1;
                    same += usize::from(near(px(&keep, x, y), o, 10));
                }
            }
        }
        assert!(total > 20_000 * zoom * zoom, "{total}");
        assert!(
            same * 100 >= total * 97,
            "zoom {zoom}: {same} of {total} photo pixels keep their colours"
        );
    }
}
