//! Printing, the platform independent part: what to print (page range, copies), how a page is
//! placed on the paper, and the plain settings the UI hands to the PDF worker. The Win32 part
//! (printer list, device context, spooler) lives in `pdf/winprint.rs`.
//!
//! Everything here is pure and unit-tested; no handle of the printing system crosses a thread (a
//! device context is created and used by the PDF worker only), so [`PrintSettings`] is plain data.

pub mod devmode;
pub mod layout;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use devmode::Sides;
use layout::SheetSetup;

/// How the page is scaled onto the paper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scaling {
    /// Enlarge or shrink so the page fills the printable area.
    #[default]
    Fit,
    /// Shrink a page that is larger than the printable area, never enlarge.
    Shrink,
    /// 100 %, centred on the paper (a larger page is clipped by the printer).
    Actual,
}

impl Scaling {
    pub const ALL: [Scaling; 3] = [Scaling::Fit, Scaling::Shrink, Scaling::Actual];

    /// The translation key of the label.
    pub fn label(self) -> &'static str {
        match self {
            Scaling::Fit => "print.scale.fit",
            Scaling::Shrink => "print.scale.shrink",
            Scaling::Actual => "print.scale.actual",
        }
    }
}

/// What the page range box of the dialog means.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RangeKind {
    #[default]
    All,
    Current,
    /// The text of the range box ("1-3, 5, 8-").
    Custom,
}

/// Why a page range cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RangeError {
    /// Nothing was typed.
    Empty,
    /// A part that is not a number or `a-b`.
    Syntax(String),
    /// Page 0 or a page after the last one.
    OutOfRange { page: usize, count: usize },
    /// `5-3`.
    Reversed(String),
}

/// Parses a page range like `1-3, 5, 8-` (1-based; an open end means "to the last page", an open
/// start "from page 1"). Returns the 0-based pages in the order typed, so `5, 1-2` prints page 5
/// first.
pub fn parse_range(text: &str, count: usize) -> Result<Vec<usize>, RangeError> {
    let mut pages = Vec::new();
    let mut any = false;
    for part in text.split([',', ';']) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        any = true;
        let number = |s: &str| {
            s.trim()
                .parse::<usize>()
                .map_err(|_| RangeError::Syntax(part.to_owned()))
        };
        let (from, to) = match part.split_once('-') {
            None => {
                let n = number(part)?;
                (n, n)
            }
            Some((a, b)) => {
                let from = if a.trim().is_empty() { 1 } else { number(a)? };
                let to = if b.trim().is_empty() {
                    count
                } else {
                    number(b)?
                };
                (from, to)
            }
        };
        for page in [from, to] {
            if page == 0 || page > count {
                return Err(RangeError::OutOfRange { page, count });
            }
        }
        if from > to {
            return Err(RangeError::Reversed(part.to_owned()));
        }
        pages.extend((from - 1)..to);
    }
    if any {
        Ok(pages)
    } else {
        Err(RangeError::Empty)
    }
}

/// The order the pages are sent to the printer in: every page `copies` times, either as whole
/// copies (`collate`: 1 2 3, 1 2 3) or page by page (1 1, 2 2, 3 3). Copies are produced here
/// instead of asking the driver (`dmCopies`), which not every driver honours.
///
/// On two-sided sheets whole sheets are repeated (collated: 1 2, 3 -, 1 2, 3; else 1 2, 1 2, 3 -,
/// 3). `None` is a blank side: without it a copy would start on the back of the one before.
pub fn print_sequence(
    pages: &[usize],
    copies: u32,
    collate: bool,
    sides: Sides,
) -> Vec<Option<usize>> {
    let copies = copies.max(1) as usize;
    // What is repeated as a whole before the next part comes.
    let part = match (collate, sides.two()) {
        (true, _) => pages.len().max(1),
        (false, true) => 2,
        (false, false) => 1,
    };
    let mut sequence = Vec::new();
    for part in pages.chunks(part) {
        for copy in 0..copies {
            if copy > 0 && sides.two() && part.len() % 2 == 1 {
                sequence.push(None);
            }
            sequence.extend(part.iter().copied().map(Some));
        }
    }
    sequence
}

#[cfg(any(windows, test))] // placing pages is part of the Windows print path
/// What the printer reports about the paper, in device pixels (`GetDeviceCaps`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paper {
    /// The printable area; the origin of the device context is its top left corner.
    pub printable_w: i32,
    pub printable_h: i32,
    /// The whole sheet and the offset of the printable area on it.
    pub physical_w: i32,
    pub physical_h: i32,
    pub offset_x: i32,
    pub offset_y: i32,
    pub dpi_x: i32,
    pub dpi_y: i32,
}

#[cfg(any(windows, test))] // placing pages is part of the Windows print path
/// Where and how large a page is drawn (device pixels, relative to the printable area) and whether
/// it is turned by 90 degrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// Turned clockwise by 90 degrees (a landscape page on portrait paper and the other way).
    pub rotated: bool,
}

