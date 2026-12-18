//! Create PDF (#119) seen by PDFium: the pages of the file made from pictures have the size asked
//! for and show the colours of the pictures, upright. Need `pdfium.dll` (skipped without it).

use super::*;
use crate::imagepdf::tests::{
    A4, PngSpec, bmp24, cmyk_jpeg, exif, g4_tiff, png_file, rgb_jpeg, rgb_png, temp_dir,
    with_segment,
};
use crate::imagepdf::{self, Options, Orientation, PageSize as Paper, Source};
use crate::pageview::Turn;
use crate::pdf::Tile;
use crate::splitmerge::Progress;

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];

/// A PDF made from the files, opened and ready to render.
struct Made {
    backend: PdfiumBackend,
    pages: Vec<PageSize>,
    dir: std::path::PathBuf,
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn make(name: &str, files: &[Vec<u8>], options: Options) -> Option<Made> {
    let dir = temp_dir(&format!("pdfium-{name}"));
    let mut paths = Vec::new();
    for (i, bytes) in files.iter().enumerate() {
        let path = dir.join(format!("picture{i:02}"));
        std::fs::write(&path, bytes).unwrap();
        paths.push(path);
    }
    let imagepdf::Outcome::Done { pdf, pages, .. } = imagepdf::convert(
        &Source::files(&paths),
        &options,
        &Progress::default(),
        false,
    ) else {
        panic!("the conversion failed");
    };
    assert!(pages >= files.len());
    let out = dir.join("out.pdf");
    std::fs::write(&out, pdf).unwrap();
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        let _ = std::fs::remove_dir_all(&dir);
        return None;
    };
    let info = backend.open(1, &out, None).unwrap();
    Some(Made {
        backend,
        pages: info.pages,
        dir,
    })
}

impl Made {
    /// The page rendered `scale` pixels per point.
    fn render(&mut self, page: usize, scale: f32) -> Bitmap {
        let size = self.pages[page];
        let (w, h) = (
            (size.width * scale).round() as u32,
            (size.height * scale).round() as u32,
        );
        self.backend
            .render(&RenderSpec {
                doc: 1,
                page,
                width: w,
                height: h,
                tile: Tile { x: 0, y: 0, w, h },
                dark: Dark::Off,
                revision: 0,
                turn: Turn::R0,
            })
            .unwrap()
    }
}

/// The colour at the fraction (`fx`, `fy`) of the bitmap, from the top left corner.
fn at(b: &Bitmap, fx: f32, fy: f32) -> [u8; 3] {
    let x = ((b.width as f32 * fx) as u32).min(b.width - 1);
    let y = ((b.height as f32 * fy) as u32).min(b.height - 1);
    let i = ((y * b.width + x) * 4) as usize;
    [b.rgba[i], b.rgba[i + 1], b.rgba[i + 2]]
}

fn is_near(got: [u8; 3], want: [u8; 3], what: &str) {
    assert!(
        got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 14),
        "{what}: {got:?} is not {want:?}"
    );
}

#[test]
fn ten_pictures_make_ten_pages_of_the_chosen_size_with_their_colours() {
    let _engine = lock_engine();
    let files: Vec<Vec<u8>> = (0..10u8)
        .map(|i| {
            let (w, h) = if i % 2 == 0 { (40, 20) } else { (20, 40) };
            rgb_png(w, h, [i * 25, 0, 255 - i * 25], [i * 25, 0, 255 - i * 25])
        })
        .collect();
    let options = Options {
        size: Paper::A4,
        orientation: Orientation::Auto,
        margin_mm: 0.0,
        ..Options::default()
    };
    let Some(mut made) = make("ten", &files, options) else {
        return;
    };
    assert_eq!(made.pages.len(), 10);
    for (i, size) in made.pages.iter().enumerate() {
        let (w, h) = if i % 2 == 0 {
            (A4.1, A4.0)
        } else {
            (A4.0, A4.1)
        };
        assert!(
            (size.width - w).abs() < 0.1 && (size.height - h).abs() < 0.1,
            "page {i}: {} x {}",
            size.width,
            size.height
        );
    }
    for i in [0usize, 3, 9] {
        let bitmap = made.render(i, 0.5);
        let level = i as u8 * 25;
        is_near(
            at(&bitmap, 0.5, 0.5),
            [level, 0, 255 - level],
            &format!("page {i}"),
        );
    }
    // The area of the page the picture does not fill stays white (a 1:2 picture on A4 portrait).
    let page = made.render(1, 0.5);
    is_near(at(&page, 0.5, 0.5), [25, 0, 230], "centre of page 1");
    is_near(at(&page, 0.01, 0.5), [255, 255, 255], "left edge of page 1");
}

#[test]
fn a_page_has_the_margins_around_a_picture_of_its_own_size() {
    let _engine = lock_engine();
    // 96 x 96 pixels without a resolution: 72 points; with 10 mm margins the page is larger.
    let Some(mut made) = make(
        "margin",
        &[rgb_png(96, 96, RED, RED)],
        Options {
            margin_mm: 10.0,
            ..Options::default()
        },
    ) else {
        return;
    };
    let m = 10.0 * 72.0 / 25.4;
    assert!((made.pages[0].width - (72.0 + 2.0 * m)).abs() < 0.1);
    let bitmap = made.render(0, 2.0);
    is_near(at(&bitmap, 0.5, 0.5), RED, "the picture");
    is_near(at(&bitmap, 0.01, 0.01), [255; 3], "the margin");
    is_near(at(&bitmap, 0.99, 0.5), [255; 3], "the margin on the right");
}

