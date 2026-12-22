//! Tests of Create PDF (#119): the layout, the reading of every kind of picture and the file made.
//! The pictures are made here (the encoders of the crates the program uses); the rendering of the
//! result by PDFium is tested in `pdf/pdfium_imagepdf_tests.rs`.

use std::io::{Cursor, Read};
use std::sync::atomic::Ordering as Atomic;

use super::*;
use crate::imagepdf_read::{Kind, Space, jpeg_info, probe, read_pictures};

pub(crate) const A4: (f32, f32) = (595.2756, 841.8898);

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

fn assert_near(got: f32, want: f32, what: &str) {
    assert!(near(got, want), "{what}: {got} is not {want}");
}

// ------------------------------------------------------------------------------ the makers

/// The segment APP1 of an EXIF block with the orientation and, when given, the resolution.
pub(crate) fn exif(orientation: u8, dpi: Option<u32>) -> Vec<u8> {
    let mut tiff = b"II*\0\x08\0\0\0".to_vec();
    let entries: Vec<(u16, u16, u32, u32)> = match dpi {
        None => vec![(0x0112, 3, 1, u32::from(orientation))],
        Some(_) => vec![
            (0x0112, 3, 1, u32::from(orientation)),
            (0x011A, 5, 1, 62),
            (0x011B, 5, 1, 70),
            (0x0128, 3, 1, 2),
        ],
    };
    tiff.extend((entries.len() as u16).to_le_bytes());
    for (tag, kind, count, value) in entries {
        tiff.extend(tag.to_le_bytes());
        tiff.extend(kind.to_le_bytes());
        tiff.extend(count.to_le_bytes());
        tiff.extend(value.to_le_bytes());
    }
    tiff.extend([0u8; 4]);
    if let Some(dpi) = dpi {
        for _ in 0..2 {
            tiff.extend(dpi.to_le_bytes());
            tiff.extend(1u32.to_le_bytes());
        }
    }
    let mut segment = vec![0xFF, 0xE1];
    segment.extend(((tiff.len() + 8) as u16).to_be_bytes());
    segment.extend(b"Exif\0\0");
    segment.extend(tiff);
    segment
}

/// The file with `segment` right after the start of image marker.
pub(crate) fn with_segment(jpeg: &[u8], segment: &[u8]) -> Vec<u8> {
    let mut out = jpeg[..2].to_vec();
    out.extend(segment);
    out.extend(&jpeg[2..]);
    out
}

fn encode_jpeg(
    w: u16,
    h: u16,
    data: &[u8],
    color: jpeg_encoder::ColorType,
    dpi: Option<u16>,
    quality: u8,
) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut out, quality);
    if let Some(dpi) = dpi {
        encoder.set_density(jpeg_encoder::PixelDensity::dpi(dpi));
    }
    encoder.encode(data, w, h, color).unwrap();
    out
}

/// A JPEG of `w` x `h`: the left half `left`, the right half `right`.
pub(crate) fn rgb_jpeg(w: u16, h: u16, left: [u8; 3], right: [u8; 3], dpi: Option<u16>) -> Vec<u8> {
    let mut data = Vec::new();
    for _ in 0..h {
        for x in 0..w {
            data.extend(if x < w / 2 { left } else { right });
        }
    }
    encode_jpeg(w, h, &data, jpeg_encoder::ColorType::Rgb, dpi, 95)
}

pub(crate) fn grey_jpeg(w: u16, h: u16, level: u8) -> Vec<u8> {
    let data = vec![level; w as usize * h as usize];
    encode_jpeg(w, h, &data, jpeg_encoder::ColorType::Luma, None, 90)
}

/// A CMYK JPEG (Adobe, stored inverted) of one colour; `cmyk` as inks (0 = none).
pub(crate) fn cmyk_jpeg(w: u16, h: u16, cmyk: [u8; 4]) -> Vec<u8> {
    let data: Vec<u8> = (0..w as usize * h as usize).flat_map(|_| cmyk).collect();
    encode_jpeg(w, h, &data, jpeg_encoder::ColorType::Cmyk, None, 95)
}

pub(crate) struct PngSpec {
    pub color: png::ColorType,
    pub depth: png::BitDepth,
    pub palette: Option<Vec<u8>>,
    pub trns: Option<Vec<u8>>,
    pub ppm: Option<u32>,
}

pub(crate) fn png_file(w: u32, h: u32, spec: PngSpec, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w, h);
    encoder.set_color(spec.color);
    encoder.set_depth(spec.depth);
    if let Some(p) = spec.palette {
        encoder.set_palette(p);
    }
    if let Some(t) = spec.trns {
        encoder.set_trns(t);
    }
    if let Some(ppm) = spec.ppm {
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: ppm,
            yppu: ppm,
            unit: png::Unit::Meter,
        }));
    }
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(data).unwrap();
    writer.finish().unwrap();
    out
}

pub(crate) fn rgb_png(w: u32, h: u32, left: [u8; 3], right: [u8; 3]) -> Vec<u8> {
    let mut data = Vec::new();
    for _ in 0..h {
        for x in 0..w {
            data.extend(if x < w / 2 { left } else { right });
        }
    }
    png_file(
        w,
        h,
        PngSpec {
            color: png::ColorType::Rgb,
            depth: png::BitDepth::Eight,
            palette: None,
            trns: None,
            ppm: None,
        },
        &data,
    )
}

