//! The Crop Pages window (Organize → Crop Pages…, #104): margins (typed or dragged on a page), or
//! the white margins of every page found on a picture of it; a preview on the pages of the
//! document. Applying is one `PageOp::SetBox`, one undo step.

use std::collections::{BTreeSet, HashMap};

use crate::app::dialogs::insert::{Failure, message};
use crate::app::document::DocView;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::search::PageOnScreen;
use crate::app::*;
use crate::cropbox::{Margins, Unit, content_rect};
use crate::editing::Phase;
use crate::pdf::edit::{PageId, PageOp, PageState};
use crate::pdf::service::{CancelToken, Priority};
use crate::pdf::text::TextRect;
use crate::pdf::{Bitmap, PdfError, RenderSpec, Tile};
use crate::print::{RangeError, parse_range};

/// Marks the renders that look for white margins (like `EXPORT_REVISION`).
pub(in crate::app) const CROP_REVISION: u32 = u32::MAX - 3;

/// The longer side of the picture white margins are looked for on, in pixels.
const PICTURE: f32 = 800.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Scope {
    #[default]
    Current,
    Selected,
    All,
    Odd,
    Even,
    Range,
}

/// The pages (0-based, sorted) a choice names.
pub(super) fn pages_of(
    scope: Scope,
    range: &str,
    current: usize,
    selected: &BTreeSet<usize>,
    count: usize,
) -> Result<Vec<usize>, RangeError> {
    Ok(match scope {
        Scope::Current => vec![current],
        Scope::Selected if selected.is_empty() => vec![current],
        Scope::Selected => selected.iter().copied().collect(),
        Scope::All => (0..count).collect(),
        // Counted from 1, as they are read.
        Scope::Odd => (0..count).step_by(2).collect(),
        Scope::Even => (1..count).step_by(2).collect(),
        Scope::Range => {
            let mut pages = parse_range(range, count)?;
            pages.sort_unstable();
            pages.dedup();
            pages
        }
    })
}

pub(in crate::app) struct CropDialog {
    doc: Option<DocId>,
    margins: Margins,
    unit: Unit,
    scope: Scope,
    range: String,
    /// Each page is cut to what is on it instead of by the margins.
    white: bool,
    /// Points left around the content of a page.
    padding: f32,
    /// The page the rectangle was drawn on: "this page" means it until another choice is made.
    drawn_on: Option<PageId>,
    /// What was found on the pictures of pages; `None`: the page is white.
    found: HashMap<PageId, Option<TextRect>>,
    /// The picture that is being made.
    asked: Option<(RenderSpec, CancelToken)>,
    /// The pages that are to be applied once all of them are looked at.
    applying: Option<Vec<PageId>>,
    /// The pages the findings are of.
    seen: PageState,
    error: Option<String>,
}

impl Default for CropDialog {
    fn default() -> Self {
        Self {
            doc: None,
            margins: Margins::default(),
            unit: Unit::default(),
            scope: Scope::default(),
            range: String::new(),
            white: false,
            padding: 6.0,
            drawn_on: None,
            found: HashMap::new(),
            asked: None,
            applying: None,
            seen: PageState::default(),
            error: None,
        }
    }
}

enum Request {
    Apply,
    Reset,
    Close,
}

/// What the window knows of the document for one frame.
struct View {
    /// Sizes of the pages as shown.
    sizes: Vec<(f32, f32)>,
    current: usize,
    selected: BTreeSet<usize>,
}

impl CropDialog {
    fn current(&self, view: &View, slots: &[PageId]) -> usize {
        self.drawn_on
            .and_then(|slot| slots.iter().position(|&s| s == slot))
            .unwrap_or(view.current)
    }

    /// The part of a page that would stay, `None` when it would not be cut.
    fn keep(&self, slot: PageId, size: (f32, f32)) -> Option<TextRect> {
        if self.white {
            let found = self.found.get(&slot).copied().flatten()?;
            Some(padded(found, self.padding, size))
        } else {
            (!self.margins.is_zero()).then(|| self.margins.keep(self.unit, size.0, size.1))
        }
    }

