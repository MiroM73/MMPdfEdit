//! Where the pictures of a page are and what to do with each, for the dark pages that keep their
//! colours (`dark.rs`).
//!
//! Pictures may sit directly on the page or inside Form XObjects (nested to any depth, e.g. a
//! stamped letterhead or an imported page). Runs on the worker thread, like all PDFium calls.
//!
//! Per page (cached, #35) the walk finds every picture with its box and its place in the object
//! tree; then each picture is drawn alone once (`picture_render`), classified (`picture_kind`:
//! photo -> kept, line art / pale background -> inverted like the page) and, when it is opaque
//! with a white background of its own, its paper mask is made (#177).

use std::collections::HashMap;
use std::sync::Arc;

use pdfium_render::prelude::*;

use super::{
    DocId, RenderSpec,
    dark::{self, Dark, PixelRect},
    picture_kind::{Kind, PaperMask},
    picture_render::{self, Affine},
};

/// How deep Form XObjects are followed.
const MAX_FORM_DEPTH: usize = 16;

/// How many objects inside forms are looked at on one page: forms that draw each other many times
/// multiply quickly. The objects of the page itself are not counted.
const MAX_FORM_OBJECTS: usize = 100_000;

/// How much the cache holds before it starts again: every page costs one plus its pictures plus
/// one per KiB of paper masks.
const CACHE_BUDGET: usize = 50_000;

/// A kept opaque picture with at least this many vector paths drawn over it is a part of a
/// drawing and is inverted like the rest (case 4 of #177). A frame (a path as large as the
/// picture) does not count.
const MIXED_MIN_PATHS: usize = 8;

/// A path with at least this share of the picture's area is a frame or a background, not a part
/// of a drawing over it.
const FRAME_SHARE: f32 = 0.9;

/// The box around one picture, in the (unrotated) user space of the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PictureBox {
    pub(super) left: f32,
    pub(super) bottom: f32,
    pub(super) right: f32,
    pub(super) top: f32,
}

impl PictureBox {
    fn area(&self) -> f32 {
        (self.right - self.left).max(0.0) * (self.top - self.bottom).max(0.0)
    }

    /// The area of the overlap with `other`.
    fn overlap(&self, other: &PictureBox) -> f32 {
        let w = self.right.min(other.right) - self.left.max(other.left);
        let h = self.top.min(other.top) - self.bottom.max(other.bottom);
        w.max(0.0) * h.max(0.0)
    }
}

/// The white background of a picture and where it is, to find it again from the page.
#[derive(Clone, Debug)]
pub(super) struct Paper {
    /// Shared by the pictures of a group (#179): strips of one scan have one mask.
    pub(super) mask: Arc<PaperMask>,
    /// The text parts of the picture (#182), inverted like the page; they are not touched by
    /// the paper mask. Shared like the mask.
    pub(super) ink: Option<Arc<PaperMask>>,
    /// Page points -> pixels of the mask.
    pub(super) to_mask: Affine,
    /// Only one picture of a group pays for the mask in `Picture::cost`.
    pub(super) owner: bool,
}

/// One picture of a page.
#[derive(Clone, Debug)]
pub(super) struct Picture {
    pub(super) bounds: PictureBox,
    /// The place in the object tree: the index in the page, then the indices inside the forms.
    pub(super) path: Vec<u32>,
    /// Shown in its own colours. A picture that is not kept is inverted like the page.
    pub(super) keep: bool,
    /// The picture could be drawn alone, so it is separated from what is around it exactly;
    /// otherwise its box is kept as it is (the behaviour before #177).
    pub(super) exact: bool,
    pub(super) paper: Option<Paper>,
    /// A text strip of a scan whose other strips are kept (#179): inverted, and where it overlaps
    /// them by a rounding error it wins, or its white paper would stay there as a line.
    pub(super) seam: bool,
}

