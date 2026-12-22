//! Tests of the dark pages that keep pictures as pictures (issue #177): the picture is drawn alone,
//! so the paper around it, what is drawn over it and its own white background are handled
//! apart. Every test needs `pdfium.dll` and is skipped without it.

use super::tests::write_temp;
use super::*;
use crate::pageview::Turn;
use crate::pdf::Tile;
use crate::pdf::dark::Dark;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

fn stream(n: u32, dict: &str, data: &str) -> String {
    format!(
        "{n} 0 obj<<{dict}/Length {}>>stream\n{data}\nendstream\nendobj\n",
        data.len()
    )
}

/// An RGB image object; `mask` is the number of its soft mask.
pub(super) fn rgb_image(n: u32, w: usize, h: usize, px: &[[u8; 3]], mask: Option<u32>) -> String {
    let data = hex(&px.concat()) + ">";
    let mask = mask.map_or(String::new(), |m| format!("/SMask {m} 0 R"));
    stream(
        n,
        &format!(
            "/Type/XObject/Subtype/Image/Width {w}/Height {h}/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/ASCIIHexDecode{mask}"
        ),
        &data,
    )
}

fn gray_mask(n: u32, w: usize, h: usize, v: &[u8]) -> String {
    let data = hex(v) + ">";
    stream(
        n,
        &format!(
            "/Type/XObject/Subtype/Image/Width {w}/Height {h}/ColorSpace/DeviceGray/BitsPerComponent 8/Filter/ASCIIHexDecode"
        ),
        &data,
    )
}

/// A one page document: catalog, pages, the page (object 3) and its content (object 4); the
/// other objects are numbered from 5.
pub(super) fn pdf(
    media: &str,
    page_extra: &str,
    resources: &str,
    content: &str,
    objects: &[String],
) -> String {
    let mut s = String::from(
        "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n",
    );
    s += &format!(
        "3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[{media}]{page_extra}/Contents 4 0 R/Resources<<{resources}>>>>endobj\n"
    );
    s += &stream(4, "", content);
    for o in objects {
        s += o;
    }
    s + "trailer<</Root 1 0 R/Size 30>>\n%%EOF\n"
}

const FONT: &str = "/Font<</F1<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>";

/// A reddish picture whose soft mask is opaque in the columns 0..4, half transparent in column 4
/// and transparent in 5..8 (object 5 = image, 6 = mask), as `/Im0`.
fn soft_objects() -> Vec<String> {
    let mask: Vec<u8> = (0..8 * 8)
        .map(|i| match i % 8 {
            0..=3 => 255,
            4 => 128,
            _ => 0,
        })
        .collect();
    vec![
        rgb_image(5, 8, 8, &[[200, 40, 40]; 64], Some(6)),
        gray_mask(6, 8, 8, &mask),
    ]
}

/// An opaque photo-like picture, 40 x 40: a white margin of 8 around a smooth colourful object
/// with a white hole of 4 x 4 in its middle (object 5, as `/Im0`).
fn photo_on_white() -> (Vec<[u8; 3]>, impl Fn(usize, usize) -> [u8; 3]) {
    let colour = |x: usize, y: usize| -> [u8; 3] {
        [
            (40 + 6 * (x - 8)) as u8,
            (40 + 6 * (y - 8)) as u8,
            (250 - 4 * (x - 8) - 3 * (y - 8)) as u8,
        ]
    };
    let mut px = Vec::new();
    for y in 0..40 {
        for x in 0..40 {
            let object = (8..32).contains(&x) && (8..32).contains(&y);
            let hole = (18..22).contains(&x) && (18..22).contains(&y);
            px.push(if object && !hole {
                colour(x, y)
            } else {
                [255; 3]
            });
        }
    }
    (px, colour)
}

/// A full-frame photo-like picture, 32 x 32, no white (object 5, as `/Im0`).
fn photo() -> String {
    let px: Vec<[u8; 3]> = (0..32 * 32)
        .map(|i| {
            let (x, y) = (i % 32, i / 32);
            [(90 + 3 * x) as u8, (90 + 3 * y) as u8, (150 + x + y) as u8]
        })
        .collect();
    rgb_image(5, 32, 32, &px, None)
}