#[cfg(any(windows, test))] // placing pages is part of the Windows print path
/// Places a page of `page_w` x `page_h` points (already turned by its own `/Rotate`) on the paper.
/// A page whose orientation differs from the sheet is turned when `auto_rotate` is on.
pub fn place_page(
    page_w: f32,
    page_h: f32,
    paper: &Paper,
    scaling: Scaling,
    auto_rotate: bool,
) -> Placement {
    let page_landscape = page_w > page_h;
    let paper_landscape = paper.physical_w > paper.physical_h;
    let square = (page_w - page_h).abs() < 0.5 || paper.physical_w == paper.physical_h;
    let rotated = auto_rotate && !square && page_landscape != paper_landscape;
    let (shown_w, shown_h) = if rotated {
        (page_h, page_w)
    } else {
        (page_w, page_h)
    };
    // The page at 100 % on this device.
    let natural_w = f64::from(shown_w) * f64::from(paper.dpi_x) / 72.0;
    let natural_h = f64::from(shown_h) * f64::from(paper.dpi_y) / 72.0;
    let fit =
        (f64::from(paper.printable_w) / natural_w).min(f64::from(paper.printable_h) / natural_h);
    let scale = match scaling {
        Scaling::Fit => fit,
        Scaling::Shrink => fit.min(1.0),
        Scaling::Actual => 1.0,
    };
    let w = ((natural_w * scale).round() as i32).max(1);
    let h = ((natural_h * scale).round() as i32).max(1);
    let (x, y) = match scaling {
        // Centred on the sheet, not on the printable area: a worksheet printed at 100 % keeps its
        // margins whatever the printer cannot reach.
        Scaling::Actual => (
            (paper.physical_w - w) / 2 - paper.offset_x,
            (paper.physical_h - h) / 2 - paper.offset_y,
        ),
        _ => ((paper.printable_w - w) / 2, (paper.printable_h - h) / 2),
    };
    Placement {
        x,
        y,
        w,
        h,
        rotated,
    }
}