/// A 24 bit bitmap of one colour at `ppm` pixels per metre (0: none).
pub(crate) fn bmp24(w: u32, h: u32, rgb: [u8; 3], ppm: u32) -> Vec<u8> {
    let stride = (w * 3).div_ceil(4) * 4;
    let mut out = b"BM".to_vec();
    out.extend((54 + stride * h).to_le_bytes());
    out.extend([0u8; 4]);
    out.extend(54u32.to_le_bytes());
    out.extend(40u32.to_le_bytes());
    out.extend((w as i32).to_le_bytes());
    out.extend((h as i32).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(24u16.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend((stride * h).to_le_bytes());
    out.extend(ppm.to_le_bytes());
    out.extend(ppm.to_le_bytes());
    out.extend([0u8; 8]);
    for _ in 0..h {
        let mut row = Vec::new();
        for _ in 0..w {
            row.extend([rgb[2], rgb[1], rgb[0]]);
        }
        row.resize(stride as usize, 0);
        out.extend(row);
    }
    out
}

/// Packs a string of `0` and `1` into bytes (the last byte is padded with zero bits).
fn bits(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter(|b| *b == b'0' || *b == b'1').collect();
    digits
        .chunks(8)
        .map(|c| {
            c.iter()
                .enumerate()
                .fold(0u8, |acc, (i, b)| acc | ((b - b'0') << (7 - i)))
        })
        .collect()
}

/// A TIFF of 8 x 4 pixels, CCITT group 4, white is zero: black pixels 2..=5 on every line.
pub(crate) fn g4_tiff() -> Vec<u8> {
    // Line 1: horizontal mode (001), white run 2 (0111), black run 4 (011), then V0 (1) for the
    // rest of the line; lines 2 to 4 are three V0 each; then the end of the block.
    let strip = bits(&format!(
        "001 0111 011 1  {}  000000000001 000000000001",
        "111 ".repeat(3 * 3)
    ));
    let mut tags: Vec<(u16, u16, u32, u32)> = vec![
        (256, 3, 1, 8),
        (257, 3, 1, 4),
        (258, 3, 1, 1),
        (259, 3, 1, 4),
        (262, 3, 1, 0),
        (273, 4, 1, 0),
        (278, 3, 1, 4),
        (279, 4, 1, strip.len() as u32),
    ];
    let ifd_len = 2 + tags.len() * 12 + 4;
    tags[5].3 = (8 + ifd_len) as u32;
    let mut out = b"II*\0\x08\0\0\0".to_vec();
    out.extend((tags.len() as u16).to_le_bytes());
    for (tag, kind, count, value) in tags {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(value.to_le_bytes());
    }
    out.extend([0u8; 4]);
    out.extend(strip);
    out
}

fn inflate(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .read_to_end(&mut out)
        .unwrap();
    out
}

fn raw(p: &Picture) -> (&Space, u8, Vec<u8>) {
    match &p.data {
        Data::Raw {
            space,
            bits,
            deflated,
        } => (space, *bits, inflate(deflated)),
        other => panic!("not a raw picture: {other:?}"),
    }
}

fn one(bytes: Vec<u8>) -> Picture {
    let mut pictures = read_pictures(&mut Cursor::new(bytes), ReadOptions::default()).unwrap();
    assert_eq!(pictures.len(), 1);
    pictures.remove(0)
}

fn read_err(bytes: Vec<u8>) -> ReadError {
    read_pictures(&mut Cursor::new(bytes), ReadOptions::default()).unwrap_err()
}

// ---------------------------------------------------------------------------- the layout

fn opts(size: PageSize, orientation: Orientation, margin_mm: f32) -> Options {
    Options {
        size,
        orientation,
        margin_mm,
        ..Options::default()
    }
}

#[test]
fn own_size_follows_the_picture_and_its_resolution() {
    let o = Options::default();
    // 3000 x 1500 pixels at 300 dpi: 10 x 5 inches.
    let p = place((3000, 1500), (300.0, 300.0), &o);
    assert_eq!((p.page_w, p.page_h), (720.0, 360.0));
    assert_eq!((p.x, p.y, p.w, p.h), (0.0, 0.0, 720.0, 360.0));
    // Other resolutions of the two axes.
    let p = place((100, 100), (100.0, 50.0), &o);
    assert_eq!((p.w, p.h), (72.0, 144.0));
}

#[test]
fn own_size_gets_the_margins_around_the_picture() {
    let o = opts(PageSize::Own, Orientation::Auto, 10.0);
    let m = 10.0 * 72.0 / 25.4;
    let p = place((720, 360), (72.0, 72.0), &o);
    assert_near(p.page_w, 720.0 + 2.0 * m, "page width");
    assert_near(p.page_h, 360.0 + 2.0 * m, "page height");
    assert_near(p.x, m, "x");
    assert_near(p.y, m, "y");
    assert_eq!((p.w, p.h), (720.0, 360.0));
}

#[test]
fn fixed_sizes_fit_and_centre_the_picture() {
    // A square picture on A4 portrait: as wide as the page, centred vertically.
    let p = place(
        (500, 500),
        (96.0, 96.0),
        &opts(PageSize::A4, Orientation::Auto, 0.0),
    );
    assert_near(p.page_w, A4.0, "width");
    assert_near(p.page_h, A4.1, "height");
    assert_near(p.w, A4.0, "picture width");
    assert_near(p.h, A4.0, "picture height");
    assert_near(p.x, 0.0, "x");
    assert_near(p.y, (A4.1 - A4.0) / 2.0, "y");
    // A tall picture is as high as the page, centred sideways.
    let p = place(
        (100, 400),
        (96.0, 96.0),
        &opts(PageSize::A4, Orientation::Auto, 0.0),
    );
    assert_near(p.h, A4.1, "tall: picture height");
    assert_near(p.x, (A4.0 - p.w) / 2.0, "tall: x");
    assert_near(p.w / p.h, 0.25, "tall: aspect ratio");
}

#[test]
fn the_orientation_is_automatic_or_forced() {
    let wide = (400, 200);
    let o = |orientation| opts(PageSize::A4, orientation, 0.0);
    let auto = place(wide, (96.0, 96.0), &o(Orientation::Auto));
    assert_near(
        auto.page_w,
        A4.1,
        "automatic: a wide picture lies on a landscape page",
    );
    assert_near(auto.page_h, A4.0, "automatic: height");
    let tall = place((200, 400), (96.0, 96.0), &o(Orientation::Auto));
    assert_near(
        tall.page_w,
        A4.0,
        "automatic: a tall picture stands on a portrait page",
    );
    let portrait = place(wide, (96.0, 96.0), &o(Orientation::Portrait));
    assert_near(portrait.page_w, A4.0, "forced portrait");
    assert_near(
        portrait.w,
        A4.0,
        "forced portrait: the picture is as wide as the page",
    );
    let landscape = place((200, 400), (96.0, 96.0), &o(Orientation::Landscape));
    assert_near(landscape.page_w, A4.1, "forced landscape");
    assert_near(landscape.h, A4.0, "forced landscape: as high as the page");
    // Letter.
    let letter = place(
        (10, 10),
        (96.0, 96.0),
        &opts(PageSize::Letter, Orientation::Auto, 0.0),
    );
    assert_near(letter.page_w, 612.0, "Letter width");
    assert_near(letter.page_h, 792.0, "Letter height");
}

#[test]
fn margins_shrink_the_area_and_never_swallow_the_page() {
    let m = 20.0 * 72.0 / 25.4;
    let p = place(
        (100, 100),
        (96.0, 96.0),
        &opts(PageSize::A4, Orientation::Auto, 20.0),
    );
    assert_near(p.w, A4.0 - 2.0 * m, "picture width inside the margins");
    assert_near(p.x, m, "x");
    // An absurd margin leaves 10 % of the shorter side for the picture.
    let p = place(
        (100, 100),
        (96.0, 96.0),
        &opts(PageSize::A4, Orientation::Auto, 5000.0),
    );
    assert!(p.w >= A4.0 * 0.09 && p.w <= A4.0 * 0.11, "{}", p.w);
    assert!(p.x > 0.0 && p.y > 0.0);
    // Not a number.
    let p = place(
        (100, 100),
        (96.0, 96.0),
        &opts(PageSize::A4, Orientation::Auto, f32::NAN),
    );
    assert_near(p.w, A4.0, "NaN margin");
}

#[test]
fn a_small_picture_fills_the_area_of_a_fixed_page() {
    let p = place(
        (16, 16),
        (96.0, 96.0),
        &opts(PageSize::A4, Orientation::Auto, 0.0),
    );
    assert_near(p.w, A4.0, "enlarged to the page");
}

#[test]
fn tiny_and_huge_pages_are_brought_into_the_range_readers_show() {
    // 100 pixels at 5000 dpi would be 1.4 points.
    let p = place((100, 100), (5000.0, 5000.0), &Options::default());
    assert!(
        p.page_w >= 3.0 - 1e-3 && p.page_w <= 14_400.0,
        "{}",
        p.page_w
    );
    assert_near(p.page_w, p.page_h, "stays square");
    // 10000 pixels at 10 dpi would be 72000 points.
    let p = place((10_000, 5000), (10.0, 10.0), &Options::default());
    assert_near(p.page_w, 14_400.0, "huge width");
    assert_near(p.page_h, 7200.0, "huge height keeps the aspect ratio");
    assert_eq!((p.x, p.y), (0.0, 0.0));
}

#[test]
fn a_picture_that_is_turned_by_its_orientation_is_placed_as_shown() {
    let mut p = one(rgb_jpeg(40, 20, [255, 0, 0], [0, 0, 255], Some(144)));
    assert_eq!(p.shown_pixels(), (40, 20));
    p.orientation = 6;
    assert_eq!(p.shown_pixels(), (20, 40));
    let at = place(p.shown_pixels(), p.shown_dpi(), &Options::default());
    assert_eq!((at.page_w, at.page_h), (10.0, 20.0));
}

#[test]
fn natural_order_counts_numbers_by_value() {
    let mut names = [
        "scan10.png",
        "Scan2.png",
        "scan1.png",
        "scan02.png",
        "a.png",
        "scan 3.png",
    ];
    names.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(
        names,
        [
            "a.png",
            "scan 3.png",
            "scan1.png",
            "Scan2.png",
            "scan02.png",
            "scan10.png"
        ]
    );
    assert_eq!(natural_cmp("a", "A"), Ordering::Equal);
    assert_eq!(natural_cmp("x9", "x10"), Ordering::Less);
    assert_eq!(natural_cmp("x", "x1"), Ordering::Less);
    assert_eq!(natural_cmp("", ""), Ordering::Equal);
    // A number longer than any integer type.
    assert_eq!(
        natural_cmp("p99999999999999999999999", "p100000000000000000000000"),
        Ordering::Less
    );
}

#[test]
fn page_sizes_and_orientations_have_stable_numbers_and_names() {
    for size in PageSize::ALL {
        assert_eq!(PageSize::from_number(size.number()), size);
    }
    for o in Orientation::ALL {
        assert_eq!(Orientation::from_number(o.number()), o);
    }
    assert_eq!(PageSize::from_number(99), PageSize::Own);
    assert_eq!(PageSize::parse("A4"), Some(PageSize::A4));
    assert_eq!(PageSize::parse(" Letter "), Some(PageSize::Letter));
    assert_eq!(PageSize::parse("own"), Some(PageSize::Own));
    assert_eq!(PageSize::parse("a3"), None);
}

// ------------------------------------------------------------------------------- JPEG

#[test]
fn a_jpeg_is_embedded_as_the_same_bytes() {
    let file = with_segment(
        &rgb_jpeg(32, 16, [200, 30, 30], [30, 30, 200], Some(300)),
        &exif(1, None),
    );
    let picture = one(file.clone());
    let Data::Jpeg {
        bytes,
        components,
        inverted,
    } = &picture.data
    else {
        panic!("not a JPEG: {picture:?}");
    };
    assert_eq!((bytes, *components, *inverted), (&file, 3, false));
    // The stream of the PDF is the file.
    let mut builder = PdfBuilder::new(Options::default());
    builder.add(&picture);
    let pdf = Document::load_mem(&builder.finish().unwrap()).unwrap();
    let streams: Vec<&Stream> = pdf
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| {
            s.dict
                .get(b"Subtype")
                .is_ok_and(|n| n.as_name().unwrap() == b"Image")
        })
        .collect();
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].content, file);
    assert_eq!(
        streams[0].dict.get(b"Filter").unwrap().as_name().unwrap(),
        b"DCTDecode"
    );
    assert_eq!(
        streams[0]
            .dict
            .get(b"ColorSpace")
            .unwrap()
            .as_name()
            .unwrap(),
        b"DeviceRGB"
    );
}