pub(super) struct Rig {
    backend: PdfiumBackend,
    _file: crate::pdf::pdfium::tests::TempPdf,
}

pub(super) fn open_rig(name: &str, text: &str) -> Option<Rig> {
    let file = write_temp(name, text);
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return None;
    };
    backend.open(1, &file, None).unwrap();
    Some(Rig {
        backend,
        _file: file,
    })
}

impl Rig {
    pub(super) fn render(
        &mut self,
        page: usize,
        (w, h): (u32, u32),
        tile: Tile,
        dark: Dark,
        turn: Turn,
    ) -> Bitmap {
        self.backend
            .render(&RenderSpec {
                doc: 1,
                page,
                width: w,
                height: h,
                tile,
                dark,
                revision: 0,
                turn,
            })
            .unwrap()
    }

    pub(super) fn whole(&mut self, (w, h): (u32, u32), dark: Dark) -> Bitmap {
        self.render(0, (w, h), Tile { x: 0, y: 0, w, h }, dark, Turn::R0)
    }
}

pub(super) fn px(b: &Bitmap, x: usize, y: usize) -> [u8; 3] {
    let i = (y * b.width as usize + x) * 4;
    [b.rgba[i], b.rgba[i + 1], b.rgba[i + 2]]
}

pub(super) fn near(a: [u8; 3], b: [u8; 3], tol: u8) -> bool {
    (0..3).all(|c| a[c].abs_diff(b[c]) <= tol)
}

/// How many pixels of the rectangle satisfy `f`.
pub(super) fn count(
    b: &Bitmap,
    (x0, y0, x1, y1): (usize, usize, usize, usize),
    f: impl Fn([u8; 3]) -> bool,
) -> usize {
    let mut n = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            n += usize::from(f(px(b, x, y)));
        }
    }
    n
}

pub(super) fn is_dark(c: [u8; 3]) -> bool {
    c.iter().all(|&v| v < 50)
}

pub(super) fn is_bright(c: [u8; 3]) -> bool {
    c.iter().all(|&v| v > 200)
}

/// A picture with a soft mask on white paper: no white box around it, its colours as they are,
/// the half transparent column over the black paper.
#[test]
fn a_soft_mask_picture_leaves_no_white_around_it() {
    let _engine = lock_engine();
    let content = "q 100 0 0 100 0 0 cm /Im0 Do Q";
    let doc = pdf(
        "0 0 200 100",
        "",
        "/XObject<</Im0 5 0 R>>",
        content,
        &soft_objects(),
    );
    let Some(mut rig) = open_rig("soft", &doc) else {
        return;
    };
    let b = rig.whole((200, 100), Dark::KeepImages);
    assert!(
        near(px(&b, 44, 50), [200, 40, 40], 3),
        "opaque part: {:?}",
        px(&b, 44, 50)
    );
    let half = px(&b, 56, 50);
    assert!(
        near(half, [100, 20, 20], 8),
        "half transparent over black: {half:?}"
    );
    assert_eq!(px(&b, 81, 50), [0, 0, 0], "transparent part is paper");
    assert_eq!(px(&b, 150, 50), [0, 0, 0], "paper");
    assert_eq!(
        count(&b, (0, 0, 200, 100), is_bright),
        0,
        "no white anywhere"
    );
}

