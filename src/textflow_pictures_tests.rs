use super::*;
use crate::pdf::text::{TextChar, TextDir};
use crate::textflow::{Flow, FlowBuilder, Kind};

const W: f32 = 5.0;

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> TextRect {
    TextRect { x0, y0, x1, y1 }
}

/// The chars of a line of text at (x, y), 10 points high.
fn line(text: &str, x: f32, y: f32) -> Vec<TextChar> {
    let mut chars: Vec<TextChar> = text
        .chars()
        .enumerate()
        .map(|(i, ch)| TextChar {
            ch,
            rect: rect(x + i as f32 * W, y, x + (i + 1) as f32 * W, y + 10.0),
            dir: TextDir::Right,
        })
        .collect();
    for ch in ['\r', '\n'] {
        chars.push(TextChar {
            ch,
            rect: TextRect::default(),
            dir: TextDir::Right,
        });
    }
    chars
}

fn page(lines: Vec<Vec<TextChar>>) -> PageText {
    PageText {
        chars: lines.into_iter().flatten().collect(),
        ..PageText::default()
    }
}

/// A picture of the page whose bytes are `[tag]` (so that the same tag is the same picture).
fn pic(tag: u8, r: TextRect) -> EncodedPicture {
    EncodedPicture {
        rect: [r.x0, r.y0, r.x1, r.y1].map(|v| (v * 10.0).round() as i32),
        data: vec![tag; 8],
        format: PictureFormat::Png,
        width_px: 10,
        height_px: 10,
    }
}

/// The page 300 x 400 with `lines`, and the pictures.
fn flow_of(pages: Vec<(Vec<Vec<TextChar>>, Vec<EncodedPicture>)>, leave_out: bool) -> Flow {
    let mut builder = FlowBuilder::new();
    builder.set_leave_out_edges(leave_out);
    for (lines, pictures) in pages {
        builder.add_page_sized(&page(lines), &[], Some((300.0, 400.0)));
        builder.add_pictures(pictures);
    }
    builder.finish()
}

/// What the blocks are: the text, or `[n]` for the picture `n`.
fn shape(flow: &Flow) -> Vec<String> {
    flow.blocks
        .iter()
        .map(|b| match b.kind {
            Kind::Picture(n) => format!("[{n}]"),
            _ => b.text.clone(),
        })
        .collect()
}

// ---- which pictures --------------------------------------------------------------------------

const PAGE: (f32, f32) = (300.0, 400.0);

#[test]
fn rules_and_bullets_are_not_pictures() {
    let boxes = [
        rect(10.0, 10.0, 200.0, 13.0),    // 3 pt high: a rule
        rect(10.0, 10.0, 13.0, 200.0),    // 3 pt wide
        rect(10.0, 10.0, 20.0, 20.0),     // both sides under 14 pt: a bullet
        rect(10.0, 10.0, 60.0, 20.0),     // a small one, but 50 x 10
        rect(10.0, 10.0, 100.0, 100.0),   // a picture
        rect(500.0, 500.0, 600.0, 600.0), // outside the page
    ];
    assert_eq!(size_filter(&boxes, PAGE), vec![3, 4]);
}

#[test]
fn a_picture_that_fills_the_page_is_a_scan_or_a_background() {
    let boxes = [
        rect(0.0, 0.0, 300.0, 400.0),
        rect(0.0, 0.0, 300.0, 330.0), // 82 %
        rect(0.0, 0.0, 300.0, 310.0), // 77.5 %
    ];
    assert_eq!(size_filter(&boxes, PAGE), vec![2]);
}