impl Picture {
    fn cost(&self) -> usize {
        1 + self.paper.as_ref().filter(|p| p.owner).map_or(0, |p| {
            (p.mask.bytes() + p.ink.as_ref().map_or(0, |i| i.bytes())) / 1024
        })
    }
}

/// The pictures of the pages rendered so far, so the objects of a page are walked once and
/// not for every tile. The boxes are in page space: one entry serves every zoom.
#[derive(Default)]
pub(super) struct PictureCache {
    pages: HashMap<(DocId, usize), Vec<Picture>>,
    cost: usize,
    /// How often a page had to be walked.
    #[cfg(test)]
    pub(super) walks: usize,
}

fn page_cost(pictures: &[Picture]) -> usize {
    1 + pictures.iter().map(Picture::cost).sum::<usize>()
}

impl PictureCache {
    /// The pictures of `page` of `doc`; `walk` finds them when they are not known yet.
    pub(super) fn get_or_walk(
        &mut self,
        doc: DocId,
        page: usize,
        walk: impl FnOnce() -> Vec<Picture>,
    ) -> &[Picture] {
        if !self.pages.contains_key(&(doc, page)) {
            let pictures = walk();
            #[cfg(test)]
            {
                self.walks += 1;
            }
            // Starting again is enough: filling the budget takes thousands of pages, and a page
            // that is dropped costs one more walk.
            let cost = page_cost(&pictures);
            if self.cost + cost > CACHE_BUDGET {
                self.pages.clear();
                self.cost = 0;
            }
            self.cost += cost;
            self.pages.insert((doc, page), pictures);
        }
        &self.pages[&(doc, page)]
    }

    /// How many cached pictures are drawn alone (not as boxes).
    #[cfg(test)]
    pub(super) fn exact_pictures(&self) -> usize {
        self.pages.values().flatten().filter(|p| p.exact).count()
    }

    /// Drops the pages of a document.
    pub(super) fn forget(&mut self, doc: DocId) {
        self.pages.retain(|&(d, _), _| d != doc);
        self.cost = self.pages.values().map(|p| page_cost(p)).sum();
    }
}

/// An image object found by the walk.
struct Found {
    path: Vec<u32>,
    seq: u32,
    bounds: PictureBox,
    /// The pixels of the image per point of its (unclipped) box; 0 when it was not asked for
    /// (`Walk::pixels`) or is not known.
    density: f32,
}

/// Walks the objects of a page; with `pixels` the pixel density of every image is read too.
fn walk_page(page: &PdfPage, pixels: bool) -> Walk {
    let mut walk = Walk {
        forms: Vec::new(),
        path: Vec::new(),
        budget: MAX_FORM_OBJECTS,
        seq: 0,
        images: Vec::new(),
        strokes: Vec::new(),
        pixels,
    };
    for (index, object) in page.objects().iter().enumerate() {
        walk.path.push(index as u32);
        walk.visit(&object);
        walk.path.pop();
    }
    walk
}

/// A picture of a page for the export to Word (#193): the image objects of one group of strips.
pub(super) struct Exportable {
    pub(super) bounds: PictureBox,
    /// The paths of the image objects (see [`Picture::path`]).
    pub(super) paths: Vec<Vec<u32>>,
    /// The most pixels per point any of the images has (0 when not known).
    pub(super) density: f32,
}

/// The pictures of a page as the export sees them: the strips of one picture are joined
/// (`group_boxes`); nothing is drawn or classified here.
pub(super) fn exportable_pictures(page: &PdfPage) -> Vec<Exportable> {
    let Walk { images, .. } = walk_page(page, true);
    let boxes: Vec<PictureBox> = images.iter().map(|f| f.bounds).collect();
    group_boxes(&boxes)
        .into_iter()
        .map(|members| Exportable {
            bounds: union_box(members.iter().map(|&i| &boxes[i])),
            paths: members.iter().map(|&i| images[i].path.clone()).collect(),
            density: members
                .iter()
                .map(|&i| images[i].density)
                .fold(0.0, f32::max),
        })
        .collect()
}