#[test]
fn the_resolution_comes_from_jfif_or_exif_and_absurd_ones_are_dropped() {
    let plain = rgb_jpeg(8, 8, [0; 3], [0; 3], None);
    let jfif = rgb_jpeg(8, 8, [0; 3], [0; 3], Some(200));
    assert_eq!(one(jfif.clone()).dpi, Some((200.0, 200.0)));
    // The encoder writes a JFIF block with a density of 1 per inch without a resolution: absurd.
    let p = one(plain.clone());
    assert_eq!(p.dpi, None, "{:?}", p.dpi);
    assert_eq!(p.shown_dpi(), (96.0, 96.0));
    // EXIF.
    let p = one(with_segment(&plain, &exif(1, Some(150))));
    assert_eq!(p.dpi, Some((150.0, 150.0)));
    // Too low and too high.
    assert_eq!(one(with_segment(&plain, &exif(1, Some(5)))).dpi, None);
    assert_eq!(one(with_segment(&plain, &exif(1, Some(9000)))).dpi, None);
}

#[test]
fn the_exif_orientation_is_kept_out_of_the_pixels() {
    let base = rgb_jpeg(40, 20, [255, 0, 0], [0, 0, 255], Some(100));
    for orientation in 1..=8u8 {
        let file = with_segment(&base, &exif(orientation, None));
        let p = one(file.clone());
        assert_eq!(p.orientation, orientation);
        assert_eq!((p.width, p.height), (40, 20), "the pixels stay as stored");
        let (w, h) = p.shown_pixels();
        assert_eq!(
            (w, h) == (20, 40),
            orientation >= 5,
            "orientation {orientation}"
        );
        assert!(matches!(&p.data, Data::Jpeg { bytes, .. } if *bytes == file));
    }
    // A value out of range is no orientation.
    let p = one(with_segment(&base, &exif(9, None)));
    assert_eq!(p.orientation, 1);
}

