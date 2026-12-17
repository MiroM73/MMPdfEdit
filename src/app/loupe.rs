//! The loupe (#115): a small window that shows the area around the pointer magnified while the
//! pointer is over the pages. It is drawn from the tiles the view has already rendered (scaled up,
//! so it is blurry at a high magnification); it asks for nothing and repaints only with the main
//! window, which repaints when the pointer moves. A tool window like the others
//! (`native_window.rs`), its position and size are in `Config::loupe_window`.

use crate::app::document::DocView;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::pageview::PageTransform;
use crate::view;

/// The magnifications of the window.
const ZOOMS: [f32; 4] = [2.0, 3.0, 4.0, 6.0];

pub(in crate::app) struct LoupeState {
    win: ToolWindow,
}

impl Default for LoupeState {
    fn default() -> Self {
        Self {
            win: ToolWindow::new("loupe"),
        }
    }
}

impl LoupeState {
    pub(in crate::app) fn is_open(&self) -> bool {
        self.win.is_open()
    }
}

impl App {
    /// View → Loupe.
    pub(in crate::app) fn toggle_loupe(&mut self) {
        if self.loupe.win.is_open() {
            self.loupe.win.close();
        } else {
            self.loupe.win.open();
        }
    }

    pub(in crate::app) fn loupe_window(&mut self, ctx: &egui::Context) {
        if !self.loupe.win.is_open() {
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
        let ppp = ctx.pixels_per_point();
        let mut window = std::mem::replace(&mut self.loupe.win, ToolWindow::new("loupe"));
        let mut state = std::mem::take(&mut self.cfg.loupe_window);
        let before = state.clone();
        let mut zoom = self.cfg.loupe_zoom;
        let active = self.active;
        let dark = self.tabs.get(active).map_or(Dark::Off, |t| t.dark);
        let turn = self.view_turn();
        let doc = self.tabs.get_mut(active).and_then(|t| t.doc.as_mut());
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
            match doc {
                Some(doc) if doc.view.hover.is_some() => {
                    paint(&painter, response.rect, doc, zoom, ppp, dark, turn);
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
    zoom: f32,
    ppp: f32,
    dark: Dark,
    turn: Turn,
) {
    let Some(at) = doc.view.hover else { return };
    let Some(upright) = doc.pages.get(at.page).copied() else {
        return;
    };
    // The page as the view shows it (turned, #113): the tiles are of the turned page.
    let size = turn.turned(upright);
    let percent = doc.view.percent;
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
}
