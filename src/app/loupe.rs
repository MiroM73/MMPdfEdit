//! The loupe (#115): a small window that shows the area around the pointer magnified while the
//! pointer is over the pages. It is drawn from the tiles the view has already rendered (scaled up,
//! so they are blurry at a high magnification), and over them a sharp picture (#161): once the
//! pointer has rested for a moment, the PDF worker renders one tile around it at the magnified
//! zoom (low priority, one request at a time, marked with `LOUPE_REVISION` so that the viewer
//! ignores it). One picture is kept; it is drawn while it belongs to what the loupe shows (document,
//! page, content revision, size, display scale, turn, dark mode) and replaced when the pointer
//! leaves it. The loupe repaints with the main window, which repaints when the pointer moves, and
//! once more when the pointer is expected to have rested. A tool window like the others
//! (`native_window.rs`), its position and size are in `Config::loupe_window`.

use crate::app::document::DocView;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::pageview::PageTransform;
use crate::pdf::service::{CancelToken, PdfService, Priority};
use crate::pdf::{RenderSpec, Tile};
use crate::view;
use std::time::Instant;

/// Marks the renders of the loupe (like `SNAPSHOT_REVISION`, which is `u32::MAX - 4`).
pub(in crate::app) const LOUPE_REVISION: u32 = u32::MAX - 5;
/// How long the pointer rests on a place before the sharp picture is asked for.
const REST: Duration = Duration::from_millis(150);
/// The whole page is never rendered larger than this on a side (the zoom is capped instead).
const MAX_PAGE_SIDE: f32 = 60_000.0;
/// The sharp tile: at most this on a side and this many pixels.
const MAX_TILE_SIDE: f32 = 4096.0;
const MAX_TILE_PIXELS: f32 = 6_000_000.0;

/// The magnifications of the window.
const ZOOMS: [f32; 4] = [2.0, 3.0, 4.0, 6.0];

pub(in crate::app) struct LoupeState {
    pub(in crate::app) win: ToolWindow,
    sharp: Sharp,
}

impl Default for LoupeState {
    fn default() -> Self {
        Self {
            win: ToolWindow::new("loupe"),
            sharp: Sharp::default(),
        }
    }
}

impl LoupeState {
    pub(in crate::app) fn is_open(&self) -> bool {
        self.win.is_open()
    }
}

/// What a sharp picture belongs to: when any of it differs, the picture is of something else.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Key {
    doc: DocId,
    page: usize,
    /// The real content revision of the page (the render carries `LOUPE_REVISION`).
    revision: u32,
    /// The whole page in pixels at the magnified zoom.
    size: (u32, u32),
    ppp_bits: u32,
    turn: Turn,
    dark: Dark,
}

struct Kept {
    key: Key,
    /// The pixels of the page the picture shows.
    tile: Tile,
    texture: egui::TextureHandle,
}

struct Pending {
    spec: RenderSpec,
    key: Key,
    cancel: CancelToken,
}

/// The sharp picture: the one kept, the request under way, the last one asked for (a failed one is
/// not asked for again) and where the pointer began to rest.
#[derive(Default)]
struct Sharp {
    kept: Option<Kept>,
    pending: Option<Pending>,
    asked: Option<(Key, Tile)>,
    rest: Option<((i32, i32), Instant)>,
}

impl Sharp {
    /// Everything is dropped: the texture is released, a request under way is cancelled.
    fn clear(&mut self) {
        if let Some(p) = self.pending.take() {
            p.cancel.cancel();
        }
        *self = Self::default();
    }

    /// Drops what belongs to another document than `doc`.
    fn keep_only(&mut self, doc: Option<DocId>) {
        let other = |key: &Key| Some(key.doc) != doc;
        if self.kept.as_ref().is_some_and(|k| other(&k.key))
            || self.pending.as_ref().is_some_and(|p| other(&p.key))
        {
            self.clear();
        }
    }
}

/// The size of the whole page in pixels for the sharp render at `zoom` times the main view, or
/// `None` when it would be no larger than the view's own tiles (the zoom is lowered when the page
/// would get larger than `MAX_PAGE_SIDE`).
fn render_size(page: (u32, u32), zoom: f32) -> Option<(u32, u32)> {
    let longer = page.0.max(page.1).max(1) as f32;
    let factor = zoom.min(MAX_PAGE_SIDE / longer);
    if factor.is_nan() || factor <= 1.0 {
        return None;
    }
    let side = |v: u32| (v as f32 * factor).round().max(1.0) as u32;
    Some((side(page.0), side(page.1)))
}

