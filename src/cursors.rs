//! Mouse pointers drawn in code (#141, #178): the open and the closed hand, the cross with a small
//! I-beam and the magnifiers of the Zoom tool. The system pointers are not enough on Windows
//! (winit shows `Grab` / `Grabbing` as the four arrows, and there is no pointer with a cross and
//! an I-beam).
//!
//! The hands and the magnifiers are a few distance-field shapes in a 32 x 32 design grid, filled
//! white with a black outline like the Windows pointers (visible on light and dark pages) and
//! rasterised with 4 x 4 anti-aliasing at any size; the outline and the ink lines are never thinner
//! than about one physical pixel, so the small pictures stay readable. The cross is built from
//! whole pixels instead (an odd size, one-pixel arms), so its straight lines are sharp.
//!
//! **Size.** The picture size is continuous: `scale = display scale x user size x Windows factor`
//! ([`total_scale`]), and every kind has its own fit so that at `scale = 1` (100 % display, 100 %
//! size, the default Windows pointer size) the visible part is as large as the Windows pointers:
//! the cross about 19 x 19 pixels, the hands about 19 x 18, the magnifiers about 20 x 20
//! ([`pixel_size`]). The user size is `Config::pointer_size_percent` (75 to 300 %, Preferences ->
//! Page Display); the Windows factor is `CursorBaseSize / 32` from
//! `HKCU\Control Panel\Cursors` ([`windows_base_size`], read at start and whenever the main window
//! gets the focus), so the pictures grow with the pointer size chosen in Windows. The zoom of the
//! user interface does not enlarge them. The size is clamped to [`MIN_PIXELS`] ..= [`MAX_PIXELS`]:
//! winit accepts 2048 pixels, but Windows pointers are at most 256 pixels (the largest
//! `CursorBaseSize`) and X11 / Wayland servers often refuse more, so 256 is the safe ceiling.
//!
//! Every picture is made once per kind and size and kept in a small cache that is emptied when it
//! grows (the slider of Preferences makes many sizes): egui-winit uploads a bitmap to the system
//! again only when the `Arc` of its pixels changes, so the same size always returns the same `Arc`.
//!
//! Applying them: [`request`] (the canvas) sets the fitting system pointer as the fallback (used
//! by windows that cannot show bitmaps, e.g. the separate viewports) and remembers the wish; **one**
//! call of [`apply`] at the end of the frame sets the bitmap only when the pointer the frame ended
//! with is still that fallback. So no other place that sets a pointer (form fields, the split
//! divider, dragged tabs, widgets over the page, the hidden pointer of a presentation) has to know
//! about the bitmaps: whatever sets a different pointer after the canvas wins.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, CursorIcon, CustomCursorImage};

/// The pointers that have a picture of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

impl CursorKind {
    #[cfg(test)]
    const ALL: [Self; 5] = [
        Self::OpenHand,
        Self::ClosedHand,
        Self::CrossIBeam,
        Self::ZoomIn,
        Self::ZoomOut,
    ];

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

    /// The hot spot in the 32 x 32 design grid: the palm for the hands, the lens for the
    /// magnifiers (the cross has its own, whole-pixel one).
    fn hotspot(self) -> (f32, f32) {
        match self {
            Self::OpenHand => (16.0, 17.0),
            Self::ClosedHand => (16.0, 18.5),
            Self::CrossIBeam => (16.0, 16.0),
            // The middle of the lens.
            Self::ZoomIn | Self::ZoomOut => (13.0, 13.0),
        }
    }

    /// The size of the picture as a fraction of the 32 x 32 design grid at `scale = 1`, chosen so
    /// that the visible part (the drawing and its outline) is as large as the Windows pointers:
    /// about 19 x 18 for the hands (drawn 25 x 23 in the grid), 20 x 20 for the magnifiers (28 x 28).
    fn fit(self) -> f32 {
        match self {
            Self::OpenHand => 0.76,
            // The fist is flatter: a little larger, so that it is about as wide as the open hand.
            Self::ClosedHand => 0.8,
            Self::ZoomIn | Self::ZoomOut => 0.72,
            // Not used: the cross is sized by `CROSS_PIXELS`.
            Self::CrossIBeam => 19.0 / 32.0,
        }
    }
}

/// The visible size of the cross (the drawing and its outline) in pixels at `scale = 1`: the
/// Windows cross is 19 x 19.
const CROSS_PIXELS: f32 = 19.0;