#[test]
fn a_picture_with_text_over_it_is_left_out() {
    let boxes = [rect(20.0, 100.0, 220.0, 200.0)];
    // Text beside it only.
    let beside = page(vec![line("Text beside the picture", 20.0, 20.0)]);
    assert_eq!(wanted(&boxes, &beside, PAGE), vec![0]);
    // Forty letters in it: a scan in parts, a box behind text.
    let over = page(vec![
        line(&"x".repeat(25), 25.0, 120.0),
        line(&"x".repeat(25), 25.0, 135.0),
    ]);
    assert!(wanted(&boxes, &over, PAGE).is_empty());
    // Fewer letters, but they cover a tenth of its area (a few big letters).
    let big: Vec<TextChar> = (0..4)
        .map(|i| TextChar {
            ch: 'W',
            rect: rect(30.0 + i as f32 * 45.0, 110.0, 70.0 + i as f32 * 45.0, 150.0),
            dir: TextDir::Right,
        })
        .collect();
    assert!(wanted(&boxes, &page(vec![big]), PAGE).is_empty());
    // A few letters (a label) do not take the picture away.
    let label = page(vec![line("Figure 1", 30.0, 150.0)]);
    assert_eq!(wanted(&boxes, &label, PAGE), vec![0]);
}

// ---- encoding --------------------------------------------------------------------------------

fn bitmap(w: u32, h: u32, opaque: bool, pixel: impl Fn(u32, u32) -> [u8; 4]) -> PagePicture {
    let mut rgba = Vec::new();
    for y in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&pixel(x, y));
        }
    }
    PagePicture {
        rect: rect(10.0, 20.0, 110.0, 70.0),
        width: w,
        height: h,
        rgba,
        opaque,
    }
}

#[test]
fn a_flat_picture_is_a_png_and_a_photo_a_jpeg() {
    let flat = bitmap(64, 64, true, |_, _| [200, 30, 30, 255]);
    let (bytes, format) = encode(&flat).unwrap();
    assert_eq!(format, PictureFormat::Png);
    assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));

    // A smooth gradient with a little noise: much smaller as a JPEG.
    let photo = bitmap(160, 160, true, |x, y| {
        let n = ((x * 7 + y * 13) % 11) as u8;
        [
            (x as u8).wrapping_add(n),
            (y as u8).wrapping_add(n),
            128 + n,
            255,
        ]
    });
    let (bytes, format) = encode(&photo).unwrap();
    assert_eq!(format, PictureFormat::Jpeg, "{} bytes", bytes.len());
    assert!(bytes.starts_with(&[0xFF, 0xD8]));
}

#[test]
fn a_picture_with_transparency_stays_a_png_with_alpha() {
    let see_through = bitmap(32, 32, false, |x, _| {
        [10, 200, 10, if x < 16 { 0 } else { 255 }]
    });
    let (bytes, format) = encode(&see_through).unwrap();
    assert_eq!(format, PictureFormat::Png);
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let reader = decoder.read_info().unwrap();
    assert_eq!(reader.info().color_type, png::ColorType::Rgba);
}

#[test]
fn a_broken_bitmap_is_not_encoded() {
    let mut bad = bitmap(4, 4, true, |_, _| [0, 0, 0, 255]);
    bad.rgba.pop();
    assert!(encode(&bad).is_none());
    bad.width = 0;
    assert!(encode(&bad).is_none());
}

#[test]
fn what_does_not_fit_is_left_out_and_counted() {
    let pictures: Vec<PagePicture> = (0..3)
        .map(|n| {
            bitmap(64, 64, true, move |x, y| {
                [(x * 4 + n) as u8, (y * 4) as u8, 9, 255]
            })
        })
        .collect();
    let (all, none_left) = encode_page(&pictures, usize::MAX);
    assert_eq!((all.len(), none_left), (3, 0));
    let one = all[0].data.len();
    let (some, left) = encode_page(&pictures, 2 * one);
    assert_eq!(some.len() + left, 3);
    assert!(left >= 1, "{} fit", some.len());
    // The place is kept in tenths of a point.
    assert_eq!(all[0].rect, [100, 200, 1100, 700]);
    assert_eq!(all[0].rect(), rect(10.0, 20.0, 110.0, 70.0));
}

// ---- where a picture goes --------------------------------------------------------------------

fn paragraph(prefix: &str, x: f32, y: f32) -> Vec<Vec<TextChar>> {
    vec![
        line(&format!("{prefix} first line of text."), x, y),
        line(&format!("{prefix} other line of text."), x, y + 12.0),
    ]
}

