//! Several pages on a side of a sheet (#260): which pages go on which side (n-up, booklet) and
//! where they stand on it. Pure: the print session (`pdf/winprint.rs`) and the preview of the
//! Print window ask the same functions, so the two cannot differ.
//!
//! All lengths are in points (1/72 inch), so a device with another resolution across than down
//! needs nothing of its own. A layout is made in its **reading frame**: the sheet as the driver
//! gives it ("device frame"), or turned by 90 degrees clockwise on it. The orientation of the
//! printer is never changed.

use serde::{Deserialize, Serialize};

#[cfg(any(windows, test))]
use super::devmode::Sides;

/// The gap between the cells of a grid (3 mm).
pub const GAP: f32 = 8.5;

/// Pages on a side of a sheet that can be chosen.
pub const COUNTS: [u8; 5] = [2, 4, 6, 9, 16];

/// A page is turned in its cell only when it comes out this much larger that way.
const CLEARLY: f32 = 1.05;

/// In which order the cells of a grid are filled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    /// Row by row.
    #[default]
    Across,
    /// Column by column.
    Down,
}

/// Which sides of the sheets of a booklet are printed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Part {
    #[default]
    Both,
    /// For a printer without duplex: the first of two jobs.
    Front,
    Back,
}

/// How the pages go on the sheets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layout {
    /// One page on a side, placed by [`crate::print::Scaling`].
    #[default]
    Single,
    Grid {
        /// One of [`COUNTS`].
        count: u8,
        order: Order,
        /// A thin line around every page.
        border: bool,
    },
    /// Two pages on a side, ordered so that the folded sheets form a book.
    Booklet { part: Part },
}

/// The layout of a job and what its choice of the reading frame is made from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SheetSetup {
    pub layout: Layout,
    /// The size (points) of the first chosen page: the same frame for the whole job.
    pub reference: (f32, f32),
}

/// What goes on one side of a sheet: the pages (0-based) of its cells, `None` = an empty cell. A
/// side without any page is blank.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Side {
    pub pages: Vec<Option<usize>>,
    /// The back of a sheet of a booklet.
    pub back: bool,
}

impl Side {
    /// The side of the layout with one page (`None` = blank).
    pub fn single(page: Option<usize>) -> Self {
        Self {
            pages: vec![page],
            back: false,
        }
    }

    #[cfg(any(windows, test))] // asked by the print session
    pub fn is_blank(&self) -> bool {
        self.pages.iter().all(Option::is_none)
    }
}

/// The places of a booklet: the number of pages filled up to a multiple of four.
fn filled(pages: usize) -> usize {
    pages.div_ceil(4) * 4
}

/// The number of sides of sheets `pages` chosen pages give, without copies.
pub fn side_count(pages: usize, layout: Layout) -> usize {
    match layout {
        Layout::Single => pages,
        Layout::Grid { count, .. } => pages.div_ceil(usize::from(count.max(1))),
        Layout::Booklet { part: Part::Both } => filled(pages) / 2,
        Layout::Booklet { .. } => filled(pages) / 4,
    }
}

/// Side `index` (below [`side_count`]) of the chosen `pages` (0-based, in print order).
pub fn side_at(pages: &[usize], layout: Layout, index: usize) -> Side {
    match layout {
        Layout::Single => Side::single(pages.get(index).copied()),
        Layout::Grid { count, .. } => {
            let count = usize::from(count.max(1));
            let chunk = pages.chunks(count).nth(index).unwrap_or_default();
            Side {
                pages: chunk.iter().copied().map(Some).collect(),
                back: false,
            }
        }
        Layout::Booklet { part } => {
            let (sheet, back) = match part {
                Part::Both => (index / 2, index % 2 == 1),
                Part::Front => (index, false),
                Part::Back => (index, true),
            };
            let n = filled(pages.len());
            // Positions among the chosen pages, left then right.
            let places = if back {
                [2 * sheet + 1, (n.saturating_sub(2 * sheet + 2))]
            } else {
                [(n.saturating_sub(2 * sheet + 1)), 2 * sheet]
            };
            Side {
                pages: places.map(|at| pages.get(at).copied()).to_vec(),
                back,
            }
        }
    }
}