/// The pictures of a page, each decided: kept or inverted, with its paper.
pub(super) fn pictures_of(page: &PdfPage) -> Vec<Picture> {
    let Walk {
        images, strokes, ..
    } = walk_page(page, false);
    let boxes: Vec<PictureBox> = images.iter().map(|f| f.bounds).collect();
    let groups = group_boxes(&boxes);
    let decided = picture_render::classify_all(page, &images_of(&images), &groups, &boxes);
    let mut out: Vec<Picture> = images
        .iter()
        .map(|found| Picture {
            bounds: found.bounds,
            path: found.path.clone(),
            keep: true,
            exact: false,
            paper: None,
            seam: false,
        })
        .collect();
    let Some(decided) = decided else { return out };
    for (members, d) in groups.iter().zip(decided) {
        // A group is judged as the one picture it is: its box, and "after" means after its last
        // member.
        let area = union_box(members.iter().map(|&i| &boxes[i]));
        let seq = members.iter().map(|&i| images[i].seq).max().unwrap_or(0);
        let mut keep = d.kind == Kind::Keep;
        // Opaque, and a drawing is made on top of it: a part of an illustration.
        if keep && d.opaque && drawn_over(&area, seq, &strokes) {
            keep = false;
        }
        let mut owner = true;
        for &i in members {
            let picture = &mut out[i];
            picture.exact = true;
            picture.seam = keep && d.inverted.contains(&i);
            picture.keep = keep && !picture.seam;
            if picture.keep && d.opaque {
                picture.paper = d.paper.clone().map(|mut p| {
                    p.owner = std::mem::take(&mut owner);
                    p
                });
            }
        }
    }
    out
}

fn images_of(images: &[Found]) -> Vec<Vec<u32>> {
    images.iter().map(|f| f.path.clone()).collect()
}

/// The smallest box around all of `boxes`.
pub(super) fn union_box<'a>(boxes: impl Iterator<Item = &'a PictureBox>) -> PictureBox {
    boxes.fold(
        PictureBox {
            left: f32::INFINITY,
            bottom: f32::INFINITY,
            right: f32::NEG_INFINITY,
            top: f32::NEG_INFINITY,
        },
        |u, b| PictureBox {
            left: u.left.min(b.left),
            bottom: u.bottom.min(b.bottom),
            right: u.right.max(b.right),
            top: u.top.max(b.top),
        },
    )
}

/// Slack (points) in which two edges count as the same: a scan stored as strips has rounding
/// gaps or overlaps of a fraction of a point up to about a pixel of the scan (0.24 pt at 300
/// dpi, 0.5 pt at 150 dpi). A fixed part covers small strips, a part of the extent along the
/// edge (0.2 %, 1.2 pt on an A4 width) the rounding of big ones; real neighbours that are
/// meant to be apart (a gap of a few points) stay apart.
fn touch_slack(extent: f32) -> f32 {
    0.25 + 0.002 * extent
}

/// Whether two boxes touch along a whole edge: the same left and right (or bottom and top) and
/// the other sides meeting. A duplicate drawn at the same place does not touch itself, and
/// boxes that are too thin to tell an edge from a size are never joined.
fn touching(a: &PictureBox, b: &PictureBox) -> bool {
    let same = |x: f32, y: f32, slack: f32| (x - y).abs() <= slack;
    let (aw, ah) = (a.right - a.left, a.top - a.bottom);
    let (bw, bh) = (b.right - b.left, b.top - b.bottom);
    let wide = same(a.left, b.left, touch_slack(aw.min(bw)))
        && same(a.right, b.right, touch_slack(aw.min(bw)));
    let high = same(a.bottom, b.bottom, touch_slack(ah.min(bh)))
        && same(a.top, b.top, touch_slack(ah.min(bh)));
    // Stacked: the extents along x are the same; one's bottom meets the other's top.
    let slack_y = touch_slack(ah.min(bh));
    let stacked = wide
        && ah > 2.0 * slack_y
        && bh > 2.0 * slack_y
        && (same(a.bottom, b.top, slack_y) || same(a.top, b.bottom, slack_y));
    let slack_x = touch_slack(aw.min(bw));
    let side_by_side = high
        && aw > 2.0 * slack_x
        && bw > 2.0 * slack_x
        && (same(a.right, b.left, slack_x) || same(a.left, b.right, slack_x));
    stacked || side_by_side
}

