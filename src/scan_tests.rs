use super::*;

/// A bitmap file of the given depth with `rows` listed from the **bottom** (as the file stores
/// them when `top_down` is false).
fn bmp(
    width: i32,
    height: i32,
    bits: u16,
    palette: &[[u8; 3]],
    rows: &[Vec<u8>],
    file: bool,
) -> Vec<u8> {
    let stride = (width as usize * bits as usize).div_ceil(32) * 4;
    let mut body = Vec::new();
    for r in rows {
        let mut row = r.clone();
        row.resize(stride, 0);
        body.extend(row);
    }
    let mut info = Vec::new();
    info.extend(40u32.to_le_bytes());
    info.extend(width.to_le_bytes());
    info.extend(height.to_le_bytes());
    info.extend(1u16.to_le_bytes());
    info.extend(bits.to_le_bytes());
    info.extend(0u32.to_le_bytes());
    info.extend(0u32.to_le_bytes());
    info.extend(5906i32.to_le_bytes());
    info.extend(5906i32.to_le_bytes());
    info.extend((palette.len() as u32).to_le_bytes());
    info.extend(0u32.to_le_bytes());
    let mut pal = Vec::new();
    for p in palette {
        pal.extend([p[2], p[1], p[0], 0]);
    }
    let mut out = Vec::new();
    if file {
        let off = 14 + info.len() + pal.len();
        out.extend(b"BM");
        out.extend(((off + body.len()) as u32).to_le_bytes());
        out.extend([0u8; 4]);
        out.extend((off as u32).to_le_bytes());
    }
    out.extend(info);
    out.extend(pal);
    out.extend(body);
    out
}

#[test]
fn a_bottom_up_24_bit_bitmap_comes_out_top_first_with_its_resolution() {
    // 2 x 2, stored bottom row first: bottom = blue, green; top = red, white (BGR bytes).
    let rows = vec![vec![255, 0, 0, 0, 255, 0], vec![0, 0, 255, 255, 255, 255]];
    let image = decode_bmp(&bmp(2, 2, 24, &[], &rows, true), 100.0).unwrap();
    assert_eq!((image.width, image.height), (2, 2));
    assert_eq!(image.rgb, [255, 0, 0, 255, 255, 255, 0, 0, 255, 0, 255, 0]);
    assert!((image.dpi_x - 150.0).abs() < 0.1);
}

#[test]
fn a_top_down_bitmap_keeps_its_order() {
    let rows = vec![vec![0, 0, 255, 255, 255, 255], vec![255, 0, 0, 0, 255, 0]];
    let image = decode_bmp(&bmp(2, -2, 24, &[], &rows, true), 100.0).unwrap();
    assert_eq!(&image.rgb[..3], &[255, 0, 0]);
    assert_eq!(&image.rgb[9..], &[0, 255, 0]);
}

#[test]
fn a_bitmap_without_the_file_header_decodes_too() {
    let rows = vec![vec![1, 2, 3, 4, 5, 6]];
    let image = decode_bmp(&bmp(2, 1, 24, &[], &rows, false), 100.0).unwrap();
    assert_eq!(image.rgb, [3, 2, 1, 6, 5, 4]);
}

#[test]
fn the_rows_are_padded_to_four_bytes() {
    // 1 pixel of 24 bits = 3 bytes + 1 of padding; two rows, bottom first.
    let rows = vec![vec![1, 2, 3], vec![4, 5, 6]];
    let image = decode_bmp(&bmp(1, 2, 24, &[], &rows, true), 100.0).unwrap();
    assert_eq!(image.rgb, [6, 5, 4, 3, 2, 1]);
}

#[test]
fn an_8_bit_bitmap_goes_through_its_palette() {
    let palette = [[0, 0, 0], [200, 100, 50]];
    let rows = vec![vec![1, 0]];
    let image = decode_bmp(&bmp(2, 1, 8, &palette, &rows, true), 100.0).unwrap();
    assert_eq!(image.rgb, [200, 100, 50, 0, 0, 0]);
}

#[test]
fn a_1_bit_bitmap_goes_through_its_palette() {
    let palette = [[0, 0, 0], [255, 255, 255]];
    let rows = vec![vec![0b1010_0000]];
    let image = decode_bmp(&bmp(4, 1, 1, &palette, &rows, true), 100.0).unwrap();
    let grey: Vec<u8> = image.rgb.chunks(3).map(|p| p[0]).collect();
    assert_eq!(grey, [255, 0, 255, 0]);
}

#[test]
fn a_header_without_a_resolution_uses_the_fallback() {
    let mut data = bmp(1, 1, 24, &[], &[vec![1, 2, 3]], true);
    data[14 + 24..14 + 32].fill(0);
    let image = decode_bmp(&data, 123.0).unwrap();
    assert_eq!((image.dpi_x, image.dpi_y), (123.0, 123.0));
}

#[test]
fn nonsense_is_refused() {
    assert!(decode_bmp(b"", 100.0).is_err());
    assert!(decode_bmp(b"BM", 100.0).is_err());
    let mut data = bmp(2, 2, 24, &[], &[vec![0; 6], vec![0; 6]], true);
    assert!(decode_bmp(&data[..data.len() - 4], 100.0).is_err());
    data[14 + 16] = 1; // RLE
    assert!(decode_bmp(&data, 100.0).is_err());
    let huge = bmp(30_000, 1, 24, &[], &[vec![]], true);
    assert!(decode_bmp(&huge, 100.0).is_err());
}

