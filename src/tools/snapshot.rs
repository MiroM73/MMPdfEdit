//! The Snapshot tool (#115): drag a rectangle on a page, the picture of that area goes to the
//! clipboard at the chosen resolution. The menu of a right click chooses the resolution and saves
//! the last snapshot as a PNG file. The geometry of a snapshot ([`plan`]) is pure and tested here;
//! the rendering is in `app/snapshot.rs`.

use eframe::egui::{self, CursorIcon, Painter, Stroke};

use crate::editing::DocEdit;
use crate::pdf::Tile;
use crate::pdf::text::{PageText, TextRect};
use crate::t;
use crate::tools::{
    PagePos, PageToScreen, PointerEvent, PointerKind, Tool, ToolAction, ToolContext,
};

/// The smallest rectangle (points) a drag makes.
const SMALLEST: f32 = 4.0;
/// The resolutions of the menu.
pub const DPIS: [u32; 5] = [72, 96, 150, 300, 600];
pub const DEFAULT_DPI: u32 = 150;
/// The most pixels a snapshot has; a higher resolution is lowered to fit.
pub const MAX_PIXELS: u64 = 64_000_000;
/// The most pixels a strip asked from the worker has.
pub const STRIP_PIXELS: u64 = 4_000_000;
/// A page is never rendered larger than this on a side (pixels).
const MAX_SIDE: u64 = 100_000;

/// Where and how a snapshot is rendered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The resolution used (lower than asked when the picture would be too large).
    pub dpi: u32,
    /// The size of the whole page in pixels at that resolution.
    pub page: (u32, u32),
    /// The area of the page in pixels: the size of the picture.
    pub tile: Tile,
    /// The resolution had to be lowered.
    pub lowered: bool,
}

/// The pixels of the area `rect` (points, y down) of a page of `width` x `height` points at `dpi`.
/// The area is cut to the page and rounded outwards to whole pixels. The resolution is lowered
/// while the picture would have more than `max_pixels`. `None` when the area is empty.
pub fn plan(width: f32, height: f32, rect: TextRect, dpi: u32, max_pixels: u64) -> Option<Plan> {
    let x0 = rect.x0.max(0.0).min(width);
    let y0 = rect.y0.max(0.0).min(height);
    let x1 = rect.x1.max(0.0).min(width);
    let y1 = rect.y1.max(0.0).min(height);
    if !(x1 > x0 && y1 > y0) || dpi == 0 {
        return None;
    }
    let mut use_dpi = dpi;
    loop {
        let f = f64::from(use_dpi) / 72.0;
        let side = |points: f32| ((f64::from(points) * f).round().max(1.0)) as u64;
        let (pw, ph) = (side(width), side(height));
        let lo = |v: f32, len: u64| ((f64::from(v) * f).floor().max(0.0) as u64).min(len - 1);
        let hi = |v: f32, len: u64| ((f64::from(v) * f).ceil().max(1.0) as u64).min(len);
        let (tx0, ty0) = (lo(x0, pw), lo(y0, ph));
        let (tx1, ty1) = (hi(x1, pw).max(tx0 + 1), hi(y1, ph).max(ty0 + 1));
        let area = (tx1 - tx0) * (ty1 - ty0);
        if (area > max_pixels || pw > MAX_SIDE || ph > MAX_SIDE) && use_dpi > 1 {
            let ratio = (max_pixels as f64 / area as f64)
                .sqrt()
                .min(MAX_SIDE as f64 / pw.max(ph) as f64)
                .min(0.99);
            use_dpi = ((f64::from(use_dpi) * ratio).floor() as u32).clamp(1, use_dpi - 1);
            continue;
        }
        return Some(Plan {
            dpi: use_dpi,
            page: (pw as u32, ph as u32),
            tile: Tile {
                x: tx0 as u32,
                y: ty0 as u32,
                w: (tx1 - tx0) as u32,
                h: (ty1 - ty0) as u32,
            },
            lowered: use_dpi != dpi,
        });
    }
}

/// The bands (full width, top to bottom) an area is rendered in, none with more than
/// `max_pixels` pixels (a band is at least one row).
pub fn bands(area: Tile, max_pixels: u64) -> Vec<Tile> {
    let rows = (max_pixels / u64::from(area.w.max(1))).clamp(1, u64::from(area.h.max(1))) as u32;
    let mut out = Vec::new();
    let mut y = 0;
    while y < area.h {
        let h = rows.min(area.h - y);
        out.push(Tile {
            x: area.x,
            y: area.y + y,
            w: area.w,
            h,
        });
        y += h;
    }
    out
}

#[derive(Default)]
pub struct SnapshotTool {
    /// Where the drag began and where it is.
    drag: Option<(PagePos, PagePos)>,
    /// A snapshot was drawn: *Save as PNG…* has something to save.
    drawn: bool,
}

