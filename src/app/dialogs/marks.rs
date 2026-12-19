//! The window of Organize → Header & Footer…, Watermark… and Bates Numbering… (#106): what goes
//! on which pages, named presets, and removing the marks again. Applying is one `PageOp`, one
//! undo step.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::dialogs::crop::{Scope, pages_of};
use crate::app::dialogs::insert::{Failure, message};
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::stamps;
use crate::app::*;
use crate::editing::Phase;
use crate::fonts::Loaded;
use crate::markset::{MM, MarkPreset, MarkSettings};
use crate::pdf::appearance::Font;
use crate::pdf::edit::{PageId, PageOp};
use crate::pdf::marks::{Mark, MarkKind, MarkLook};
use crate::pdf::picture::{EncodedImage, PictureError};

/// The longer side of a watermark picture, in pixels.
const MAX_PICTURE: u32 = 2500;

type ReadPicture = (String, Result<Arc<EncodedImage>, PictureError>);

pub(in crate::app) struct MarksDialog {
    doc: Option<DocId>,
    kind: MarkKind,
    settings: MarkSettings,
    scope: Scope,
    range: String,
    replace: bool,
    /// The name typed for a preset.
    preset: String,
    /// The picture of the watermark, of this path.
    picture: Option<(String, Arc<EncodedImage>)>,
    reading: Option<Receiver<ReadPicture>>,
    /// Apply was pressed and waits for the font or the picture.
    applying: bool,
    error: Option<String>,
}

impl Default for MarksDialog {
    fn default() -> Self {
        Self {
            doc: None,
            kind: MarkKind::HeaderFooter,
            settings: MarkSettings::default(),
            scope: Scope::All,
            range: String::new(),
            replace: true,
            preset: String::new(),
            picture: None,
            reading: None,
            applying: false,
            error: None,
        }
    }
}

enum Request {
    Apply,
    Remove,
    Close,
    Kind(MarkKind),
    PickPicture,
    SavePreset,
    DeletePreset,
}

/// What the window shows of the document.
struct View {
    pages: usize,
    current: usize,
    selected: BTreeSet<usize>,
    slots: Vec<PageId>,
}

fn kind_name(kind: MarkKind) -> String {
    match kind {
        MarkKind::HeaderFooter => t!("marks.header_footer"),
        MarkKind::Watermark => t!("marks.watermark"),
        MarkKind::Bates => t!("marks.bates"),
    }
}

impl App {
    /// The command of the Organize tab: the window on the tab of `kind`.
    pub(in crate::app) fn open_marks_dialog(&mut self, kind: MarkKind) {
        let Some(id) = self.doc().map(|d| d.id) else {
            return;
        };
        let picked = self.doc().is_some_and(|d| !d.pane.selected.is_empty());
        self.marks_dlg.doc = Some(id);
        self.marks_dlg.applying = false;
        self.marks_dlg.scope = if picked { Scope::Selected } else { Scope::All };
        self.load_mark_settings(kind);
        self.prepare_session(id);
        self.marks_win.open();
    }

    fn load_mark_settings(&mut self, kind: MarkKind) {
        let dlg = &mut self.marks_dlg;
        dlg.kind = kind;
        dlg.settings = self
            .cfg
            .mark_settings
            .get(kind.tag())
            .cloned()
            .unwrap_or_else(|| MarkSettings::of(kind));
        dlg.error = None;
        dlg.preset.clear();
    }