/// The tile to render for the pointer at `centre` of a page of `page` pixels, when the loupe shows
/// `half` pixels to each side of it: a little larger than that (so that small moves need no new
/// one), limited in size, and inside the page.
fn wanted_tile(page: (u32, u32), centre: (f32, f32), half: (f32, f32)) -> Tile {
    let mut w = (half.0 * 3.0).clamp(1.0, MAX_TILE_SIDE.min(page.0 as f32));
    let mut h = (half.1 * 3.0).clamp(1.0, MAX_TILE_SIDE.min(page.1 as f32));
    if w * h > MAX_TILE_PIXELS {
        let k = (MAX_TILE_PIXELS / (w * h)).sqrt();
        (w, h) = ((w * k).max(1.0), (h * k).max(1.0));
    }
    let (w, h) = (
        (w.ceil() as u32).clamp(1, page.0.max(1)),
        (h.ceil() as u32).clamp(1, page.1.max(1)),
    );
    let place = |c: f32, len: u32, all: u32| {
        ((c - len as f32 / 2.0).round().max(0.0) as u32).min(all - len)
    };
    Tile {
        x: place(centre.0, w, page.0.max(1)),
        y: place(centre.1, h, page.1.max(1)),
        w,
        h,
    }
}

/// Whether `tile` holds everything of the page the loupe shows (`half` pixels to each side of
/// `centre`).
fn covers(tile: Tile, page: (u32, u32), centre: (f32, f32), half: (f32, f32)) -> bool {
    let inside = |c: f32, half: f32, from: u32, len: u32, all: u32| {
        (c - half).max(0.0) >= from as f32 - 0.5
            && (c + half).min(all as f32) <= (from + len) as f32 + 0.5
    };
    inside(centre.0, half.0, tile.x, tile.w, page.0)
        && inside(centre.1, half.1, tile.y, tile.h, page.1)
}

/// Whether the kept picture is good for what the loupe shows now: of the same thing, and either
/// holding the whole area or the very tile that would be asked for.
fn fits(
    kept: Option<(&Key, Tile)>,
    key: &Key,
    wanted: Tile,
    centre: (f32, f32),
    half: (f32, f32),
) -> bool {
    kept.is_some_and(|(k, tile)| {
        k == key && (tile == wanted || covers(tile, key.size, centre, half))
    })
}

impl App {
    /// View → Loupe.
    pub(in crate::app) fn toggle_loupe(&mut self) {
        if self.loupe.win.is_open() {
            self.loupe.win.close();
            self.loupe.sharp.clear();
        } else {
            self.loupe.win.open();
        }
    }

    pub(in crate::app) fn loupe_window(&mut self, ctx: &egui::Context) {
        if !self.loupe.win.is_open() {
            // Closed with its title bar: the picture goes with it.
            self.loupe.sharp.clear();
            return;
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("loupe.title"),
            default_size: [320.0, 360.0],
            min_size: [160.0, 180.0],
            on_top: false,
        };
        // Inside the window the context reports the pixels per point of that window.
        // The main window it magnifies may be on another monitor than the root.
        let ppp = ctx.input_for(self.win.id.viewport(), |i| i.pixels_per_point());
        let mut window = std::mem::replace(&mut self.loupe.win, ToolWindow::new("loupe"));
        let mut state = std::mem::take(&mut self.cfg.loupe_window);
        let before = state.clone();
        let mut zoom = self.cfg.loupe_zoom;
        let dark = self.active_tab().map_or(Dark::Off, |t| t.dark);
        let turn = self.view_turn();
        let doc = self.win.doc_mut(&mut self.tabs);
        let sharp = &mut self.loupe.sharp;
        sharp.keep_only(doc.as_ref().map(|d| d.id));
        let pdf = &self.pdf;
        window.show(ctx, native, &spec, &mut state, |ui| {
            ui.horizontal(|ui| {
                ui.label(t!("loupe.zoom"));
                for z in ZOOMS {
                    ui.selectable_value(&mut zoom, z, format!("{z}×"));
                }
            });
            let (response, painter) =
                ui.allocate_painter(ui.available_size(), egui::Sense::hover());
            painter.rect_filled(response.rect, 0.0, egui::Color32::from_gray(90));
            // The half hovered last, whichever has the focus; its zoom counts (#165).
            let seen = doc.as_ref().and_then(|d| d.hovered_place());
            match (doc, seen) {
                (Some(doc), Some(seen)) => {
                    paint(
                        &painter,
                        response.rect,
                        doc,
                        seen,
                        (zoom, ppp, dark, turn),
                        (sharp, pdf, ui.ctx()),
                    );
                }
                _ => {
                    painter.text(
                        response.rect.center(),
                        egui::Align2::CENTER_CENTER,
                        t!("loupe.hint"),
                        egui::FontId::proportional(14.0),
                        egui::Color32::WHITE,
                    );
                }
            }
            // The cross of the pointer.
            let c = response.rect.center();
            let stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(230, 50, 50));
            painter.line_segment([c - egui::vec2(6.0, 0.0), c + egui::vec2(6.0, 0.0)], stroke);
            painter.line_segment([c - egui::vec2(0.0, 6.0), c + egui::vec2(0.0, 6.0)], stroke);
        });
        self.loupe.win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.loupe_window = state;
        if zoom != self.cfg.loupe_zoom {
            self.cfg.loupe_zoom = zoom;
            self.cfg_dirty = true;
        }
    }
}

