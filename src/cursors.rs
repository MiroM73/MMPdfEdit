//! Mouse pointers drawn in code (#141): the open and the closed hand and the cross with a small
//! I-beam. The system pointers are not enough on Windows (winit shows `Grab` / `Grabbing` as the
//! four arrows, and there is no pointer with a cross and an I-beam).
//!
//! The pictures are described as a few distance-field shapes in a 32 x 32 design grid, filled
//! white with a black outline like the Windows pointers (visible on light and dark pages) and
//! rasterised with 4 x 4 anti-aliasing at the size wanted: 32 px at 100 % display scaling, 48 px at
//! 150 % and so on ([`size_for_scale`]; the zoom of the user interface does not enlarge them, only
//! the scale of the display does). Every picture is made once per size and kept: egui-winit
//! uploads a bitmap to the system again only when the `Arc` of its pixels changes.
//!
//! Applying them: [`request`] (the canvas) sets the fitting system pointer as the fallback (used
//! by windows that cannot show bitmaps, e.g. the separate viewports) and remembers the wish; **one**
//! call of [`apply`] at the end of the frame sets the bitmap only when the pointer the frame ended
//! with is still that fallback. So no other place that sets a pointer (form fields, the split
//! divider, dragged tabs, widgets over the page, the hidden pointer of a presentation) has to know
//! about the bitmaps: whatever sets a different pointer after the canvas wins.

use std::sync::{Arc, OnceLock};

use eframe::egui::{self, CursorIcon, CustomCursorImage};

/// The pointers that have a picture of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
    /// The Hand tool.
    OpenHand,
    /// The Hand tool while the page is dragged.
    ClosedHand,
    /// The Select Text tool outside of text: a cross with a small I-beam.
    CrossIBeam,
    /// The Zoom tool: a magnifier with a plus (winit shows `ZoomIn` as the plain arrow on Windows).
    ZoomIn,
    /// The Zoom tool with Alt held (Alt+click zooms out): a magnifier with a minus.
    ZoomOut,
}

/// How many pointers have a picture (the size of the cache).
const KINDS: usize = 5;

impl CursorKind {
    #[cfg(test)]
    const ALL: [Self; KINDS] = [
        Self::OpenHand,
        Self::ClosedHand,
        Self::CrossIBeam,
        Self::ZoomIn,
        Self::ZoomOut,
    ];

    fn index(self) -> usize {
        match self {
            Self::OpenHand => 0,
            Self::ClosedHand => 1,
            Self::CrossIBeam => 2,
            Self::ZoomIn => 3,
            Self::ZoomOut => 4,
        }
    }

    /// The system pointer shown where the bitmap cannot be.
    pub fn fallback(self) -> CursorIcon {
        match self {
            Self::OpenHand => CursorIcon::Grab,
            Self::ClosedHand => CursorIcon::Grabbing,
            Self::CrossIBeam => CursorIcon::Crosshair,
            Self::ZoomIn => CursorIcon::ZoomIn,
            Self::ZoomOut => CursorIcon::ZoomOut,
        }
    }

    /// The hot spot in the 32 x 32 design grid: the palm for the hands, the middle of the cross.
    fn hotspot(self) -> (f32, f32) {
        match self {
            Self::OpenHand => (16.0, 17.0),
            Self::ClosedHand => (16.0, 18.5),
            Self::CrossIBeam => (16.0, 16.0),
            // The middle of the lens.
            Self::ZoomIn | Self::ZoomOut => (13.0, 13.0),
        }
    }
}

/// The sizes of the pictures in pixels (the design grid is 32).
pub const SIZES: [u16; 4] = [32, 48, 64, 96];

/// The picture size for a display scale (`native_pixels_per_point`): the nearest of [`SIZES`] to
/// `32 * scale`.
pub fn size_for_scale(scale: f32) -> u16 {
    let want = 32.0 * if scale.is_finite() { scale } else { 1.0 };
    // A tie (125 %) goes to the larger picture.
    *SIZES
        .iter()
        .min_by(|a, b| {
            (f32::from(**a) - want)
                .abs()
                .total_cmp(&(f32::from(**b) - want).abs())
                .then(b.cmp(a))
        })
        .unwrap_or(&32)
}

// ---------------------------------------------------------------------------------------------
// Shapes