#[test]
fn grey_rgb_and_cmyk_jpegs_get_their_colour_space() {
    let grey = one(grey_jpeg(8, 8, 100));
    assert!(matches!(
        grey.data,
        Data::Jpeg {
            components: 1,
            inverted: false,
            ..
        }
    ));
    let cmyk = cmyk_jpeg(8, 8, [255, 0, 0, 0]);
    let info = jpeg_info(&cmyk, false).unwrap();
    assert_eq!((info.components, info.adobe), (4, true));
    let p = one(cmyk.clone());
    assert!(
        matches!(&p.data, Data::Jpeg { components: 4, inverted: true, bytes } if *bytes == cmyk)
    );
    let mut builder = PdfBuilder::new(Options::default());
    builder.add(&p);
    let pdf = Document::load_mem(&builder.finish().unwrap()).unwrap();
    let image = pdf
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .find(|s| s.dict.has(b"Decode"))
        .expect("an image with /Decode");
    assert_eq!(
        image.dict.get(b"ColorSpace").unwrap().as_name().unwrap(),
        b"DeviceCMYK"
    );
    assert_eq!(
        image.dict.get(b"Decode").unwrap().as_array().unwrap().len(),
        8
    );
}

#[test]
fn recompressing_makes_another_jpeg_of_the_same_picture() {
    let file = with_segment(
        &rgb_jpeg(64, 64, [200, 20, 20], [20, 20, 200], Some(300)),
        &exif(6, None),
    );
    let again = read_pictures(
        &mut Cursor::new(file.clone()),
        ReadOptions {
            keep_jpeg: false,
            quality: 30,
        },
    )
    .unwrap()
    .remove(0);
    let Data::Jpeg {
        bytes, components, ..
    } = &again.data
    else {
        panic!("not a JPEG");
    };
    assert_ne!(*bytes, file);
    assert!(bytes.len() < file.len(), "{} < {}", bytes.len(), file.len());
    assert_eq!((*components, again.orientation, again.width), (3, 6, 64));
    assert_eq!(jpeg_info(bytes, false).unwrap().components, 3);
    // A CMYK picture cannot be encoded again here: it stays as it is.
    let cmyk = cmyk_jpeg(8, 8, [0, 255, 0, 0]);
    let kept = read_pictures(
        &mut Cursor::new(cmyk.clone()),
        ReadOptions {
            keep_jpeg: false,
            quality: 30,
        },
    )
    .unwrap()
    .remove(0);
    assert!(matches!(&kept.data, Data::Jpeg { bytes, .. } if *bytes == cmyk));
}

// -------------------------------------------------------------------------------- PNG