/// Draws the cached tiles of the page under the pointer into `area`, magnified `zoom` times
/// (relative to the main view), with the pointer in the middle. `ppp` is the main window's.
fn paint(
    painter: &egui::Painter,
    area: egui::Rect,
    doc: &mut DocView,
    (at, percent): (crate::tools::PagePos, f32),
    (zoom, ppp, dark, turn): (f32, f32, Dark, Turn),
    (sharp, pdf, ctx): (&mut Sharp, &PdfService, &egui::Context),
) {
    let Some(upright) = doc.pages.get(at.page).copied() else {
        return;
    };
    // The page as the view shows it (turned, #113): the tiles are of the turned page.
    let size = turn.turned(upright);
    let (pw, ph) = view::page_pixels(size, percent, ppp);
    // The page in the loupe's logical pixels: its size and where its top left lies.
    let page_size = egui::vec2(pw as f32, ph as f32) / ppp * zoom;
    let seen = PageTransform::new(upright, turn, 1.0, egui::Pos2::ZERO).to_screen(at.x, at.y);
    let pointer = egui::vec2(seen.x / size.width.max(1.0), seen.y / size.height.max(1.0));
    let origin = area.center() - egui::vec2(pointer.x * page_size.x, pointer.y * page_size.y);
    let painter = painter.with_clip_rect(area);
    painter.rect_filled(
        egui::Rect::from_min_size(origin, page_size),
        0.0,
        if dark.is_on() {
            egui::Color32::BLACK
        } else {
            egui::Color32::WHITE
        },
    );
    let revision = doc.revision(at.page);
    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    let dest = |tile: crate::pdf::Tile, width: u32, height: u32| {
        let f = view::tile_fractions(tile, width, height);
        egui::Rect::from_min_max(
            origin + egui::vec2(f.min.x * page_size.x, f.min.y * page_size.y),
            origin + egui::vec2(f.max.x * page_size.x, f.max.y * page_size.y),
        )
    };
    // Tiles of other zooms first (they stand in where the right ones are missing).
    let stand_ins = view::placeholders(
        doc.tiles.keys(),
        doc.id,
        at.page,
        dark,
        (pw, ph),
        revision,
        turn,
    );
    for old in stand_ins {
        let rect = dest(old.tile, old.width, old.height);
        if rect.intersects(area)
            && let Some(texture) = doc.tiles.get(&old)
        {
            painter.image(texture.id(), rect, uv, egui::Color32::WHITE);
        }
    }
    // The tiles of the zoom shown, those around the pointer.
    let half = area.size() / 2.0 / zoom * ppp;
    let (cx, cy) = (pointer.x * pw as f32, pointer.y * ph as f32);
    for tile in view::tiles_in(pw, ph, cx - half.x, cy - half.y, cx + half.x, cy + half.y) {
        let spec = crate::pdf::RenderSpec {
            doc: doc.id,
            page: at.page,
            width: pw,
            height: ph,
            tile,
            dark,
            revision,
            turn,
        };
        if let Some(texture) = doc.tiles.get(&spec) {
            painter.image(texture.id(), dest(tile, pw, ph), uv, egui::Color32::WHITE);
        }
    }
    // The sharp picture over them.
    let loupe_ppp = ctx.pixels_per_point();
    let place = Place {
        doc: doc.id,
        page: at.page,
        revision,
        pixels: (pw, ph),
        pointer,
        // The loupe may be a window of its own on another display: its own scale counts.
        ppp: loupe_ppp,
        dark,
        turn,
    };
    sharp_layer(
        &painter,
        area,
        origin,
        page_size,
        // Render pixels per pixel of the main view: one per physical pixel of the loupe.
        zoom * loupe_ppp / ppp,
        &place,
        sharp,
        pdf,
        ctx,
    );
}