/// Joins the pictures that touch along a whole edge (`touching`) into groups, transitively
/// (strips 1-2-3, a grid of tiles): the indices of every group in ascending order, the groups in
/// the order of their first member. A picture that touches nothing is a group of its own. The
/// cost is quadratic, so lists longer than `MAX_CLASSIFIED_PICTURES` (which are not taken apart
/// anyway) stay single.
pub(super) fn group_boxes(boxes: &[PictureBox]) -> Vec<Vec<usize>> {
    let n = boxes.len();
    let mut root: Vec<usize> = (0..n).collect();
    fn find(root: &mut [usize], mut i: usize) -> usize {
        while root[i] != i {
            root[i] = root[root[i]];
            i = root[i];
        }
        i
    }
    if n <= picture_render::MAX_CLASSIFIED_PICTURES {
        for i in 0..n {
            for j in i + 1..n {
                if touching(&boxes[i], &boxes[j]) {
                    let (ri, rj) = (find(&mut root, i), find(&mut root, j));
                    root[ri.max(rj)] = ri.min(rj);
                }
            }
        }
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut of_root: HashMap<usize, usize> = HashMap::new();
    for i in 0..n {
        let r = find(&mut root, i);
        let g = *of_root.entry(r).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[g].push(i);
    }
    groups
}

/// Whether enough vector paths are drawn over a picture (after it, overlapping it) for it to be a
/// part of a drawing.
fn drawn_over(picture: &PictureBox, seq: u32, strokes: &[(u32, PictureBox)]) -> bool {
    let area = picture.area();
    if area <= 0.0 {
        return false;
    }
    let count = strokes
        .iter()
        .filter(|(s, b)| *s > seq && b.area() < FRAME_SHARE * area && picture.overlap(b) > 0.0)
        .count();
    count >= MIXED_MIN_PATHS
}

struct Walk {
    /// The matrices of the forms around the object being visited, outermost first.
    forms: Vec<PdfMatrix>,
    /// The indices of the object being visited (see `Picture::path`).
    path: Vec<u32>,
    budget: usize,
    /// Counts the objects in drawing order.
    seq: u32,
    images: Vec<Found>,
    /// The vector paths drawn after the first picture (the only ones that can lie over one).
    strokes: Vec<(u32, PictureBox)>,
    /// Read the pixel size of the images (the export to Word needs it, the dark pages do not).
    pixels: bool,
}

impl Walk {
    fn visit(&mut self, object: &PdfPageObject) {
        self.seq += 1;
        if object.as_image_object().is_some() {
            if let Some(bounds) = self.page_box(object, true) {
                let density = if self.pixels {
                    self.density(object)
                } else {
                    0.0
                };
                self.images.push(Found {
                    path: self.path.clone(),
                    seq: self.seq,
                    bounds,
                    density,
                });
            }
        } else if object.as_path_object().is_some() {
            if !self.images.is_empty()
                && let Some(b) = self.page_box(object, false)
            {
                self.strokes.push((self.seq, b));
            }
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
                    self.path.push(index as u32);
                    self.visit(&child);
                    self.path.pop();
                }
            }
            self.forms.pop();
        }
    }

    /// The pixels of an image per point of its whole (unclipped) box.
    fn density(&self, object: &PdfPageObject) -> f32 {
        let (Some(image), Some(whole)) = (object.as_image_object(), self.page_box(object, false))
        else {
            return 0.0;
        };
        let pixels = image.width().unwrap_or(0);
        let width = whole.right - whole.left;
        if width > 0.0 {
            pixels as f32 / width
        } else {
            0.0
        }
    }

    /// PDFium gives the bounds of an object inside a form in the space of that form, so the
    /// corners go through the matrices of the forms, innermost first. `clip`: a picture is cut to
    /// its clip paths.
    fn page_box(&self, image: &PdfPageObject, clip: bool) -> Option<PictureBox> {
        let q = image.bounds().ok()?;
        let mut corners = [
            (q.x1(), q.y1()),
            (q.x2(), q.y2()),
            (q.x3(), q.y3()),
            (q.x4(), q.y4()),
        ];
        // What a clip path cuts away is not the picture: a cropped photo keeps only its visible
        // part (#51). The clip is in the space of the bounds, the form's own for an object in a
        // form, and its box includes that of the form's `/BBox`.
        if clip && let Some(clip) = clip_path_boxes(image) {
            let mut area = corners.map(|c| (c.0.value, c.1.value));
            for rect in clip {
                area = cut(area, rect)?;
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
        Some(PictureBox {
            left: xs.into_iter().fold(f32::INFINITY, f32::min),
            bottom: ys.into_iter().fold(f32::INFINITY, f32::min),
            right: xs.into_iter().fold(f32::NEG_INFINITY, f32::max),
            top: ys.into_iter().fold(f32::NEG_INFINITY, f32::max),
        })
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

/// Night reading of a rendered tile (`rgba`, BGRA turned to RGBA, still as the paper looks):
/// the lightness is inverted; with `Dark::KeepImages` the pictures to keep are drawn alone on a
/// transparent background and put back in their own colours over the dark paper, and
/// what is drawn over them is left alone (#177).
pub(super) fn dark_tile(
    cache: &mut PictureCache,
    page: &PdfPage,
    spec: &RenderSpec,
    rgba: &mut [u8],
) {
    let t = spec.tile;
    if spec.dark != Dark::KeepImages {
        dark::invert_lightness(rgba, t.w, &[]);
        return;
    }
    let pictures = cache.get_or_walk(spec.doc, spec.page, || pictures_of(page));
    let here: Vec<(&Picture, PixelRect)> = pictures
        .iter()
        .filter(|p| p.keep)
        .filter_map(|p| tile_rect(page, spec, &p.bounds).map(|r| (p, r)))
        .collect();
    if here.is_empty() {
        dark::invert_lightness(rgba, t.w, &[]);
        return;
    }
    if here.iter().all(|(p, _)| p.exact) {
        let paths: Vec<&[u32]> = here.iter().map(|(p, _)| p.path.as_slice()).collect();
        if let Some(mut image) = picture_render::render_kept(page, spec, &paths) {
            let mut alpha = picture_render::paper_alpha(page, spec, rgba, &mut image, &here);
            if let Some(alpha) = &mut alpha {
                let seams = pictures.iter().filter(|p| p.seam);
                for r in seams.filter_map(|p| tile_rect(page, spec, &p.bounds)) {
                    picture_render::cover(alpha, rgba, &image, (t.w, t.h), r);
                }
            }
            dark::compose_kept(rgba, &image, alpha.as_deref());
            return;
        }
    }
    // The pictures could not be drawn alone: their boxes are kept as they are.
    let rects: Vec<PixelRect> = here.iter().map(|(_, r)| *r).collect();
    dark::invert_lightness(rgba, t.w, &rects);
}

/// One picture as a rectangle of the tile `spec` asks for (tile pixels); `None` when it is not in
/// the tile. The box is converted by PDFium itself, so the page rotation and box are right.
pub(super) fn tile_rect(page: &PdfPage, spec: &RenderSpec, b: &PictureBox) -> Option<PixelRect> {
    // The same size and turn (#113) as the render of the tile.
    let config = super::pdfium::page_config(spec).ok()?;
    let t = spec.tile;
    let pixel = |x: f32, y: f32| {
        page.points_to_pixels(PdfPoints::new(x), PdfPoints::new(y), &config)
            .ok()
    };
    let (ax, ay) = pixel(b.left, b.bottom)?;
    let (bx, by) = pixel(b.right, b.top)?;
    let rect = (
        ax.min(bx) as f32,
        ay.min(by) as f32,
        ax.max(bx) as f32,
        ay.max(by) as f32,
    );
    dark::clip_to_tile(rect, t.x, t.y, t.w, t.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxes(n: usize) -> Vec<Picture> {
        let one = Picture {
            bounds: PictureBox {
                left: 0.0,
                bottom: 0.0,
                right: 1.0,
                top: 1.0,
            },
            path: vec![0],
            keep: true,
            exact: true,
            paper: None,
            seam: false,
        };
        vec![one; n]
    }

    fn b(left: f32, bottom: f32, right: f32, top: f32) -> PictureBox {
        PictureBox {
            left,
            bottom,
            right,
            top,
        }
    }

    #[test]
    fn strips_stacked_or_in_columns_are_one_group() {
        // Three strips with rounding gaps and overlaps of a fraction of a point.
        let strips = [
            b(10.0, 200.0, 210.0, 300.0),
            b(10.1, 99.8, 209.9, 200.2),
            b(10.0, 0.0, 210.0, 100.0),
        ];
        assert_eq!(group_boxes(&strips), vec![vec![0, 1, 2]]);
        // Columns, listed out of order: 0 and 2 join through 1.
        let columns = [
            b(0.0, 0.0, 50.0, 80.0),
            b(100.0, 0.0, 150.0, 80.0),
            b(50.0, 0.0, 100.0, 80.0),
        ];
        assert_eq!(group_boxes(&columns), vec![vec![0, 1, 2]]);
    }

    #[test]
    fn a_grid_of_tiles_is_one_group() {
        let mut tiles = Vec::new();
        for row in 0..3 {
            for col in 0..4 {
                let (x, y) = (col as f32 * 50.0, row as f32 * 40.0);
                tiles.push(b(x, y, x + 50.0, y + 40.0));
            }
        }
        assert_eq!(group_boxes(&tiles), vec![(0..12).collect::<Vec<_>>()]);
    }

    #[test]
    fn pictures_that_do_not_touch_along_a_whole_edge_stay_apart() {
        let base = b(0.0, 0.0, 100.0, 50.0);
        // A gap larger than the slack, different widths, a partial edge, a corner, a duplicate,
        // an overlap by half.
        for other in [
            b(0.0, 56.0, 100.0, 106.0),
            b(0.0, 50.0, 80.0, 100.0),
            b(0.0, 50.0, 140.0, 100.0),
            b(50.0, 50.0, 150.0, 100.0),
            b(100.0, 50.0, 200.0, 100.0),
            base,
            b(0.0, 25.0, 100.0, 75.0),
        ] {
            assert_eq!(
                group_boxes(&[base, other]),
                vec![vec![0], vec![1]],
                "{other:?}"
            );
        }
    }

    #[test]
    fn two_separate_groups_are_listed_in_order() {
        let boxes = [
            b(0.0, 0.0, 100.0, 50.0),
            b(300.0, 300.0, 400.0, 340.0),
            b(0.0, 50.0, 100.0, 100.0),
            b(300.0, 340.0, 400.0, 380.0),
            b(500.0, 0.0, 520.0, 10.0),
        ];
        assert_eq!(group_boxes(&boxes), vec![vec![0, 2], vec![1, 3], vec![4]]);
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
