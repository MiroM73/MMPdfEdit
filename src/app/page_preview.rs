//! A preview of pages in a window (#252): one page picture at a time out of a list of pages, with
//! arrows and a click on the left or right half of the picture to go to the previous or next one.
//!
//! It knows no tab and no `DocView`: the caller names the document, the pages and what a page looks
//! like (`PreviewSource`), so a file that is only in memory can be previewed too. A frame goes:
//! `ui` draws and notes which pictures are wanted, `ask` requests one of them, and the answer comes
//! back through `is_waiting_for` and `accept` (`App::page_previews`).
//!
//! The fetching of the pictures is [`Pictures`], which the preview of whole sheets in the Print
//! window uses too (#260).

use std::collections::HashSet;

use crate::app::viewer::paint_texture;
use crate::app::*;
use crate::pdf::service::CancelToken;
use crate::pdf::{Bitmap, PageSize, RenderSpec};
use crate::tilecache::TileCache;

/// The longer side of a picture is a multiple of this (pixels): a resize does not render anew at
/// every pixel.
const STEP: f32 = 64.0;
pub(in crate::app) const MAX_SIDE: f32 = 1024.0;
/// The shown page and both neighbours fit even at `MAX_SIDE` squared, so they never push each
/// other out (and be rendered for ever).
const BUDGET: usize = 16 * 1024 * 1024;

/// What is previewed, given anew every frame.
pub(in crate::app) struct PreviewSource<'a> {
    pub doc: DocId,
    /// 0-based, in the order they are gone through; a page may be there more than once.
    pub pages: &'a [usize],
    pub size: &'a dyn Fn(usize) -> PageSize,
    /// `DocView::revision`; 0 for a document that never changes.
    pub revision: &'a dyn Fn(usize) -> u32,
}

/// The pictures of pages of a preview: a cache, one request at a time, and the pictures the last
/// frame wanted.
pub(in crate::app) struct Pictures {
    cache: TileCache<RenderSpec, egui::TextureHandle>,
    pending: Option<(RenderSpec, CancelToken)>,
    /// Pages (with their revision) that could not be rendered: no new tries.
    failed: HashSet<(usize, u32)>,
    /// The pictures the last frame asked for, the most wanted first. All of them have to fit the
    /// budget together, or they would push each other out and be rendered for ever.
    wanted: Vec<RenderSpec>,
}

impl Default for Pictures {
    fn default() -> Self {
        Self {
            cache: TileCache::new(BUDGET),
            pending: None,
            failed: HashSet::new(),
            wanted: Vec::new(),
        }
    }
}

impl Pictures {
    /// A new frame: what it wants follows with `want`.
    pub fn clear_wanted(&mut self) {
        self.wanted.clear();
    }

    pub fn want(&mut self, spec: RenderSpec) {
        if !self.wanted.contains(&spec) {
            self.wanted.push(spec);
        }
    }

    /// The picture of `spec`, marked as used.
    pub fn get(&mut self, spec: &RenderSpec) -> Option<&egui::TextureHandle> {
        self.cache.get(spec)
    }

    /// Another picture of the same page, to stand in while `spec` is rendered.
    pub fn stand_in(&self, spec: &RenderSpec) -> Option<RenderSpec> {
        let same = |s: &&RenderSpec| (s.page, s.revision) == (spec.page, spec.revision);
        self.cache.keys().find(same).copied()
    }

    pub fn has_failed(&self, spec: &RenderSpec) -> bool {
        self.failed.contains(&(spec.page, spec.revision))
    }

    /// Requests the next picture wanted, one at a time; `send` is `PdfService::thumbnail`.
    pub fn ask(&mut self, send: impl FnOnce(RenderSpec) -> CancelToken) {
        if let Some((spec, token)) = &self.pending
            && !self.wanted.contains(spec)
        {
            token.cancel();
            self.pending = None;
        }
        if self.pending.is_some() {
            return;
        }
        let (cache, failed) = (&mut self.cache, &self.failed);
        let next = self.wanted.iter().find(|s| {
            // `get`, not `contains`: what is still wanted counts as used.
            !failed.contains(&(s.page, s.revision)) && cache.get(s).is_none()
        });
        if let Some(&spec) = next {
            self.pending = Some((spec, send(spec)));
        }
    }

