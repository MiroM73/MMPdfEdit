//! Aligning, distributing and sizing several selected fields (#122, step 3). The rules are pure
//! functions on rectangles; `DocEdit::arrange_form` sends the result as one change of the history.

use super::*;

/// What Arrange does with the selected fields of the page of the primary one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrange {
    /// Left, right, top or bottom edges like those of the primary field.
    AlignLeft,
    AlignRight,
    AlignTop,
    AlignBottom,
    /// The centres get the x (a column) or the y (a row) of the primary field's centre.
    CentreHorizontally,
    CentreVertically,
    /// Equal gaps between three or more fields; the outer ones stay.
    DistributeHorizontally,
    DistributeVertically,
    /// The width and / or the height of the primary field.
    SameWidth,
    SameHeight,
    SameSize,
}

impl Arrange {
    pub const ALL: [Arrange; 11] = [
        Self::AlignLeft,
        Self::AlignRight,
        Self::AlignTop,
        Self::AlignBottom,
        Self::CentreHorizontally,
        Self::CentreVertically,
        Self::DistributeHorizontally,
        Self::DistributeVertically,
        Self::SameWidth,
        Self::SameHeight,
        Self::SameSize,
    ];

    /// The translation key of its name (the same as its command's).
    pub fn label_key(self) -> &'static str {
        match self {
            Self::AlignLeft => "form.align_left",
            Self::AlignRight => "form.align_right",
            Self::AlignTop => "form.align_top",
            Self::AlignBottom => "form.align_bottom",
            Self::CentreHorizontally => "form.centre_h",
            Self::CentreVertically => "form.centre_v",
            Self::DistributeHorizontally => "form.distribute_h",
            Self::DistributeVertically => "form.distribute_v",
            Self::SameWidth => "form.same_width",
            Self::SameHeight => "form.same_height",
            Self::SameSize => "form.same_size",
        }
    }

    /// How many fields it needs: the others are lined up with the primary one, a distribution
    /// needs a field between the outer two.
    pub fn needs(self) -> usize {
        match self {
            Self::DistributeHorizontally | Self::DistributeVertically => 3,
            _ => 2,
        }
    }
}

/// A rectangle moved so that it lies on the page, as far as it fits.
fn on_page(mut r: TextRect, size: Point) -> TextRect {
    let shift = |low: f32, high: f32, limit: f32| {
        // (A field wider than the page starts at its edge.)
        if high - low >= limit || low < 0.0 {
            -low
        } else if high > limit {
            limit - high
        } else {
            0.0
        }
    };
    let (dx, dy) = (shift(r.x0, r.x1, size.0), shift(r.y0, r.y1, size.1));
    r.x0 += dx;
    r.x1 += dx;
    r.y0 += dy;
    r.y1 += dy;
    r
}

/// The sides of one axis: (low, high) of a rectangle.
type Axis = fn(&TextRect) -> (f32, f32);
type Put = fn(&mut TextRect, f32, f32);

fn across_x(r: &TextRect) -> (f32, f32) {
    (r.x0, r.x1)
}
fn across_y(r: &TextRect) -> (f32, f32) {
    (r.y0, r.y1)
}
fn put_x(r: &mut TextRect, low: f32, high: f32) {
    (r.x0, r.x1) = (low, high);
}
fn put_y(r: &mut TextRect, low: f32, high: f32) {
    (r.y0, r.y1) = (low, high);
}