/// All sides of a job.
pub fn sides(pages: &[usize], layout: Layout) -> Vec<Side> {
    (0..side_count(pages.len(), layout))
        .map(|index| side_at(pages, layout, index))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The sheet in the device frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sheet {
    /// The physical paper.
    pub width: f32,
    pub height: f32,
    /// The printable area on it.
    pub printable: Rect,
}

impl Sheet {
    /// A sheet of the size alone, with the unprintable margin of a typical printer (the preview).
    pub fn assumed((width, height): (f32, f32)) -> Self {
        const MARGIN: f32 = 12.0;
        Sheet {
            width,
            height,
            printable: Rect {
                x: MARGIN,
                y: MARGIN,
                w: width - 2.0 * MARGIN,
                h: height - 2.0 * MARGIN,
            },
        }
    }

    #[cfg(any(windows, test))] // what the printer reports
    pub fn of_paper(paper: &super::Paper) -> Self {
        let x = |v: i32| v as f32 * 72.0 / paper.dpi_x as f32;
        let y = |v: i32| v as f32 * 72.0 / paper.dpi_y as f32;
        Sheet {
            width: x(paper.physical_w),
            height: y(paper.physical_h),
            printable: Rect {
                x: x(paper.offset_x),
                y: y(paper.offset_y),
                w: x(paper.printable_w),
                h: y(paper.printable_h),
            },
        }
    }
}

/// The reading frame of a layout on a sheet and its cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// Turned by 90 degrees clockwise on the sheet.
    pub turned: bool,
    /// The physical sheet as it is read.
    pub width: f32,
    pub height: f32,
    /// In the order they are filled, relative to the corner of the sheet as it is read.
    pub cells: Vec<Rect>,
}

/// The shapes (columns, rows) a grid of `count` cells can have.
fn shapes(count: u8) -> &'static [(u8, u8)] {
    match count {
        2 => &[(2, 1), (1, 2)],
        4 => &[(2, 2)],
        6 => &[(3, 2), (2, 3)],
        9 => &[(3, 3)],
        16 => &[(4, 4)],
        _ => &[(1, 1)],
    }
}

/// How large a page of `page` points comes out in a space of `space`.
fn fit(page: (f32, f32), space: (f32, f32)) -> f32 {
    (space.0 / page.0.max(1.0)).min(space.1 / page.1.max(1.0))
}

/// The printable area in the reading frame.
fn readable(sheet: &Sheet, turned: bool) -> Rect {
    let p = sheet.printable;
    if turned {
        Rect {
            x: p.y,
            y: sheet.width - p.x - p.w,
            w: p.h,
            h: p.w,
        }
    } else {
        p
    }
}

fn size_as_read(sheet: &Sheet, turned: bool) -> (f32, f32) {
    if turned {
        (sheet.height, sheet.width)
    } else {
        (sheet.width, sheet.height)
    }
}

/// The frame and the cells of `layout`; [`Layout::Single`] has one cell, the printable area (it is
/// placed by [`crate::print::place_page`] instead). `reference` is the size of the first page.
pub fn frame(sheet: &Sheet, layout: Layout, reference: (f32, f32)) -> Frame {
    let (turned, cells) = match layout {
        Layout::Single => (false, vec![sheet.printable]),
        Layout::Grid { count, order, .. } => grid(sheet, count, order, reference),
        Layout::Booklet { .. } => booklet(sheet),
    };
    let (width, height) = size_as_read(sheet, turned);
    Frame {
        turned,
        width,
        height,
        cells,
    }
}