/// An opaque photo with a white background of its own: the background becomes paper, the object
/// keeps its colours, the white hole inside it stays white, and the rim has no white fringe.
#[test]
fn an_opaque_photo_on_white_loses_only_its_background() {
    let _engine = lock_engine();
    let (pixels, colour) = photo_on_white();
    let objects = vec![rgb_image(5, 40, 40, &pixels, None)];
    let content = "q 100 0 0 100 0 0 cm /Im0 Do Q";
    let doc = pdf(
        "0 0 200 100",
        "",
        "/XObject<</Im0 5 0 R>>",
        content,
        &objects,
    );
    let Some(mut rig) = open_rig("parrot", &doc) else {
        return;
    };
    let b = rig.whole((200, 100), Dark::KeepImages);
    for (x, y) in [(2, 2), (97, 2), (2, 97), (97, 97), (10, 50)] {
        assert!(
            is_dark(px(&b, x, y)),
            "background at {x},{y}: {:?}",
            px(&b, x, y)
        );
    }
    // The texel (x, y) of the picture is 2.5 points wide.
    for (tx, ty) in [(10usize, 10usize), (25, 12), (13, 28), (28, 28)] {
        let at = (tx as f32 * 2.5 + 1.2) as usize;
        let got = px(&b, at, (ty as f32 * 2.5 + 1.2) as usize);
        assert!(
            near(got, colour(tx, ty), 14),
            "object at {tx},{ty}: {got:?} vs {:?}",
            colour(tx, ty)
        );
    }
    assert!(
        is_bright(px(&b, 50, 50)),
        "the hole inside the object stays white"
    );
    // Nothing white but the hole (10 x 10 points, plus the anti-aliased rim of it).
    let white = count(&b, (0, 0, 200, 100), |c| c.iter().all(|&v| v > 240));
    assert!((60..=160).contains(&white), "white pixels: {white}");
    assert!(is_dark(px(&b, 150, 50)), "paper beside the picture");
}

/// PDFium draws a picture on whole pixels, so one at a fractional place reaches a pixel over its
/// box. No white line may be left there (the parrot of the book of #177).
#[test]
fn a_white_background_leaves_no_line_at_the_edge_of_the_picture() {
    let _engine = lock_engine();
    let (pixels, _) = photo_on_white();
    let objects = vec![rgb_image(5, 40, 40, &pixels, None)];
    let mut lines = Vec::new();
    for (i, (x, y, side)) in [
        (20.0, 20.0, 100.0),
        (20.3, 20.7, 99.5),
        (20.49, 20.51, 99.02),
        (20.9, 20.1, 98.3),
        (33.37, 21.63, 87.77),
    ]
    .into_iter()
    .enumerate()
    {
        let content = format!("q {side} 0 0 {side} {x} {y} cm /Im0 Do Q");
        let doc = pdf(
            "0 0 200 140",
            "",
            "/XObject<</Im0 5 0 R>>",
            &content,
            &objects,
        );
        let Some(mut rig) = open_rig(&format!("edge{i}"), &doc) else {
            return;
        };
        for (w, h) in [
            (200u32, 140u32),
            (246, 172),
            (315, 220),
            (333, 233),
            (500, 350),
        ] {
            let b = rig.whole((w, h), Dark::KeepImages);
            let zoom = w as f32 / 200.0;
            // The object starts 8 texels inside the picture: the 3 at its edge are background.
            let inset = side / 40.0 * 3.0;
            let (l, r) = ((x + inset) * zoom, (x + side - inset) * zoom);
            let (top, bottom) = (
                (140.0 - y - side + inset) * zoom,
                (140.0 - y - inset) * zoom,
            );
            for py in 0..h as usize {
                for px_ in 0..w as usize {
                    let (fx, fy) = (px_ as f32, py as f32);
                    let inside = fx > l && fx < r && fy > top && fy < bottom;
                    if !inside && !is_dark(px(&b, px_, py)) {
                        lines.push((i, w, px_, py));
                    }
                }
            }
        }
    }
    assert!(
        lines.is_empty(),
        "{} light pixels, first {:?}",
        lines.len(),
        &lines[..lines.len().min(5)]
    );
}
/// Black text over an opaque kept picture stays black (readable on it); the same text over bare
/// paper is inverted (light on the dark paper). Text over the transparent part of a soft masked
/// picture is inverted too.
#[test]
fn text_over_a_picture_keeps_its_colours_and_over_the_paper_it_is_inverted() {
    let _engine = lock_engine();
    let text = "BT /F1 30 Tf 10 35 Td (MMMMMM) Tj ET";
    // Opaque photo on the left half, the text runs over it and on over the paper.
    let content = format!("q 100 0 0 100 0 0 cm /Im0 Do Q {text}");
    let doc = pdf(
        "0 0 200 100",
        "",
        &format!("/XObject<</Im0 5 0 R>>{FONT}"),
        &content,
        &[photo()],
    );
    let Some(mut rig) = open_rig("text-photo", &doc) else {
        return;
    };
    let b = rig.whole((200, 100), Dark::KeepImages);
    let on_picture = count(&b, (10, 30, 95, 70), is_dark);
    let bright_on_paper = count(&b, (110, 30, 160, 70), is_bright);
    assert!(on_picture > 60, "black text on the picture: {on_picture}");
    assert!(
        bright_on_paper > 30,
        "light text on the paper: {bright_on_paper}"
    );
    assert!(
        near(px(&b, 3, 3), [93, 93, 153], 6),
        "the picture itself: {:?}",
        px(&b, 3, 3)
    );

    // Soft mask: the text on the opaque part is black, on the transparent part and the paper light.
    let content = format!("q 100 0 0 100 0 0 cm /Im0 Do Q {text}");
    let doc = pdf(
        "0 0 200 100",
        "",
        &format!("/XObject<</Im0 5 0 R>>{FONT}"),
        &content,
        &soft_objects(),
    );
    let Some(mut rig) = open_rig("text-soft", &doc) else {
        return;
    };
    let b = rig.whole((200, 100), Dark::KeepImages);
    assert!(
        count(&b, (10, 30, 48, 70), is_dark) > 20,
        "text on the opaque part"
    );
    assert!(
        count(&b, (66, 30, 98, 70), is_bright) > 10,
        "light text on the transparent part"
    );
}