/// The smallest and the largest picture in pixels (see the module comment for the ceiling).
pub const MIN_PIXELS: u16 = 12;
pub const MAX_PIXELS: u16 = 255;

/// The range of the user setting, in percent.
pub const MIN_PERCENT: u32 = 75;
pub const MAX_PERCENT: u32 = 300;
pub const DEFAULT_PERCENT: u32 = 100;

/// The user size as a factor: the setting clamped to [`MIN_PERCENT`] ..= [`MAX_PERCENT`].
pub fn user_factor(percent: u32) -> f32 {
    percent.clamp(MIN_PERCENT, MAX_PERCENT) as f32 / 100.0
}

/// The Windows factor: `CursorBaseSize / 32` (32 is the default, the largest is 256); a missing,
/// zero or odd value counts as the default.
pub fn windows_factor(base: u32) -> f32 {
    if base == 0 {
        1.0
    } else {
        base.clamp(32, 256) as f32 / 32.0
    }
}

/// The scale of the pictures: display scale (`native_pixels_per_point`; 1 for a missing, zero,
/// negative or not finite value) x user size x Windows factor.
pub fn total_scale(display: f32, percent: u32, windows_base: u32) -> f32 {
    let display = if display.is_finite() && display > 0.0 {
        display.clamp(0.5, 8.0)
    } else {
        1.0
    };
    display * user_factor(percent) * windows_factor(windows_base)
}

/// The side of the (square) picture of `kind` in pixels at `scale` (see [`total_scale`]); the
/// cross is always odd, so that its middle is one pixel.
pub fn pixel_size(kind: CursorKind, scale: f32) -> u16 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let px = if kind == CursorKind::CrossIBeam {
        let v = (CROSS_PIXELS * scale).round().min(1e4) as i32;
        (v | 1) as f32 // an even size goes to the next odd one
    } else {
        (32.0 * kind.fit() * scale).round()
    };
    let px = px.clamp(f32::from(MIN_PIXELS), f32::from(MAX_PIXELS)) as u16;
    // The limits are not odd on both ends: keep the cross odd.
    if kind == CursorKind::CrossIBeam {
        px | 1
    } else {
        px
    }
}

// ---------------------------------------------------------------------------------------------
// The pointer size of Windows

/// The last `CursorBaseSize` read (0 = not read yet).
static WINDOWS_BASE: AtomicU32 = AtomicU32::new(0);
/// Whether the main window had the focus in the last frame.
static WAS_FOCUSED: AtomicBool = AtomicBool::new(false);

/// `CursorBaseSize` of the user (Settings -> Accessibility -> Mouse pointer), 32 when it is not
/// set or this is not Windows. Reads the registry: not for every frame.
pub fn windows_base_size() -> u32 {
    let base = os::cursor_base_size().unwrap_or(32);
    WINDOWS_BASE.store(base, Ordering::Relaxed);
    base
}

/// The value read last (reads it the first time).
fn windows_base_cached() -> u32 {
    match WINDOWS_BASE.load(Ordering::Relaxed) {
        0 => windows_base_size(),
        base => base,
    }
}

/// Reads the registry again when the window has just got the focus (the user may have changed the
/// pointer size in Windows meanwhile).
fn refresh_on_focus(focused: bool) {
    if focused && !WAS_FOCUSED.swap(true, Ordering::Relaxed) {
        windows_base_size();
    } else if !focused {
        WAS_FOCUSED.store(false, Ordering::Relaxed);
    }
}

#[cfg(windows)]
mod os {
    const HKEY_CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
    const RRF_RT_REG_DWORD: u32 = 0x10;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(
            key: isize,
            subkey: *const u16,
            name: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut std::ffi::c_void,
            size: *mut u32,
        ) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn cursor_base_size() -> Option<u32> {
        let mut value = 0u32;
        let mut size = 4u32;
        // SAFETY: both strings are NUL-terminated; `value` is a 4-byte buffer and `size` says so;
        // RRF_RT_REG_DWORD restricts the answer to a DWORD.
        let res = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                wide("Control Panel\\Cursors").as_ptr(),
                wide("CursorBaseSize").as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut value).cast(),
                &mut size,
            )
        };
        (res == 0).then_some(value)
    }
}