#[test]
fn a_palette_png_stays_a_palette() {
    // 4 x 2 pixels, 2 bits each, indices 0 1 2 3 / 3 2 1 0.
    let palette = vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 10, 20, 30];
    let file = png_file(
        4,
        2,
        PngSpec {
            color: png::ColorType::Indexed,
            depth: png::BitDepth::Two,
            palette: Some(palette.clone()),
            trns: None,
            ppm: Some(11811),
        },
        &[0b0001_1011, 0b1110_0100],
    );
    let p = one(file);
    let (space, bits, samples) = raw(&p);
    assert_eq!(*space, Space::Indexed { palette });
    assert_eq!(bits, 2);
    assert_eq!(samples, [0b0001_1011, 0b1110_0100]);
    let (x, y) = p.dpi.unwrap();
    assert!(
        (x - 300.0).abs() < 0.1 && (y - 300.0).abs() < 0.1,
        "{x} {y}"
    );
}

#[test]
fn a_png_with_alpha_is_shown_on_white_and_stays_lossless() {
    // One red pixel, one half transparent red, one transparent.
    let data = [255, 0, 0, 255, 255, 0, 0, 128, 9, 9, 9, 0];
    let file = png_file(
        3,
        1,
        PngSpec {
            color: png::ColorType::Rgba,
            depth: png::BitDepth::Eight,
            palette: None,
            trns: None,
            ppm: None,
        },
        &data,
    );
    let p = one(file);
    let (space, bits, samples) = raw(&p);
    assert_eq!((*space == Space::Rgb, bits), (true, 8));
    assert_eq!(&samples[..3], [255, 0, 0]);
    assert_eq!(&samples[3..6], [255, 127, 127]);
    assert_eq!(&samples[6..], [255, 255, 255]);
    assert_eq!(p.dpi, None);
}

#[test]
fn a_palette_png_with_transparency_is_shown_on_white() {
    let file = png_file(
        2,
        1,
        PngSpec {
            color: png::ColorType::Indexed,
            depth: png::BitDepth::Eight,
            palette: Some(vec![0, 0, 0, 0, 255, 0]),
            trns: Some(vec![255, 0]),
            ppm: None,
        },
        &[0, 1],
    );
    let (space, bits, samples) = raw(&one(file)).clone_parts();
    assert_eq!((space, bits), (Space::Rgb, 8));
    assert_eq!(samples, [0, 0, 0, 255, 255, 255]);
}

trait CloneParts {
    fn clone_parts(self) -> (Space, u8, Vec<u8>);
}

impl CloneParts for (&Space, u8, Vec<u8>) {
    fn clone_parts(self) -> (Space, u8, Vec<u8>) {
        (self.0.clone(), self.1, self.2)
    }
}

#[test]
fn a_16_bit_png_becomes_8_bit_and_a_1_bit_png_stays_1_bit() {
    // Two RGB pixels of 16 bits.
    let data = [
        0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xFF, 0xFF, 0x00, 0x00, 0x80, 0x00,
    ];
    let file = png_file(
        2,
        1,
        PngSpec {
            color: png::ColorType::Rgb,
            depth: png::BitDepth::Sixteen,
            palette: None,
            trns: None,
            ppm: None,
        },
        &data,
    );
    let (space, bits, samples) = raw(&one(file)).clone_parts();
    assert_eq!((space, bits), (Space::Rgb, 8));
    assert_eq!(samples, [0x12, 0x56, 0x9A, 0xFF, 0x00, 0x80]);
    // 16 bit grey.
    let file = png_file(
        2,
        1,
        PngSpec {
            color: png::ColorType::Grayscale,
            depth: png::BitDepth::Sixteen,
            palette: None,
            trns: None,
            ppm: None,
        },
        &[0xAB, 0xCD, 0x00, 0x01],
    );
    let (space, bits, samples) = raw(&one(file)).clone_parts();
    assert_eq!((space, bits, samples), (Space::Gray, 8, vec![0xAB, 0x00]));
    // 1 bit grey, 10 pixels wide: rows are padded to bytes and stay so.
    let file = png_file(
        10,
        2,
        PngSpec {
            color: png::ColorType::Grayscale,
            depth: png::BitDepth::One,
            palette: None,
            trns: None,
            ppm: None,
        },
        &[0b1010_1010, 0b1100_0000, 0b0101_0101, 0b0100_0000],
    );
    let (space, bits, samples) = raw(&one(file)).clone_parts();
    assert_eq!((space, bits), (Space::Gray, 1));
    assert_eq!(
        samples,
        [0b1010_1010, 0b1100_0000, 0b0101_0101, 0b0100_0000]
    );
}

#[test]
fn a_png_is_never_turned_into_a_jpeg() {
    let p = one(rgb_png(64, 64, [10, 200, 10], [200, 10, 10]));
    let (space, bits, samples) = raw(&p).clone_parts();
    assert_eq!((space, bits, samples.len()), (Space::Rgb, 8, 64 * 64 * 3));
    assert_eq!(&samples[..3], [10, 200, 10]);
    assert_eq!(&samples[samples.len() - 3..], [200, 10, 10]);
}

// -------------------------------------------------------------------------------- BMP

#[test]
fn a_bitmap_is_read_with_its_resolution_and_simplified() {
    let p = one(bmp24(5, 3, [10, 120, 230], 11811));
    let (space, bits, samples) = raw(&p).clone_parts();
    assert_eq!((space, bits, samples.len()), (Space::Rgb, 8, 5 * 3 * 3));
    assert_eq!(&samples[..3], [10, 120, 230]);
    let (x, _) = p.dpi.unwrap();
    assert!((x - 300.0).abs() < 0.1);
    // No resolution in the header.
    assert_eq!(one(bmp24(2, 2, [1, 2, 3], 0)).dpi, None);
    // Grey stays grey, black and white stays one bit.
    let (space, bits, _) = raw(&one(bmp24(9, 2, [90, 90, 90], 0))).clone_parts();
    assert_eq!((space, bits), (Space::Gray, 8));
    let p = one(bmp24(9, 2, [255, 255, 255], 0));
    let (space, bits, samples) = raw(&p).clone_parts();
    assert_eq!((space, bits), (Space::Gray, 1));
    assert_eq!(samples, [0xFF, 0x80, 0xFF, 0x80]);
}

