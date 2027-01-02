//! Tests of several pages per sheet and booklet (#260) through the PDFium backend and the
//! "Microsoft Print to PDF" driver, which prints on one side of a portrait sheet. Skipped without
//! the driver or `pdfium.dll`.

use super::print_tests::{Extra, cell_colour, chequered_page};
use super::tests::TempPdf;
use super::*;
use crate::pdf::Tile;
use crate::print::layout::{self, Layout, Order, Part, SheetSetup, Side};
use crate::print::{PrintSettings, Scaling};

const DRIVER: &str = "Microsoft Print to PDF";

/// A page of the generated document: size, `/Rotate` and fill.
#[derive(Clone, Copy)]
struct Page {
    width: u32,
    height: u32,
    rotate: u32,
    colour: [u8; 3],
}

/// Pages filled with one colour, with a white square in the corner that is top left when shown.
fn document(pages: &[Page]) -> String {
    let mut objects = String::new();
    let mut kids = String::new();
    for (n, page) in pages.iter().enumerate() {
        let (id, content) = (3 + 2 * n, 4 + 2 * n);
        kids += &format!("{id} 0 R ");
        let (w, h) = (page.width, page.height);
        let [r, g, b] = page.colour.map(|v| f32::from(v) / 255.0);
        // The corner that `/Rotate 90` brings to the top left is the bottom left one.
        let (x, y) = if page.rotate == 90 {
            (0, 0)
        } else {
            (0, h - 50)
        };
        let drawing = format!("{r} {g} {b} rg 0 0 {w} {h} re f 1 1 1 rg {x} {y} 50 50 re f");
        objects += &format!(
            "{id} 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 {w} {h}]/Rotate {}\
             /Contents {content} 0 R>>endobj\n{content} 0 obj<</Length {}>>stream\n{drawing}\n\
             endstream endobj\n",
            page.rotate,
            drawing.len(),
        );
    }
    format!(
        "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
         2 0 obj<</Type/Pages/Kids[{kids}]/Count {}>>endobj\n{objects}\
         trailer<</Root 1 0 R/Size {}>>\n",
        pages.len(),
        3 + 2 * pages.len(),
    )
}

struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Picture {
    fn at(&self, x: f32, y: f32) -> [u8; 3] {
        let (x, y) = (x as u32, y as u32);
        assert!(x < self.width && y < self.height, "{x} {y}");
        let at = (y * self.width + x) as usize * 4;
        [self.rgba[at], self.rgba[at + 1], self.rgba[at + 2]]
    }

    /// Left, top, right and bottom of the pixels of a colour.
    fn bounds(&self, colour: [u8; 3]) -> Option<[f32; 4]> {
        let mut found: Option<[f32; 4]> = None;
        for (n, pixel) in self.rgba.chunks(4).enumerate() {
            if near(&pixel[..3], &colour) {
                let x = (n as u32 % self.width) as f32;
                let y = (n as u32 / self.width) as f32;
                let b = found.get_or_insert([x, y, x + 1.0, y + 1.0]);
                *b = [
                    b[0].min(x),
                    b[1].min(y),
                    b[2].max(x + 1.0),
                    b[3].max(y + 1.0),
                ];
            }
        }
        found
    }
}

fn near(a: &[u8], b: &[u8]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) < 60)
}

/// Prints `sides` of the document and returns the pages of the printed file, a pixel per point.
fn print(document: &[u8], layout: Layout, reference: (f32, f32), sides: &[Side]) -> Vec<Picture> {
    let _engine = lock_engine();
    let mut backend = PdfiumBackend::load().expect("checked by the caller");
    let path = TempPdf::new("print-sheets-in");
    std::fs::write(&path, document).unwrap();
    let out = TempPdf::new("print-sheets-out");
    backend.open(1, &path, None).unwrap();
    let settings = PrintSettings {
        printer: DRIVER.into(),
        devmode: Vec::new(),
        scaling: Scaling::Actual,
        sheet: SheetSetup { layout, reference },
        annotations: true,
        auto_rotate: true,
        grey: false,
        ask_sides: true,
        job_name: "MM PdfEdit test".into(),
        output: Some(out.to_path_buf()),
    };
    backend.print_start_threaded(9, 1, &settings).unwrap();
    for side in sides {
        backend.print_side(9, side).unwrap();
    }
    backend.print_end(9).unwrap();
    let info = backend.open(2, &out, None).unwrap();
    info.pages
        .iter()
        .enumerate()
        .map(|(page, size)| {
            let (w, h) = (size.width.round() as u32, size.height.round() as u32);
            let bitmap = backend
                .render(&RenderSpec {
                    doc: 2,
                    page,
                    width: w,
                    height: h,
                    tile: Tile { x: 0, y: 0, w, h },
                    dark: Default::default(),
                    revision: 0,
                    turn: crate::pageview::Turn::R0,
                })
                .unwrap();
            Picture {
                width: w,
                height: h,
                rgba: bitmap.rgba,
            }
        })
        .collect()
}