    pub(in crate::app) fn marks_window(&mut self, ctx: &egui::Context) {
        if !self.marks_win.is_open() {
            return;
        }
        self.take_mark_picture();
        // The list of fonts is what the typewriter has.
        self.read_fonts(ctx, true);
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("marks.title"),
            default_size: [520.0, 600.0],
            min_size: [480.0, 520.0],
            on_top: false,
        };
        let mut failure = None;
        let mut view = None;
        let active = self.doc().map(|d| d.id);
        if let Some(doc) = self.doc()
            && Some(doc.id) == self.marks_dlg.doc
        {
            if let Some(error) = doc.edit.failure.as_ref() {
                failure = Some(edits::message(error));
            } else if doc.edit.phase == Phase::Ready {
                if !doc.edit.pages_allowed {
                    failure = Some(t!("edit.error.pages_forbidden"));
                } else {
                    view = Some(View {
                        pages: doc.pages.len(),
                        current: doc.view.current,
                        selected: doc.pane.selected.clone(),
                        slots: (0..doc.pages.len()).map(|p| doc.edit.slot_of(p)).collect(),
                    });
                }
            }
        } else if active != self.marks_dlg.doc {
            failure = Some(t!("insert.err.moved"));
        }
        let fonts: Vec<(String, String)> = self
            .typing
            .list()
            .iter()
            .map(|f| (f.name.clone(), f.label.clone()))
            .collect();
        let font_name = self.mark_font_name(&fonts);
        let mut window = std::mem::replace(&mut self.marks_win, ToolWindow::new("marks"));
        let mut state = std::mem::take(&mut self.cfg.marks_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.marks_dlg);
        let presets = std::mem::take(&mut self.cfg.mark_presets);
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            let shown = Shown {
                view: view.as_ref(),
                failure: failure.as_deref(),
                fonts: &fonts,
                font: &font_name,
                presets: &presets,
            };
            request = marks_ui(ui, &mut dlg, &shown);
        });
        self.marks_win = window;
        self.marks_dlg = dlg;
        self.cfg.mark_presets = presets;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.marks_window = state;
        if !self.marks_win.is_open() {
            return;
        }
        match request {
            Some(Request::Kind(kind)) => {
                self.keep_mark_settings();
                self.load_mark_settings(kind);
            }
            Some(Request::PickPicture) => self.pick_mark_picture(ctx),
            Some(Request::SavePreset) => self.save_mark_preset(),
            Some(Request::DeletePreset) => {
                let (name, kind) = (self.marks_dlg.preset.clone(), self.marks_dlg.kind.tag());
                self.cfg
                    .mark_presets
                    .retain(|p| p.name != name || p.kind != kind);
                self.cfg_dirty = true;
            }
            Some(Request::Close) => {
                self.keep_mark_settings();
                self.marks_win.close();
            }
            Some(Request::Apply) => {
                self.marks_dlg.applying = true;
                self.marks_dlg.error = None;
            }
            Some(Request::Remove) => {
                if let Some((view, pages)) = view.as_ref().zip(self.mark_pages(view.as_ref())) {
                    let pages = pages.iter().map(|&p| view.slots[p]).collect();
                    let kinds = self.marks_dlg.kind.bit();
                    self.apply_marks(PageOp::Unmark { pages, kinds });
                }
            }
            None => {}
        }
        if self.marks_dlg.applying
            && self.marks_win.is_open()
            && let Some(view) = &view
        {
            self.apply_when_ready(ctx, view, &font_name);
        }
    }

    /// The pages the window is set to, `None` with the reason shown when the range is wrong.
    fn mark_pages(&mut self, view: Option<&View>) -> Option<Vec<usize>> {
        let view = view?;
        let dlg = &mut self.marks_dlg;
        match pages_of(
            dlg.scope,
            &dlg.range,
            view.current,
            &view.selected,
            view.pages,
        ) {
            Ok(pages) => Some(pages),
            Err(e) => {
                dlg.error = Some(message(&Failure::Range(e)));
                None
            }
        }
    }

    /// The font of the settings, else the one of the typewriter, else the first.
    fn mark_font_name(&self, fonts: &[(String, String)]) -> String {
        [&self.marks_dlg.settings.font, &self.cfg.type_font]
            .into_iter()
            .find(|name| fonts.iter().any(|f| &f.0 == *name))
            .cloned()
            .or_else(|| {
                crate::fonts::choose(self.typing.list(), &self.cfg.type_font)
                    .map(|f| f.name.clone())
            })
            .unwrap_or_default()
    }

    fn apply_when_ready(&mut self, ctx: &egui::Context, view: &View, font_name: &str) {
        // The list of fonts may still be read.
        if font_name.is_empty() {
            return;
        }
        let font = match self.typing.font(ctx, font_name) {
            Loaded::Ready(font) => font,
            Loaded::Pending => return,
            Loaded::Failed => {
                self.marks_dlg.applying = false;
                self.marks_dlg.error = Some(t!("marks.err.font", font = font_name));
                return;
            }
        };
        let dlg = &self.marks_dlg;
        let picture = dlg.kind == MarkKind::Watermark && dlg.settings.picture;
        let image = dlg
            .picture
            .as_ref()
            .filter(|(path, _)| *path == dlg.settings.picture_path)
            .map(|(_, image)| image.clone());
        if picture && image.is_none() {
            if dlg.reading.is_none() {
                self.read_mark_picture(ctx);
            }
            return;
        }
        self.marks_dlg.applying = false;
        let Some(pages) = self.mark_pages(Some(view)) else {
            return;
        };
        let marks = self.make_marks(view, &pages, font, image.filter(|_| picture));
        if marks.is_empty() {
            self.marks_dlg.error = Some(t!("marks.err.nothing"));
            return;
        }
        // A character the font has no glyph for would print as an empty box.
        let missing: BTreeSet<char> = marks
            .iter()
            .flat_map(|(_, m)| m.texts.iter().flat_map(|(_, t)| m.look.font.missing(t)))
            .collect();
        if !missing.is_empty() {
            let chars: String = missing.into_iter().collect();
            self.marks_dlg.error = Some(t!("marks.err.glyphs", chars = chars));
            return;
        }
        let replace = self.marks_dlg.replace;
        self.apply_marks(PageOp::Mark { marks, replace });
    }

    fn make_marks(
        &self,
        view: &View,
        pages: &[usize],
        font: Font,
        image: Option<Arc<EncodedImage>>,
    ) -> Vec<(PageId, Mark)> {
        let kind = self.marks_dlg.kind;
        let settings = &self.marks_dlg.settings;
        let tenths = |v: f32| (v * 10.0).round().max(0.0) as u32;
        let look = Arc::new(MarkLook {
            kind,
            font,
            size: tenths(settings.size),
            color: settings.color,
            opacity: settings.opacity.clamp(1, 100),
            margin: settings.margin.map(|mm| tenths(mm * MM)),
            angle: settings.angle,
            behind: kind == MarkKind::Watermark && settings.behind,
            image: image.map(|i| (i, settings.picture_width.clamp(1, 100))),
        });
        let date = chrono::Local::now().format("%Y-%m-%d").to_string();
        let name = self
            .tabs
            .get(self.active)
            .map_or_else(String::new, |t| t.name());
        pages
            .iter()
            .enumerate()
            .filter_map(|(nth, &page)| {
                let texts = settings.texts_of(kind, (page, nth, view.pages), &date, &name);
                (look.image.is_some() || !texts.is_empty()).then(|| {
                    let look = look.clone();
                    (view.slots[page], Mark { look, texts })
                })
            })
            .collect()
    }

    fn apply_marks(&mut self, op: PageOp) {
        if self.pages_may_change() && self.request_pages(op) {
            self.keep_mark_settings();
            self.marks_win.close();
        }
    }

    /// The settings in the window are the ones it opens with next time.
    fn keep_mark_settings(&mut self) {
        let tag = self.marks_dlg.kind.tag().to_owned();
        let settings = self.marks_dlg.settings.clone();
        if self.cfg.mark_settings.get(&tag) != Some(&settings) {
            self.cfg.mark_settings.insert(tag, settings);
            self.cfg_dirty = true;
        }
    }

    fn save_mark_preset(&mut self) {
        let preset = MarkPreset {
            name: self.marks_dlg.preset.trim().to_owned(),
            kind: self.marks_dlg.kind.tag().to_owned(),
            settings: self.marks_dlg.settings.clone(),
        };
        if preset.name.is_empty() {
            return;
        }
        self.marks_dlg.preset.clone_from(&preset.name);
        let list = &mut self.cfg.mark_presets;
        match list
            .iter_mut()
            .find(|p| p.name == preset.name && p.kind == preset.kind)
        {
            Some(old) => *old = preset,
            None => list.push(preset),
        }
        self.cfg_dirty = true;
    }

    fn pick_mark_picture(&mut self, ctx: &egui::Context) {
        let picked = crate::modal::pick_file(
            rfd::FileDialog::new()
                .set_title(t!("stamp.pick_file"))
                .add_filter(t!("stamp.filter"), &["png", "jpg", "jpeg"]),
        );
        if let Some(path) = picked {
            self.marks_dlg.settings.picture_path = path.display().to_string();
            self.read_mark_picture(ctx);
        }
    }

    /// Reads and encodes the picture on a thread of its own.
    fn read_mark_picture(&mut self, ctx: &egui::Context) {
        let path = self.marks_dlg.settings.picture_path.clone();
        let (send, receive) = channel();
        let repaint = ctx.clone();
        self.marks_dlg.reading = Some(receive);
        let spawned = std::thread::Builder::new()
            .name("mark-picture".into())
            .spawn(move || {
                let read = std::fs::read(PathBuf::from(&path))
                    .map_err(|_| PictureError::Unreadable)
                    .and_then(|bytes| EncodedImage::from_file(bytes, MAX_PICTURE))
                    .map(Arc::new);
                let _ = send.send((path, read));
                repaint.request_repaint();
            });
        if spawned.is_err() {
            self.marks_dlg.reading = None;
        }
    }

    fn take_mark_picture(&mut self) {
        let dlg = &mut self.marks_dlg;
        let Some(reading) = &dlg.reading else {
            return;
        };
        match reading.try_recv() {
            Ok((path, Ok(image))) => {
                dlg.picture = Some((path, image));
                dlg.reading = None;
            }
            Ok((_, Err(e))) => {
                dlg.reading = None;
                dlg.applying = false;
                dlg.error = Some(stamps::error_text(e));
            }
            Err(TryRecvError::Disconnected) => {
                dlg.reading = None;
                dlg.applying = false;
            }
            Err(TryRecvError::Empty) => {}
        }
    }
}

