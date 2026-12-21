//! Drawing pictures alone (issue #177): PDFium draws a page with every object that is not wanted
//! switched off (`FPDFPageObj_SetIsActive`), on a transparent background, so the picture comes
//! out with its own alpha and nothing of the paper, the text or the drawings around it.
//!
//! Runs on the worker thread, like all PDFium calls. Every switched-off object is switched on
//! again when the `Isolation` is dropped, also after an error.

use std::collections::HashSet;
use std::sync::Arc;

use pdfium_render::prelude::*;

use super::{
    RenderSpec,
    dark::{self, PixelRect},
    pdfium::page_config,
    picture_kind::{self, Kind},
    picture_parts,
    pictures::{self, Paper, Picture, PictureBox},
};

/// Pages with more objects than this are not taken apart (switching them off and on for every
/// tile would be slower than the pictures are worth); their pictures are kept as boxes.
const MAX_ISOLATED_OBJECTS: usize = 60_000;

/// Pages with more pictures than this (maps, tables made of small symbols) keep their boxes too: each
/// picture needs a drawing of its own, which would hold the worker for too long.
pub(super) const MAX_CLASSIFIED_PICTURES: usize = 200;

/// The long side (pixels) a picture is drawn at to be classified and to find its paper.
const PICTURE_SIDE: f32 = 1024.0;

/// A picture is drawn at most at this many pixels per point.
const PICTURE_MAX_SCALE: f32 = 4.0;

/// A distance far enough from the origin to read the scale of a page -> device conversion with
/// PDFium's integer results.
const PROBE: f32 = 100_000.0;

/// `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Affine {
    pub(super) a: f64,
    pub(super) b: f64,
    pub(super) c: f64,
    pub(super) d: f64,
    pub(super) e: f64,
    pub(super) f: f64,
}

impl Affine {
    pub(super) fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    pub(super) fn translate(x: f64, y: f64) -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: x,
            f: y,
        }
    }

    pub(super) fn inverse(&self) -> Option<Self> {
        let det = self.a * self.d - self.b * self.c;
        if det.abs() < 1e-12 {
            return None;
        }
        let (a, b, c, d) = (self.d / det, -self.b / det, -self.c / det, self.a / det);
        Some(Self {
            a,
            b,
            c,
            d,
            e: -(a * self.e + c * self.f),
            f: -(b * self.e + d * self.f),
        })
    }

    /// First `self`, then `next`.
    pub(super) fn then(&self, next: &Affine) -> Self {
        Self {
            a: next.a * self.a + next.c * self.b,
            b: next.b * self.a + next.d * self.b,
            c: next.a * self.c + next.c * self.d,
            d: next.b * self.c + next.d * self.d,
            e: next.a * self.e + next.c * self.f + next.e,
            f: next.b * self.e + next.d * self.f + next.f,
        }
    }
}

/// The conversion page points -> device pixels of `config`, as PDFium does it (rotation, page
/// box, turn), read from three points far apart so that its integer results are precise.
pub(super) fn device_affine(page: &PdfPage, config: &PdfRenderConfig) -> Option<Affine> {
    let at = |x: f32, y: f32| {
        page.points_to_pixels(PdfPoints::new(x), PdfPoints::new(y), config)
            .ok()
            .map(|(px, py)| (f64::from(px), f64::from(py)))
    };
    let (x0, y0) = at(0.0, 0.0)?;
    let (x1, y1) = at(PROBE, 0.0)?;
    let (x2, y2) = at(0.0, PROBE)?;
    let p = f64::from(PROBE);
    Some(Affine {
        a: (x1 - x0) / p,
        b: (y1 - y0) / p,
        c: (x2 - x0) / p,
        d: (y2 - y0) / p,
        e: x0,
        f: y0,
    })
}

/// The page objects that are switched off, and the wanted ones that stay on. Dropping it
/// switches everything on again.
pub(super) struct Isolation<'a> {
    off: Vec<PdfPageObject<'a>>,
    /// The wanted objects in drawing order.
    kept: Vec<PdfPageObject<'a>>,
}

impl Drop for Isolation<'_> {
    fn drop(&mut self) {
        for object in self.off.iter_mut().chain(self.kept.iter_mut()) {
            // Nothing to do when this fails: the page is dropped right after.
            let _ = object.set_active();
        }
    }
}

impl Isolation<'_> {
    /// Switches on only the wanted objects of `shown` (indices into the wanted ones).
    fn show_only(&mut self, shown: &[usize]) -> bool {
        for (j, object) in self.kept.iter_mut().enumerate() {
            let done = if shown.contains(&j) {
                object.set_active()
            } else {
                object.set_inactive()
            };
            if done.is_err() {
                return false;
            }
        }
        true
    }
}