/// A pale picture (grey rings on white) is inverted like the page: no kept box, and a line of
/// text across its edge looks the same on both sides.
#[test]
fn a_pale_picture_is_inverted_and_the_text_across_it_is_uniform() {
    let _engine = lock_engine();
    let px_: Vec<[u8; 3]> = (0..40 * 40)
        .map(|i| {
            let (x, y) = ((i % 40) as f32 - 20.0, (i / 40) as f32 - 20.0);
            let ring = ((x * x + y * y).sqrt() / 4.0).fract();
            let v = if ring < 0.25 {
                215
            } else if ring < 0.4 {
                235
            } else {
                255
            };
            [v; 3]
        })
        .collect();
    let objects = vec![rgb_image(5, 40, 40, &px_, None)];
    let content = "q 100 0 0 100 0 0 cm /Im0 Do Q BT /F1 30 Tf 10 35 Td (MMMMMM) Tj ET";
    let doc = pdf(
        "0 0 200 100",
        "",
        &format!("/XObject<</Im0 5 0 R>>{FONT}"),
        content,
        &objects,
    );
    let Some(mut rig) = open_rig("pale", &doc) else {
        return;
    };
    let kept = rig.whole((200, 100), Dark::KeepImages);
    let all = rig.whole((200, 100), Dark::Invert);
    assert_eq!(
        kept.rgba, all.rgba,
        "a pale picture is handled exactly like Invert"
    );
    assert!(
        is_dark(px(&kept, 3, 3)),
        "its white is dark: {:?}",
        px(&kept, 3, 3)
    );
    let inside = count(&kept, (12, 30, 95, 70), is_bright);
    let outside = count(&kept, (105, 30, 158, 70), is_bright);
    assert!(
        inside > 30 && outside > 30,
        "light text on both sides: {inside} {outside}"
    );
}

/// Many vector paths drawn over an opaque picture make it a part of a drawing: it is inverted
/// like the rest. A couple of paths do not.
#[test]
fn a_picture_under_a_drawing_is_inverted() {
    let _engine = lock_engine();
    let rects = |n: usize| -> String {
        (0..n)
            .map(|i| {
                format!(
                    "1 0 0 rg {} {} 6 6 re f ",
                    5 + 10 * (i % 8),
                    5 + 20 * (i / 8)
                )
            })
            .collect()
    };
    let probe = (3, 95);
    for (n, kept) in [(2, true), (10, false)] {
        let content = format!("q 100 0 0 100 0 0 cm /Im0 Do Q {}", rects(n));
        let doc = pdf(
            "0 0 200 100",
            "",
            "/XObject<</Im0 5 0 R>>",
            &content,
            &[photo()],
        );
        let Some(mut rig) = open_rig("mixed", &doc) else {
            return;
        };
        let b = rig.whole((200, 100), Dark::KeepImages);
        let p = px(&b, probe.0, probe.1);
        assert_eq!(near(p, [92, 178, 181], 8), kept, "{n} paths: pixel {p:?}");
    }
}