    /// Whether the answer for `spec` belongs to this preview.
    pub fn is_waiting_for(&self, spec: &RenderSpec) -> bool {
        self.pending.as_ref().is_some_and(|(s, _)| s == spec)
    }

    /// Takes the answer waited for; a failure only marks the page.
    pub fn accept(
        &mut self,
        ctx: &egui::Context,
        spec: RenderSpec,
        result: Result<Bitmap, PdfError>,
    ) {
        if !self.is_waiting_for(&spec) {
            return;
        }
        self.pending = None;
        let Ok(bmp) = result else {
            self.failed.insert((spec.page, spec.revision));
            return;
        };
        let size = [bmp.width as usize, bmp.height as usize];
        let image = egui::ColorImage::from_rgba_unmultiplied(size, &bmp.rgba);
        let name = format!("page preview {} {} {}", spec.doc, spec.page, spec.width);
        let texture = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
        self.cache.insert(spec, texture, bmp.rgba.len());
    }

    /// Cancels the request and frees the pictures.
    pub fn release(&mut self) {
        if let Some((_, token)) = self.pending.take() {
            token.cancel();
        }
        self.cache.retain(|_| false);
        self.failed.clear();
        self.wanted.clear();
    }

    #[cfg(test)]
    pub fn waiting(&self) -> Option<&(RenderSpec, CancelToken)> {
        self.pending.as_ref()
    }

    #[cfg(test)]
    pub fn wanted(&self) -> &[RenderSpec] {
        &self.wanted
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.cache.len()
    }
}

/// The longer side of a picture may be at most this when `pictures` of them are shown at once, so
/// that they fit the budget together.
pub(in crate::app) fn side_limit(pictures: usize) -> f32 {
    let fits = (BUDGET as f32 / 4.0 / pictures.max(1) as f32).sqrt();
    ((fits / STEP).floor() * STEP).clamp(STEP, MAX_SIDE)
}

#[derive(Default)]
pub(in crate::app) struct PagePreview {
    doc: Option<DocId>,
    pages: Vec<usize>,
    /// The position in `pages`, and the page there (kept while the list is empty).
    at: usize,
    page: Option<usize>,
    pictures: Pictures,
    /// The last picture painted: it stands in while the same page is rendered at another size.
    painted: Option<RenderSpec>,
    ready: bool,
}

impl Drop for PagePreview {
    fn drop(&mut self) {
        self.release();
    }
}

/// The position for a new list of pages (not empty): where it was when the same page is still
/// there, else at that page wherever it is, else as near as the list allows.
fn kept(pages: &[usize], at: usize, page: Option<usize>) -> usize {
    if page.is_some() && pages.get(at).copied() == page {
        return at;
    }
    let found = page.and_then(|page| pages.iter().position(|&p| p == page));
    found.unwrap_or_else(|| at.min(pages.len().saturating_sub(1)))
}

/// The request for the picture of a page shown in a space of `space` pixels, its longer side at
/// most `limit`.
pub(in crate::app) fn picture_spec(
    doc: DocId,
    page: usize,
    size: PageSize,
    space: egui::Vec2,
    revision: u32,
    limit: f32,
) -> RenderSpec {
    let (w, h) = (size.width.max(1.0), size.height.max(1.0));
    let side = w.max(h) * (space.x / w).min(space.y / h);
    let side = ((side / STEP).ceil() * STEP).clamp(STEP, limit);
    crate::previews::spec_in([side, side], doc, page, size, Dark::Off, revision)
}

impl PagePreview {
    /// Pictures of another document are no use.
    fn follow_doc(&mut self, doc: DocId) {
        if self.doc != Some(doc) {
            self.release();
            self.doc = Some(doc);
            (self.at, self.page) = (0, None);
            self.pages.clear();
        }
    }