impl SnapshotTool {
    fn shown(&self) -> Option<(usize, TextRect)> {
        let (start, now) = self.drag?;
        Some((
            start.page,
            TextRect {
                x0: start.x.min(now.x),
                y0: start.y.min(now.y),
                x1: start.x.max(now.x),
                y1: start.y.max(now.y),
            },
        ))
    }
}

impl Tool for SnapshotTool {
    fn id(&self) -> &'static str {
        "snapshot"
    }

    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Crosshair)
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        match event.kind {
            PointerKind::Press => self.drag = event.at.map(|p| (p, p)),
            PointerKind::Drag => {
                if let (Some((start, now)), Some(p)) = (&mut self.drag, event.at)
                    && p.page == start.page
                {
                    *now = p;
                }
            }
            PointerKind::Release => {
                let shown = self.shown();
                self.drag = None;
                if let Some((page, rect)) = shown
                    && rect.x1 - rect.x0 >= SMALLEST
                    && rect.y1 - rect.y0 >= SMALLEST
                {
                    self.drawn = true;
                    ctx.action = Some(ToolAction::SnapshotDrawn { page, rect });
                }
            }
            PointerKind::Click | PointerKind::DoubleClick => self.drag = None,
        }
    }

    fn has_menu(&self, _ctx: &ToolContext) -> bool {
        true
    }

    fn menu_at(&mut self, _at: PagePos, _ctx: &ToolContext) -> bool {
        true
    }

    fn menu(&mut self, ui: &mut egui::Ui, ctx: &mut ToolContext) -> Option<ToolAction> {
        let mut chosen = None;
        ui.label(t!("snapshot.resolution"));
        for dpi in DPIS {
            let label = t!("snapshot.dpi", dpi = dpi);
            if ui.radio(ctx.snapshot_dpi == dpi, label).clicked() {
                chosen = Some(ToolAction::SnapshotDpi(dpi));
                ui.close();
            }
        }
        ui.separator();
        if ui
            .add_enabled(self.drawn, egui::Button::new(t!("snapshot.save_png")))
            .clicked()
        {
            chosen = Some(ToolAction::SnapshotSave);
            ui.close();
        }
        chosen
    }

    fn paint_overlay(&self, painter: &Painter, to_screen: PageToScreen<'_>, _edit: &DocEdit) {
        let Some((page, rect)) = self.shown() else {
            return;
        };
        let at = |x, y| to_screen(PagePos { page, x, y });
        if let (Some(a), Some(b)) = (at(rect.x0, rect.y0), at(rect.x1, rect.y1)) {
            let r = egui::Rect::from_two_pos(a, b);
            let blue = egui::Color32::from_rgb(40, 110, 230);
            painter.rect_filled(r, 0.0, blue.gamma_multiply(0.12));
            painter.rect_stroke(r, 0.0, Stroke::new(1.5, blue), egui::StrokeKind::Inside);
        }
    }
}