// ------------------------------------------------------------------------------- TIFF

fn tiff_pages(pages: &[(u32, u32, u8)], dpi: Option<u32>) -> Vec<u8> {
    use tiff::encoder::{Rational, TiffEncoder, colortype};
    let mut out = Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut out).unwrap();
    for &(w, h, value) in pages {
        // Odd pages are grey, even ones colour.
        if value % 2 == 1 {
            let mut image = encoder.new_image::<colortype::Gray8>(w, h).unwrap();
            if let Some(d) = dpi {
                image.resolution(tiff::tags::ResolutionUnit::Inch, Rational { n: d, d: 1 });
            }
            image.write_data(&vec![value; (w * h) as usize]).unwrap();
        } else {
            let mut image = encoder.new_image::<colortype::RGB8>(w, h).unwrap();
            if let Some(d) = dpi {
                image.resolution(tiff::tags::ResolutionUnit::Inch, Rational { n: d, d: 1 });
            }
            image
                .write_data(
                    &(0..w * h)
                        .flat_map(|_| [value, 0, 255])
                        .collect::<Vec<u8>>(),
                )
                .unwrap();
        }
    }
    out.into_inner()
}

#[test]
fn every_page_of_a_tiff_is_a_picture() {
    let file = tiff_pages(&[(8, 4, 1), (6, 6, 2), (4, 9, 3)], Some(200));
    let info = probe(&mut Cursor::new(file.clone())).unwrap();
    assert_eq!(
        (info.kind, info.width, info.height, info.pages),
        (Kind::Tiff, 8, 4, 3)
    );
    let pictures = read_pictures(&mut Cursor::new(file), ReadOptions::default()).unwrap();
    assert_eq!(pictures.len(), 3);
    assert_eq!(
        pictures
            .iter()
            .map(|p| (p.width, p.height))
            .collect::<Vec<_>>(),
        [(8, 4), (6, 6), (4, 9)]
    );
    assert!(pictures.iter().all(|p| p.dpi == Some((200.0, 200.0))));
    let (space, bits, samples) = raw(&pictures[0]).clone_parts();
    assert_eq!((space, bits, samples), (Space::Gray, 8, vec![1; 32]));
    let (space, _, samples) = raw(&pictures[1]).clone_parts();
    assert_eq!(space, Space::Rgb);
    assert_eq!(&samples[..3], [2, 0, 255]);
    // Three pages in the PDF, each as large as its picture at 200 dpi.
    let mut builder = PdfBuilder::new(Options::default());
    pictures.iter().for_each(|p| builder.add(p));
    let pdf = Document::load_mem(&builder.finish().unwrap()).unwrap();
    assert_eq!(pdf.get_pages().len(), 3);
}

#[test]
fn a_black_and_white_fax_tiff_stays_one_bit() {
    let file = g4_tiff();
    let info = probe(&mut Cursor::new(file.clone())).unwrap();
    assert_eq!((info.width, info.height, info.pages), (8, 4, 1));
    let p = one(file);
    let (space, bits, samples) = raw(&p).clone_parts();
    assert_eq!((space, bits), (Space::Gray, 1));
    // PDF gray: 0 = black. Pixels 2 to 5 of every line are black: 11000011.
    assert_eq!(samples, [0b1100_0011; 4]);
}

#[test]
fn a_palette_tiff_keeps_its_palette_and_a_cmyk_tiff_its_inks() {
    use tiff::encoder::{TiffEncoder, colortype};
    let mut out = Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut out).unwrap();
    encoder
        .write_image::<colortype::CMYK8>(2, 1, &[0, 0, 0, 0, 255, 0, 0, 0])
        .unwrap();
    let p = one(out.into_inner());
    let (space, bits, samples) = raw(&p).clone_parts();
    assert_eq!(
        (space, bits, samples),
        (Space::Cmyk, 8, vec![0, 0, 0, 0, 255, 0, 0, 0])
    );
}

// ------------------------------------------------------------------- bad files and limits

#[test]
fn files_that_cannot_be_read_get_their_own_error() {
    assert_eq!(read_err(Vec::new()), ReadError::Empty);
    assert_eq!(
        read_err(b"just some text".to_vec()),
        ReadError::Unrecognised
    );
    assert_eq!(
        read_err(b"%PDF-1.4 not a picture".to_vec()),
        ReadError::Unrecognised
    );
    let jpeg = rgb_jpeg(32, 32, [1, 2, 3], [4, 5, 6], None);
    // Cut in the middle of the scan, and right after the start marker.
    assert!(matches!(
        read_err(jpeg[..jpeg.len() / 2].to_vec()),
        ReadError::Damaged(_)
    ));
    assert!(matches!(
        read_err(vec![0xFF, 0xD8, 0xFF]),
        ReadError::Damaged(_)
    ));
    let png = rgb_png(16, 16, [1; 3], [2; 3]);
    assert!(matches!(
        read_err(png[..png.len() / 2].to_vec()),
        ReadError::Damaged(_)
    ));
    assert!(matches!(
        read_err(png[..20].to_vec()),
        ReadError::Damaged(_)
    ));
    let bmp = bmp24(8, 8, [1; 3], 0);
    assert!(matches!(
        read_err(bmp[..60].to_vec()),
        ReadError::Damaged(_)
    ));
    assert!(matches!(read_err(b"BM".to_vec()), ReadError::Damaged(_)));
    let tiff = tiff_pages(&[(8, 8, 2)], None);
    assert!(matches!(
        read_err(tiff[..30].to_vec()),
        ReadError::Damaged(_) | ReadError::Io(_)
    ));
    assert!(matches!(
        read_err(b"II*\0".to_vec()),
        ReadError::Damaged(_) | ReadError::Io(_)
    ));
    // Every message is text.
    assert!(!ReadError::Empty.message().is_empty());
}