#[test]
fn a_range_becomes_the_usual_resolutions_inside_it() {
    assert_eq!(dpis_of_range(75, 600, 1), [75, 100, 150, 200, 300, 600]);
    assert_eq!(dpis_of_range(100, 300, 50), [100, 150, 200, 300]);
    assert_eq!(dpis_of_range(100, 300, 100), [100, 200, 300]);
    assert_eq!(dpis_of_range(110, 130, 1), [110, 130]);
    assert!(dpis_of_range(0, 0, 1).is_empty());
}

#[test]
fn the_resolution_is_the_wanted_one_or_the_nearest_to_300() {
    assert_eq!(pick_dpi(&[150, 300, 600], 150), 150);
    assert_eq!(pick_dpi(&[150, 300, 600], 200), 300);
    assert_eq!(pick_dpi(&[100, 150], 300), 150);
    assert_eq!(pick_dpi(&[], 200), 200);
}

fn picture(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> ScanImage {
    let mut rgb = Vec::new();
    for y in 0..h {
        for x in 0..w {
            rgb.extend(f(x, y));
        }
    }
    ScanImage {
        width: w,
        height: h,
        dpi_x: 150.0,
        dpi_y: 150.0,
        rgb,
    }
}

#[test]
fn black_and_white_splits_dark_from_light_whatever_the_paper_tone() {
    // Grey-ish paper (200) with dark text (40): the threshold lies between.
    let image = picture(
        16,
        2,
        |x, _| if x < 8 { [40, 40, 40] } else { [200, 200, 200] },
    );
    let level = otsu_threshold(&to_grey(&image));
    assert!((40..200).contains(&level), "level {level}");
    let bits = to_black_white(&image);
    assert_eq!(bits, [0x00, 0xFF, 0x00, 0xFF]);
}

#[test]
fn black_and_white_rows_are_padded_to_whole_bytes() {
    let image = picture(10, 1, |_, _| [255, 255, 255]);
    // Otsu on a flat picture: everything is above or at the level; no panic, 2 bytes per row.
    assert_eq!(to_black_white(&image).len(), 2);
}

#[test]
fn a_page_is_encoded_per_mode_and_sized_on_paper() {
    let image = picture(30, 20, |x, y| [(x * 8) as u8, (y * 12) as u8, 90]);
    let colour = encode_page(&image, ColorMode::Colour, 80).unwrap();
    assert_eq!(colour.data, PageData::Jpeg { components: 3 });
    assert_eq!(&colour.bytes[..2], &[0xFF, 0xD8]);
    let grey = encode_page(&image, ColorMode::Grey, 80).unwrap();
    assert_eq!(grey.data, PageData::Jpeg { components: 1 });
    let bw = encode_page(&image, ColorMode::BlackWhite, 80).unwrap();
    assert_eq!(bw.data, PageData::Bilevel);
    assert_eq!(bw.bytes[0], 0x78); // zlib header
    assert_eq!(page_points(1275, 1752, 150.0), (612.0, 840.96));
    assert_eq!(colour.dpi, 150.0);
}

#[test]
fn a_picture_turns_clockwise() {
    // 2 x 1: A B  ->  90 degrees: A over B (1 x 2).
    let rgb = [1, 1, 1, 2, 2, 2];
    assert_eq!(rotate_rgb(2, 1, &rgb, 90), (1, 2, vec![1, 1, 1, 2, 2, 2]));
    assert_eq!(rotate_rgb(2, 1, &rgb, 180), (2, 1, vec![2, 2, 2, 1, 1, 1]));
    assert_eq!(rotate_rgb(2, 1, &rgb, 270), (1, 2, vec![2, 2, 2, 1, 1, 1]));
    assert_eq!(rotate_rgb(2, 1, &rgb, 0), (2, 1, rgb.to_vec()));
}

#[test]
fn the_thumbnail_keeps_the_proportions_and_the_colours() {
    let image = picture(400, 200, |_, _| [10, 20, 30]);
    let (w, h, rgb) = thumbnail(&image);
    assert!(w <= THUMB_SIDE && h <= THUMB_SIDE);
    assert_eq!(w, 2 * h);
    assert_eq!(rgb.len(), (w * h * 3) as usize);
    assert_eq!(&rgb[..3], &[10, 20, 30]);
}

#[test]
fn a_paper_size_gives_the_area_on_the_glass() {
    assert_eq!(area_mil(Paper::Whole, (0.0, 0.0), None), None);
    // A4 = 8268 x 11693 thousandths of an inch.
    assert_eq!(area_mil(Paper::A4, (0.0, 0.0), None), Some((8268, 11693)));
    // The glass is the limit.
    assert_eq!(
        area_mil(Paper::Legal, (0.0, 0.0), Some((8500, 11700))),
        Some((8500, 11700))
    );
    assert_eq!(
        area_mil(Paper::Custom, (100.0, 150.0), None),
        Some((3937, 5906))
    );
    assert_eq!(area_mil(Paper::Custom, (0.0, 150.0), None), None);
    assert_eq!(area_pixels((8268, 11693), 300), (2480, 3507));
    assert_eq!(Paper::from_number(Paper::A5.number()), Paper::A5);
    assert_eq!(Paper::from_number(99), Paper::Whole);
}

#[test]
fn the_top_left_of_a_picture_is_cut_out() {
    let image = picture(4, 3, |x, y| [x as u8, y as u8, 0]);
    let cut = crop_top_left(image.clone(), 2, 2);
    assert_eq!((cut.width, cut.height), (2, 2));
    assert_eq!(cut.rgb, vec![0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 1, 0]);
    assert_eq!(crop_top_left(image.clone(), 10, 10), image);
}