fn available() -> bool {
    let there = super::library_path().is_some()
        && crate::pdf::winprint::list_printers()
            .iter()
            .any(|p| p == DRIVER);
    if !there {
        eprintln!("skipped, no PDFium or no {DRIVER}");
    }
    there
}

const COLOURS: [[u8; 3]; 8] = [
    [255, 0, 0],
    [0, 255, 0],
    [0, 0, 255],
    [255, 255, 0],
    [255, 0, 255],
    [0, 255, 255],
    [0, 0, 0],
    [128, 128, 128],
];

#[test]
fn a_booklet_of_eight_pages_is_printed_in_its_order() {
    if !available() {
        return;
    }
    let pages = COLOURS.map(|colour| Page {
        width: 200,
        height: 300,
        rotate: 0,
        colour,
    });
    let layout = Layout::Booklet { part: Part::Both };
    let chosen: Vec<usize> = (0..8).collect();
    let sides = layout::sides(&chosen, layout);
    let printed = print(document(&pages).as_bytes(), layout, (200.0, 300.0), &sides);
    assert_eq!(printed.len(), 4);
    let mut order = Vec::new();
    for sheet in &printed {
        assert!(
            sheet.height > sheet.width,
            "the orientation of the printer stays"
        );
        let (w, half) = (sheet.width as f32, sheet.height as f32 / 2.0);
        // Turned clockwise: the left page is the top half, its width goes down the sheet.
        let scale = (w / 300.0).min(half / 200.0);
        let page = |middle: f32| {
            let right = w / 2.0 + 150.0 * scale;
            let top = middle - 100.0 * scale;
            // The white square is at the top left of the page, now at the top right.
            assert!(near(
                &sheet.at(right - 25.0 * scale, top + 25.0 * scale),
                &[255; 3]
            ));
            let seen = sheet.at(w / 2.0, middle);
            1 + COLOURS.iter().position(|c| near(c, &seen)).expect("a page")
        };
        order.push((page(half / 2.0), page(half * 1.5)));
    }
    assert_eq!(order, [(8, 1), (2, 7), (6, 3), (4, 5)]);
}

#[test]
fn pages_of_mixed_sizes_stay_in_their_cells() {
    if !available() {
        return;
    }
    let page = |width, height, rotate, n: usize| Page {
        width,
        height,
        rotate,
        colour: COLOURS[n],
    };
    let pages = [
        page(200, 300, 0, 0),
        page(400, 200, 0, 1),
        page(300, 300, 0, 2),
        page(200, 300, 90, 4),
    ];
    for border in [false, true] {
        let layout = Layout::Grid {
            count: 4,
            order: Order::Across,
            border,
        };
        let sides = layout::sides(&[0, 1, 2, 3], layout);
        let printed = print(document(&pages).as_bytes(), layout, (200.0, 300.0), &sides);
        assert_eq!(printed.len(), 1);
        let sheet = &printed[0];
        let (w, h) = (sheet.width as f32, sheet.height as f32);
        let cell = ((w - layout::GAP) / 2.0, (h - layout::GAP) / 2.0);
        // How each page shows: the landscape ones (also by /Rotate) are turned.
        let shown = [(2.0, 3.0), (1.0, 2.0), (1.0, 1.0), (2.0, 3.0)];
        for (n, (sw, sh)) in shown.into_iter().enumerate() {
            let left = (n % 2) as f32 * (cell.0 + layout::GAP);
            let top = (n / 2) as f32 * (cell.1 + layout::GAP);
            let scale = (cell.0 / sw).min(cell.1 / sh);
            let (pw, ph) = (sw * scale, sh * scale);
            let (x, y) = (left + (cell.0 - pw) / 2.0, top + (cell.1 - ph) / 2.0);
            let seen = sheet.bounds(pages[n].colour).expect("the page");
            let expected = [x, y, x + pw, y + ph];
            let close = seen.iter().zip(expected).all(|(a, b)| (a - b).abs() < 4.0);
            assert!(close, "border {border}, page {n}: {seen:?} {expected:?}");
            // The border is a dark line on the edge of the placed page. Every colour here and
            // white have a full channel, so only the line is dark.
            let dark = (-1..=2).any(|dx| {
                let pixel = sheet.at(x + dx as f32, y + ph / 2.0);
                pixel.iter().all(|&v| v < 200)
            });
            assert_eq!(dark, border, "border {border}, page {n}");
        }
    }
}