    /// The pictures, for a preview that draws `doc` in its own way (the sheets of the Print
    /// window): it then calls `clear_wanted` and `want`, and the rest goes as for this one.
    pub fn pictures_of(&mut self, doc: DocId) -> &mut Pictures {
        self.follow_doc(doc);
        self.ready = false;
        &mut self.pictures
    }

    /// Takes the list of the frame.
    fn follow(&mut self, doc: DocId, pages: &[usize]) {
        self.follow_doc(doc);
        if self.pages != pages {
            self.pages = pages.to_vec();
            if !pages.is_empty() {
                self.at = kept(pages, self.at, self.page);
                self.page = Some(pages[self.at]);
            }
        }
    }

    /// The next list starts at its first page.
    pub fn rewind(&mut self) {
        (self.at, self.page) = (0, None);
        // Also the same list as before is then taken anew.
        self.pages.clear();
    }

    /// One page back or forth; the ends are not wrapped.
    fn step(&mut self, forward: bool) {
        let to = if forward {
            Some(self.at + 1).filter(|&to| to < self.pages.len())
        } else {
            self.at.checked_sub(1)
        };
        if let Some(to) = to {
            self.at = to;
            self.page = self.pages.get(to).copied();
        }
    }

    /// The page shown (0-based), `None` for an empty list.
    pub fn page(&self) -> Option<usize> {
        self.page.filter(|_| !self.pages.is_empty())
    }

    /// The last frame showed the picture of the page (or that it has none).
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// Fills the rest of `ui`. Call `ask` afterwards.
    pub fn ui(&mut self, ui: &mut egui::Ui, source: &PreviewSource) {
        self.follow(source.doc, source.pages);
        self.pictures.clear_wanted();
        self.ready = false;
        if self.pages.is_empty() {
            self.ready = true;
            ui.centered_and_justified(|ui| ui.weak(t!("preview.empty")));
            return;
        }
        // The arrows first, so the picture is of the page they went to.
        egui::Panel::bottom(ui.scope_id().with("page_preview"))
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| self.arrows(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.picture(ui, source));
    }

    fn text(&self) -> String {
        let page = self.page.unwrap_or(0) + 1;
        let count = self.pages.len();
        t!("preview.page", page = page, at = self.at + 1, count = count)
    }