/// What the window draws besides its own state.
struct Shown<'a> {
    view: Option<&'a View>,
    failure: Option<&'a str>,
    /// (PostScript name, label).
    fonts: &'a [(String, String)],
    font: &'a str,
    presets: &'a [MarkPreset],
}

fn marks_ui(ui: &mut egui::Ui, dlg: &mut MarksDialog, shown: &Shown) -> Option<Request> {
    let mut request = None;
    ui.horizontal(|ui| {
        for kind in MarkKind::ALL {
            if ui
                .selectable_label(dlg.kind == kind, kind_name(kind))
                .clicked()
                && dlg.kind != kind
            {
                request = Some(Request::Kind(kind));
            }
        }
    });
    ui.separator();
    let Some(view) = shown.view else {
        match shown.failure {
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
    preset_row(ui, dlg, shown.presets, &mut request);
    ui.add_space(4.0);
    match dlg.kind {
        MarkKind::HeaderFooter => header_footer(ui, &mut dlg.settings),
        MarkKind::Watermark => watermark(ui, dlg, &mut request),
        MarkKind::Bates => bates_fields(ui, &mut dlg.settings),
    }
    ui.add_space(4.0);
    look_fields(ui, dlg, shown);
    ui.separator();
    ui.label(t!("crop.pages"));
    for row in [
        [
            (Scope::All, t!("crop.scope.all")),
            (
                Scope::Current,
                t!("crop.scope.current", page = view.current + 1),
            ),
            (Scope::Selected, t!("crop.scope.selected")),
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
    if dlg.scope == Scope::Range {
        ui.add(egui::TextEdit::singleline(&mut dlg.range).hint_text("1-3, 5, 8-"));
    }
    ui.checkbox(&mut dlg.replace, t!("marks.replace"));
    if let Some(error) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    if dlg.applying {
        ui.spinner();
    }
    ui.add_space(6.0);
    ui.separator();
    ui.horizontal(|ui| {
        let content = dlg.settings.has_content(dlg.kind);
        let apply = egui::Button::new(t!("marks.apply"));
        if ui.add_enabled(content && !dlg.applying, apply).clicked() {
            request = Some(Request::Apply);
        }
        if ui
            .button(t!("marks.remove"))
            .on_hover_text(t!("marks.remove.tip"))
            .clicked()
        {
            request = Some(Request::Remove);
        }
        if ui.button(t!("insert.close")).clicked() {
            request = Some(Request::Close);
        }
    });
    request
}

fn preset_row(
    ui: &mut egui::Ui,
    dlg: &mut MarksDialog,
    presets: &[MarkPreset],
    request: &mut Option<Request>,
) {
    let tag = dlg.kind.tag();
    let own = presets.iter().filter(|p| p.kind == tag);
    ui.horizontal(|ui| {
        ui.label(t!("marks.preset"));
        egui::ComboBox::from_id_salt("mark_preset")
            .width(uizoom::px(ui.ctx(), 140.0))
            .selected_text(dlg.preset.as_str())
            .show_ui(ui, |ui| {
                for preset in own.clone() {
                    if ui
                        .selectable_label(preset.name == dlg.preset, &preset.name)
                        .clicked()
                    {
                        dlg.preset.clone_from(&preset.name);
                        dlg.settings = preset.settings.clone();
                    }
                }
            });
        ui.add(
            egui::TextEdit::singleline(&mut dlg.preset)
                .desired_width(uizoom::px(ui.ctx(), 120.0))
                .hint_text(t!("marks.preset.name")),
        );
        let named = !dlg.preset.trim().is_empty();
        let save = egui::Button::new(t!("marks.preset.save"));
        if ui.add_enabled(named, save).clicked() {
            *request = Some(Request::SavePreset);
        }
        let exists = own.clone().any(|p| p.name == dlg.preset);
        let delete = egui::Button::new(t!("marks.preset.delete"));
        if ui.add_enabled(exists, delete).clicked() {
            *request = Some(Request::DeletePreset);
        }
    });
}

fn place_name(place: usize) -> String {
    match place {
        0 => t!("marks.place.top_left"),
        1 => t!("marks.place.top_centre"),
        2 => t!("marks.place.top_right"),
        3 => t!("marks.place.bottom_left"),
        4 => t!("marks.place.bottom_centre"),
        _ => t!("marks.place.bottom_right"),
    }
}

fn header_footer(ui: &mut egui::Ui, settings: &mut MarkSettings) {
    egui::Grid::new("mark_texts")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            for (i, text) in settings.texts.iter_mut().enumerate() {
                ui.label(place_name(i));
                ui.add(egui::TextEdit::singleline(text).desired_width(uizoom::px(ui.ctx(), 320.0)));
                ui.end_row();
            }
            ui.label(t!("marks.first_page"));
            ui.add(egui::DragValue::new(&mut settings.first_page).range(0..=1_000_000));
            ui.end_row();
        });
    ui.weak(t!("marks.macros"));
}

fn watermark(ui: &mut egui::Ui, dlg: &mut MarksDialog, request: &mut Option<Request>) {
    let settings = &mut dlg.settings;
    ui.horizontal(|ui| {
        ui.radio_value(&mut settings.picture, false, t!("marks.text"));
        ui.radio_value(&mut settings.picture, true, t!("marks.picture"));
    });
    if settings.picture {
        ui.horizontal(|ui| {
            if ui.button(t!("marks.choose")).clicked() {
                *request = Some(Request::PickPicture);
            }
            let name =
                crate::app::document::file_name(std::path::Path::new(&settings.picture_path));
            ui.label(name);
        });
        ui.horizontal(|ui| {
            ui.label(t!("marks.width"));
            ui.add(egui::Slider::new(&mut settings.picture_width, 5..=100).suffix(" %"));
        });
    } else {
        ui.add(
            egui::TextEdit::singleline(&mut settings.text)
                .desired_width(f32::INFINITY)
                .hint_text(t!("marks.watermark.hint")),
        );
    }
    ui.horizontal(|ui| {
        ui.label(t!("marks.angle"));
        ui.add(egui::Slider::new(&mut settings.angle, -90..=90).suffix("°"));
    });
    ui.checkbox(&mut settings.behind, t!("marks.behind"))
        .on_hover_text(t!("marks.behind.tip"));
}

fn bates_fields(ui: &mut egui::Ui, settings: &mut MarkSettings) {
    egui::Grid::new("mark_bates")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            ui.label(t!("marks.prefix"));
            ui.text_edit_singleline(&mut settings.prefix);
            ui.end_row();
            ui.label(t!("marks.suffix"));
            ui.text_edit_singleline(&mut settings.suffix);
            ui.end_row();
            ui.label(t!("marks.start"));
            ui.add(egui::DragValue::new(&mut settings.start).range(0..=999_999_999_999u64));
            ui.end_row();
            ui.label(t!("marks.digits"));
            ui.add(egui::DragValue::new(&mut settings.digits).range(1..=15));
            ui.end_row();
            ui.label(t!("marks.place"));
            egui::ComboBox::from_id_salt("mark_place")
                .selected_text(place_name(settings.place))
                .show_ui(ui, |ui| {
                    for i in 0..6 {
                        ui.selectable_value(&mut settings.place, i, place_name(i));
                    }
                });
            ui.end_row();
        });
}