/// What the sharp picture is for: the page under the pointer as the loupe shows it.
struct Place {
    doc: DocId,
    page: usize,
    revision: u32,
    /// The page at the zoom of the main view.
    pixels: (u32, u32),
    /// The pointer on the (turned) page as fractions of its size.
    pointer: egui::Vec2,
    ppp: f32,
    dark: Dark,
    turn: Turn,
}

/// Draws the kept sharp picture where it belongs and asks for a better one when there is none that
/// fits (after the pointer has rested).
#[allow(clippy::too_many_arguments)] // the painting context and the state, kept apart
fn sharp_layer(
    painter: &egui::Painter,
    area: egui::Rect,
    origin: egui::Pos2,
    page_size: egui::Vec2,
    zoom: f32,
    place: &Place,
    sharp: &mut Sharp,
    pdf: &PdfService,
    ctx: &egui::Context,
) {
    let Some(size) = render_size(place.pixels, zoom) else {
        sharp.clear();
        return;
    };
    let key = Key {
        doc: place.doc,
        page: place.page,
        revision: place.revision,
        size,
        ppp_bits: place.ppp.to_bits(),
        turn: place.turn,
        dark: place.dark,
    };
    // A picture or a request of something else is of no use any more.
    if sharp.kept.as_ref().is_some_and(|k| k.key != key) {
        sharp.kept = None;
        // Back at the same spot it has to be asked for again.
        sharp.asked = None;
    }
    if sharp.pending.as_ref().is_some_and(|p| p.key != key)
        && let Some(p) = sharp.pending.take()
    {
        p.cancel.cancel();
        sharp.asked = None;
    }
    // The area in the pixels of the render, around the pointer.
    let centre = (
        place.pointer.x * size.0 as f32,
        place.pointer.y * size.1 as f32,
    );
    let per_logical = size.0 as f32 / page_size.x.max(1.0);
    let half = (
        area.width() / 2.0 * per_logical,
        area.height() / 2.0 * per_logical,
    );
    if let Some(kept) = &sharp.kept {
        let f = view::tile_fractions(kept.tile, size.0, size.1);
        let rect = egui::Rect::from_min_max(
            origin + egui::vec2(f.min.x * page_size.x, f.min.y * page_size.y),
            origin + egui::vec2(f.max.x * page_size.x, f.max.y * page_size.y),
        );
        if rect.intersects(area) {
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            painter.image(kept.texture.id(), rect, uv, egui::Color32::WHITE);
        }
    }
    let wanted = wanted_tile(size, centre, half);
    let kept = sharp.kept.as_ref().map(|k| (&k.key, k.tile));
    if fits(kept, &key, wanted, centre, half)
        || sharp.pending.is_some()
        || sharp.asked == Some((key, wanted))
    {
        sharp.rest = None;
        return;
    }
    // Ask only when the pointer has rested on the place.
    let spot = (
        (place.pointer.x * place.pixels.0 as f32).round() as i32,
        (place.pointer.y * place.pixels.1 as f32).round() as i32,
    );
    let since = match sharp.rest {
        Some((at, since)) if at == spot => since,
        _ => {
            let now = Instant::now();
            sharp.rest = Some((spot, now));
            now
        }
    };
    let waited = since.elapsed();
    if waited < REST {
        // The main window repaints the loupe: it is drawn inside its frame.
        ctx.request_repaint_after_for(REST - waited, egui::ViewportId::ROOT);
        return;
    }
    let spec = RenderSpec {
        doc: key.doc,
        page: key.page,
        width: size.0,
        height: size.1,
        tile: wanted,
        dark: key.dark,
        revision: LOUPE_REVISION,
        turn: key.turn,
    };
    let cancel = pdf.render(spec, Priority::Low);
    sharp.pending = Some(Pending { spec, key, cancel });
    sharp.asked = Some((key, wanted));
    sharp.rest = None;
}

impl App {
    /// The sharp render of the loupe arrived (routed by `LOUPE_REVISION`). A failure only leaves
    /// the blurry picture; an answer for something else than what is asked for now is dropped.
    pub(in crate::app) fn loupe_tile(
        &mut self,
        ctx: &egui::Context,
        spec: RenderSpec,
        result: Result<crate::pdf::Bitmap, PdfError>,
    ) {
        let Some(pending) = self.loupe.sharp.pending.take_if(|p| p.spec == spec) else {
            return;
        };
        let Ok(bitmap) = result else { return };
        // The page changed meanwhile: the picture is of the old content.
        let current = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .find(|d| d.id == spec.doc)
            .map(|d| d.revision(spec.page));
        if current != Some(pending.key.revision) {
            return;
        }
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [bitmap.width as usize, bitmap.height as usize],
            &bitmap.rgba,
        );
        let texture = ctx.load_texture("loupe", image, egui::TextureOptions::LINEAR);
        self.loupe.sharp.kept = Some(Kept {
            key: pending.key,
            tile: spec.tile,
            texture,
        });
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sharp_render_is_the_page_at_the_magnified_zoom() {
        assert_eq!(render_size((800, 1000), 4.0), Some((3200, 4000)));
        // Nothing to gain at 1 x.
        assert_eq!(render_size((800, 1000), 1.0), None);
    }

