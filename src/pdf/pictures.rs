//! Where the pictures of a page are, for the dark pages that keep their colours (`dark.rs`).
//!
//! Pictures may sit directly on the page or inside Form XObjects (nested to any depth, e.g. a
//! stamped letterhead or an imported page). Runs on the worker thread, like all PDFium calls.

use pdfium_render::prelude::*;

use super::{
    RenderSpec,
    dark::{self, PixelRect},
};

/// How deep Form XObjects are followed.
const MAX_FORM_DEPTH: usize = 16;

/// How many objects inside forms are looked at on one page: forms that draw each other many times
/// multiply quickly. The objects of the page itself are not counted.
const MAX_FORM_OBJECTS: usize = 100_000;

/// The box around one picture, in the (unrotated) user space of the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PictureBox {
    left: f32,
    bottom: f32,
    right: f32,
    top: f32,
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