    /// Draws what is going to be cut off the pages on screen.
    pub(in crate::app) fn paint(&self, ui: &egui::Ui, pages: &[PageOnScreen], doc: &DocView) {
        if self.doc != Some(doc.id) {
            return;
        }
        let current = self
            .drawn_on
            .and_then(|slot| doc.edit.view_of_slot(slot))
            .unwrap_or(doc.current);
        let count = doc.pages.len();
        let selected = &doc.pane.selected;
        let Ok(scope) = pages_of(self.scope, &self.range, current, selected, count) else {
            return;
        };
        let shade = egui::Color32::from_black_alpha(90);
        let blue = egui::Color32::from_rgb(40, 110, 230);
        for p in pages {
            if scope.binary_search(&p.page).is_err() {
                continue;
            }
            let Some(size) = doc.pages.get(p.page) else {
                continue;
            };
            let slot = doc.edit.slot_of(p.page);
            let Some(keep) = self.keep(slot, (size.width, size.height)) else {
                continue;
            };
            let keep = egui::Rect::from_min_max(
                p.rect.min + egui::vec2(keep.x0, keep.y0) * p.scale,
                p.rect.min + egui::vec2(keep.x1, keep.y1) * p.scale,
            )
            .intersect(p.rect);
            if !keep.is_positive() {
                continue;
            }
            let painter = ui.painter();
            let r = p.rect;
            for part in [
                egui::Rect::from_min_max(r.min, egui::pos2(r.max.x, keep.min.y)),
                egui::Rect::from_min_max(egui::pos2(r.min.x, keep.max.y), r.max),
                egui::Rect::from_min_max(
                    egui::pos2(r.min.x, keep.min.y),
                    egui::pos2(keep.min.x, keep.max.y),
                ),
                egui::Rect::from_min_max(
                    egui::pos2(keep.max.x, keep.min.y),
                    egui::pos2(r.max.x, keep.max.y),
                ),
            ] {
                painter.rect_filled(part, 0.0, shade);
            }
            painter.rect_stroke(
                keep,
                0.0,
                egui::Stroke::new(1.0, blue),
                egui::StrokeKind::Inside,
            );
        }
    }
}

impl App {
    /// Organize → Crop Pages…: the Crop tool and the window.
    pub(in crate::app) fn open_crop_dialog(&mut self) {
        let Some(id) = self.doc().map(|d| d.id) else {
            return;
        };
        // The rule of the other commands (`page_targets`): the pick, else the page in view. A right
        // click on a thumbnail picks just that one.
        let picked = self.doc().is_some_and(|d| !d.pane.selected.is_empty());
        let dlg = &mut self.crop_dlg;
        dlg.doc = Some(id);
        dlg.margins = Margins::default();
        dlg.white = false;
        dlg.drawn_on = None;
        dlg.error = None;
        dlg.applying = None;
        dlg.scope = if picked {
            Scope::Selected
        } else {
            Scope::Current
        };
        self.crop_dlg.forget_pictures();
        self.set_tool("crop");
        self.prepare_session(id);
        self.crop_win.open();
    }

    /// A rectangle was dragged on `page` with the Crop tool.
    pub(in crate::app) fn crop_drawn(&mut self, page: usize, rect: TextRect) {
        if !self.crop_win.is_open() || self.crop_dlg.doc != self.doc().map(|d| d.id) {
            self.open_crop_dialog();
        }
        let Some(doc) = self.doc() else {
            return;
        };
        let Some(size) = doc.pages.get(page) else {
            return;
        };
        let margins = Margins::around(rect, self.crop_dlg.unit, size.width, size.height);
        let slot = doc.edit.slot_of(page);
        self.crop_dlg.margins = margins;
        self.crop_dlg.white = false;
        self.crop_dlg.drawn_on = Some(slot);
    }