/// What `isolate` needs to know while it walks.
struct Wanted<'w> {
    images: &'w HashSet<&'w [u32]>,
    /// Every proper prefix of a wanted path: the forms that contain a wanted picture.
    forms: &'w HashSet<&'w [u32]>,
}

/// Switches off every object of the page except the pictures at `paths` (and the forms that
/// contain them, whose other children are switched off). `None` when the page is too large or
/// PDFium refuses; everything is on again then.
pub(super) fn isolate<'a>(page: &'a PdfPage<'a>, paths: &[&[u32]]) -> Option<Isolation<'a>> {
    let images: HashSet<&[u32]> = paths.iter().copied().collect();
    let forms: HashSet<&[u32]> = paths
        .iter()
        .flat_map(|p| (1..p.len()).map(move |n| &p[..n]))
        .collect();
    let wanted = Wanted {
        images: &images,
        forms: &forms,
    };
    let mut iso = Isolation {
        off: Vec::new(),
        kept: Vec::new(),
    };
    let mut budget = MAX_ISOLATED_OBJECTS;
    let mut path = Vec::new();
    for (index, object) in page.objects().iter().enumerate() {
        path.push(index as u32);
        let ok = visit(object, &mut path, &wanted, &mut iso, &mut budget);
        path.pop();
        if !ok {
            return None;
        }
    }
    (iso.kept.len() == paths.len()).then_some(iso)
}

fn visit<'a>(
    mut object: PdfPageObject<'a>,
    path: &mut Vec<u32>,
    wanted: &Wanted,
    iso: &mut Isolation<'a>,
    budget: &mut usize,
) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    if object.as_image_object().is_some() && wanted.images.contains(path.as_slice()) {
        iso.kept.push(object);
        return true;
    }
    if wanted.forms.contains(path.as_slice())
        && let PdfPageObject::XObjectForm(form) = &object
    {
        for index in 0..form.len() {
            let Ok(child) = form.get(index) else { continue };
            path.push(index as u32);
            let ok = visit(child, path, wanted, iso, budget);
            path.pop();
            if !ok {
                return false;
            }
        }
        return true;
    }
    if object.set_inactive().is_err() {
        return false;
    }
    iso.off.push(object);
    true
}

/// Draws the page as a BGRA bitmap on a transparent background without annotations; straight
/// (not premultiplied) RGBA out.
fn render_rgba(page: &PdfPage, config: PdfRenderConfig, w: i32, h: i32) -> Option<Vec<u8>> {
    let mut bitmap = PdfBitmap::empty(w, h, PdfBitmapFormat::BGRA).ok()?;
    let config = config
        .set_clear_color(PdfColor::new(0, 0, 0, 0))
        .render_annotations(false)
        // Must stay on: without it PDFium takes the path that ignores the origin of a tile. The
        // widgets of a form (not the other annotations) are drawn then, which only matters for a
        // widget on top of a kept picture.
        .render_form_data(true);
    page.render_into_bitmap_with_config(&mut bitmap, &config)
        .ok()?;
    Some(bitmap.as_rgba_bytes())
}

/// The pictures at `paths` as the tile `spec` asks for them: RGBA of the size of the tile, the
/// rest transparent.
pub(super) fn render_kept(page: &PdfPage, spec: &RenderSpec, paths: &[&[u32]]) -> Option<Vec<u8>> {
    let t = spec.tile;
    let config = page_config(spec)
        .ok()?
        .set_origin(-i32::try_from(t.x).ok()?, -i32::try_from(t.y).ok()?);
    let isolation = isolate(page, paths)?;
    let image = render_rgba(
        page,
        config,
        i32::try_from(t.w).ok()?,
        i32::try_from(t.h).ok()?,
    );
    drop(isolation);
    image
}

/// What was decided about one picture.
pub(super) struct Decided {
    pub(super) kind: Kind,
    /// No transparency of its own.
    pub(super) opaque: bool,
    pub(super) paper: Option<Paper>,
    /// The members of a kept group with dark paper that are text only: they are inverted, which
    /// gives the same dark paper and text that can be read (#179).
    pub(super) inverted: Vec<usize>,
}

/// A picture drawn on its own at a fixed size, whatever the zoom: the bitmap and the conversion
/// of page points into its pixels.
struct Drawn {
    rgba: Vec<u8>,
    w: u32,
    h: u32,
    to_pixels: Affine,
}