/// Everything the worker needs to print; plain data, so it can cross the channel.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PrintSettings {
    /// The printer name as the system lists it.
    pub printer: String,
    /// The `DEVMODE` the driver's property box returned (paper, orientation, quality …); empty =
    /// the defaults of the printer.
    pub devmode: Vec<u8>,
    pub scaling: Scaling,
    /// Several pages on a side of a sheet (#260).
    pub sheet: SheetSetup,
    /// Draw the annotations (only those with the Print flag, see `docs/architecture.md`).
    pub annotations: bool,
    /// Turn a page whose orientation differs from the paper.
    pub auto_rotate: bool,
    /// Draw everything in shades of grey: not every driver honours `dmColor`.
    pub grey: bool,
    /// Ask the driver for its defaults when `devmode` is empty, so that the answer to the start of
    /// the job says how many sides are printed. A slow call, needed only for more copies.
    pub ask_sides: bool,
    /// The name of the job in the print queue.
    pub job_name: String,
    /// Print into this file instead of to the printer (the "Microsoft Print to PDF" driver then
    /// asks for no file name; used by the tests and the command line).
    pub output: Option<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_syntax() {
        assert_eq!(parse_range("1-3, 5, 8-", 9), Ok(vec![0, 1, 2, 4, 7, 8]));
        assert_eq!(parse_range("-2", 5), Ok(vec![0, 1]));
        assert_eq!(parse_range(" 4 ; 2 ", 5), Ok(vec![3, 1]));
        assert_eq!(parse_range("3,3", 5), Ok(vec![2, 2]));
        assert_eq!(parse_range("-", 3), Ok(vec![0, 1, 2]));
    }

    #[test]
    fn range_errors() {
        assert_eq!(parse_range("", 5), Err(RangeError::Empty));
        assert_eq!(parse_range(" , ", 5), Err(RangeError::Empty));
        assert!(matches!(parse_range("a", 5), Err(RangeError::Syntax(_))));
        assert!(matches!(parse_range("1-x", 5), Err(RangeError::Syntax(_))));
        assert_eq!(
            parse_range("0", 5),
            Err(RangeError::OutOfRange { page: 0, count: 5 })
        );
        assert_eq!(
            parse_range("2-6", 5),
            Err(RangeError::OutOfRange { page: 6, count: 5 })
        );
        assert!(matches!(
            parse_range("4-2", 5),
            Err(RangeError::Reversed(_))
        ));
        // A document without pages has nothing to print.
        assert!(parse_range("1", 0).is_err());
    }

    #[test]
    fn copies_collated_or_not() {
        let order = |pages: &[usize], copies, collate| {
            let order = print_sequence(pages, copies, collate, Sides::One);
            order.into_iter().map(Option::unwrap).collect::<Vec<_>>()
        };
        assert_eq!(order(&[0, 1], 1, true), vec![0, 1]);
        assert_eq!(order(&[0, 1], 2, true), vec![0, 1, 0, 1]);
        assert_eq!(order(&[0, 1, 2], 2, true), vec![0, 1, 2, 0, 1, 2]);
        assert_eq!(order(&[0, 1], 2, false), vec![0, 0, 1, 1]);
        assert_eq!(order(&[4], 0, false), vec![4]);
        assert!(order(&[], 2, true).is_empty());
    }

    /// Every copy starts on the front of a sheet; `.` is a blank side.
    #[test]
    fn copies_on_two_sided_sheets() {
        let order = |pages: &[usize], copies, collate| {
            let order = |sides| {
                print_sequence(pages, copies, collate, sides)
                    .into_iter()
                    .map(|p| p.map_or(".".to_owned(), |p| p.to_string()))
                    .collect::<String>()
            };
            // The edge does not matter.
            assert_eq!(order(Sides::LongEdge), order(Sides::ShortEdge));
            order(Sides::LongEdge)
        };
        assert_eq!(order(&[1, 2, 3], 3, true), "123.123.123");
        assert_eq!(order(&[1, 2, 3, 4], 2, true), "12341234");
        assert_eq!(order(&[1, 2, 3, 4], 2, false), "12123434");
        assert_eq!(order(&[1, 2, 3], 3, false), "1212123.3.3");
        for collate in [true, false] {
            assert_eq!(order(&[1], 3, collate), "1.1.1");
            assert_eq!(order(&[1], 1, collate), "1");
            // One copy is never padded.
            assert_eq!(order(&[1, 2, 3], 1, collate), "123");
            assert_eq!(order(&[], 3, collate), "");
        }
        // A selection in its own order, with a page twice.
        assert_eq!(order(&[7, 2, 2], 2, true), "722.722");
        assert_eq!(order(&[7, 2, 2], 2, false), "72722.2");
    }

    /// A4 at 600 dpi with 0.17 inch unprintable margins (a typical laser printer).
    fn a4() -> Paper {
        Paper {
            printable_w: 4800,
            printable_h: 6800,
            physical_w: 4961,
            physical_h: 7016,
            offset_x: 80,
            offset_y: 108,
            dpi_x: 600,
            dpi_y: 600,
        }
    }

    #[test]
    fn fit_fills_the_printable_area_and_is_centred() {
        // An A4 page (595 x 842 pt) is 4958 x 7017 px at 100 %: the width limits it.
        let p = place_page(595.0, 842.0, &a4(), Scaling::Fit, true);
        assert!(!p.rotated);
        assert_eq!(p.w, 4800);
        assert!(p.h < 6800 && p.h > 6780);
        assert_eq!(p.x, 0);
        assert_eq!(p.y, (6800 - p.h) / 2);
        // A tall narrow page is limited by the height instead.
        let tall = place_page(300.0, 842.0, &a4(), Scaling::Fit, true);
        assert_eq!(tall.h, 6800);
        assert_eq!(tall.x, (4800 - tall.w) / 2);
    }

    #[test]
    fn fit_enlarges_a_small_page_shrink_does_not() {
        let fit = place_page(200.0, 300.0, &a4(), Scaling::Fit, true);
        assert!(fit.w > 1667 && fit.h > 2500);
        let shrink = place_page(200.0, 300.0, &a4(), Scaling::Shrink, true);
        assert_eq!((shrink.w, shrink.h), (1667, 2500));
        // A page larger than the paper is shrunk by both.
        let big = place_page(1190.0, 1684.0, &a4(), Scaling::Shrink, true);
        assert_eq!(big.w, 4800);
    }

    #[test]
    fn actual_size_is_centred_on_the_sheet() {
        // A4 at 100 %: 4960 x 7015 px, i.e. the sheet; its origin is the corner of the sheet, so
        // relative to the printable area it starts at minus the unprintable margin.
        let p = place_page(595.0, 842.0, &a4(), Scaling::Actual, true);
        assert_eq!((p.w, p.h), (4958, 7017));
        assert_eq!(p.x, (4961 - 4958) / 2 - 80);
        assert_eq!(p.y, (7016 - 7017) / 2 - 108);
    }

    #[test]
    fn landscape_page_is_turned_on_portrait_paper() {
        let p = place_page(842.0, 595.0, &a4(), Scaling::Fit, true);
        assert!(p.rotated);
        assert_eq!(p.w, 4800);
        let off = place_page(842.0, 595.0, &a4(), Scaling::Fit, false);
        assert!(!off.rotated);
        assert_eq!(off.w, 4800);
        assert!(off.h < 3400);
        // The other way round, and a square page is never turned.
        let mut land = a4();
        std::mem::swap(&mut land.physical_w, &mut land.physical_h);
        assert!(place_page(595.0, 842.0, &land, Scaling::Fit, true).rotated);
        assert!(!place_page(500.0, 500.0, &a4(), Scaling::Fit, true).rotated);
    }
}