/// A picture inside a Form XObject is drawn alone: the text of the form over the paper is inverted
/// (it would stay black if it were drawn with the picture).
#[test]
fn a_picture_inside_a_form_is_separated_from_the_rest_of_the_form() {
    let _engine = lock_engine();
    let (pixels, _) = photo_on_white();
    let form = stream(
        7,
        "/Type/XObject/Subtype/Form/BBox[0 0 200 100]/Resources<</XObject<</Im0 5 0 R>>/Font<</F1<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>",
        "q 100 0 0 100 0 0 cm /Im0 Do Q BT /F1 30 Tf 110 35 Td (MMM) Tj ET",
    );
    let objects = vec![rgb_image(5, 40, 40, &pixels, None), form];
    let doc = pdf(
        "0 0 200 100",
        "",
        "/XObject<</Fm 7 0 R>>",
        "/Fm Do",
        &objects,
    );
    let Some(mut rig) = open_rig("form", &doc) else {
        return;
    };
    let b = rig.whole((200, 100), Dark::KeepImages);
    assert!(
        is_dark(px(&b, 3, 3)),
        "the background of the picture is paper"
    );
    assert!(
        count(&b, (20, 20, 80, 80), |c| !is_dark(c) && !is_bright(c)) > 2000,
        "the object is kept"
    );
    assert!(
        count(&b, (105, 30, 195, 75), is_bright) > 30,
        "light text on the paper"
    );
}

/// The page /Rotate and the turn of Rotate View move the picture and the mask with it.
#[test]
fn rotation_and_turn_keep_the_picture_and_its_paper() {
    let _engine = lock_engine();
    let (pixels, _) = photo_on_white();
    let objects = vec![rgb_image(5, 40, 40, &pixels, None)];
    let content = "q 100 0 0 100 0 0 cm /Im0 Do Q";
    let kept = |b: &Bitmap| {
        count(b, (0, 0, b.width as usize, b.height as usize), |c| {
            !is_dark(c) && !is_bright(c)
        })
    };
    // The page rotated by 90 degrees: 100 x 200 pixels.
    let doc = pdf(
        "0 0 200 100",
        "/Rotate 90",
        "/XObject<</Im0 5 0 R>>",
        content,
        &objects,
    );
    let Some(mut rig) = open_rig("rotate", &doc) else {
        return;
    };
    let b = rig.render(
        0,
        (100, 200),
        Tile {
            x: 0,
            y: 0,
            w: 100,
            h: 200,
        },
        Dark::KeepImages,
        Turn::R0,
    );
    assert!(kept(&b) > 2000, "the object: {}", kept(&b));
    assert!(
        count(&b, (0, 0, 100, 200), |c| c.iter().all(|&v| v > 240)) < 160,
        "no white box (only the hole)"
    );
    assert!(is_dark(px(&b, 3, 3)) && is_dark(px(&b, 97, 97)));
    // The same upright page turned by 90 degrees in the viewer.
    let doc = pdf(
        "0 0 200 100",
        "",
        "/XObject<</Im0 5 0 R>>",
        content,
        &objects,
    );
    let Some(mut rig) = open_rig("turn", &doc) else {
        return;
    };
    for turn in [Turn::R90, Turn::R180, Turn::R270] {
        let (w, h) = if turn == Turn::R180 {
            (200, 100)
        } else {
            (100, 200)
        };
        let b = rig.render(0, (w, h), Tile { x: 0, y: 0, w, h }, Dark::KeepImages, turn);
        assert!(kept(&b) > 2000, "{turn:?}: the object: {}", kept(&b));
        assert!(
            count(&b, (0, 0, w as usize, h as usize), |c| c
                .iter()
                .all(|&v| v > 240))
                < 160,
            "{turn:?}: no white box"
        );
    }
}

