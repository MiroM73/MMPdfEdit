//! The pictures of a page for the export to Word (#193): which ones are worth exporting, each
//! drawn alone at the resolution it has (`picture_render::render_kept`: soft masks, clips, the
//! rotation of the page and the colour spaces come out right, and nothing of the text or the
//! drawings around it).

use super::*;
use crate::pdf::dark::Dark;
use crate::pdf::{Tile, picture_render};
use crate::textflow_pictures::{size_filter, wanted};

/// A picture is never drawn with more than this many pixels per inch.
const MAX_DPI: f32 = 220.0;
/// The resolution when the image does not tell its pixel size.
const DEFAULT_DPI: f32 = 150.0;
/// The most pixels of one picture.
const MAX_PICTURE_PIXELS: f64 = 4_000_000.0;
/// The most pixels of all the pictures of one page (the raw bitmaps wait for the encoding).
const MAX_PAGE_PIXELS: f64 = 12_000_000.0;
/// The most pictures of one page; the largest ones are taken.
const MAX_PICTURES: usize = 64;

/// The pixel scale of a picture of `w` x `h` points: what the image has, at most [`MAX_DPI`],
/// and at most `pixels` pixels altogether.
pub(super) fn picture_scale(density: f32, w: f32, h: f32, pixels: f64) -> f32 {
    let natural = if density > 0.0 {
        density
    } else {
        DEFAULT_DPI / 72.0
    };
    let area = f64::from(w.max(0.01)) * f64::from(h.max(0.01));
    let fits = (pixels / area).sqrt() as f32;
    natural.min(MAX_DPI / 72.0).min(fits)
}

impl PdfiumBackend {
    pub(super) fn read_page_pictures(
        &self,
        doc: DocId,
        page: usize,
    ) -> Result<Vec<PagePicture>, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let page_no = page;
        let page = document
            .pages()
            .get(i32::try_from(page).map_err(|_| PdfError::NoSuchTarget)?)
            .map_err(|_| PdfError::NoSuchTarget)?;
        let found = pictures::exportable_pictures(&page);
        if found.is_empty() {
            return Ok(Vec::new());
        }
        let (page_w, page_h) = (page.width().value, page.height().value);
        // The boxes in the space of the text (points, top left, after the rotation).
        let config = PdfRenderConfig::new().set_target_size(
            (page_w * TEXT_SCALE).round() as i32,
            (page_h * TEXT_SCALE).round() as i32,
        );
        let device = |x: f32, y: f32| {
            page.points_to_pixels(PdfPoints::new(x), PdfPoints::new(y), &config)
                .ok()
                .map(|(px, py)| (px as f32 / TEXT_SCALE, py as f32 / TEXT_SCALE))
        };
        let rects: Vec<TextRect> = found
            .iter()
            .map(|f| {
                let (b, a) = (
                    device(f.bounds.left, f.bounds.bottom),
                    device(f.bounds.right, f.bounds.top),
                );
                match (a, b) {
                    (Some(a), Some(b)) => TextRect {
                        x0: a.0.min(b.0),
                        y0: a.1.min(b.1),
                        x1: a.0.max(b.0),
                        y1: a.1.max(b.1),
                    },
                    _ => TextRect::default(),
                }
            })
            .collect();
        let size = (page_w, page_h);
        // The text of the page is read only when a picture passes the rules that need no text.
        if size_filter(&rects, size).is_empty() {
            return Ok(Vec::new());
        }
        let text = self.read_page_text(doc, page_no, false)?;
        let mut chosen = wanted(&rects, &text, size);
        let area = |i: usize| (rects[i].x1 - rects[i].x0) * (rects[i].y1 - rects[i].y0);
        chosen.sort_by(|a, b| area(*b).total_cmp(&area(*a)));
        chosen.truncate(MAX_PICTURES);
        let mut out: Vec<PagePicture> = Vec::new();
        let mut budget = MAX_PAGE_PIXELS;
        for i in chosen {
            let f = &found[i];
            let (w, h) = (rects[i].x1 - rects[i].x0, rects[i].y1 - rects[i].y0);
            let scale = picture_scale(f.density, w, h, budget.min(MAX_PICTURE_PIXELS));
            if scale <= 0.0 || budget < 1_000.0 {
                continue;
            }
            let spec = RenderSpec {
                doc,
                page: page_no,
                width: (page_w * scale).ceil().max(1.0) as u32,
                height: (page_h * scale).ceil().max(1.0) as u32,
                tile: Tile {
                    x: 0,
                    y: 0,
                    w: (page_w * scale).ceil().max(1.0) as u32,
                    h: (page_h * scale).ceil().max(1.0) as u32,
                },
                dark: Dark::Off,
                revision: 0,
                turn: Turn::R0,
            };
            let Some(r) = pictures::tile_rect(&page, &spec, &f.bounds) else {
                continue;
            };
            let (tw, th) = (r.x1.saturating_sub(r.x0), r.y1.saturating_sub(r.y0));
            if tw == 0 || th == 0 {
                continue;
            }
            let tile = RenderSpec {
                tile: Tile {
                    x: r.x0,
                    y: r.y0,
                    w: tw,
                    h: th,
                },
                ..spec
            };
            let paths: Vec<&[u32]> = f.paths.iter().map(Vec::as_slice).collect();
            // A picture that cannot be drawn alone is skipped: what lies around it must not be
            // exported with it.
            let Some(rgba) = picture_render::render_kept(&page, &tile, &paths) else {
                continue;
            };
            if rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
                continue;
            }
            let opaque = rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
            budget -= f64::from(tw) * f64::from(th);
            let (sx, sy) = (page_w / spec.width as f32, page_h / spec.height as f32);
            out.push(PagePicture {
                rect: TextRect {
                    x0: r.x0 as f32 * sx,
                    y0: r.y0 as f32 * sy,
                    x1: r.x1 as f32 * sx,
                    y1: r.y1 as f32 * sy,
                },
                width: tw,
                height: th,
                rgba,
                opaque,
            });
        }
        out.sort_by(|a, b| {
            a.rect
                .y0
                .total_cmp(&b.rect.y0)
                .then(a.rect.x0.total_cmp(&b.rect.x0))
        });
        Ok(out)
    }
}