/// The text of the page inside `rect` (upright page points), in reading order with the line
/// breaks Copy gives: a character belongs to it when the centre of its box is inside. Characters
/// without a box (spaces and generated line breaks) belong to it when the characters around them
/// do. Pieces that are not neighbours (another column in between) are joined by a line break when
/// the text had one there, else by a space.
pub fn text_in_rect(text: &PageText, rect: TextRect) -> String {
    let chars = &text.chars;
    let inside = |c: &crate::pdf::text::TextChar| {
        let r = c.rect;
        !r.is_empty() && {
            let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
            cx >= rect.x0 && cx <= rect.x1 && cy >= rect.y0 && cy <= rect.y1
        }
    };
    // Whether the nearest character with a box before / after each one is inside.
    let mut before = vec![false; chars.len()];
    let mut last = false;
    for (i, c) in chars.iter().enumerate() {
        before[i] = last;
        if !c.rect.is_empty() {
            last = inside(c);
        }
    }
    let mut kept = vec![false; chars.len()];
    let mut next = false;
    for (i, c) in chars.iter().enumerate().rev() {
        if c.rect.is_empty() {
            kept[i] = before[i] && next;
        } else {
            next = inside(c);
            kept[i] = next;
        }
    }
    let mut out = String::new();
    let mut run_end: Option<usize> = None;
    let mut i = 0;
    while i < chars.len() {
        if !kept[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && kept[i] {
            i += 1;
        }
        if let Some(end) = run_end {
            let broken = chars[end..start]
                .iter()
                .any(|c| matches!(c.ch, '\r' | '\n'));
            out.push_str(if broken { "\r\n" } else { " " });
        }
        out.push_str(&text.text_between(start, i - 1));
        run_end = Some(i);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> TextRect {
        TextRect { x0, y0, x1, y1 }
    }

    #[test]
    fn the_picture_has_the_size_of_the_area_at_the_resolution() {
        // 72 points at 144 dpi are 144 pixels.
        let p = plan(
            600.0,
            800.0,
            rect(100.0, 100.0, 172.0, 136.0),
            144,
            MAX_PIXELS,
        )
        .unwrap();
        assert_eq!(p.page, (1200, 1600));
        assert_eq!(
            p.tile,
            Tile {
                x: 200,
                y: 200,
                w: 144,
                h: 72
            }
        );
        assert!(!p.lowered);
        assert_eq!(p.dpi, 144);
    }

    #[test]
    fn the_area_is_cut_to_the_page_and_rounded_outwards() {
        let p = plan(
            100.0,
            100.0,
            rect(-20.0, 99.5, 150.0, 300.0),
            72,
            MAX_PIXELS,
        )
        .unwrap();
        assert_eq!(
            p.tile,
            Tile {
                x: 0,
                y: 99,
                w: 100,
                h: 1
            }
        );
        assert!(plan(100.0, 100.0, rect(120.0, 10.0, 150.0, 20.0), 72, MAX_PIXELS).is_none());
        assert!(plan(100.0, 100.0, rect(10.0, 10.0, 10.0, 20.0), 72, MAX_PIXELS).is_none());
        assert!(plan(100.0, 100.0, rect(10.0, 10.0, 20.0, 20.0), 0, MAX_PIXELS).is_none());
    }

    #[test]
    fn a_too_large_picture_lowers_the_resolution() {
        let whole = rect(0.0, 0.0, 600.0, 800.0);
        // The whole page at 600 dpi has 4 000 x 6 667 = 27 Mpx: fine for 64 Mpx, too much for 10 Mpx.
        let ok = plan(600.0, 800.0, whole, 600, MAX_PIXELS).unwrap();
        assert!(!ok.lowered && ok.dpi == 600);
        let low = plan(600.0, 800.0, whole, 600, 10_000_000).unwrap();
        assert!(low.lowered && low.dpi < 600);
        assert!(u64::from(low.tile.w) * u64::from(low.tile.h) <= 10_000_000);
        // A huge page cannot be rendered at all at a high resolution, but a small area can.
        let area = rect(0.0, 0.0, 100.0, 100.0);
        let big = plan(14000.0, 14000.0, area, 600, MAX_PIXELS).unwrap();
        assert!(big.lowered);
        assert!(u64::from(big.page.0) <= MAX_SIDE);
    }

    #[test]
    fn bands_cover_the_area_in_rows() {
        let area = Tile {
            x: 10,
            y: 20,
            w: 1000,
            h: 2500,
        };
        let bands = bands(area, 1_000_000);
        assert!(
            bands
                .iter()
                .all(|b| u64::from(b.w) * u64::from(b.h) <= 1_000_000)
        );
        assert!(bands.iter().all(|b| b.x == 10 && b.w == 1000));
        assert_eq!(bands.first().unwrap().y, 20);
        assert_eq!(bands.iter().map(|b| b.h).sum::<u32>(), 2500);
        for pair in bands.windows(2) {
            assert_eq!(pair[0].y + pair[0].h, pair[1].y);
        }
        // A band is at least one row, however wide.
        let wide = Tile {
            x: 0,
            y: 0,
            w: 5_000_000,
            h: 2,
        };
        assert_eq!(super::bands(wide, 1_000_000).len(), 2);
    }

    fn page(lines: &[&str]) -> PageText {
        use crate::pdf::text::{TextChar, TextDir};
        let mut chars = Vec::new();
        for (row, line) in lines.iter().enumerate() {
            for (i, ch) in line.chars().enumerate() {
                let (x, y) = (i as f32 * 10.0, row as f32 * 20.0);
                let boxed = ch != ' ';
                chars.push(TextChar {
                    ch,
                    rect: if boxed {
                        rect(x, y, x + 10.0, y + 10.0)
                    } else {
                        TextRect::default()
                    },
                    dir: TextDir::Right,
                });
            }
            if row + 1 < lines.len() {
                for ch in ['\r', '\n'] {
                    chars.push(TextChar {
                        ch,
                        rect: TextRect::default(),
                        dir: TextDir::Right,
                    });
                }
            }
        }
        PageText {
            chars,
            ..PageText::default()
        }
    }

    #[test]
    fn the_text_of_the_rectangle_is_read_by_the_centres_of_the_characters() {
        let text = page(&["abc def", "ghi jkl"]);
        // "bc de" of the first line: centres of b..e are inside, a (centre 5) and f are not.
        assert_eq!(text_in_rect(&text, rect(6.0, 0.0, 59.0, 10.0)), "bc de");
        // Two lines, the middle columns.
        assert_eq!(text_in_rect(&text, rect(11.0, 0.0, 29.0, 30.0)), "bc\r\nhi");
        // A tail and a head: the line break stays between them.
        assert_eq!(
            text_in_rect(&text, rect(50.0, 0.0, 100.0, 30.0)),
            "ef\r\nkl"
        );
        // Nothing inside.
        assert_eq!(text_in_rect(&text, rect(200.0, 0.0, 300.0, 30.0)), "");
        assert_eq!(
            text_in_rect(&PageText::default(), rect(0.0, 0.0, 9.0, 9.0)),
            ""
        );
    }
}