    #[test]
    fn a_huge_page_has_its_zoom_lowered_or_none() {
        // 9000 x 12000 pixels at 6 x would be 72000: lowered to 60000 on the long side.
        let (w, h) = render_size((9000, 12000), 6.0).unwrap();
        assert_eq!(h, 60_000);
        assert_eq!(w, 45_000);
        // Already as large as allowed: the view's own tiles are as sharp.
        assert_eq!(render_size((50_000, 70_000), 6.0), None);
    }

    #[test]
    fn the_tile_is_around_the_pointer_inside_the_page_and_bounded() {
        let page = (4000, 6000);
        let t = wanted_tile(page, (2000.0, 3000.0), (150.0, 180.0));
        assert_eq!((t.w, t.h), (450, 540));
        assert_eq!((t.x, t.y), (1775, 2730));
        // At the corner it is moved into the page.
        let t = wanted_tile(page, (10.0, 5990.0), (150.0, 180.0));
        assert_eq!((t.x, t.y), (0, 6000 - 540));
        // A large loupe is limited.
        let t = wanted_tile((100_000, 100_000), (50_000.0, 50_000.0), (4000.0, 4000.0));
        assert!(t.w <= 4096 && t.h <= 4096);
        assert!(t.w as f32 * t.h as f32 <= MAX_TILE_PIXELS + 4096.0 * 2.0);
        // A page smaller than the tile gives the page.
        let t = wanted_tile((200, 300), (100.0, 100.0), (150.0, 180.0));
        assert_eq!(
            t,
            Tile {
                x: 0,
                y: 0,
                w: 200,
                h: 300
            }
        );
    }

    fn key(size: (u32, u32)) -> Key {
        Key {
            doc: DocId::default(),
            page: 0,
            revision: 3,
            size,
            ppp_bits: 1.0f32.to_bits(),
            turn: Turn::R0,
            dark: Dark::Off,
        }
    }

    #[test]
    fn a_kept_picture_fits_while_it_holds_the_area() {
        let size = (4000, 6000);
        let (centre, half) = ((2000.0, 3000.0), (150.0, 180.0));
        let wanted = wanted_tile(size, centre, half);
        let k = key(size);
        assert!(fits(Some((&k, wanted)), &k, wanted, centre, half));
        // A small move: the area is still inside the tile, nothing new is asked for.
        let moved = (2060.0, 3050.0);
        let next = wanted_tile(size, moved, half);
        assert_ne!(next, wanted);
        assert!(fits(Some((&k, wanted)), &k, next, moved, half));
        // A large one is not.
        let far = (2400.0, 3000.0);
        assert!(!fits(
            Some((&k, wanted)),
            &k,
            wanted_tile(size, far, half),
            far,
            half
        ));
        // Nothing kept.
        assert!(!fits(None, &k, wanted, centre, half));
    }

    #[test]
    fn a_picture_of_something_else_does_not_fit() {
        let size = (4000, 6000);
        let (centre, half) = ((2000.0, 3000.0), (150.0, 180.0));
        let wanted = wanted_tile(size, centre, half);
        let k = key(size);
        let others = [
            Key { revision: 4, ..k },
            Key { page: 1, ..k },
            Key {
                size: (3000, 4500),
                ..k
            },
            Key {
                turn: Turn::R90,
                ..k
            },
            Key {
                dark: Dark::KeepImages,
                ..k
            },
            Key {
                ppp_bits: 2.0f32.to_bits(),
                ..k
            },
        ];
        for other in others {
            assert!(!fits(Some((&other, wanted)), &k, wanted, centre, half));
        }
    }

    #[test]
    fn the_tile_that_cannot_hold_the_area_is_not_asked_for_again() {
        // A loupe larger than the tile limit: the area is never covered, but the picture of the
        // very tile that is wanted is good enough.
        let size = (100_000, 100_000);
        let (centre, half) = ((50_000.0, 50_000.0), (4000.0, 4000.0));
        let wanted = wanted_tile(size, centre, half);
        let k = key(size);
        assert!(!covers(wanted, size, centre, half));
        assert!(fits(Some((&k, wanted)), &k, wanted, centre, half));
    }
}