/// Draws a picture alone; the page is already isolated down to it.
fn draw_picture(page: &PdfPage, b: &PictureBox) -> Option<Drawn> {
    let (bw, bh) = (b.right - b.left, b.top - b.bottom);
    if bw <= 0.0 || bh <= 0.0 {
        return None;
    }
    let scale = (PICTURE_SIDE / bw.max(bh)).min(PICTURE_MAX_SCALE);
    let (pw, ph) = (page.width().value, page.height().value);
    let config = PdfRenderConfig::new().set_target_size(
        (pw * scale).ceil().max(1.0) as i32,
        (ph * scale).ceil().max(1.0) as i32,
    );
    let pixel = |x: f32, y: f32| {
        page.points_to_pixels(PdfPoints::new(x), PdfPoints::new(y), &config)
            .ok()
    };
    let (ax, ay) = pixel(b.left, b.bottom)?;
    let (bx, by) = pixel(b.right, b.top)?;
    let (x0, y0) = (ax.min(bx), ay.min(by));
    let (w, h) = ((ax.max(bx) - x0).max(1), (ay.max(by) - y0).max(1));
    let to_pixels =
        device_affine(page, &config)?.then(&Affine::translate(-f64::from(x0), -f64::from(y0)));
    let rgba = render_rgba(page, config.set_origin(-x0, -y0), w, h)?;
    Some(Drawn {
        rgba,
        w: w as u32,
        h: h as u32,
        to_pixels,
    })
}

fn kind_of(drawn: &Drawn) -> Kind {
    let (small, _, _) =
        picture_kind::reduce(&drawn.rgba, drawn.w, drawn.h, picture_kind::SMALL_SIDE);
    picture_kind::classify(&drawn.rgba, &small)
}

/// Draws every group of pictures alone and decides what to do with it. `images` are the paths
/// of the pictures in drawing order and `boxes` their boxes; `groups` (`pictures::group_boxes`)
/// are lists of indices into them. A group of strips of one scan is drawn together over its
/// common box and judged as the one picture it is, so it is kept or inverted as a whole (#179);
/// a group of one is the picture itself. Groups whose members differ in transparency are joined
/// as well: the joined drawing then simply is not opaque, which is what one picture with a
/// soft mask would be. One `Decided` per group; `None` when the page cannot be taken apart (too
/// many objects, PDFium refuses), then the pictures are kept as boxes.
pub(super) fn classify_all(
    page: &PdfPage,
    images: &[Vec<u32>],
    groups: &[Vec<usize>],
    boxes: &[PictureBox],
) -> Option<Vec<Decided>> {
    if images.is_empty() {
        return Some(Vec::new());
    }
    if images.len() > MAX_CLASSIFIED_PICTURES {
        return None;
    }
    let paths: Vec<&[u32]> = images.iter().map(Vec::as_slice).collect();
    let mut isolation = isolate(page, &paths)?;
    let mut out = Vec::with_capacity(groups.len());
    for members in groups {
        if !isolation.show_only(members) {
            return None;
        }
        let bounds = pictures::union_box(members.iter().map(|&i| &boxes[i]));
        let Some(drawn) = draw_picture(page, &bounds) else {
            // Not drawable (a box without size): nothing to keep.
            out.push(Decided {
                kind: Kind::Flat,
                opaque: false,
                paper: None,
                inverted: Vec::new(),
            });
            continue;
        };
        let kind = kind_of(&drawn);
        let opaque = picture_kind::is_opaque(&drawn.rgba);
        // The white background connected to the edge of the WHOLE joined picture: the edges
        // between the strips are inside the bitmap, so they are no edges of the mask.
        let paper = (kind == Kind::Keep && opaque)
            .then(|| picture_kind::paper_mask_with_core(&drawn.rgba, drawn.w, drawn.h))
            .flatten()
            .map(|(mask, core)| Paper {
                mask: Arc::new(mask),
                // Text on the paper of a scan with a photo (#182).
                ink: picture_parts::ink_mask(&drawn.rgba, drawn.w, drawn.h, &core).map(Arc::new),
                to_mask: drawn.to_pixels,
                owner: true,
            });
        // The paper of the whole scan turns dark, and black text kept on it could not be read. A
        // strip that is only text is inverted then: its paper is dark as well, so no edge shows.
        let mut inverted = Vec::new();
        if members.len() > 1 && paper.is_some() {
            for &i in members {
                if !isolation.show_only(&[i]) {
                    return None;
                }
                if draw_picture(page, &boxes[i]).is_none_or(|d| kind_of(&d) == Kind::Flat) {
                    inverted.push(i);
                }
            }
        }
        out.push(Decided {
            kind,
            opaque,
            paper,
            inverted,
        });
    }
    Some(out)
}