/// Two neighbouring tiles agree with the whole page, at every zoom: the paper mask belongs to the
/// picture, not to the tile.
#[test]
fn tiles_agree_with_the_page() {
    let _engine = lock_engine();
    let (pixels, _) = photo_on_white();
    let objects = vec![rgb_image(5, 40, 40, &pixels, None)];
    // The picture straddles the border of the tiles at x = 100 (and at 200 when zoomed).
    let content = "q 100 0 0 100 60 0 cm /Im0 Do Q";
    let doc = pdf(
        "0 0 200 100",
        "",
        "/XObject<</Im0 5 0 R>>",
        content,
        &objects,
    );
    let Some(mut rig) = open_rig("tiles", &doc) else {
        return;
    };
    for zoom in [1u32, 2, 3] {
        let (w, h) = (200 * zoom, 100 * zoom);
        let whole = rig.whole((w, h), Dark::KeepImages);
        let left = rig.render(
            0,
            (w, h),
            Tile {
                x: 0,
                y: 0,
                w: w / 2,
                h,
            },
            Dark::KeepImages,
            Turn::R0,
        );
        let right = rig.render(
            0,
            (w, h),
            Tile {
                x: w / 2,
                y: 0,
                w: w / 2,
                h,
            },
            Dark::KeepImages,
            Turn::R0,
        );
        for y in 0..h as usize {
            for x in 0..w as usize {
                let tile = if x < (w / 2) as usize { &left } else { &right };
                let tx = if x < (w / 2) as usize {
                    x
                } else {
                    x - (w / 2) as usize
                };
                // PDFium resamples a picture at the edge of a tile with a rounding of one level.
                assert!(
                    near(px(&whole, x, y), px(tile, tx, y), 2),
                    "zoom {zoom} at {x},{y}"
                );
            }
        }
        assert!(
            count(&whole, (0, 0, w as usize, h as usize), |c| !is_dark(c)
                && !is_bright(c))
                > 2000 * (zoom * zoom) as usize / 2
        );
    }
}

/// Drawing the pictures alone must leave the page as it was: the same page without dark pages is
/// byte for byte the same before and after dark renders (also with a form and a soft mask).
#[test]
fn the_page_is_unchanged_by_dark_renders() {
    let _engine = lock_engine();
    let (pixels, _) = photo_on_white();
    let form = stream(
        7,
        "/Type/XObject/Subtype/Form/BBox[0 0 200 100]/Resources<</XObject<</Im0 5 0 R>>/Font<</F1<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>",
        "q 100 0 0 100 0 0 cm /Im0 Do Q BT /F1 30 Tf 110 35 Td (MMM) Tj ET",
    );
    let mut objects = vec![rgb_image(5, 40, 40, &pixels, None), form];
    objects.extend(vec![
        rgb_image(8, 8, 8, &[[200, 40, 40]; 64], Some(9)),
        gray_mask(9, 8, 8, &[128; 64]),
    ]);
    let doc = pdf(
        "0 0 200 100",
        "",
        &format!("/XObject<</Fm 7 0 R/Im1 8 0 R>>{FONT}"),
        "/Fm Do q 40 0 0 40 150 0 cm /Im1 Do Q BT /F1 20 Tf 5 5 Td (text) Tj ET",
        &objects,
    );
    let Some(mut rig) = open_rig("restore", &doc) else {
        return;
    };
    let before = rig.whole((200, 100), Dark::Off);
    for _ in 0..2 {
        rig.whole((200, 100), Dark::KeepImages);
        rig.render(
            0,
            (200, 100),
            Tile {
                x: 50,
                y: 20,
                w: 100,
                h: 50,
            },
            Dark::KeepImages,
            Turn::R0,
        );
        rig.whole((200, 100), Dark::Invert);
    }
    assert_eq!(rig.whole((200, 100), Dark::Off).rgba, before.rgba);
}