    fn arrows(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if arrow(ui, "prev_tab", "preview.prev", self.at > 0) {
                self.step(false);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let more = self.at + 1 < self.pages.len();
                if arrow(ui, "next_tab", "preview.next", more) {
                    self.step(true);
                }
                ui.centered_and_justified(|ui| ui.label(self.text()));
            });
        });
    }

    fn picture(&mut self, ui: &mut egui::Ui, source: &PreviewSource) {
        let area = ui.available_rect_before_wrap();
        ui.allocate_rect(area, egui::Sense::hover());
        // Where the page at the position goes: as large as fits, in the middle.
        let place = |page: Option<&usize>| {
            let size = (source.size)(page.copied().unwrap_or(0));
            let page = egui::vec2(size.width.max(1.0), size.height.max(1.0));
            let scale = (area.width() / page.x).min(area.height() / page.y);
            egui::Rect::from_center_size(area.center(), page * scale)
        };
        let id = ui.scope_id().with("page_picture");
        let picture = place(self.pages.get(self.at));
        let response = ui.interact(picture, id, egui::Sense::click());
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            self.step(pos.x >= picture.center().x);
            // The arrows were drawn for the page before.
            ui.ctx().request_repaint();
        }
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, self.text()));
        let pixels = area.size() * ui.ctx().pixels_per_point();
        let spec_of = |page: usize| {
            let (size, revision) = ((source.size)(page), (source.revision)(page));
            picture_spec(source.doc, page, size, pixels, revision, MAX_SIDE)
        };
        let at = self.at;
        let near = [Some(at), Some(at + 1), at.checked_sub(1)];
        for page in near.into_iter().flatten().filter_map(|i| self.pages.get(i)) {
            let spec = spec_of(*page);
            self.pictures.want(spec);
        }
        let Some(&spec) = self.pictures.wanted.first() else {
            return;
        };
        let dest = place(Some(&spec.page));
        let paper = egui::Color32::WHITE;
        ui.painter().rect_filled(dest, 0.0, paper);
        if self.pictures.get(&spec).is_some() {
            self.painted = Some(spec);
            self.ready = true;
        }
        let same = |s: &RenderSpec| (s.page, s.revision) == (spec.page, spec.revision);
        if let Some(painted) = self.painted.filter(same)
            && let Some(texture) = self.pictures.get(&painted)
        {
            paint_texture(ui, texture, dest);
        } else if self.pictures.has_failed(&spec) {
            self.ready = true;
            ui.painter().text(
                dest.center(),
                egui::Align2::CENTER_CENTER,
                t!("preview.failed"),
                egui::TextStyle::Body.resolve(ui.style()),
                egui::Color32::DARK_GRAY,
            );
        }
        let edge = ui.visuals().widgets.noninteractive.bg_stroke;
        ui.painter()
            .rect_stroke(dest, 0.0, edge, egui::StrokeKind::Outside);
    }

    /// Requests the next picture wanted, one at a time; `send` is `PdfService::thumbnail`.
    pub fn ask(&mut self, send: impl FnOnce(RenderSpec) -> CancelToken) {
        self.pictures.ask(send);
    }

    /// Whether the answer for `spec` belongs to this preview.
    pub fn is_waiting_for(&self, spec: &RenderSpec) -> bool {
        self.pictures.is_waiting_for(spec)
    }

    /// Takes the answer waited for; a failure only marks the page.
    pub fn accept(
        &mut self,
        ctx: &egui::Context,
        spec: RenderSpec,
        result: Result<Bitmap, PdfError>,
    ) {
        self.pictures.accept(ctx, spec, result);
    }

    /// The pages of `doc` changed (or an operation on them was refused): the worker drops what was
    /// asked before without an answer, and a page number may mean another page now.
    pub fn forget(&mut self, doc: DocId) {
        if self.doc == Some(doc) {
            self.release();
        }
    }

    /// Cancels the request and frees the pictures; the list and the position stay.
    pub fn release(&mut self) {
        self.pictures.release();
        self.painted = None;
        self.ready = false;
    }

    #[cfg(test)]
    pub fn waiting(&self) -> Option<&(RenderSpec, CancelToken)> {
        self.pictures.waiting()
    }

    #[cfg(test)]
    pub fn wanted(&self) -> &[RenderSpec] {
        self.pictures.wanted()
    }

    #[cfg(test)]
    pub fn pictures(&self) -> usize {
        self.pictures.len()
    }
}

/// An arrow button with a name for screen readers and a tooltip; `true` when clicked.
pub(in crate::app) fn arrow(ui: &mut egui::Ui, icon: &str, key: &str, enabled: bool) -> bool {
    let tint = if enabled {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color().gamma_multiply(0.6)
    };
    let side = uizoom::px(ui.ctx(), 20.0);
    let button = match crate::icons::image(icon, side, tint) {
        Some(image) => egui::Button::image(image),
        None => egui::Button::new(if icon == "prev_tab" { "<" } else { ">" }),
    };
    let response = ui.add_enabled(enabled, button);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, t!(key)));
    response.on_hover_text(t!(key)).clicked()
}

