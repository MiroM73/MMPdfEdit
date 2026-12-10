//! Where the pictures of a page are, for the dark pages that keep their colours (`dark.rs`).
//!
//! Pictures may sit directly on the page or inside Form XObjects (nested to any depth, e.g. a
//! stamped letterhead or an imported page). Runs on the worker thread, like all PDFium calls.

use std::collections::HashMap;

use pdfium_render::prelude::*;

use super::{
    DocId, RenderSpec,
    dark::{self, PixelRect},
};

/// How deep Form XObjects are followed.
const MAX_FORM_DEPTH: usize = 16;

/// How many objects inside forms are looked at on one page: forms that draw each other many times
/// multiply quickly. The objects of the page itself are not counted.
const MAX_FORM_OBJECTS: usize = 100_000;

/// How much the cache holds before it starts again: every page costs one plus its pictures.
const CACHE_BUDGET: usize = 50_000;

/// The box around one picture, in the (unrotated) user space of the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PictureBox {
    left: f32,
    bottom: f32,
    right: f32,
    top: f32,
}

/// The picture boxes of the pages rendered so far, so the objects of a page are walked once and
/// not for every tile. The boxes are in page space: one entry serves every zoom.
#[derive(Default)]
pub(super) struct PictureCache {
    pages: HashMap<(DocId, usize), Vec<PictureBox>>,
    cost: usize,
    /// How often a page had to be walked.
    #[cfg(test)]
    pub(super) walks: usize,
}

impl PictureCache {
    /// The boxes of `page` of `doc`; `walk` finds them when they are not known yet.
    pub(super) fn get_or_walk(
        &mut self,
        doc: DocId,
        page: usize,
        walk: impl FnOnce() -> Vec<PictureBox>,
    ) -> &[PictureBox] {
        if !self.pages.contains_key(&(doc, page)) {
            let boxes = walk();
            #[cfg(test)]
            {
                self.walks += 1;
            }
            // Starting again is enough: filling the budget takes thousands of pages, and a page
            // that is dropped costs one more walk.
            if self.cost + boxes.len() + 1 > CACHE_BUDGET {
                self.pages.clear();
                self.cost = 0;
            }
            self.cost += boxes.len() + 1;
            self.pages.insert((doc, page), boxes);
        }
        &self.pages[&(doc, page)]
    }

    /// Drops the pages of a document.
    pub(super) fn forget(&mut self, doc: DocId) {
        self.pages.retain(|&(d, _), _| d != doc);
        self.cost = self.pages.values().map(|b| b.len() + 1).sum();
    }
}

/// The pictures of a page.
pub(super) fn picture_boxes(page: &PdfPage) -> Vec<PictureBox> {
    let mut walk = Walk {
        forms: Vec::new(),
        budget: MAX_FORM_OBJECTS,
        boxes: Vec::new(),
    };
    for object in page.objects().iter() {
        walk.visit(&object);
    }
    walk.boxes
}

struct Walk {
    /// The matrices of the forms around the object being visited, outermost first.
    forms: Vec<PdfMatrix>,
    budget: usize,
    boxes: Vec<PictureBox>,
}

impl Walk {
    fn visit(&mut self, object: &PdfPageObject) {
        if object.as_image_object().is_some() {
            self.add(object);
        } else if let Some(form) = object.as_x_object_form_object() {
            if self.forms.len() >= MAX_FORM_DEPTH {
                return;
            }
            let Ok(matrix) = form.matrix() else { return };
            self.forms.push(matrix);
            for index in 0..form.len() {
                if self.budget == 0 {
                    break;
                }
                self.budget -= 1;
                if let Ok(child) = form.get(index) {
                    self.visit(&child);
                }
            }
            self.forms.pop();
        }
    }

    /// PDFium gives the bounds of an object inside a form in the space of that form, so the
    /// corners go through the matrices of the forms, innermost first.
    fn add(&mut self, image: &PdfPageObject) {
        let Ok(q) = image.bounds() else { return };
        let mut corners = [
            (q.x1(), q.y1()),
            (q.x2(), q.y2()),
            (q.x3(), q.y3()),
            (q.x4(), q.y4()),
        ];
        // What a clip path cuts away is not the picture: a cropped photo keeps only its visible
        // part (#51). The clip is in the space of the bounds, the form's own for an object in a
        // form, and its box includes that of the form's `/BBox`.
        if let Some(clip) = clip_path_boxes(image) {
            let mut area = corners.map(|c| (c.0.value, c.1.value));
            for rect in clip {
                match cut(area, rect) {
                    Some(cut) => area = cut,
                    None => return,
                }
            }
            corners = area.map(|c| (PdfPoints::new(c.0), PdfPoints::new(c.1)));
        }
        for matrix in self.forms.iter().rev() {
            for corner in &mut corners {
                *corner = matrix.apply_to_points(corner.0, corner.1);
            }
        }
        let xs = corners.map(|c| c.0.value);
        let ys = corners.map(|c| c.1.value);
        self.boxes.push(PictureBox {
            left: xs.into_iter().fold(f32::INFINITY, f32::min),
            bottom: ys.into_iter().fold(f32::INFINITY, f32::min),
            right: xs.into_iter().fold(f32::NEG_INFINITY, f32::max),
            top: ys.into_iter().fold(f32::NEG_INFINITY, f32::max),
        });
    }
}