#[test]
fn a_picture_between_two_paragraphs_stays_between_them() {
    let mut lines = paragraph("Above", 20.0, 20.0);
    lines.extend(paragraph("Below", 20.0, 160.0));
    let flow = flow_of(
        vec![(lines, vec![pic(1, rect(20.0, 60.0, 200.0, 140.0))])],
        true,
    );
    assert_eq!(
        shape(&flow),
        vec![
            "Above first line of text. Above other line of text.",
            "[0]",
            "Below first line of text. Below other line of text."
        ]
    );
    assert_eq!(flow.pictures.len(), 1);
    assert_eq!(flow.pictures[0].width_emu, 180 * 12_700);
    assert_eq!(flow.pictures[0].height_emu, 80 * 12_700);
}

#[test]
fn a_picture_across_two_columns_goes_between_the_halves() {
    // Two columns above and two below a picture that spans both.
    let mut lines = Vec::new();
    for (y, tag) in [(20.0, "Top"), (160.0, "Bottom")] {
        lines.extend(paragraph(&format!("{tag} left"), 20.0, y));
        lines.extend(paragraph(&format!("{tag} right"), 200.0, y));
    }
    let flow = flow_of(
        vec![(lines, vec![pic(1, rect(20.0, 60.0, 280.0, 140.0))])],
        true,
    );
    let shape = shape(&flow);
    assert_eq!(shape.len(), 5, "{shape:?}");
    assert!(shape[0].starts_with("Top left") && shape[1].starts_with("Top right"));
    assert_eq!(shape[2], "[0]");
    assert!(shape[3].starts_with("Bottom left") && shape[4].starts_with("Bottom right"));
}

#[test]
fn a_picture_in_one_column_cuts_only_that_column() {
    let mut lines = Vec::new();
    for (y, tag) in [(20.0, "Top"), (160.0, "Bottom")] {
        lines.extend(paragraph(&format!("{tag} left"), 20.0, y));
        lines.extend(paragraph(&format!("{tag} right"), 200.0, y));
    }
    let flow = flow_of(
        vec![(lines, vec![pic(1, rect(20.0, 60.0, 130.0, 140.0))])],
        true,
    );
    let shape = shape(&flow);
    assert_eq!(shape.len(), 5, "{shape:?}");
    assert!(shape[0].starts_with("Top left"));
    assert_eq!(shape[1], "[0]");
    assert!(shape[2].starts_with("Bottom left"));
    assert!(shape[3].starts_with("Top right") && shape[4].starts_with("Bottom right"));
}

#[test]
fn a_picture_beside_the_text_comes_after_what_starts_above_it() {
    let mut lines = paragraph("Short", 20.0, 20.0);
    lines.extend(paragraph("Next", 20.0, 100.0));
    let flow = flow_of(
        vec![(lines, vec![pic(1, rect(200.0, 20.0, 290.0, 80.0))])],
        true,
    );
    let shape = shape(&flow);
    assert_eq!(shape.len(), 3, "{shape:?}");
    // No region lies under it: it follows the region that starts above it.
    assert!(shape[0].starts_with("Short"));
    assert!(shape[1].starts_with("Next"));
    assert_eq!(shape[2], "[0]");
}

#[test]
fn a_picture_at_the_top_or_the_end_of_a_page() {
    let lines = paragraph("Only", 20.0, 100.0);
    let flow = flow_of(
        vec![(
            lines,
            vec![
                pic(1, rect(20.0, 10.0, 200.0, 60.0)),
                pic(2, rect(20.0, 200.0, 200.0, 260.0)),
            ],
        )],
        true,
    );
    let shape = shape(&flow);
    assert_eq!(shape.len(), 3, "{shape:?}");
    assert_eq!(shape[0], "[0]");
    assert!(shape[1].starts_with("Only"));
    assert_eq!(shape[2], "[1]");
}