/// A page with an image mask went through a bitmap of its own (#257): in a cell too it is whole,
/// also where the frame is turned.
#[test]
fn a_page_with_masks_is_whole_in_a_cell() {
    if !available() {
        return;
    }
    let (width, height) = (200, 400);
    let grid = |count| Layout::Grid {
        count,
        order: Order::Down,
        border: false,
    };
    let mut wrong = Vec::new();
    for extra in [
        Extra::ImageMask,
        Extra::SoftMask,
        Extra::BothMasks,
        Extra::Blending,
    ] {
        let document = chequered_page(width, height, extra);
        for layout in [grid(2), grid(4), Layout::Booklet { part: Part::Front }] {
            let count = match layout {
                Layout::Grid { count, .. } => usize::from(count),
                _ => 2,
            };
            let side = Side {
                pages: vec![Some(0); count],
                back: false,
            };
            let reference = (width as f32, height as f32);
            let printed = print(&document, layout, reference, &[side]);
            let sheet = &printed[0];
            // The driver has no unprintable margins.
            let paper = (sheet.width as f32, sheet.height as f32);
            let full = layout::Sheet {
                width: paper.0,
                height: paper.1,
                printable: layout::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: paper.0,
                    h: paper.1,
                },
            };
            let frame = layout::frame(&full, layout, reference);
            for (n, &cell) in frame.cells.iter().enumerate() {
                let (read, turned) = layout::place(reference, cell, true);
                let to = layout::to_device(read, &full, frame.turned, false);
                let turns = layout::rotation(frame.turned, turned, false);
                let mut missing = Vec::new();
                for row in 0..8 {
                    for column in 0..8 {
                        // The middle of the square, in parts of the page.
                        let (u, v) = ((column as f32 + 0.5) / 8.0, (row as f32 + 0.5) / 8.0);
                        let (u, v) = match turns {
                            0 => (u, v),
                            1 => (1.0 - v, u),
                            2 => (1.0 - u, 1.0 - v),
                            _ => (v, 1.0 - u),
                        };
                        let pixel = sheet.at(to.x + u * to.w, to.y + v * to.h);
                        if !near(&pixel, &cell_colour(column, row)) {
                            missing.push((column, row));
                        }
                    }
                }
                if !missing.is_empty() {
                    wrong.push(format!("{extra:?} {layout:?} cell {n}: {missing:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "cells are missing:\n{}", wrong.join("\n"));
}

/// A blank side of a booklet is a page of its own; a page that does not exist or more pages than
/// places fail the side.
#[test]
fn blank_sides_and_bad_sides() {
    if !available() {
        return;
    }
    let page = Page {
        width: 200,
        height: 300,
        rotate: 0,
        colour: COLOURS[0],
    };
    let layout = Layout::Booklet { part: Part::Both };
    let sides = layout::sides(&[0], layout);
    let printed = print(document(&[page]).as_bytes(), layout, (200.0, 300.0), &sides);
    let painted: Vec<bool> = printed
        .iter()
        .map(|p| p.bounds(COLOURS[0]).is_some())
        .collect();
    assert_eq!(painted, [true, false]);

    let _engine = lock_engine();
    let mut backend = PdfiumBackend::load().expect("loaded before");
    let path = TempPdf::new("print-bad-in");
    std::fs::write(&path, document(&[page])).unwrap();
    backend.open(1, &path, None).unwrap();
    for side in [
        Side {
            pages: vec![Some(0), Some(7)],
            back: false,
        },
        Side {
            pages: vec![Some(0); 3],
            back: false,
        },
        Side {
            pages: vec![Some(usize::MAX), None],
            back: false,
        },
    ] {
        let out = TempPdf::new("print-bad-out");
        let settings = PrintSettings {
            printer: DRIVER.into(),
            devmode: Vec::new(),
            scaling: Scaling::Fit,
            sheet: SheetSetup {
                layout,
                reference: (200.0, 300.0),
            },
            annotations: true,
            auto_rotate: true,
            grey: false,
            ask_sides: false,
            job_name: "MM PdfEdit test".into(),
            output: Some(out.to_path_buf()),
        };
        backend.print_start_threaded(9, 1, &settings).unwrap();
        assert!(backend.print_side(9, &side).is_err(), "{side:?}");
        backend.print_abort(9);
    }
}