fn grid(sheet: &Sheet, count: u8, order: Order, reference: (f32, f32)) -> (bool, Vec<Rect>) {
    let cell = |(w, h): (f32, f32), (columns, rows): (u8, u8)| {
        let side = |all: f32, n: u8| (all - GAP * f32::from(n - 1)).max(1.0) / f32::from(n);
        (side(w, columns), side(h, rows))
    };
    // Chosen from the size of the paper, not of the printable area: the preview does not know
    // the margins and has to choose the same. A tie keeps the first one, which is not turned.
    let mut best = (0.0, false, shapes(count)[0]);
    for turned in [false, true] {
        for &shape in shapes(count) {
            let size = fit(reference, cell(size_as_read(sheet, turned), shape));
            if size > best.0 * 1.001 {
                best = (size, turned, shape);
            }
        }
    }
    let (_, turned, (columns, rows)) = best;
    let area = readable(sheet, turned);
    let (w, h) = cell((area.w, area.h), (columns, rows));
    let at = |column: u8, row: u8| Rect {
        x: area.x + f32::from(column) * (w + GAP),
        y: area.y + f32::from(row) * (h + GAP),
        w,
        h,
    };
    let cells = match order {
        Order::Across => (0..rows)
            .flat_map(|row| (0..columns).map(move |column| at(column, row)))
            .collect(),
        Order::Down => (0..columns)
            .flat_map(|column| (0..rows).map(move |row| at(column, row)))
            .collect(),
    };
    (turned, cells)
}

/// A landscape frame; the largest rectangle inside the printable area that is centred on the
/// physical sheet, halved at the fold, so that front and back sides match.
fn booklet(sheet: &Sheet) -> (bool, Vec<Rect>) {
    let turned = sheet.height > sheet.width;
    let (width, height) = size_as_read(sheet, turned);
    let area = readable(sheet, turned);
    let (cx, cy) = (width / 2.0, height / 2.0);
    let half_w = (cx - area.x).min(area.x + area.w - cx).max(1.0);
    let half_h = (cy - area.y).min(area.y + area.h - cy).max(1.0);
    let half = |x| Rect {
        x,
        y: cy - half_h,
        w: half_w,
        h: 2.0 * half_h,
    };
    (turned, vec![half(cx - half_w), half(cx)])
}

/// Where a page of `page` points goes in a cell (both as read): fitted and centred, and turned by
/// 90 degrees when `auto_rotate` is on and it comes out clearly larger that way.
pub fn place(page: (f32, f32), cell: Rect, auto_rotate: bool) -> (Rect, bool) {
    let (w, h) = (page.0.max(1.0), page.1.max(1.0));
    let turned =
        auto_rotate && fit((h, w), (cell.w, cell.h)) > fit((w, h), (cell.w, cell.h)) * CLEARLY;
    let (w, h) = if turned { (h, w) } else { (w, h) };
    let scale = fit((w, h), (cell.w, cell.h));
    let (w, h) = (w * scale, h * scale);
    let rect = Rect {
        x: cell.x + (cell.w - w) / 2.0,
        y: cell.y + (cell.h - h) / 2.0,
        w,
        h,
    };
    (rect, turned)
}

/// A rectangle of the reading frame in the device frame, relative to the corner of the printable
/// area. `flip`: the side is turned by 180 degrees about the middle of the paper.
#[cfg(any(windows, test))] // used by the print session
pub fn to_device(rect: Rect, sheet: &Sheet, turned: bool, flip: bool) -> Rect {
    let mut to = if turned {
        Rect {
            x: sheet.width - rect.y - rect.h,
            y: rect.x,
            w: rect.h,
            h: rect.w,
        }
    } else {
        rect
    };
    if flip {
        to.x = sheet.width - to.x - to.w;
        to.y = sheet.height - to.y - to.h;
    }
    to.x -= sheet.printable.x;
    to.y -= sheet.printable.y;
    to
}

/// Whether `side` is turned by 180 degrees. A landscape side has to be turned over the short edge
/// of the paper: a booklet that really prints over the long one turns its back sides.
#[cfg(any(windows, test))] // used by the print session
pub fn flipped(layout: Layout, side: &Side, sheet_sides: Sides) -> bool {
    side.back && matches!(layout, Layout::Booklet { .. }) && sheet_sides == Sides::LongEdge
}

/// The `rotate` of `FPDF_RenderPage` (quarter turns clockwise) from the turn of the frame, of the
/// page in its cell and of the side.
#[cfg(any(windows, test))] // used by the print session
pub fn rotation(frame_turned: bool, page_turned: bool, flip: bool) -> i32 {
    (i32::from(frame_turned) + i32::from(page_turned) + 2 * i32::from(flip)) % 4
}

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;