    fn close_crop(&mut self) {
        self.crop_win.close();
        self.crop_dlg.forget_pictures();
        self.crop_dlg.applying = None;
        if self.cfg.tool == "crop" {
            self.set_tool("hand");
        }
    }

    pub(in crate::app) fn crop_window(&mut self, ctx: &egui::Context) {
        if !self.crop_win.is_open() {
            return;
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("crop.title"),
            default_size: [440.0, 460.0],
            min_size: [400.0, 420.0],
            on_top: false,
        };
        let mut failure = None;
        let mut view = None;
        let active = self.doc().map(|d| d.id);
        if let Some(doc) = self.doc()
            && Some(doc.id) == self.crop_dlg.doc
        {
            if let Some(error) = doc.edit.failure.as_ref() {
                failure = Some(edits::message(error));
            } else if doc.edit.phase == Phase::Ready {
                if !doc.edit.pages_allowed {
                    failure = Some(t!("edit.error.pages_forbidden"));
                } else {
                    let slots: Vec<PageId> =
                        (0..doc.pages.len()).map(|p| doc.edit.slot_of(p)).collect();
                    view = Some((
                        View {
                            sizes: doc.pages.iter().map(|p| (p.width, p.height)).collect(),
                            current: doc.current,
                            selected: doc.pane.selected.clone(),
                        },
                        slots,
                        doc.edit.pages.clone(),
                    ));
                }
            }
        } else if active != self.crop_dlg.doc {
            failure = Some(t!("insert.err.moved"));
        }
        // Pages that changed look different now.
        if let Some((_, _, pages)) = &view
            && *pages != self.crop_dlg.seen
        {
            self.crop_dlg.seen.clone_from(pages);
            self.crop_dlg.forget_pictures();
            self.crop_dlg.applying = None;
        }
        let mut window = std::mem::replace(&mut self.crop_win, ToolWindow::new("crop"));
        let mut state = std::mem::take(&mut self.cfg.crop_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.crop_dlg);
        let mut request = None;
        let shown = dlg.preview_key();
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = crop_ui(ui, &mut dlg, failure.as_deref(), view.as_ref());
        });
        self.crop_win = window;
        // Closed with the title bar or Esc.
        if !self.crop_win.is_open() {
            self.cfg.crop_window = state;
            self.crop_dlg = dlg;
            self.close_crop();
            return;
        }
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.crop_window = state;
        // The preview on the pages was painted before the window: again when it has changed.
        if dlg.preview_key() != shown {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        self.crop_dlg = dlg;
        // Enter in the main window applies too.
        if request.is_none()
            && !ctx.egui_wants_keyboard_input()
            && ctx.input(|i| i.key_pressed(egui::Key::Enter))
            && (self.crop_dlg.white || !self.crop_dlg.margins.is_zero())
        {
            request = Some(Request::Apply);
        }
        let Some((view, slots, _)) = view else {
            if matches!(request, Some(Request::Close)) {
                self.close_crop();
            }
            return;
        };
        let current = self.crop_dlg.current(&view, &slots);
        let dlg = &self.crop_dlg;
        let scope = pages_of(
            dlg.scope,
            &dlg.range,
            current,
            &view.selected,
            view.sizes.len(),
        );
        match (request, scope) {
            (Some(Request::Apply), Ok(pages)) => {
                if self.crop_dlg.white {
                    let targets = pages.iter().map(|&p| slots[p]).collect();
                    self.crop_dlg.applying = Some(targets);
                } else {
                    let margins = self.crop_dlg.margins;
                    let unit = self.crop_dlg.unit;
                    let boxes = pages
                        .iter()
                        .map(|&p| {
                            let (width, height) = view.sizes[p];
                            (slots[p], Some(margins.keep(unit, width, height)))
                        })
                        .collect();
                    self.apply_crop(boxes);
                }
            }
            (Some(Request::Reset), Ok(pages)) => {
                let boxes = pages.iter().map(|&p| (slots[p], None)).collect();
                self.apply_crop(boxes);
            }
            (Some(Request::Apply | Request::Reset), Err(e)) => {
                self.crop_dlg.error = Some(message(&Failure::Range(e)));
            }
            (Some(Request::Close), _) => self.close_crop(),
            (None, _) => {}
        }
        if self.crop_win.is_open() {
            self.look_for_content(&view, &slots, current);
        }
    }

    fn apply_crop(&mut self, boxes: Vec<(PageId, Option<TextRect>)>) {
        if self.pages_may_change() && self.request_pages(PageOp::SetBox(boxes)) {
            self.close_crop();
        }
    }

    /// Asks for the picture of the next page whose content is wanted: of the pages being applied,
    /// else of the page in view (for the preview). Applies once all of them are known.
    fn look_for_content(&mut self, view: &View, slots: &[PageId], current: usize) {
        let dlg = &mut self.crop_dlg;
        if !dlg.white || dlg.asked.is_some() {
            return;
        }
        let page_of = |slot: PageId| slots.iter().position(|&s| s == slot);
        let next = match &dlg.applying {
            Some(targets) => targets
                .iter()
                .find(|slot| !dlg.found.contains_key(slot))
                .copied(),
            None => slots
                .get(current)
                .copied()
                .filter(|slot| !dlg.found.contains_key(slot)),
        };
        let Some(page) = next.and_then(page_of) else {
            if let Some(targets) = dlg.applying.take() {
                let boxes: Vec<_> = targets
                    .iter()
                    .filter_map(|&slot| {
                        let size = *view.sizes.get(page_of(slot)?)?;
                        Some((slot, Some(dlg.keep(slot, size)?)))
                    })
                    .collect();
                if boxes.is_empty() {
                    dlg.error = Some(t!("crop.err.white"));
                } else {
                    self.apply_crop(boxes);
                }
            }
            return;
        };
        let (Some(doc), Some(&(width, height))) = (dlg.doc, view.sizes.get(page)) else {
            return;
        };
        let scale = PICTURE / width.max(height).max(1.0);
        let (w, h) = (
            ((width * scale).round() as u32).max(1),
            ((height * scale).round() as u32).max(1),
        );
        let spec = RenderSpec {
            doc,
            page,
            width: w,
            height: h,
            tile: Tile { x: 0, y: 0, w, h },
            dark: Default::default(),
            revision: CROP_REVISION,
        };
        let token = self.pdf.render(spec, Priority::Normal);
        self.crop_dlg.asked = Some((spec, token));
    }

    /// An operation on the pages of `doc` was answered: the worker may have dropped the picture
    /// asked for, so it is asked again.
    pub(in crate::app) fn crop_pages_answered(&mut self, doc: DocId) {
        if self.crop_dlg.doc == Some(doc)
            && let Some((_, token)) = self.crop_dlg.asked.take()
        {
            token.cancel();
        }
    }

    /// A picture the window asked for arrived.
    pub(in crate::app) fn crop_picture(
        &mut self,
        ctx: &egui::Context,
        spec: RenderSpec,
        result: Result<Bitmap, PdfError>,
    ) {
        let dlg = &mut self.crop_dlg;
        if dlg.asked.as_ref().is_none_or(|(asked, _)| *asked != spec) {
            return;
        }
        dlg.asked = None;
        let size = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .find(|d| d.id == spec.doc)
            .and_then(|d| Some((d.pages.get(spec.page)?, d.edit.slot_of(spec.page))));
        let Some((size, slot)) = size else {
            return;
        };
        match result {
            Ok(picture) => {
                let found = content_rect(&picture, size.width, size.height, 0.0);
                self.crop_dlg.found.insert(slot, found);
            }
            Err(e) => {
                self.crop_dlg.applying = None;
                self.crop_dlg.white = false;
                self.crop_dlg.error = Some(t!("export.err.render", error = format!("{e:?}")));
            }
        }
        ctx.request_repaint();
    }
}