/// Font, size, colour, opacity and margins.
fn look_fields(ui: &mut egui::Ui, dlg: &mut MarksDialog, shown: &Shown) {
    let kind = dlg.kind;
    let settings = &mut dlg.settings;
    let text = !(kind == MarkKind::Watermark && settings.picture);
    egui::Grid::new("mark_look")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            if text {
                ui.label(t!("marks.font"));
                let label = shown
                    .fonts
                    .iter()
                    .find(|f| f.0 == shown.font)
                    .map_or(shown.font, |f| &f.1);
                egui::ComboBox::from_id_salt("mark_font")
                    .width(uizoom::px(ui.ctx(), 220.0))
                    .height(300.0)
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        for (name, label) in shown.fonts {
                            if ui.selectable_label(name == shown.font, label).clicked() {
                                settings.font.clone_from(name);
                            }
                        }
                    });
                ui.end_row();
                ui.label(t!("marks.size"));
                ui.add(egui::DragValue::new(&mut settings.size).range(4.0..=300.0));
                ui.end_row();
                ui.label(t!("marks.color"));
                ui.color_edit_button_srgb(&mut settings.color);
                ui.end_row();
            }
            ui.label(t!("marks.opacity"));
            ui.add(egui::Slider::new(&mut settings.opacity, 5..=100).suffix(" %"));
            ui.end_row();
            if kind != MarkKind::Watermark {
                ui.label(t!("marks.margins"));
                ui.horizontal(|ui| {
                    for margin in &mut settings.margin {
                        ui.add(
                            egui::DragValue::new(margin)
                                .range(0.0..=100.0)
                                .max_decimals(1)
                                .suffix(" mm"),
                        );
                    }
                });
                ui.end_row();
            }
        });
}