#[test]
fn every_kind_of_picture_shows_its_colours() {
    let _engine = lock_engine();
    let palette = png_file(
        4,
        2,
        PngSpec {
            color: png::ColorType::Indexed,
            depth: png::BitDepth::Two,
            palette: Some(vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 10, 20, 30]),
            trns: None,
            ppm: None,
        },
        &[0b0001_1011, 0b1110_0100],
    );
    let one_bit = png_file(
        8,
        2,
        PngSpec {
            color: png::ColorType::Grayscale,
            depth: png::BitDepth::One,
            palette: None,
            trns: None,
            ppm: None,
        },
        &[0b1100_1100, 0b0011_0011],
    );
    let alpha = png_file(
        2,
        1,
        PngSpec {
            color: png::ColorType::Rgba,
            depth: png::BitDepth::Eight,
            palette: None,
            trns: None,
            ppm: None,
        },
        &[255, 0, 0, 255, 0, 255, 0, 0],
    );
    let files = vec![
        rgb_jpeg(40, 20, RED, BLUE, Some(72)),
        bmp24(8, 8, [0, 160, 0], 0),
        palette,
        one_bit,
        alpha,
        cmyk_jpeg(16, 16, [255, 0, 0, 0]),
        cmyk_jpeg(16, 16, [0, 0, 0, 0]),
        cmyk_jpeg(16, 16, [0, 0, 0, 255]),
        g4_tiff(),
    ];
    let Some(mut made) = make("kinds", &files, Options::default()) else {
        return;
    };
    assert_eq!(made.pages.len(), files.len());
    // The JPEG, at its 72 dpi: 40 x 20 points.
    assert!((made.pages[0].width - 40.0).abs() < 0.1);
    let b = made.render(0, 4.0);
    is_near(at(&b, 0.25, 0.5), RED, "JPEG left");
    is_near(at(&b, 0.75, 0.5), BLUE, "JPEG right");
    let b = made.render(1, 4.0);
    is_near(at(&b, 0.5, 0.5), [0, 160, 0], "bitmap");
    let b = made.render(2, 20.0);
    for (x, want) in [
        (0.125, RED),
        (0.375, [0, 255, 0]),
        (0.625, BLUE),
        (0.875, [10, 20, 30]),
    ] {
        is_near(at(&b, x, 0.25), want, "palette, first row");
    }
    is_near(at(&b, 0.125, 0.75), [10, 20, 30], "palette, second row");
    is_near(at(&b, 0.875, 0.75), RED, "palette, second row, last");
    let b = made.render(3, 20.0);
    is_near(at(&b, 0.06, 0.25), [255; 3], "1 bit, white");
    is_near(at(&b, 0.31, 0.25), [0; 3], "1 bit, black");
    is_near(at(&b, 0.06, 0.75), [0; 3], "1 bit, second row black");
    let b = made.render(4, 20.0);
    is_near(at(&b, 0.25, 0.5), RED, "alpha, opaque pixel");
    is_near(
        at(&b, 0.75, 0.5),
        [255; 3],
        "alpha, transparent pixel is white",
    );
    let b = made.render(5, 4.0);
    let cyan = at(&b, 0.5, 0.5);
    assert!(cyan[0] < 90 && cyan[2] > 150, "CMYK cyan: {cyan:?}");
    is_near(at(&made.render(6, 4.0), 0.5, 0.5), [255; 3], "CMYK paper");
    let black = at(&made.render(7, 4.0), 0.5, 0.5);
    assert!(black.iter().all(|&c| c < 70), "CMYK black: {black:?}");
    // The fax TIFF: black pixels 2 to 5 of 8.
    let b = made.render(8, 40.0);
    is_near(at(&b, 0.5, 0.5), [0; 3], "fax, black bar");
    is_near(at(&b, 0.06, 0.5), [255; 3], "fax, white left");
    is_near(at(&b, 0.94, 0.5), [255; 3], "fax, white right");
}

#[test]
fn the_orientation_of_a_jpeg_turns_it_upright_without_changing_the_pixels() {
    let _engine = lock_engine();
    // Stored 40 x 20, red on the left, blue on the right. Where the red half is when shown:
    // (fraction of the width, of the height) of the middle of the red half.
    let cases: [(u8, (f32, f32)); 8] = [
        (1, (0.25, 0.5)),
        (2, (0.75, 0.5)),
        (3, (0.75, 0.5)),
        (4, (0.25, 0.5)),
        (5, (0.5, 0.25)),
        (6, (0.5, 0.25)),
        (7, (0.5, 0.75)),
        (8, (0.5, 0.75)),
    ];
    let base = rgb_jpeg(40, 20, RED, BLUE, Some(72));
    let files: Vec<Vec<u8>> = cases
        .iter()
        .map(|(o, _)| with_segment(&base, &exif(*o, None)))
        .collect();
    let Some(mut made) = make("orientation", &files, Options::default()) else {
        return;
    };
    for (page, (orientation, red)) in cases.iter().enumerate() {
        let size = made.pages[page];
        let turned = *orientation >= 5;
        let (w, h) = if turned { (20.0, 40.0) } else { (40.0, 20.0) };
        assert!(
            (size.width - w).abs() < 0.1 && (size.height - h).abs() < 0.1,
            "orientation {orientation}: {} x {}",
            size.width,
            size.height
        );
        let b = made.render(page, 4.0);
        is_near(
            at(&b, red.0, red.1),
            RED,
            &format!("orientation {orientation}: red"),
        );
        let blue = (1.0 - red.0, 1.0 - red.1);
        is_near(
            at(&b, blue.0, blue.1),
            BLUE,
            &format!("orientation {orientation}: blue"),
        );
    }
}