/// `found` with `padding` points around it, on a page of `size`.
fn padded(found: TextRect, padding: f32, size: (f32, f32)) -> TextRect {
    TextRect {
        x0: (found.x0 - padding).max(0.0),
        y0: (found.y0 - padding).max(0.0),
        x1: (found.x1 + padding).min(size.0),
        y1: (found.y1 + padding).min(size.1),
    }
}

/// What the shading on the pages depends on.
type PreviewKey = (
    Margins,
    Unit,
    Scope,
    String,
    bool,
    f32,
    Option<PageId>,
    usize,
);

impl CropDialog {
    fn preview_key(&self) -> PreviewKey {
        (
            self.margins,
            self.unit,
            self.scope,
            self.range.clone(),
            self.white,
            self.padding,
            self.drawn_on,
            self.found.len(),
        )
    }

    fn forget_pictures(&mut self) {
        if let Some((_, token)) = self.asked.take() {
            token.cancel();
        }
        self.found.clear();
    }
}

fn unit_name(unit: Unit) -> String {
    match unit {
        Unit::Millimetres => t!("crop.unit.mm"),
        Unit::Percent => "%".to_owned(),
        Unit::Points => t!("crop.unit.pt"),
    }
}

fn crop_ui(
    ui: &mut egui::Ui,
    dlg: &mut CropDialog,
    failure: Option<&str>,
    view: Option<&(View, Vec<PageId>, PageState)>,
) -> Option<Request> {
    let mut request = None;
    let Some((view, slots, _)) = view else {
        match failure {
            Some(text) => {
                ui.colored_label(ui.visuals().error_fg_color, text);
            }
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t!("insert.reading"));
                });
            }
        }
        if ui.button(t!("insert.close")).clicked() {
            request = Some(Request::Close);
        }
        return request;
    };
    let current = dlg.current(view, slots);
    let size = view.sizes.get(current).copied().unwrap_or((595.0, 842.0));
    let pages = pages_of(
        dlg.scope,
        &dlg.range,
        current,
        &view.selected,
        view.sizes.len(),
    );
    ui.label(t!("crop.hint"));
    ui.add_space(4.0);
    ui.radio_value(&mut dlg.white, false, t!("crop.margins"));
    ui.add_enabled_ui(!dlg.white, |ui| {
        ui.indent("crop_margins", |ui| {
            ui.horizontal(|ui| {
                ui.label(t!("crop.unit"));
                let before = dlg.unit;
                for unit in Unit::ALL {
                    ui.selectable_value(&mut dlg.unit, unit, unit_name(unit));
                }
                // The same box in the other unit.
                if dlg.unit != before {
                    let keep = dlg.margins.keep(before, size.0, size.1);
                    dlg.margins = Margins::around(keep, dlg.unit, size.0, size.1);
                }
            });
            let limit = |side: f32| dlg.unit.value_of(side, side);
            let (wide, high) = (limit(size.0), limit(size.1));
            let speed = if dlg.unit == Unit::Points { 1.0 } else { 0.2 };
            egui::Grid::new("crop_grid")
                .num_columns(4)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    let m = &mut dlg.margins;
                    let field = |ui: &mut egui::Ui, label: String, v: &mut f32, max: f32| {
                        ui.label(label);
                        ui.add(
                            egui::DragValue::new(v)
                                .range(0.0..=max)
                                .max_decimals(1)
                                .speed(speed),
                        );
                    };
                    field(ui, t!("crop.left"), &mut m.left, wide);
                    field(ui, t!("crop.right"), &mut m.right, wide);
                    ui.end_row();
                    field(ui, t!("crop.top"), &mut m.top, high);
                    field(ui, t!("crop.bottom"), &mut m.bottom, high);
                    ui.end_row();
                });
        });
    });
    ui.radio_value(&mut dlg.white, true, t!("crop.white"));
    ui.add_enabled_ui(dlg.white, |ui| {
        ui.indent("crop_white", |ui| {
            ui.horizontal(|ui| {
                ui.label(t!("crop.padding"));
                ui.add(
                    egui::DragValue::new(&mut dlg.padding)
                        .range(0.0..=72.0)
                        .suffix(format!(" {}", t!("crop.unit.pt"))),
                );
            });
            if dlg.white
                && slots
                    .get(current)
                    .is_some_and(|s| dlg.found.get(s) == Some(&None))
            {
                ui.label(t!("crop.page_white"));
            }
        });
    });
    ui.separator();
    ui.label(t!("crop.pages"));
    let before = dlg.scope;
    for row in [
        [
            (Scope::Current, t!("crop.scope.current", page = current + 1)),
            (Scope::Selected, t!("crop.scope.selected")),
            (Scope::All, t!("crop.scope.all")),
        ],
        [
            (Scope::Odd, t!("crop.scope.odd")),
            (Scope::Even, t!("crop.scope.even")),
            (Scope::Range, t!("crop.scope.range")),
        ],
    ] {
        ui.horizontal(|ui| {
            for (scope, name) in row {
                let usable = scope != Scope::Selected || !view.selected.is_empty();
                ui.add_enabled_ui(usable, |ui| ui.radio_value(&mut dlg.scope, scope, name));
            }
        });
    }
    if dlg.scope != before {
        dlg.drawn_on = None;
        dlg.applying = None;
        dlg.error = None;
    }
    if dlg.scope == Scope::Range {
        let edit = egui::TextEdit::singleline(&mut dlg.range).hint_text("1-3, 5, 8-");
        ui.add(edit);
    }
    match &pages {
        Ok(pages) => {
            ui.label(t!("crop.count", count = pages.len()));
        }
        Err(e) => {
            let text = message(&Failure::Range(e.clone()));
            ui.colored_label(ui.visuals().error_fg_color, text);
        }
    }
    if let Some(error) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    if let Some(targets) = &dlg.applying {
        let done = targets.iter().filter(|s| dlg.found.contains_key(s)).count();
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(t!("crop.looking", done = done, count = targets.len()));
        });
    }
    ui.add_space(8.0);
    ui.separator();
    ui.horizontal(|ui| {
        let ready = dlg.applying.is_none() && pages.is_ok();
        let apply = egui::Button::new(t!("crop.apply"));
        let something = dlg.white || !dlg.margins.is_zero();
        if ui.add_enabled(ready && something, apply).clicked() {
            request = Some(Request::Apply);
        }
        let reset = egui::Button::new(t!("crop.reset"));
        if ui
            .add_enabled(ready, reset)
            .on_hover_text(t!("crop.reset.tip"))
            .clicked()
        {
            request = Some(Request::Reset);
        }
        if ui.button(t!("insert.close")).clicked() {
            request = Some(Request::Close);
        }
        if ready
            && something
            && !ui.egui_wants_keyboard_input()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
        {
            request = Some(Request::Apply);
        }
    });
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_names_its_pages() {
        let picked = BTreeSet::from([4, 1]);
        let pages = |scope, range| pages_of(scope, range, 2, &picked, 6);
        assert_eq!(pages(Scope::Current, ""), Ok(vec![2]));
        assert_eq!(pages(Scope::Selected, ""), Ok(vec![1, 4]));
        assert_eq!(pages(Scope::Odd, ""), Ok(vec![0, 2, 4]));
        assert_eq!(pages(Scope::Even, ""), Ok(vec![1, 3, 5]));
        assert_eq!(pages(Scope::Range, "5,1-2,1"), Ok(vec![0, 1, 4]));
        assert!(pages(Scope::Range, "9").is_err());
        assert_eq!(
            pages_of(Scope::Selected, "", 3, &BTreeSet::new(), 6),
            Ok(vec![3])
        );
    }
}