/// Equal gaps along one axis between the fields, which stay in the order of their centres; the
/// first and the last stay where they are. Fields that overlap (the gap would be negative) get
/// equal distances of their centres instead.
fn distribute<K: Copy>(items: &[(K, TextRect)], axis: Axis, put: Put) -> Vec<(K, TextRect)> {
    let mut sorted: Vec<(K, TextRect)> = items.to_vec();
    sorted.sort_by(|a, b| {
        let centre = |r: &TextRect| (axis(r).0 + axis(r).1) / 2.0;
        centre(&a.1)
            .partial_cmp(&centre(&b.1))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let n = sorted.len();
    if n < 3 {
        return sorted;
    }
    let outer = (sorted[0].1, sorted[n - 1].1);
    let (first, last) = (axis(&outer.0), axis(&outer.1));
    let widths: f32 = sorted.iter().map(|(_, r)| axis(r).1 - axis(r).0).sum();
    let gap = (last.1 - first.0 - widths) / (n - 1) as f32;
    if gap >= 0.0 {
        let mut at = first.0;
        for (_, r) in &mut sorted {
            let width = axis(r).1 - axis(r).0;
            put(r, at, at + width);
            at += width + gap;
        }
    } else {
        let (c0, c1) = ((first.0 + first.1) / 2.0, (last.0 + last.1) / 2.0);
        for (i, (_, r)) in sorted.iter_mut().enumerate() {
            let width = axis(r).1 - axis(r).0;
            let centre = c0 + (c1 - c0) * i as f32 / (n - 1) as f32;
            put(r, centre - width / 2.0, centre + width / 2.0);
        }
    }
    // The outer ones stay exactly (no rounding).
    sorted[0].1 = outer.0;
    sorted[n - 1].1 = outer.1;
    sorted
}

/// The rectangles the fields `items` (all on one page of `size`) get from `op`, the primary one as
/// the reference; only those that change, all kept on the page.
pub fn arranged<K: Copy + PartialEq>(
    op: Arrange,
    items: &[(K, TextRect)],
    primary: K,
    size: Point,
) -> Vec<(K, TextRect)> {
    let Some(reference) = items.iter().find(|(k, _)| *k == primary).map(|(_, r)| *r) else {
        return Vec::new();
    };
    let width = reference.x1 - reference.x0;
    let height = reference.y1 - reference.y0;
    let centre = |r: &TextRect| ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
    let moved: Vec<(K, TextRect)> = match op {
        Arrange::DistributeHorizontally => distribute(items, across_x, put_x),
        Arrange::DistributeVertically => distribute(items, across_y, put_y),
        _ => items
            .iter()
            .map(|&(key, mut r)| {
                let (w, h) = (r.x1 - r.x0, r.y1 - r.y0);
                match op {
                    Arrange::AlignLeft => put_x(&mut r, reference.x0, reference.x0 + w),
                    Arrange::AlignRight => put_x(&mut r, reference.x1 - w, reference.x1),
                    Arrange::AlignTop => put_y(&mut r, reference.y0, reference.y0 + h),
                    Arrange::AlignBottom => put_y(&mut r, reference.y1 - h, reference.y1),
                    Arrange::CentreHorizontally => {
                        let x = centre(&reference).0;
                        put_x(&mut r, x - w / 2.0, x + w / 2.0);
                    }
                    Arrange::CentreVertically => {
                        let y = centre(&reference).1;
                        put_y(&mut r, y - h / 2.0, y + h / 2.0);
                    }
                    Arrange::SameWidth | Arrange::SameSize => {
                        r.x1 = r.x0 + width;
                        if op == Arrange::SameSize {
                            r.y1 = r.y0 + height;
                        }
                    }
                    Arrange::SameHeight => r.y1 = r.y0 + height,
                    Arrange::DistributeHorizontally | Arrange::DistributeVertically => {}
                }
                (key, r)
            })
            .collect(),
    };
    moved
        .into_iter()
        .map(|(key, r)| (key, on_page(r, size)))
        .filter(|(key, r)| {
            let near = |a: f32, b: f32| (a - b).abs() < 0.01;
            items.iter().any(|(k, old)| {
                k == key
                    && !(near(old.x0, r.x0)
                        && near(old.y0, r.y0)
                        && near(old.x1, r.x1)
                        && near(old.y1, r.y1))
            })
        })
        .collect()
}

impl DocEdit {
    /// The field the others are lined up with: the one clicked last among the selected ones.
    pub fn form_primary(&self) -> Option<AnnotKey> {
        let selection = &self.form.selection;
        self.form
            .primary
            .filter(|key| selection.contains(key))
            .or_else(|| selection.iter().next().copied())
    }

    /// The page of the primary field: the only page Arrange works on.
    pub fn form_primary_page(&self) -> Option<usize> {
        Some(self.design_field(self.form_primary()?)?.page)
    }

    /// How many selected fields Arrange would work on (those on the page of the primary one).
    pub fn arrangeable(&self) -> usize {
        let Some(page) = self.form_primary_page() else {
            return 0;
        };
        self.selected_fields_ref()
            .into_iter()
            .filter(|f| f.page == page)
            .count()
    }

    /// Arranges the selected fields of the primary one's page as one step. `size`: that page.
    /// `true`: something was changed.
    pub fn arrange_form(&mut self, op: Arrange, size: PageSize) -> bool {
        self.finish_form_nudge();
        let (Some(primary), Some(page)) = (self.form_primary(), self.form_primary_page()) else {
            return false;
        };
        let items: Vec<(AnnotKey, TextRect)> = self
            .selected_fields()
            .into_iter()
            .filter(|(_, f)| f.page == page)
            .map(|(key, f)| (key, f.rect))
            .collect();
        if items.len() < op.needs() {
            return false;
        }
        let changes: Vec<Change> = arranged(op, &items, primary, (size.width, size.height))
            .into_iter()
            .filter_map(|(key, rect)| {
                let mut field = self.design_field(key)?.clone();
                field.rect = rect;
                Some(self.design_change(key, field))
            })
            .collect();
        let any = !changes.is_empty();
        self.apply_form_changes(changes);
        any
    }
}