/// How far (tile pixels) a picture can reach over its box: PDFium draws it on whole pixels.
const EDGE_REACH: u32 = 2;

/// The alpha of the drawn pictures `image` (tile size) with the white background of the pictures
/// that have one taken away: where the mask of a picture says paper and the pixel itself is
/// white. The pixels just outside the box go by the nearest edge of the mask, otherwise a white
/// line is left there. `None` when no picture here has a background.
///
/// Where the ink mask of a picture (#182) says text and the page shows just the picture there,
/// the picture is taken away completely (alpha 0 in `image` and in the result), so the inverted
/// page shows through: the text looks exactly as on an inverted page, rim included. Something
/// drawn over the picture (`rgba` is not the bare picture) is left as it is.
#[allow(clippy::chunks_exact_to_as_chunks)]
pub(super) fn paper_alpha(
    page: &PdfPage,
    spec: &RenderSpec,
    rgba: &[u8],
    image: &mut [u8],
    here: &[(&Picture, PixelRect)],
) -> Option<Vec<u8>> {
    if here.iter().all(|(p, _)| p.paper.is_none()) {
        return None;
    }
    let t = spec.tile;
    let to_page = device_affine(page, &page_config(spec).ok()?)?.inverse()?;
    let tile_to_page = Affine::translate(f64::from(t.x), f64::from(t.y)).then(&to_page);
    let mut alpha: Vec<u8> = image.chunks_exact(4).map(|p| p[3]).collect();
    let width = t.w as usize;
    for (picture, rect) in here {
        let Some(paper) = &picture.paper else {
            continue;
        };
        let to_mask = tile_to_page.then(&paper.to_mask);
        let xs = rect.x0.saturating_sub(EDGE_REACH)..(rect.x1 + EDGE_REACH).min(t.w);
        let ys = rect.y0.saturating_sub(EDGE_REACH)..(rect.y1 + EDGE_REACH).min(t.h);
        let (right, bottom) = (
            i64::from(paper.mask.width) - 1,
            i64::from(paper.mask.height) - 1,
        );
        for y in ys.start as usize..ys.end as usize {
            for x in xs.start as usize..xs.end as usize {
                let (mx, my) = to_mask.apply(x as f64 + 0.5, y as f64 + 0.5);
                let mx = (mx.floor() as i64).clamp(0, right);
                let my = (my.floor() as i64).clamp(0, bottom);
                let i = y * width + x;
                if let Some(ink) = &paper.ink
                    && ink.get(mx, my)
                    && image[i * 4 + 3] > 0
                    && dark::is_bare(&rgba[i * 4..i * 4 + 3], &image[i * 4..i * 4 + 4])
                {
                    image[i * 4 + 3] = 0;
                    alpha[i] = 0;
                    continue;
                }
                if !paper.mask.get(mx, my) {
                    continue;
                }
                let px = &image[i * 4..i * 4 + 3];
                let white = u32::from(picture_kind::whiteness(px[0], px[1], px[2]));
                // From the pixel's own alpha and the smallest wins, so a pixel that the
                // reach of two pictures of one group (#179) covers is not thinned twice.
                let own = (u32::from(image[i * 4 + 3]) * (255 - white) / 255) as u8;
                alpha[i] = alpha[i].min(own);
            }
        }
    }
    Some(alpha)
}

/// Takes the kept pictures (`image`, their `alpha`) away where an inverted strip of the same scan
/// (its box `rect` of a tile of `size`) is drawn over them: strips overlap by a rounding error,
/// and PDFium draws them on whole pixels. The white paper of the strip would be taken for
/// something drawn over the picture and stay white. Where the page (`rgba`) still shows the
/// picture nothing changes.
pub(super) fn cover(
    alpha: &mut [u8],
    rgba: &[u8],
    image: &[u8],
    size: (u32, u32),
    rect: PixelRect,
) {
    for y in rect.y0.saturating_sub(EDGE_REACH)..(rect.y1 + EDGE_REACH).min(size.1) {
        for x in rect.x0.saturating_sub(EDGE_REACH)..(rect.x1 + EDGE_REACH).min(size.0) {
            let i = (y * size.0 + x) as usize;
            let (page, own) = (&rgba[i * 4..i * 4 + 3], &image[i * 4..i * 4 + 4]);
            if own[3] > 0 && !dark::is_bare(page, own) {
                alpha[i] = 0;
            }
        }
    }
}