#[cfg(not(windows))]
mod os {
    /// There is no such setting: the default (32).
    pub fn cursor_base_size() -> Option<u32> {
        None
    }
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

    /// A vertical line moved so that it is centred on a pixel (`k` design units per pixel): a gap
    /// between fingers is then one sharp black column and not two grey ones.
    fn snap_vertical(self, k: f32) -> Self {
        match self {
            Self::Capsule(a, b, r) if a.0 == b.0 => {
                let x = ((a.0 / k).floor() + 0.5) * k;
                Self::Capsule((x, a.1), (x, b.1), r)
            }
            other => other,
        }
    }

    /// Half of the thickness of the line (to thicken thin ink lines at small sizes).
    fn half_width(self) -> f32 {
        match self {
            Self::Capsule(_, _, r) => r,
            Self::Ring(_, _, w) => w,
            Self::Round(_, h, _) => h.0.min(h.1),
        }
    }
}

/// A pointer: the union of the shapes `body` (white inside, outlined in black) and the lines `ink`
/// drawn black on top of it.
struct Drawing {
    body: &'static [Prim],
    ink: &'static [Prim],
}

/// The width of the black outline in the design grid (at least one pixel is kept, see
/// `rasterise`).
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
/// The outline and the ink lines are at least about one physical pixel wide.
fn rasterise(kind: CursorKind, size: u16) -> Vec<u8> {
    if kind == CursorKind::CrossIBeam {
        return rasterise_cross(size);
    }
    let d = drawing(kind);
    let n = u32::from(size);
    let k = 32.0 / size as f32; // design units per pixel
    let outline = OUTLINE.max(1.0 * k);
    let ink_half = 0.5 * k;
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
                        .map(|p| {
                            let p = p.snap_vertical(k);
                            p.distance(x, y) - (ink_half - p.half_width()).max(0.0)
                        })
                        .fold(f32::MAX, f32::min);
                    if body <= 0.0 {
                        cover += 1;
                        if ink > 0.0 {
                            white += 1;
                        }
                    } else if body <= outline {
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

/// The nearest odd number (at least 1).
fn odd(x: f32) -> i32 {
    ((x - 1.0) / 2.0).round().max(0.0) as i32 * 2 + 1
}

/// The middle pixel of the cross picture of `size` (odd) pixels: the hot spot.
fn cross_middle(size: u16) -> u16 {
    size / 2
}

/// Draws the cross with the small I-beam in whole pixels: arms of an odd width, a black outline of
/// whole pixels around them, so that every line is sharp. `size` is the visible size and odd.
fn rasterise_cross(size: u16) -> Vec<u8> {
    let n = i32::from(size);
    let s = n as f32 / CROSS_PIXELS; // 1 at the default size
    let c = i32::from(cross_middle(size));
    let o = ((0.9 * s).round() as i32).max(1); // the outline
    let w = odd(1.8 * s); // the white core of the arms (about twice the outline)
    let hw = w / 2;
    let mut white = vec![false; (n * n) as usize];
    let mut fill = |x0: i32, y0: i32, x1: i32, y1: i32| {
        for y in y0.max(0)..=y1.min(n - 1) {
            for x in x0.max(0)..=x1.min(n - 1) {
                white[(y * n + x) as usize] = true;
            }
        }
    };
    // The arms: the white part ends one outline before the edge of the picture.
    fill(o, c - hw, n - 1 - o, c + hw);
    fill(c - hw, o, c + hw, n - 1 - o);
    // The I-beam at the lower right: two serifs and the stem between them.
    let serif_w = odd(3.0 * s);
    let serif_h = (s.round() as i32).max(1);
    let stem_w = odd(s);
    let stem_h = ((3.0 * s).round() as i32).max(1);
    let total_h = 2 * serif_h + stem_h;
    let (cx, top) = (
        c + (5.5 * s).round() as i32,
        c + (5.5 * s).round() as i32 - total_h / 2,
    );
    fill(cx - serif_w / 2, top, cx + serif_w / 2, top + serif_h - 1);
    fill(
        cx - stem_w / 2,
        top + serif_h,
        cx + stem_w / 2,
        top + serif_h + stem_h - 1,
    );
    let bottom = top + total_h - 1;
    fill(
        cx - serif_w / 2,
        bottom - serif_h + 1,
        cx + serif_w / 2,
        bottom,
    );
    // The outline: the pixels within `o` of the white (a square neighbourhood keeps the corners).
    let at = |x: i32, y: i32| x >= 0 && y >= 0 && x < n && y < n && white[(y * n + x) as usize];
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            if at(x, y) {
                out.extend_from_slice(&[255, 255, 255, 255]);
            } else if (-o..=o).any(|dy| (-o..=o).any(|dx| at(x + dx, y + dy))) {
                out.extend_from_slice(&[0, 0, 0, 255]);
            } else {
                out.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    out
}

/// The pictures made so far (kept while the size stays; emptied when too many sizes pile up).
type Cache = Mutex<HashMap<(CursorKind, u16), CustomCursorImage>>;

/// Enough for a few sizes of all kinds; the slider of Preferences makes one size per step.
const CACHE_LIMIT: usize = 20;

fn cache() -> &'static Cache {
    static CACHE: std::sync::OnceLock<Cache> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The picture of `kind` at `scale` (see [`total_scale`]); made once per size, later calls return
/// clones that share the same pixels.
pub fn image(kind: CursorKind, scale: f32) -> CustomCursorImage {
    image_px(cache(), kind, pixel_size(kind, scale))
}

fn image_px(cache: &Cache, kind: CursorKind, size: u16) -> CustomCursorImage {
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= CACHE_LIMIT && !cache.contains_key(&(kind, size)) {
        cache.clear();
    }
    cache
        .entry((kind, size))
        .or_insert_with(|| make(kind, size))
        .clone()
}

fn make(kind: CursorKind, size: u16) -> CustomCursorImage {
    let max = size - 1;
    let hotspot = if kind == CursorKind::CrossIBeam {
        let m = cross_middle(size);
        [m, m]
    } else {
        let (hx, hy) = kind.hotspot();
        let k = f32::from(size) / 32.0;
        [
            ((hx * k).round() as u16).min(max),
            ((hy * k).round() as u16).min(max),
        ]
    };
    CustomCursorImage {
        rgba: Arc::from(rasterise(kind, size)),
        size: [size, size],
        hotspot,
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

/// The wish of one window: the passes are counted for each of them.
fn wish_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique(("mmpdfedit_cursor_wish", ctx.viewport_id()))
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
    let id = wish_id(ctx);
    ctx.data_mut(|d| d.insert_temp(id, wish));
}

/// Whether the wish of `pass` is granted: the pointer the frame ended with is still its fallback.
fn granted(wish: Option<Wish>, pass: u64, final_icon: CursorIcon) -> Option<CursorKind> {
    wish.filter(|w| w.pass == pass && w.icon == final_icon)
        .map(|w| w.kind)
}

/// The scale of the pictures now: the display, the user size (`percent`) and the pointer size of
/// Windows.
fn current_scale(ctx: &egui::Context, percent: u32) -> f32 {
    total_scale(
        ctx.native_pixels_per_point().unwrap_or(1.0),
        percent,
        windows_base_cached(),
    )
}

/// The last call of a frame: sets the bitmap of the wish, if nothing set another pointer after it.
/// Cheap (a lookup and an `Arc` clone). `percent` is `Config::pointer_size_percent`; the pointer
/// size of Windows is read again when the window gets the focus.
pub fn apply(ctx: &egui::Context, percent: u32) {
    // Any window of the program: with several of them only one has the focus, and the registry must
    // not be read in every frame of the others.
    let focused = |i: &egui::InputState| {
        let mut windows = i.raw.viewports.values();
        windows.any(|v| v.focused.unwrap_or(true))
    };
    refresh_on_focus(ctx.input(focused));
    let id = wish_id(ctx);
    let wish = ctx.data(|d| d.get_temp::<Wish>(id));
    let final_icon = ctx.output(|o| o.cursor_icon);
    if let Some(kind) = granted(wish, ctx.cumulative_pass_nr(), final_icon) {
        ctx.set_cursor_image(Some(image(kind, current_scale(ctx, percent))));
    }
}

// ---------------------------------------------------------------------------------------------
// Preview (Preferences)

/// Draws the picture of `kind` at its real size (one picture pixel is one screen pixel). The
/// texture is loaded again only when the size changes.
fn preview_one(ui: &mut egui::Ui, kind: CursorKind, percent: u32) {
    let ctx = ui.ctx().clone();
    let size = pixel_size(kind, current_scale(&ctx, percent));
    let id = egui::Id::unique(("mmpdfedit_cursor_preview", format!("{kind:?}")));
    let cached = ctx.data(|d| d.get_temp::<(u16, egui::TextureHandle)>(id));
    let tex = match cached {
        Some((s, tex)) if s == size => tex,
        _ => {
            let img = image_px(cache(), kind, size);
            let color = egui::ColorImage::from_rgba_unmultiplied(
                [usize::from(size), usize::from(size)],
                &img.rgba,
            );
            let tex = ctx.load_texture(
                format!("cursor-preview-{kind:?}"),
                color,
                egui::TextureOptions::NEAREST,
            );
            ctx.data_mut(|d| d.insert_temp(id, (size, tex.clone())));
            tex
        }
    };
    let side = f32::from(size) / ctx.pixels_per_point();
    ui.add(egui::Image::new((tex.id(), egui::vec2(side, side))));
}

/// The hand, the cross and the magnifier at their real size on a light and on a dark ground.
/// The two grounds lie side by side when there is room, else one below the other, and the
/// pointers inside a ground wrap too (the window may be narrow and the size up to 300 %, #181).
pub fn preview(ui: &mut egui::Ui, percent: u32) {
    const KINDS: [CursorKind; 3] = [
        CursorKind::OpenHand,
        CursorKind::CrossIBeam,
        CursorKind::ZoomIn,
    ];
    const MARGIN: f32 = 8.0;
    let ctx = ui.ctx().clone();
    let scale = current_scale(&ctx, percent);
    let side = |kind| f32::from(pixel_size(kind, scale)) / ctx.pixels_per_point();
    let spacing = ui.spacing().item_spacing;
    let ground_width = KINDS.iter().map(|k| side(*k)).sum::<f32>()
        + spacing.x * (KINDS.len() - 1) as f32
        + 2.0 * MARGIN;
    let side_by_side = ui.available_width() >= 2.0 * ground_width + spacing.x;
    let grounds = |ui: &mut egui::Ui| {
        for ground in [egui::Color32::from_gray(235), egui::Color32::from_gray(40)] {
            egui::Frame::new()
                .fill(ground)
                .inner_margin(MARGIN)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for kind in KINDS {
                            preview_one(ui, kind, percent);
                        }
                    });
                });
        }
    };
    if side_by_side {
        ui.horizontal(grounds);
    } else {
        ui.vertical(grounds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The width and the height of the visible part (alpha above 0).
    fn visible(img: &CustomCursorImage) -> (usize, usize) {
        let n = usize::from(img.size[0]);
        let (mut x0, mut y0, mut x1, mut y1) = (n, n, 0, 0);
        for (i, p) in img.rgba.chunks(4).enumerate() {
            if p[3] > 0 {
                let (x, y) = (i % n, i / n);
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
        (x1 + 1 - x0, y1 + 1 - y0)
    }

    #[test]
    fn the_factors_are_safe_and_clamped() {
        assert_eq!(user_factor(100), 1.0);
        assert_eq!(user_factor(0), 0.75);
        assert_eq!(user_factor(50), 0.75);
        assert_eq!(user_factor(1000), 3.0);
        assert_eq!(windows_factor(32), 1.0);
        assert_eq!(windows_factor(48), 1.5);
        assert_eq!(windows_factor(256), 8.0);
        assert_eq!(windows_factor(100_000), 8.0);
        assert_eq!(windows_factor(0), 1.0);
        assert_eq!(windows_factor(8), 1.0);
        assert_eq!(total_scale(1.0, 100, 32), 1.0);
        assert_eq!(total_scale(1.5, 200, 32), 3.0);
        assert_eq!(total_scale(1.0, 100, 64), 2.0);
        assert_eq!(total_scale(2.0, 150, 48), 2.0 * 1.5 * 1.5);
        for bad in [f32::NAN, 0.0, -1.0, f32::INFINITY] {
            assert_eq!(total_scale(bad, 100, 32), 1.0, "{bad}");
        }
        // The display scale is bounded too.
        assert_eq!(total_scale(100.0, 100, 32), 8.0);
    }

    #[test]
    fn the_size_grows_with_every_factor_and_stays_in_the_limits() {
        for kind in CursorKind::ALL {
            let at = |s: f32| pixel_size(kind, s);
            assert!(at(0.75) < at(1.0) && at(1.0) < at(1.5) && at(1.5) < at(2.0));
            assert!(at(2.0) < at(3.0));
            assert_eq!(at(f32::NAN), at(1.0));
            assert_eq!(at(0.0), at(1.0));
            assert_eq!(at(-3.0), at(1.0));
            assert_eq!(at(1e9), MAX_PIXELS);
            assert_eq!(at(f32::INFINITY), at(1.0));
            assert!(at(1e-6) >= MIN_PIXELS);
            // The extremes of all settings together are drawn and are not larger than allowed.
            let top = total_scale(8.0, 300, 256);
            assert_eq!(pixel_size(kind, top), MAX_PIXELS);
        }
        // The cross is odd at every size, so that its middle is one pixel.
        for i in 1..400 {
            assert_eq!(pixel_size(CursorKind::CrossIBeam, i as f32 / 40.0) % 2, 1);
        }
    }

    #[test]
    fn the_default_size_matches_the_windows_pointers() {
        // 100 % display scaling, 100 %, the default Windows pointer size: the Windows cross is
        // 19 x 19, the hand 18 x 24 (over links; the grab hands are about 19 x 18), the zoom
        // pointers about 20 x 20.
        let one = total_scale(1.0, 100, 32);
        assert_eq!(visible(&image(CursorKind::CrossIBeam, one)), (19, 19));
        for kind in [CursorKind::OpenHand, CursorKind::ClosedHand] {
            let (w, h) = visible(&image(kind, one));
            let tall = if kind == CursorKind::OpenHand { 17 } else { 15 };
            assert!(
                (18..=20).contains(&w) && (tall..=19).contains(&h),
                "{kind:?} {w}x{h}"
            );
        }
        for kind in [CursorKind::ZoomIn, CursorKind::ZoomOut] {
            let (w, h) = visible(&image(kind, one));
            assert!(
                (19..=21).contains(&w) && (19..=21).contains(&h),
                "{kind:?} {w}x{h}"
            );
        }
    }

    #[test]
    fn the_visible_size_scales_with_the_settings() {
        // The pointer size of Windows doubled (64) doubles the pictures, 200 % does as well.
        for kind in CursorKind::ALL {
            let base = visible(&image(kind, total_scale(1.0, 100, 32))).0 as f32;
            for scale in [
                total_scale(1.0, 100, 64),
                total_scale(1.0, 200, 32),
                total_scale(2.0, 100, 32),
            ] {
                let w = visible(&image(kind, scale)).0 as f32;
                assert!((w / base - 2.0).abs() < 0.2, "{kind:?}: {base} -> {w}");
            }
        }
    }

    #[test]
    fn the_hot_spot_is_inside_the_picture_at_every_size() {
        for kind in CursorKind::ALL {
            for i in 1..=60 {
                let scale = i as f32 / 20.0 + if i > 56 { 8.0 } else { 0.0 }; // 0.05 .. 11
                let img = image(kind, scale);
                let size = img.size[0];
                assert_eq!(img.size, [size, size]);
                assert!(
                    img.hotspot[0] < size && img.hotspot[1] < size,
                    "{kind:?} {size}"
                );
                assert_eq!(img.rgba.len(), usize::from(size) * usize::from(size) * 4);
            }
        }
        // The middle of the cross is the hot spot, and a pixel of the arms.
        for scale in [0.75, 1.0, 1.5, 2.0, 3.0, 6.0] {
            let img = image(CursorKind::CrossIBeam, scale);
            let n = usize::from(img.size[0]);
            assert_eq!(img.hotspot, [(n / 2) as u16, (n / 2) as u16]);
            let at = (n / 2 * n + n / 2) * 4;
            assert_eq!(&img.rgba[at..at + 4], &[255, 255, 255, 255], "{scale}");
        }
    }

    #[test]
    fn a_picture_is_made_once_per_size() {
        // A cache of its own: the tests run at the same time, and one that makes many sizes empties
        // the shared one (#183).
        let cache = Cache::default();
        for kind in CursorKind::ALL {
            let (a, b) = (image_px(&cache, kind, 48), image_px(&cache, kind, 48));
            assert!(Arc::ptr_eq(&a.rgba, &b.rgba));
            assert!(!Arc::ptr_eq(&a.rgba, &image_px(&cache, kind, 80).rgba));
        }
    }

    #[test]
    fn the_cache_does_not_grow_without_limit() {
        let cache = Cache::default();
        for size in 24..100 {
            image_px(&cache, CursorKind::OpenHand, size);
            assert!(cache.lock().unwrap().len() <= CACHE_LIMIT);
        }
    }

    #[test]
    fn the_pictures_have_white_filling_black_outline_and_clear_corners() {
        for kind in CursorKind::ALL {
            for scale in [0.75, 1.0, 1.5, 2.0] {
                let img = image(kind, scale);
                let px: Vec<&[u8]> = img.rgba.chunks(4).collect();
                let white = px.iter().filter(|p| p[3] == 255 && p[0] == 255).count();
                let black = px.iter().filter(|p| p[3] > 128 && p[0] < 64).count();
                assert!(white > 10, "{kind:?} {scale}: {white} white pixels");
                assert!(black > 20, "{kind:?} {scale}: {black} black pixels");
                assert_eq!(px[0][3], 0, "{kind:?}: the corner is clear");
            }
        }
        // The hot spot of a hand is on its palm (white).
        for scale in [0.75, 1.0, 2.0] {
            let hand = image(CursorKind::OpenHand, scale);
            let n = usize::from(hand.size[0]);
            let at = (usize::from(hand.hotspot[1]) * n + usize::from(hand.hotspot[0])) * 4;
            assert_eq!(&hand.rgba[at..at + 4], &[255, 255, 255, 255], "{scale}");
        }
    }

    #[test]
    fn the_hands_differ_from_each_other_and_the_cross() {
        let a = image(CursorKind::OpenHand, 1.0);
        let b = image(CursorKind::ClosedHand, 1.0);
        let c = image(CursorKind::CrossIBeam, 1.0);
        assert_ne!(a.rgba, b.rgba);
        assert_ne!(a.rgba, c.rgba);
    }

    #[test]
    fn the_magnifiers_differ_by_their_sign() {
        let plus = image(CursorKind::ZoomIn, 1.0);
        let minus = image(CursorKind::ZoomOut, 1.0);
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
            apply(ctx, DEFAULT_PERCENT);
            assert!(ctx.output(|o| o.cursor_image.is_some()));
        })
        .textures_delta
        .clear();
        ctx.run_ui(Default::default(), |ui| {
            let ctx = ui.ctx();
            request(ctx, CursorKind::ClosedHand);
            ctx.set_cursor_icon(CursorIcon::None);
            apply(ctx, DEFAULT_PERCENT);
            assert!(ctx.output(|o| o.cursor_image.is_none()));
        })
        .textures_delta
        .clear();
    }

    /// The pointer size of Windows is read without a crash (32 on a default setup / elsewhere).
    #[test]
    fn the_windows_pointer_size_is_readable() {
        let base = windows_base_size();
        assert!(base > 0);
        assert!(windows_factor(base) >= 1.0);
    }

    /// Writes the pictures as PNG files to look at them (`cargo test -q write_cursor_pngs --
    /// --ignored`) into the folder in `CURSOR_PNG_DIR` (default `target/cursors`): each size at
    /// 75, 100, 150 and 200 % on a light and a dark ground, magnified 8 x, the hot spot red.
    #[test]
    #[ignore = "writes files for a visual check"]
    fn write_cursor_pngs() {
        let dir = std::env::var("CURSOR_PNG_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/cursors")
            });
        std::fs::create_dir_all(&dir).unwrap();
        for kind in CursorKind::ALL {
            for scale in [0.75, 1.0, 1.5, 2.0] {
                let img = image(kind, scale);
                let n = usize::from(img.size[0]);
                let zoom = 8;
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
                        if ix == hx && iy == hy && sx % zoom < 3 && y % zoom < 3 {
                            c = [255.0, 0.0, 0.0];
                        }
                        for i in 0..3 {
                            rgb[(y * w + x) * 3 + i] = c[i] as u8;
                        }
                    }
                }
                let name = format!("{kind:?}_{}pct.png", (scale * 100.0) as u32);
                let file = std::fs::File::create(dir.join(name)).unwrap();
                let mut enc = png::Encoder::new(file, w as u32, h as u32);
                enc.set_color(png::ColorType::Rgb);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().unwrap().write_image_data(&rgb).unwrap();
            }
        }
    }
}