/// A shape as a signed distance (negative inside), in the 32 x 32 design grid.
#[derive(Clone, Copy)]
enum Prim {
    /// A segment `a`-`b` thickened by `r` (a finger; a disc when `a == b`).
    Capsule((f32, f32), (f32, f32), f32),
    /// A rectangle with the centre, the half sizes and the corner radius.
    Round((f32, f32), (f32, f32), f32),
    /// A ring: the centre, the radius of its middle line and the half width.
    Ring((f32, f32), f32, f32),
}

impl Prim {
    fn distance(self, x: f32, y: f32) -> f32 {
        match self {
            Self::Capsule(a, b, r) => {
                let (px, py) = (x - a.0, y - a.1);
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let len2 = dx * dx + dy * dy;
                let t = if len2 > 0.0 {
                    ((px * dx + py * dy) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (px - dx * t).hypot(py - dy * t) - r
            }
            Self::Ring(c, r, w) => ((x - c.0).hypot(y - c.1) - r).abs() - w,
            Self::Round(c, h, r) => {
                let qx = (x - c.0).abs() - (h.0 - r);
                let qy = (y - c.1).abs() - (h.1 - r);
                qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
            }
        }
    }
}

/// A pointer: the union of the shapes `body` (white inside, outlined in black) and the lines `ink`
/// drawn black on top of it.
struct Drawing {
    body: &'static [Prim],
    ink: &'static [Prim],
}

/// The width of the black outline in the design grid.
const OUTLINE: f32 = 1.0;

const OPEN_HAND: Drawing = Drawing {
    body: &[
        // The palm.
        Prim::Round((17.0, 20.5), (7.5, 5.8), 3.5),
        // The fingers: index, middle, ring, little.
        Prim::Capsule((12.0, 10.0), (12.0, 18.0), 2.2),
        Prim::Capsule((16.0, 7.5), (16.0, 18.0), 2.2),
        Prim::Capsule((20.0, 9.0), (20.0, 18.0), 2.2),
        Prim::Capsule((24.0, 12.0), (24.0, 18.0), 2.1),
        // The thumb.
        Prim::Capsule((9.5, 22.0), (5.2, 15.5), 2.3),
    ],
    ink: &[
        // The gaps between the fingers.
        Prim::Capsule((14.0, 11.5), (14.0, 18.0), 0.6),
        Prim::Capsule((18.0, 10.5), (18.0, 18.0), 0.6),
        Prim::Capsule((22.0, 12.5), (22.0, 18.0), 0.6),
    ],
};

const CLOSED_HAND: Drawing = Drawing {
    body: &[
        // The fist and the four knuckles on top of it.
        Prim::Round((16.5, 21.0), (9.0, 6.0), 3.5),
        Prim::Capsule((10.5, 15.0), (10.5, 17.0), 2.5),
        Prim::Capsule((14.8, 14.2), (14.8, 17.0), 2.5),
        Prim::Capsule((19.2, 14.2), (19.2, 17.0), 2.5),
        Prim::Capsule((23.4, 15.0), (23.4, 17.0), 2.4),
        // The thumb across the fingers.
        Prim::Capsule((8.5, 21.0), (15.5, 21.5), 2.2),
    ],
    ink: &[
        // The gaps between the fingers.
        Prim::Capsule((12.65, 14.0), (12.65, 17.5), 0.6),
        Prim::Capsule((17.0, 13.5), (17.0, 17.5), 0.6),
        Prim::Capsule((21.3, 14.0), (21.3, 17.5), 0.6),
    ],
};

const CROSS_IBEAM: Drawing = Drawing {
    body: &[
        // The cross (arms 2 wide).
        Prim::Round((16.0, 16.0), (13.0, 1.0), 0.0),
        Prim::Round((16.0, 16.0), (1.0, 13.0), 0.0),
        // The I-beam at the lower right: the stem and the two serifs.
        Prim::Round((25.5, 25.0), (0.9, 4.0), 0.0),
        Prim::Round((25.5, 21.2), (2.4, 0.8), 0.0),
        Prim::Round((25.5, 28.8), (2.4, 0.8), 0.0),
    ],
    ink: &[],
};

/// The rim of the lens of the magnifiers, drawn black.
const RING: Prim = Prim::Ring((13.0, 13.0), 8.0, 0.9);

/// The magnifier: the lens (white glass), the handle, and the sign in the lens as ink.
const ZOOM_IN: Drawing = Drawing {
    body: &[
        Prim::Capsule((13.0, 13.0), (13.0, 13.0), 9.0),
        Prim::Capsule((20.0, 20.0), (27.5, 27.5), 2.4),
    ],
    ink: &[
        Prim::Round((13.0, 13.0), (4.6, 1.0), 0.0),
        Prim::Round((13.0, 13.0), (1.0, 4.6), 0.0),
        // The ring of the lens.
        RING,
    ],
};

const ZOOM_OUT: Drawing = Drawing {
    body: &[
        Prim::Capsule((13.0, 13.0), (13.0, 13.0), 9.0),
        Prim::Capsule((20.0, 20.0), (27.5, 27.5), 2.4),
    ],
    ink: &[Prim::Round((13.0, 13.0), (4.6, 1.0), 0.0), RING],
};

fn drawing(kind: CursorKind) -> &'static Drawing {
    match kind {
        CursorKind::OpenHand => &OPEN_HAND,
        CursorKind::ClosedHand => &CLOSED_HAND,
        CursorKind::CrossIBeam => &CROSS_IBEAM,
        CursorKind::ZoomIn => &ZOOM_IN,
        CursorKind::ZoomOut => &ZOOM_OUT,
    }
}

/// Anti-aliasing: samples per pixel and axis.
const SUPER: u32 = 4;

/// Draws a pointer of `size` pixels: straight (not premultiplied) RGBA, which is what winit takes.
fn rasterise(kind: CursorKind, size: u16) -> Vec<u8> {
    let d = drawing(kind);
    let n = u32::from(size);
    let k = 32.0 / size as f32;
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for py in 0..n {
        for px in 0..n {
            // Sums of premultiplied white, and of the coverage.
            let (mut white, mut cover) = (0u32, 0u32);
            for sy in 0..SUPER {
                for sx in 0..SUPER {
                    let x = (px as f32 + (sx as f32 + 0.5) / SUPER as f32) * k;
                    let y = (py as f32 + (sy as f32 + 0.5) / SUPER as f32) * k;
                    let body = d
                        .body
                        .iter()
                        .map(|p| p.distance(x, y))
                        .fold(f32::MAX, f32::min);
                    let ink = d
                        .ink
                        .iter()
                        .map(|p| p.distance(x, y))
                        .fold(f32::MAX, f32::min);
                    if body <= 0.0 {
                        cover += 1;
                        if ink > 0.0 {
                            white += 1;
                        }
                    } else if body <= OUTLINE {
                        cover += 1;
                    }
                }
            }
            let total = SUPER * SUPER;
            // The colour of the covered samples: white where `white` of them are white.
            let grey = (white * 255 + cover / 2).checked_div(cover).unwrap_or(0);
            let alpha = (cover * 255 + total / 2) / total;
            out.extend_from_slice(&[grey as u8, grey as u8, grey as u8, alpha as u8]);
        }
    }
    out
}

/// The picture of `kind` at `size` (one of [`SIZES`]); made once, later calls return clones that
/// share the same pixels.
pub fn image(kind: CursorKind, size: u16) -> CustomCursorImage {
    static CACHE: [OnceLock<CustomCursorImage>; KINDS * SIZES.len()] =
        [const { OnceLock::new() }; KINDS * SIZES.len()];
    let at = SIZES.iter().position(|s| *s == size).unwrap_or(0);
    CACHE[kind.index() * SIZES.len() + at]
        .get_or_init(|| make(kind, SIZES[at]))
        .clone()
}

fn make(kind: CursorKind, size: u16) -> CustomCursorImage {
    let (hx, hy) = kind.hotspot();
    let k = f32::from(size) / 32.0;
    let max = size - 1;
    CustomCursorImage {
        rgba: Arc::from(rasterise(kind, size)),
        size: [size, size],
        hotspot: [
            ((hx * k).round() as u16).min(max),
            ((hy * k).round() as u16).min(max),
        ],
    }
}

// ---------------------------------------------------------------------------------------------
// Applying

/// What the canvas asked for in a frame.
#[derive(Clone, Copy)]
struct Wish {
    kind: CursorKind,
    /// The system pointer set with it.
    icon: CursorIcon,
    /// The pass of egui it was made in.
    pass: u64,
}

fn wish_id() -> egui::Id {
    egui::Id::unique("mmpdfedit_cursor_wish")
}

/// Asks for the picture of `kind` over the page: sets its system pointer (the fallback) and
/// remembers the wish for [`apply`].
pub fn request(ctx: &egui::Context, kind: CursorKind) {
    let icon = kind.fallback();
    ctx.set_cursor_icon(icon);
    let wish = Wish {
        kind,
        icon,
        pass: ctx.cumulative_pass_nr(),
    };
    ctx.data_mut(|d| d.insert_temp(wish_id(), wish));
}

/// Whether the wish of `pass` is granted: the pointer the frame ended with is still its fallback.
fn granted(wish: Option<Wish>, pass: u64, final_icon: CursorIcon) -> Option<CursorKind> {
    wish.filter(|w| w.pass == pass && w.icon == final_icon)
        .map(|w| w.kind)
}

/// The last call of a frame: sets the bitmap of the wish, if nothing set another pointer after it.
/// Idempotent and cheap (a lookup and an `Arc` clone).
pub fn apply(ctx: &egui::Context) {
    let wish = ctx.data(|d| d.get_temp::<Wish>(wish_id()));
    let final_icon = ctx.output(|o| o.cursor_icon);
    if let Some(kind) = granted(wish, ctx.cumulative_pass_nr(), final_icon) {
        let size = size_for_scale(ctx.native_pixels_per_point().unwrap_or(1.0));
        ctx.set_cursor_image(Some(image(kind, size)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_follow_the_display_scale_only() {
        assert_eq!(size_for_scale(1.0), 32);
        assert_eq!(size_for_scale(1.25), 48);
        assert_eq!(size_for_scale(1.1), 32);
        assert_eq!(size_for_scale(1.5), 48);
        assert_eq!(size_for_scale(2.0), 64);
        assert_eq!(size_for_scale(3.0), 96);
        assert_eq!(size_for_scale(5.0), 96);
        assert_eq!(size_for_scale(0.5), 32);
        assert_eq!(size_for_scale(f32::NAN), 32);
    }

    #[test]
    fn the_hot_spot_is_inside_the_picture_at_every_size() {
        for kind in CursorKind::ALL {
            for size in SIZES {
                let img = image(kind, size);
                assert_eq!(img.size, [size, size]);
                assert!(
                    img.hotspot[0] < size && img.hotspot[1] < size,
                    "{kind:?} {size}"
                );
                assert_eq!(img.rgba.len(), usize::from(size) * usize::from(size) * 4);
            }
        }
        // The hot spot scales: the middle of the cross is the middle of the picture.
        assert_eq!(image(CursorKind::CrossIBeam, 32).hotspot, [16, 16]);
        assert_eq!(image(CursorKind::CrossIBeam, 64).hotspot, [32, 32]);
    }

    #[test]
    fn a_picture_is_made_once() {
        for kind in CursorKind::ALL {
            let (a, b) = (image(kind, 48), image(kind, 48));
            assert!(Arc::ptr_eq(&a.rgba, &b.rgba));
            assert!(!Arc::ptr_eq(&a.rgba, &image(kind, 32).rgba));
        }
    }

    #[test]
    fn the_pictures_have_white_filling_black_outline_and_clear_corners() {
        for kind in CursorKind::ALL {
            let img = image(kind, 32);
            let px: Vec<&[u8]> = img.rgba.chunks(4).collect();
            let white = px.iter().filter(|p| p[3] == 255 && p[0] == 255).count();
            let black = px.iter().filter(|p| p[3] > 128 && p[0] < 64).count();
            assert!(white > 20, "{kind:?}: {white} white pixels");
            assert!(black > 20, "{kind:?}: {black} black pixels");
            assert_eq!(px[0][3], 0, "{kind:?}: the corner is clear");
        }
        // The hot spot of a hand is on its palm (white), the centre of the cross on its arms.
        let hand = image(CursorKind::OpenHand, 32);
        let at = (usize::from(hand.hotspot[1]) * 32 + usize::from(hand.hotspot[0])) * 4;
        assert_eq!(&hand.rgba[at..at + 4], &[255, 255, 255, 255]);
    }

    #[test]
    fn the_hands_differ_from_each_other_and_the_cross() {
        let a = image(CursorKind::OpenHand, 32);
        let b = image(CursorKind::ClosedHand, 32);
        let c = image(CursorKind::CrossIBeam, 32);
        assert_ne!(a.rgba, b.rgba);
        assert_ne!(a.rgba, c.rgba);
    }

    #[test]
    fn the_magnifiers_differ_by_their_sign() {
        let plus = image(CursorKind::ZoomIn, 32);
        let minus = image(CursorKind::ZoomOut, 32);
        assert_ne!(plus.rgba, minus.rgba);
        assert_eq!(plus.hotspot, minus.hotspot);
        assert_eq!(CursorKind::ZoomIn.fallback(), CursorIcon::ZoomIn);
        assert_eq!(CursorKind::ZoomOut.fallback(), CursorIcon::ZoomOut);
    }

    #[test]
    fn the_bitmap_is_set_only_while_the_fallback_is_the_final_pointer() {
        let wish = Some(Wish {
            kind: CursorKind::OpenHand,
            icon: CursorIcon::Grab,
            pass: 7,
        });
        assert_eq!(
            granted(wish, 7, CursorIcon::Grab),
            Some(CursorKind::OpenHand)
        );
        // Another pointer was set later (form field, divider, widget, hidden pointer).
        assert_eq!(granted(wish, 7, CursorIcon::Text), None);
        assert_eq!(granted(wish, 7, CursorIcon::None), None);
        // A wish of an earlier frame.
        assert_eq!(granted(wish, 8, CursorIcon::Grab), None);
        assert_eq!(granted(None, 7, CursorIcon::Grab), None);
    }

    #[test]
    fn apply_sets_the_image_through_the_context() {
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |ui| {
            let ctx = ui.ctx();
            request(ctx, CursorKind::ClosedHand);
            apply(ctx);
            assert!(ctx.output(|o| o.cursor_image.is_some()));
        })
        .textures_delta
        .clear();
        ctx.run_ui(Default::default(), |ui| {
            let ctx = ui.ctx();
            request(ctx, CursorKind::ClosedHand);
            ctx.set_cursor_icon(CursorIcon::None);
            apply(ctx);
            assert!(ctx.output(|o| o.cursor_image.is_none()));
        })
        .textures_delta
        .clear();
    }

    /// Writes the pictures as PNG files into `target/cursors/` to look at them
    /// (`cargo test -q write_cursor_pngs -- --ignored`): each size on a light and a dark ground.
    #[test]
    #[ignore = "writes files for a visual check"]
    fn write_cursor_pngs() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/cursors");
        std::fs::create_dir_all(&dir).unwrap();
        for kind in CursorKind::ALL {
            for size in SIZES {
                let img = image(kind, size);
                let n = usize::from(size);
                // Light and dark ground side by side, magnified 4 x, the hot spot marked red.
                let zoom = 4;
                let (w, h) = (n * 2 * zoom, n * zoom);
                let mut rgb = vec![0u8; w * h * 3];
                for y in 0..h {
                    for x in 0..w {
                        let (half, sx) = (x / (n * zoom), x % (n * zoom));
                        let (ix, iy) = (sx / zoom, y / zoom);
                        let ground = if half == 0 { 235.0 } else { 40.0 };
                        let p = &img.rgba[(iy * n + ix) * 4..(iy * n + ix) * 4 + 4];
                        let a = f32::from(p[3]) / 255.0;
                        let mut c = [0.0f32; 3];
                        for (i, v) in c.iter_mut().enumerate() {
                            *v = f32::from(p[i]) * a + ground * (1.0 - a);
                        }
                        let (hx, hy) = (usize::from(img.hotspot[0]), usize::from(img.hotspot[1]));
                        if ix == hx && iy == hy {
                            c = [255.0, 0.0, 0.0];
                        }
                        for i in 0..3 {
                            rgb[(y * w + x) * 3 + i] = c[i] as u8;
                        }
                    }
                }
                let name = format!("{kind:?}_{size}.png");
                let file = std::fs::File::create(dir.join(name)).unwrap();
                let mut enc = png::Encoder::new(file, w as u32, h as u32);
                enc.set_color(png::ColorType::Rgb);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().unwrap().write_image_data(&rgb).unwrap();
            }
        }
    }
}