/// The boxes (left, bottom, right, top) of the paths that clip an object; `None` when it has no
/// clip path.
fn clip_path_boxes(object: &PdfPageObject) -> Option<Vec<[f32; 4]>> {
    let clip = object.get_clip_path()?;
    let mut out = Vec::new();
    for index in 0..clip.len() {
        let Ok(segments) = clip.get(index) else {
            continue;
        };
        let mut rect = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        let mut any = false;
        for segment in segments.iter() {
            let (x, y) = segment.point();
            rect = [
                rect[0].min(x.value),
                rect[1].min(y.value),
                rect[2].max(x.value),
                rect[3].max(y.value),
            ];
            any = true;
        }
        // An empty path clips everything away in PDF, but one PDFium could not read must not hide
        // a picture: it is left out.
        if any {
            out.push(rect);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The part of the quadrilateral `area` inside `clip` (left, bottom, right, top). A box that lies
/// inside it is left as it is (it may be turned); one that is cut becomes the rectangle of what is
/// left. `None` when nothing is left.
fn cut(area: [(f32, f32); 4], clip: [f32; 4]) -> Option<[(f32, f32); 4]> {
    let xs = area.map(|c| c.0);
    let ys = area.map(|c| c.1);
    let left = xs.into_iter().fold(f32::INFINITY, f32::min);
    let right = xs.into_iter().fold(f32::NEG_INFINITY, f32::max);
    let bottom = ys.into_iter().fold(f32::INFINITY, f32::min);
    let top = ys.into_iter().fold(f32::NEG_INFINITY, f32::max);
    if clip[0] <= left && clip[1] <= bottom && clip[2] >= right && clip[3] >= top {
        return Some(area);
    }
    let (l, b) = (left.max(clip[0]), bottom.max(clip[1]));
    let (r, t) = (right.min(clip[2]), top.min(clip[3]));
    (l < r && b < t).then_some([(l, t), (r, t), (r, b), (l, b)])
}

/// The pictures as rectangles of the tile `spec` asks for (tile pixels). The boxes are converted
/// by PDFium itself, so the page rotation and box are right.
pub(super) fn tile_rects(
    page: &PdfPage,
    spec: &RenderSpec,
    boxes: &[PictureBox],
) -> Vec<PixelRect> {
    let config = PdfRenderConfig::new().set_target_size(
        i32::try_from(spec.width).unwrap_or(i32::MAX),
        i32::try_from(spec.height).unwrap_or(i32::MAX),
    );
    let t = spec.tile;
    let pixel = |x: f32, y: f32| {
        page.points_to_pixels(PdfPoints::new(x), PdfPoints::new(y), &config)
            .ok()
    };
    boxes
        .iter()
        .filter_map(|b| {
            let (ax, ay) = pixel(b.left, b.bottom)?;
            let (bx, by) = pixel(b.right, b.top)?;
            let rect = (
                ax.min(bx) as f32,
                ay.min(by) as f32,
                ax.max(bx) as f32,
                ay.max(by) as f32,
            );
            dark::clip_to_tile(rect, t.x, t.y, t.w, t.h)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxes(n: usize) -> Vec<PictureBox> {
        let one = PictureBox {
            left: 0.0,
            bottom: 0.0,
            right: 1.0,
            top: 1.0,
        };
        vec![one; n]
    }

    #[test]
    fn a_picture_is_cut_to_its_clip() {
        let area = [(0.0, 100.0), (200.0, 100.0), (200.0, 0.0), (0.0, 0.0)];
        assert_eq!(
            cut(area, [-5.0, -5.0, 300.0, 300.0]),
            Some(area),
            "inside: as it is"
        );
        assert_eq!(
            cut(area, [0.0, 0.0, 50.0, 100.0]),
            Some([(0.0, 100.0), (50.0, 100.0), (50.0, 0.0), (0.0, 0.0)])
        );
        assert_eq!(
            cut(area, [300.0, 0.0, 400.0, 100.0]),
            None,
            "nothing visible"
        );
    }

    #[test]
    fn a_page_is_walked_once_until_it_is_forgotten() {
        let mut cache = PictureCache::default();
        assert_eq!(cache.get_or_walk(1, 0, || boxes(2)).len(), 2);
        assert_eq!(cache.get_or_walk(1, 0, || boxes(9)).len(), 2, "cached");
        cache.get_or_walk(1, 1, || boxes(0));
        cache.get_or_walk(2, 0, || boxes(1));
        cache.get_or_walk(1, 1, || boxes(9));
        assert_eq!(cache.walks, 3, "a page without pictures is cached too");
        cache.forget(1);
        assert_eq!(cache.cost, 2, "only document 2 is left");
        assert_eq!(cache.get_or_walk(1, 0, || boxes(3)).len(), 3);
        assert_eq!(cache.get_or_walk(2, 0, || boxes(9)).len(), 1);
    }

    #[test]
    fn the_cache_stays_within_its_budget() {
        let mut cache = PictureCache::default();
        for page in 0..10 {
            cache.get_or_walk(1, page, || boxes(CACHE_BUDGET / 4));
            assert!(cache.cost <= CACHE_BUDGET, "{}", cache.cost);
        }
        // A page that is larger than the whole budget is still served.
        let huge = cache.get_or_walk(1, 100, || boxes(CACHE_BUDGET * 2)).len();
        assert_eq!(huge, CACHE_BUDGET * 2);
        assert_eq!(cache.pages.len(), 1);
    }
}