#[test]
fn a_paragraph_that_goes_on_below_a_picture_stays_one_paragraph() {
    let lines = vec![
        line("This sentence starts above the picture and", 20.0, 20.0),
        line("continues below it until the end.", 20.0, 150.0),
    ];
    let flow = flow_of(
        vec![(lines, vec![pic(1, rect(20.0, 60.0, 200.0, 130.0))])],
        true,
    );
    let shape = shape(&flow);
    assert_eq!(
        shape,
        vec![
            "This sentence starts above the picture and continues below it until the end.",
            "[0]"
        ]
    );
}

#[test]
fn a_page_with_a_picture_only_is_written_and_counts_as_without_text() {
    let flow = flow_of(
        vec![(Vec::new(), vec![pic(1, rect(20.0, 60.0, 200.0, 130.0))])],
        true,
    );
    assert!(!flow.is_empty());
    assert_eq!(flow.empty_pages, 1);
    assert_eq!(shape(&flow), vec!["[0]"]);
    // No picture, no text: nothing.
    assert!(flow_of(vec![(Vec::new(), Vec::new())], true).is_empty());
}

#[test]
fn pages_without_pictures_give_the_same_flow_as_before() {
    let pages = |extra: bool| {
        let mut builder = FlowBuilder::new();
        for tag in ["One", "Two"] {
            builder.add_page_sized(&page(paragraph(tag, 20.0, 40.0)), &[], Some(PAGE));
            if extra {
                builder.add_pictures(Vec::new());
            }
        }
        builder.finish()
    };
    assert_eq!(pages(false), pages(true));
    assert!(pages(true).pictures.is_empty());
}

// ---- running logos and copies ----------------------------------------------------------------

fn pages_with_logo(count: usize, leave_out: bool) -> Flow {
    let pages = (0..count)
        .map(|n| {
            let mut lines = paragraph(&format!("Page{n}"), 20.0, 100.0);
            lines.extend(paragraph(&format!("More{n}"), 20.0, 200.0));
            (lines, vec![pic(7, rect(20.0, 10.0, 120.0, 40.0))])
        })
        .collect();
    flow_of(pages, leave_out)
}

#[test]
fn a_logo_in_the_header_of_every_page_is_left_out_with_the_running_lines() {
    let kept = |flow: &Flow| {
        flow.blocks
            .iter()
            .filter(|b| matches!(b.kind, Kind::Picture(_)))
            .count()
    };
    assert_eq!(kept(&pages_with_logo(3, true)), 0);
    assert!(pages_with_logo(3, true).pictures.is_empty());
    assert_eq!(kept(&pages_with_logo(3, false)), 3);
    // On two pages it is not a running one.
    assert_eq!(kept(&pages_with_logo(2, true)), 2);
}

#[test]
fn a_logo_in_the_middle_of_the_page_is_not_a_running_one() {
    let pages = (0..4)
        .map(|n| {
            (
                paragraph(&format!("Page{n}"), 20.0, 20.0),
                vec![pic(7, rect(20.0, 150.0, 120.0, 250.0))],
            )
        })
        .collect();
    let flow = flow_of(pages, true);
    assert_eq!(flow.pictures.len(), 1);
    assert_eq!(
        flow.blocks
            .iter()
            .filter(|b| matches!(b.kind, Kind::Picture(0)))
            .count(),
        4
    );
}

#[test]
fn the_same_picture_is_stored_once() {
    let flow = flow_of(
        vec![(
            paragraph("Text", 20.0, 20.0),
            vec![
                pic(5, rect(20.0, 100.0, 120.0, 150.0)),
                pic(5, rect(20.0, 200.0, 120.0, 250.0)),
                pic(5, rect(20.0, 300.0, 70.0, 325.0)),
            ],
        )],
        true,
    );
    // Two sizes, one set of bytes.
    assert_eq!(flow.pictures.len(), 2);
    assert!(Arc::ptr_eq(&flow.pictures[0].data, &flow.pictures[1].data));
    assert_eq!(
        flow.blocks
            .iter()
            .filter(|b| b.kind == Kind::Picture(0))
            .count(),
        2
    );
}