impl App {
    /// Every page preview of the program: they get their answers before the documents do, and are
    /// told when pages change.
    pub(in crate::app) fn page_previews(&mut self) -> [&mut PagePreview; 2] {
        [
            &mut self.delete_dlg.preview,
            &mut self.print_dlg.preview.view,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: PageSize = PageSize {
        width: 595.0,
        height: 842.0,
    };

    #[test]
    fn the_previewed_page_is_kept_when_the_list_changes() {
        assert_eq!(kept(&[4, 5, 6], 1, Some(5)), 1);
        assert_eq!(kept(&[2, 4, 5], 1, Some(5)), 2);
        // Gone: the position, as far as the list goes.
        assert_eq!(kept(&[1, 2], 1, Some(9)), 1);
        assert_eq!(kept(&[1], 3, Some(9)), 0);
        assert_eq!(kept(&[7, 8], 0, None), 0);
    }

    #[test]
    fn the_arrows_stop_at_the_ends_and_go_through_repeated_pages() {
        let mut p = PagePreview::default();
        p.follow(1, &[2, 2, 2]);
        p.step(false);
        assert_eq!((p.at, p.page()), (0, Some(2)));
        p.step(true);
        p.step(true);
        p.step(true);
        assert_eq!(p.at, 2);
        p.follow(1, &[2, 2, 2, 5]);
        assert_eq!(p.at, 2);
    }

    #[test]
    fn an_empty_list_in_between_loses_nothing() {
        let mut p = PagePreview::default();
        p.follow(1, &[0, 1, 2]);
        p.step(true);
        p.follow(1, &[]);
        assert_eq!(p.page(), None);
        p.follow(1, &[1, 2, 3]);
        assert_eq!((p.at, p.page()), (0, Some(1)));
        // Another document starts at its first page.
        p.follow(2, &[0, 1]);
        assert_eq!((p.at, p.page()), (0, Some(0)));
    }

    #[test]
    fn the_picture_fits_the_space_in_steps() {
        let spec = |w, h| picture_spec(1, 0, A4, egui::vec2(w, h), 0, MAX_SIDE);
        let s = spec(300.0, 400.0);
        assert_eq!(s.height, 448);
        assert_eq!(s.width, 317);
        // A few pixels more are the same picture.
        assert_eq!(spec(305.0, 410.0), s);
        assert_eq!(spec(9000.0, 9000.0).height, 1024);
        assert_eq!(spec(0.0, 0.0).height, 64);
        assert!(3 * 4 * (MAX_SIDE * MAX_SIDE) as usize <= BUDGET);
        // Any number of pages of a side fit together.
        for count in 1..=16 {
            let side = side_limit(count) as usize;
            assert!(count * 4 * side * side <= BUDGET, "{count}");
        }
        assert_eq!((side_limit(2), side_limit(16)), (MAX_SIDE, 512.0));
    }

    #[test]
    fn a_click_on_a_half_of_the_picture_goes_back_or_forth() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 500.0));
        let source = PreviewSource {
            doc: 1,
            pages: &[0, 1, 2],
            size: &|_| A4,
            revision: &|_| 0,
        };
        let mut p = PagePreview::default();
        let frame = |p: &mut PagePreview, events| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| p.ui(ui, &source));
            output.drop_without_applying_deltas();
        };
        frame(&mut p, Vec::new());
        let click = |p: &mut PagePreview, x| {
            let pos = egui::pos2(x, 200.0);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(p, vec![egui::Event::PointerMoved(pos), button(true)]);
            frame(p, vec![button(false)]);
            p.at
        };
        assert_eq!(click(&mut p, 300.0), 1);
        assert_eq!(click(&mut p, 300.0), 2);
        assert_eq!(click(&mut p, 300.0), 2, "not wrapped");
        assert_eq!(click(&mut p, 100.0), 1);
        // Beside the picture.
        assert_eq!(click(&mut p, 2.0), 1);
    }

    #[test]
    fn one_request_at_a_time_and_an_unwanted_one_is_cancelled() {
        let spec = |page| picture_spec(1, page, A4, egui::vec2(100.0, 100.0), 0, MAX_SIDE);
        let mut p = PagePreview::default();
        p.pictures.wanted = vec![spec(0), spec(1)];
        let token = CancelToken::default();
        p.ask(|_| token.clone());
        assert!(p.is_waiting_for(&spec(0)));
        p.ask(|_| panic!("one is on the way"));
        p.pictures.wanted = vec![spec(5)];
        p.ask(|_| CancelToken::default());
        assert!(token.is_cancelled() && p.is_waiting_for(&spec(5)));
        // A failed page is not asked for again.
        let ctx = egui::Context::default();
        p.accept(&ctx, spec(5), Err(PdfError::NoSuchTarget));
        p.ask(|_| panic!("failed"));
        assert_eq!(p.waiting().map(|w| w.0), None);
    }
}