#[test]
fn absurd_sizes_are_refused_before_anything_is_allocated() {
    // A PNG header that says 100000 x 100000 (and nothing else).
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::new();
    ihdr.extend(100_000u32.to_be_bytes());
    ihdr.extend(100_000u32.to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    let chunk = |name: &[u8; 4], body: &[u8]| {
        let mut c = (body.len() as u32).to_be_bytes().to_vec();
        let mut crc = crc32fast::Hasher::new();
        crc.update(name);
        crc.update(body);
        c.extend(name);
        c.extend(body);
        c.extend(crc.finalize().to_be_bytes());
        c
    };
    png.extend(chunk(b"IHDR", &ihdr));
    png.extend(chunk(b"IDAT", &[0x78, 0x9C]));
    assert!(matches!(
        read_err(png.clone()),
        ReadError::TooBig { width: 100_000, .. }
    ));
    assert!(matches!(
        probe(&mut Cursor::new(png)),
        Err(ReadError::TooBig { .. })
    ));
    // A JPEG that says 65535 x 65535.
    let mut jpeg = rgb_jpeg(16, 16, [1; 3], [2; 3], None);
    let sof = jpeg.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
    jpeg[sof + 5..sof + 9].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
    assert!(matches!(read_err(jpeg.clone()), ReadError::TooBig { .. }));
    assert!(matches!(
        probe(&mut Cursor::new(jpeg)),
        Err(ReadError::TooBig { .. })
    ));
    // A bitmap of 40000 x 40000.
    let mut bmp = bmp24(2, 2, [1; 3], 0);
    bmp[18..22].copy_from_slice(&40_000i32.to_le_bytes());
    bmp[22..26].copy_from_slice(&40_000i32.to_le_bytes());
    assert!(read_err(bmp.clone()) != ReadError::Empty);
    assert!(matches!(
        probe(&mut Cursor::new(bmp)),
        Err(ReadError::TooBig { .. })
    ));
}

#[test]
fn the_kind_comes_from_the_first_bytes_not_from_the_name() {
    let dir = temp_dir("kind");
    let png = rgb_png(8, 8, [1; 3], [2; 3]);
    let named_wrongly = dir.join("picture.jpg");
    std::fs::write(&named_wrongly, &png).unwrap();
    let info = probe_file(&named_wrongly).unwrap();
    assert_eq!((info.kind, info.width, info.height), (Kind::Png, 8, 8));
    assert!(is_picture_file(&named_wrongly));
    let text = dir.join("notes.png");
    std::fs::write(&text, "not a picture").unwrap();
    assert_eq!(probe_file(&text), Err(ReadError::Unrecognised));
    assert!(!is_picture_file(&text));
    let pdf = dir.join("a.pdf");
    std::fs::write(&pdf, "%PDF-1.4\n").unwrap();
    assert!(!is_picture_file(&pdf));
    assert!(matches!(
        probe_file(&dir.join("missing.png")),
        Err(ReadError::Io(_))
    ));
    std::fs::write(dir.join("empty.png"), "").unwrap();
    assert_eq!(probe_file(&dir.join("empty.png")), Err(ReadError::Empty));
    std::fs::remove_dir_all(&dir).unwrap();
}

// --------------------------------------------------------------------- the whole conversion

pub(crate) fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("mmpdfedit-imagepdf-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn pages_of(pdf: &[u8]) -> Vec<(f32, f32)> {
    let doc = Document::load_mem(pdf).unwrap();
    doc.get_pages()
        .values()
        .map(|id| {
            let page = doc.get_dictionary(*id).unwrap();
            let b = page.get(b"MediaBox").unwrap().as_array().unwrap();
            let f = |i: usize| b[i].as_float().unwrap();
            (f(2) - f(0), f(3) - f(1))
        })
        .collect()
}

#[test]
fn ten_pictures_become_ten_pages_of_the_chosen_size() {
    let dir = temp_dir("ten");
    let mut files = Vec::new();
    for i in 0..10u32 {
        let path = dir.join(format!("p{i}.png"));
        // Wide and tall pictures alternate.
        let (w, h) = if i % 2 == 0 { (60, 30) } else { (30, 60) };
        std::fs::write(&path, rgb_png(w, h, [i as u8 * 20, 0, 0], [0, 0, 0])).unwrap();
        files.push(path);
    }
    let progress = Progress::default();
    let Outcome::Done {
        pdf,
        pages,
        skipped,
    } = convert(
        &Source::files(&files),
        &opts(PageSize::A4, Orientation::Auto, 5.0),
        &progress,
        false,
    )
    else {
        panic!("not done");
    };
    assert_eq!((pages, skipped.len()), (10, 0));
    assert_eq!(progress.done.load(Atomic::Relaxed), 10);
    let sizes = pages_of(&pdf);
    assert_eq!(sizes.len(), 10);
    for (i, (w, h)) in sizes.iter().enumerate() {
        let (want_w, want_h) = if i % 2 == 0 {
            (A4.1, A4.0)
        } else {
            (A4.0, A4.1)
        };
        assert!(near(*w, want_w) && near(*h, want_h), "page {i}: {w} x {h}");
    }
    // The own size: the size of each picture at 96 dpi (it states none).
    let Outcome::Done { pdf, .. } = convert(
        &Source::files(&files),
        &Options::default(),
        &progress,
        false,
    ) else {
        panic!("not done");
    };
    let sizes = pages_of(&pdf);
    assert!(
        near(sizes[0].0, 45.0) && near(sizes[0].1, 22.5),
        "{:?}",
        sizes[0]
    );
    assert!(
        near(sizes[1].0, 22.5) && near(sizes[1].1, 45.0),
        "{:?}",
        sizes[1]
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_that_fails_stops_or_is_skipped() {
    let dir = temp_dir("skip");
    let good = dir.join("a.png");
    let bad = dir.join("b.jpg");
    let tiff = dir.join("c.tif");
    std::fs::write(&good, rgb_png(8, 8, [1; 3], [2; 3])).unwrap();
    std::fs::write(&bad, "broken").unwrap();
    std::fs::write(&tiff, tiff_pages(&[(8, 8, 1), (8, 8, 2)], None)).unwrap();
    let files = vec![good.clone(), bad.clone(), tiff.clone()];
    let progress = Progress::default();
    match convert(
        &Source::files(&files),
        &Options::default(),
        &progress,
        false,
    ) {
        Outcome::Failed(f) => assert_eq!((f.path, f.error), (bad.clone(), ReadError::Unrecognised)),
        other => panic!("{other:?}"),
    }
    match convert(&Source::files(&files), &Options::default(), &progress, true) {
        Outcome::Done {
            pdf,
            pages,
            skipped,
        } => {
            assert_eq!(pages, 3, "one picture and two TIFF pages");
            assert_eq!(pages_of(&pdf).len(), 3);
            assert_eq!(skipped.len(), 1);
            assert_eq!(skipped[0].path, bad);
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        convert(&Source::files(&[bad]), &Options::default(), &progress, true),
        Outcome::Empty
    ));
    assert!(matches!(
        convert(&[], &Options::default(), &progress, true),
        Outcome::Empty
    ));
    progress.cancel.store(true, Atomic::Relaxed);
    assert!(matches!(
        convert(
            &Source::files(&[good]),
            &Options::default(),
            &progress,
            true
        ),
        Outcome::Cancelled
    ));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_pages_of_the_file_are_in_the_order_of_the_list() {
    let dir = temp_dir("order");
    let mut files = Vec::new();
    for (name, w) in [("b.png", 10u32), ("a.png", 20), ("c.png", 30)] {
        let path = dir.join(name);
        std::fs::write(&path, rgb_png(w, 10, [1; 3], [2; 3])).unwrap();
        files.push(path);
    }
    let Outcome::Done { pdf, .. } = convert(
        &Source::files(&files),
        &Options::default(),
        &Progress::default(),
        false,
    ) else {
        panic!("not done");
    };
    let widths: Vec<f32> = pages_of(&pdf).iter().map(|s| s.0).collect();
    assert_eq!(widths, [7.5, 15.0, 22.5]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_picture_from_the_clipboard_is_shown_on_white() {
    let p = Picture::from_rgba(2, 1, &[0, 0, 255, 255, 1, 2, 3, 0]).unwrap();
    let (space, bits, samples) = raw(&p).clone_parts();
    assert_eq!(
        (space, bits, samples),
        (Space::Rgb, 8, vec![0, 0, 255, 255, 255, 255])
    );
    assert!(Picture::from_rgba(2, 2, &[0; 4]).is_err());
    assert!(Picture::from_rgba(0, 2, &[]).is_err());
}

#[test]
fn the_command_line_makes_a_pdf_of_pictures() {
    use crate::cliconvert::{Job, run};
    use crate::export::Target;
    let dir = temp_dir("cli");
    let (a, b, bad) = (dir.join("a.jpg"), dir.join("b.png"), dir.join("c.png"));
    std::fs::write(&a, rgb_jpeg(30, 20, [1; 3], [2; 3], Some(150))).unwrap();
    std::fs::write(&b, rgb_png(20, 30, [1; 3], [2; 3])).unwrap();
    std::fs::write(&bad, "not a picture").unwrap();
    let job = |files: Vec<PathBuf>, output: Option<PathBuf>, size| Job {
        files,
        target: Target::Images,
        page: None,
        dpi: 150,
        output,
        ocr_language: None,
        split: None,
        split_name: None,
        merge: crate::splitmerge::MergeOptions::default(),
        page_size: size,
        keep_headers: false,
        no_pictures: false,
        fill: crate::fillform::FillOptions::default(),
    };
    let out = dir.join("out.pdf");
    let report = run(&job(
        vec![a.clone(), b.clone()],
        Some(out.clone()),
        Some(PageSize::A4),
    ))
    .unwrap();
    assert!(report.contains("out.pdf"), "{report}");
    let sizes = pages_of(&std::fs::read(&out).unwrap());
    assert_eq!(sizes.len(), 2);
    assert!(
        near(sizes[0].0, A4.1) && near(sizes[1].0, A4.0),
        "{sizes:?}"
    );
    // No output given: next to the first picture, named after it.
    run(&job(vec![b.clone()], None, None)).unwrap();
    assert_eq!(
        pages_of(&std::fs::read(dir.join("b.pdf")).unwrap()).len(),
        1
    );
    // A picture that cannot be read ends the run with its name, and nothing is written.
    let never = dir.join("never.pdf");
    let error = run(&job(vec![a.clone(), bad], Some(never.clone()), None)).unwrap_err();
    assert!(error.contains("c.png"), "{error}");
    assert!(!never.exists());
    // Not over one of the pictures.
    assert!(run(&job(vec![a.clone()], Some(a), None)).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}
