//! The paper is taken away from generated pictures.

use super::*;

const WIDTH: u32 = 800;
const HEIGHT: u32 = 400;

/// Whether the "signature" of the test pictures is at a pixel: a wave 8 pixels thick.
fn on_line(x: u32, y: u32) -> bool {
    (200..600).contains(&x) && {
        let wave = 200.0 + 50.0 * (x as f32 / 40.0).sin();
        (y as f32 - wave).abs() < 6.0
    }
}

fn png(color: png::ColorType, pixel: impl Fn(u32, u32) -> Vec<u8>) -> Vec<u8> {
    let pixels: Vec<u8> = (0..HEIGHT)
        .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
        .flat_map(|(x, y)| pixel(x, y))
        .collect();
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, WIDTH, HEIGHT);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixels).unwrap();
    drop(writer);
    out
}

/// A picture of paper of a brightness that depends on the place, with ink of a share of it.
fn photo(paper: impl Fn(u32, u32) -> u8, ink: [f32; 3]) -> Photo {
    let bytes = png(png::ColorType::Rgb, |x, y| {
        let p = paper(x, y);
        if on_line(x, y) {
            ink.map(|share| (f32::from(p) * share) as u8).to_vec()
        } else {
            vec![p; 3]
        }
    });
    Photo::load(bytes).unwrap()
}

/// The result holds the wave and nothing else: about its size, mostly empty, empty corners.
fn assert_wave(ink: &Ink) {
    assert_wave_of(ink, 200);
}

/// `solid_above`: how dark the ink of the line is at least.
fn assert_wave_of(ink: &Ink, solid_above: u8) {
    assert!((395..430).contains(&ink.width), "{}", ink.width);
    assert!((105..140).contains(&ink.height), "{}", ink.height);
    let (w, h) = (ink.width as usize, ink.height as usize);
    for corner in [0, w - 1, (h - 1) * w, h * w - 1] {
        assert_eq!(ink.alpha[corner], 0);
    }
    let solid = ink.alpha.iter().filter(|&&a| a > solid_above).count();
    let empty = ink.alpha.iter().filter(|&&a| a == 0).count();
    assert!((3000..8000).contains(&solid), "{solid}");
    assert!(empty > w * h * 3 / 4, "{empty} of {}", w * h);
}

#[test]
fn black_ink_on_white_paper() {
    assert_wave(&photo(|_, _| 250, [0.1; 3]).ink(0.5).unwrap());
}

#[test]
fn light_that_falls_unevenly_is_not_ink() {
    let gradient = |x: u32, y: u32| (235 - x * 150 / WIDTH - y * 30 / HEIGHT) as u8;
    for strength in [0.2, 0.5, 0.8] {
        assert_wave(&photo(gradient, [0.15; 3]).ink(strength).unwrap());
    }
}

#[test]
fn the_grain_of_the_paper_is_not_ink() {
    let grain = |x: u32, y: u32| {
        let seed = (x * 7919 + y * 104_729).wrapping_mul(2_654_435_761);
        205 + (seed >> 27) as u8
    };
    assert_wave(&photo(grain, [0.2; 3]).ink(0.5).unwrap());
    // Even at full strength the single grains are dropped.
    assert_wave(&photo(grain, [0.2; 3]).ink(1.0).unwrap());
}

#[test]
fn blue_ink_counts_as_much_as_black() {
    assert_wave(&photo(|_, _| 240, [0.25, 0.35, 0.85]).ink(0.5).unwrap());
}

#[test]
fn a_dark_photo_works_as_a_bright_one() {
    assert_wave(&photo(|_, _| 90, [0.3; 3]).ink(0.5).unwrap());
}

#[test]
fn a_faint_line_needs_more_strength() {
    let faint = photo(|_, _| 240, [0.82; 3]);
    assert_eq!(faint.ink(0.0), Err(NoInk::Nothing));
    assert_wave_of(&faint.ink(1.0).unwrap(), 100);
}

#[test]
fn a_transparent_picture_keeps_its_own_transparency() {
    // White ink: by brightness there would be nothing.
    let bytes = png(png::ColorType::Rgba, |x, y| {
        vec![255, 255, 255, if on_line(x, y) { 255 } else { 0 }]
    });
    let photo = Photo::load(bytes).unwrap();
    assert!(photo.is_transparent());
    assert_wave(&photo.ink(0.0).unwrap());
}

#[test]
fn an_opaque_picture_with_an_alpha_channel_is_treated_as_paper() {
    let bytes = png(png::ColorType::Rgba, |x, y| {
        let v = if on_line(x, y) { 10 } else { 250 };
        vec![v, v, v, 255]
    });
    let photo = Photo::load(bytes).unwrap();
    assert!(!photo.is_transparent());
    assert_wave(&photo.ink(0.5).unwrap());
}

#[test]
fn an_empty_picture_and_a_solid_one_give_no_signature() {
    let white = Photo::load(png(png::ColorType::Grayscale, |_, _| vec![255])).unwrap();
    assert_eq!(white.ink(0.5), Err(NoInk::Nothing));
    let clear = Photo::load(png(png::ColorType::Rgba, |_, _| vec![0; 4])).unwrap();
    assert_eq!(clear.ink(0.5), Err(NoInk::Nothing));
    // Fine dark stripes over most of the picture.
    let stripes = png(png::ColorType::Grayscale, |x, _| {
        vec![if x % 8 < 5 { 10 } else { 250 }]
    });
    assert_eq!(
        Photo::load(stripes).unwrap().ink(0.5),
        Err(NoInk::Everything)
    );
}

#[test]
fn a_damaged_file_is_refused() {
    assert!(Photo::load(b"no picture".to_vec()).is_err());
    let mut cut = png(png::ColorType::Grayscale, |_, _| vec![255]);
    cut.truncate(40);
    assert!(Photo::load(cut).is_err());
}