/// Timing of a 1024 x 1024 tile with a kept picture (`cargo test --release dark_tile_speed --
/// --ignored --nocapture`).
#[test]
#[ignore]
fn dark_tile_speed() {
    let _engine = lock_engine();
    let px_: Vec<[u8; 3]> = (0..256 * 256)
        .map(|i| {
            let (x, y) = (i % 256, i / 256);
            [(x ^ y) as u8, (x * 3 + y) as u8, (y * 2) as u8]
        })
        .collect();
    let objects = vec![rgb_image(5, 256, 256, &px_, None)];
    let content =
        "q 400 0 0 300 100 400 cm /Im0 Do Q BT /F1 20 Tf 50 750 Td (Some text on the page) Tj ET"
            .to_string();
    let doc = pdf(
        "0 0 612 792",
        "",
        &format!("/XObject<</Im0 5 0 R>>{FONT}"),
        &content,
        &objects,
    );
    let Some(mut rig) = open_rig("speed", &doc) else {
        return;
    };
    let (w, h) = (1224, 1584);
    let tile = Tile {
        x: 0,
        y: 400,
        w: 1024,
        h: 1024,
    };
    let mut time = |what: &str, dark: Dark, n: u32| {
        let t = std::time::Instant::now();
        for _ in 0..n {
            rig.render(0, (w, h), tile, dark, Turn::R0);
        }
        eprintln!("{what}: {:?} per tile", t.elapsed() / n);
    };
    time("off", Dark::Off, 10);
    time("invert", Dark::Invert, 10);
    time("keep, first (walk + classification)", Dark::KeepImages, 1);
    time("keep, cached", Dark::KeepImages, 10);
    let blank = Tile {
        x: 0,
        y: 0,
        w: 1024,
        h: 400,
    };
    let t = std::time::Instant::now();
    for _ in 0..10 {
        rig.render(0, (w, h), blank, Dark::KeepImages, Turn::R0);
    }
    eprintln!(
        "keep, tile without a picture: {:?} per tile",
        t.elapsed() / 10
    );

    // The same page with 20 000 small paths: the objects are switched off and on for every tile.
    let many: String = (0..20_000)
        .map(|i| format!("{} {} 2 2 re f ", (i % 200) * 3, 50 + (i / 200) * 3))
        .collect();
    let doc = pdf(
        "0 0 612 792",
        "",
        &format!("/XObject<</Im0 5 0 R>>{FONT}"),
        &(content.clone() + &many),
        &objects,
    );
    let Some(mut rig) = open_rig("speed-many", &doc) else {
        return;
    };
    let mut time = |what: &str, dark: Dark, n: u32| {
        let t = std::time::Instant::now();
        for _ in 0..n {
            rig.render(0, (w, h), tile, dark, Turn::R0);
        }
        eprintln!("20 000 paths, {what}: {:?} per tile", t.elapsed() / n);
    };
    time("invert", Dark::Invert, 5);
    time("keep, first", Dark::KeepImages, 1);
    time("keep, cached", Dark::KeepImages, 5);
}

/// Drawing every picture of a page alone takes too long when there are hundreds of them: such a page
/// keeps the boxes of its pictures as they are, with their white background.
#[test]
fn a_page_with_hundreds_of_pictures_keeps_their_boxes() {
    let _engine = lock_engine();
    let (pixels, _) = photo_on_white();
    let page = |count: usize| {
        pdf(
            "0 0 100 100",
            "",
            "/XObject<</Im0 5 0 R>>",
            &"q 80 0 0 80 10 10 cm /Im0 Do Q\n".repeat(count),
            &[rgb_image(5, 40, 40, &pixels, None)],
        )
    };
    for (count, exact) in [(2, 2), (201, 0)] {
        let Some(mut rig) = open_rig(&format!("many{count}"), &page(count)) else {
            return;
        };
        let shown = rig.whole((100, 100), Dark::KeepImages);
        assert_eq!(
            rig.backend.engine.pictures.exact_pictures(),
            exact,
            "{count}"
        );
        assert!(is_dark(px(&shown, 4, 4)), "the paper is dark");
        let corner = px(&shown, 14, 14);
        assert_eq!(is_bright(corner), exact == 0, "{count}: {corner:?}");
    }
}
