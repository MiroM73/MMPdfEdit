//! Comment → Handwritten Signature… (#259): the window with the saved signatures, drawing one,
//! and taking one from a picture of paper. Choosing one sets the Stamp tool (`app/stamps.rs`).
//!
//! Signatures are personal data: no name and no path of one is logged or kept in the settings.

use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{Color32, Pos2, Rect, Sense, Stroke, TextureHandle, Vec2};

use crate::app::*;
use crate::commands::Action;
use crate::config::Config;
use crate::handwriting::paper::{MAX_PHOTO_FILE, NoInk, Photo};
use crate::handwriting::store::{self, Saved};
use crate::handwriting::strokes::{self, Point};
use crate::handwriting::{self, Ink};

pub(in crate::app) struct HandwritingDialog {
    pub(in crate::app) window: native_window::ToolWindow,
    page: Page,
}

impl Default for HandwritingDialog {
    fn default() -> Self {
        Self {
            window: native_window::ToolWindow::new("handwriting"),
            page: Page::default(),
        }
    }
}

/// What the window holds while it is open.
#[derive(Default)]
struct Page {
    mode: Mode,
    cards: Vec<Card>,
    /// The folder being read on a thread.
    listing: Option<Receiver<Vec<Saved>>>,
    error: Option<String>,
}

#[derive(Default)]
enum Mode {
    #[default]
    List,
    Draw(Drawing),
    Picture(Box<FromPicture>),
    /// Asks before the signature of this card is deleted.
    Delete(PathBuf, String),
}

struct Card {
    saved: Saved,
    texture: Option<TextureHandle>,
}

struct Drawing {
    /// Points from the top left corner of the drawing area.
    strokes: Vec<Vec<Point>>,
    /// The button is down and the last stroke grows.
    down: bool,
    name: String,
}

struct FromPicture {
    loading: Option<Receiver<Result<Photo, String>>>,
    photo: Option<Arc<Photo>>,
    strength: f32,
    /// The paper being removed: one job at a time.
    running: Option<Receiver<Extracted>>,
    result: Option<Extracted>,
    texture: Option<TextureHandle>,
    name: String,
}

/// The strength it was made with, and the ink.
type Extracted = (f32, Result<Arc<Ink>, NoInk>);

/// What the window asks the program to do.
enum Ask {
    Choose(usize),
    ConfirmDelete(PathBuf),
    PickPicture,
    Save(Ink, String),
    Colour,
    SignDocument,
}

fn folder() -> Option<PathBuf> {
    Config::dir().map(|d| d.join("handwriting"))
}

/// Runs `job` on a thread of its own and wakes the program when it is done.
fn on_thread<T: Send + 'static>(
    ctx: &egui::Context,
    job: impl FnOnce() -> T + Send + 'static,
) -> Option<Receiver<T>> {
    let (tx, rx) = channel();
    let repaint = ctx.clone();
    std::thread::Builder::new()
        .name("signature".into())
        .spawn(move || {
            let _ = tx.send(job());
            repaint.request_repaint();
        })
        .ok()?;
    Some(rx)
}

/// What a finished job sent; the receiver is gone afterwards.
fn take<T>(waiting: &mut Option<Receiver<T>>) -> Option<T> {
    match waiting.as_ref()?.try_recv() {
        Ok(value) => {
            *waiting = None;
            Some(value)
        }
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => {
            *waiting = None;
            None
        }
    }
}

fn load_photo(path: PathBuf) -> Result<Photo, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_PHOTO_FILE + 1).read_to_end(&mut bytes))
        .map_err(|e| t!("stamp.error.file", error = e.to_string()))?;
    if bytes.len() as u64 > MAX_PHOTO_FILE {
        return Err(stamps::error_text(
            crate::pdf::picture::PictureError::TooBig,
        ));
    }
    Photo::load(bytes).map_err(stamps::error_text)
}

impl App {
    /// The ribbon's Handwritten Signature.
    pub(in crate::app) fn open_handwriting(&mut self, ctx: &egui::Context) {
        if !self.handwriting.window.is_open() {
            self.handwriting.page = Page::default();
            self.list_signatures(ctx);
        }
        self.handwriting.window.open();
    }

    fn list_signatures(&mut self, ctx: &egui::Context) {
        let Some(folder) = folder() else {
            return;
        };
        self.handwriting.page.listing = on_thread(ctx, move || store::list(&folder));
    }

    /// Every frame: what the threads made, and the window.
    pub(in crate::app) fn handwriting_frame(&mut self, ctx: &egui::Context) {
        if !self.handwriting.window.is_open() {
            // The pictures of signatures are not kept while nobody looks at them.
            self.handwriting.page = Page::default();
            return;
        }
        self.handwriting.page.poll(ctx);
        self.handwriting_window(ctx);
    }

    fn handwriting_window(&mut self, ctx: &egui::Context) {
        let spec = native_window::ToolSpec {
            title: t!("handwriting.window"),
            default_size: [560.0, 480.0],
            min_size: [420.0, 340.0],
            on_top: true,
        };
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let sign = crate::commands::COMMANDS
            .iter()
            .find(|c| c.action == Action::SignDocument)
            .is_some_and(|c| c.is_enabled(&self.command_state()));
        let mut state = self.cfg.handwriting_window.clone();
        let before = (self.cfg.handwriting_blue, self.cfg.handwriting_width);
        let (mut blue, mut width) = before;
        let mut ask = None;
        let dialog = &mut self.handwriting;
        let page = &mut dialog.page;
        dialog.window.show(ctx, native, &spec, &mut state, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(t!("handwriting.note")).strong());
                let link = ui
                    .add_enabled(sign, egui::Link::new(t!("handwriting.sign_link")))
                    .on_hover_text(t!("handwriting.sign_link.tip"));
                if link.clicked() {
                    ask = Some(Ask::SignDocument);
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(t!("handwriting.colour"));
                let changed = ui
                    .radio_value(&mut blue, false, t!("handwriting.black"))
                    .changed()
                    | ui.radio_value(&mut blue, true, t!("handwriting.blue"))
                        .changed();
                if changed {
                    ask = Some(Ask::Colour);
                }
            });
            if let Some(error) = &page.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            let [r, g, b] = handwriting::colour(blue);
            let ink = Color32::from_rgb(r, g, b);
            let asked = match &mut page.mode {
                Mode::List => list_ui(ui, &mut page.cards, page.listing.is_some(), ink),
                Mode::Draw(drawing) => draw_ui(ui, drawing, &mut width, ink),
                Mode::Picture(picture) => picture_ui(ui, picture, ink),
                Mode::Delete(path, name) => delete_ui(ui, path, name),
            };
            match asked {
                Some(Step::Ask(a)) => ask = Some(a),
                Some(Step::Go(mode)) => {
                    page.mode = mode;
                    page.error = None;
                }
                None => {}
            }
        });
        if state != self.cfg.handwriting_window {
            self.cfg.handwriting_window = state;
            self.cfg_dirty = true;
        }
        if before != (blue, width) {
            (self.cfg.handwriting_blue, self.cfg.handwriting_width) = (blue, width);
            self.cfg_dirty = true;
        }
        if let Some(ask) = ask {
            self.signature_asked(ctx, ask);
        }
    }

    fn signature_asked(&mut self, ctx: &egui::Context, ask: Ask) {
        match ask {
            Ask::Choose(index) => {
                let Some(card) = self.handwriting.page.cards.get(index) else {
                    return;
                };
                let saved = card.saved.clone();
                let blue = self.cfg.handwriting_blue;
                match self
                    .stamps
                    .choose_signature(saved.name, saved.path, saved.ink, blue)
                {
                    Ok(()) => {
                        self.set_tool("stamp");
                        self.handwriting.window.close();
                    }
                    Err(e) => self.handwriting.page.error = Some(stamps::error_text(e)),
                }
            }
            Ask::ConfirmDelete(path) => {
                match store::delete(&path) {
                    Ok(()) => self.stamps.forget_signature(&path),
                    Err(e) => {
                        self.handwriting.page.error =
                            Some(t!("handwriting.error.delete", error = e.to_string()));
                    }
                }
                self.handwriting.page.mode = Mode::List;
                self.list_signatures(ctx);
            }
            Ask::PickPicture => {
                let picked = crate::modal::pick_file(
                    rfd::FileDialog::new()
                        .set_title(t!("stamp.pick_file"))
                        .add_filter(t!("stamp.filter"), &["png", "jpg", "jpeg"]),
                );
                let Some(path) = picked else {
                    return;
                };
                self.handwriting.page.error = None;
                self.handwriting.page.mode = Mode::Picture(Box::new(FromPicture {
                    loading: on_thread(ctx, move || load_photo(path)),
                    photo: None,
                    strength: 0.5,
                    running: None,
                    result: None,
                    texture: None,
                    name: t!("handwriting.default_name"),
                }));
            }
            Ask::Save(ink, name) => {
                let Some(folder) = folder() else {
                    return;
                };
                let fallback = t!("handwriting.default_name");
                match store::save(&folder, &name, &fallback, &ink) {
                    Ok(_) => {
                        self.handwriting.page.mode = Mode::List;
                        self.handwriting.page.error = None;
                        self.list_signatures(ctx);
                    }
                    Err(e) => {
                        self.handwriting.page.error =
                            Some(t!("handwriting.error.save", error = e.to_string()));
                    }
                }
            }
            Ask::Colour => self.stamps.recolour_signature(self.cfg.handwriting_blue),
            Ask::SignDocument => {
                // The window stays on top of others: it would hide the one that opens.
                self.handwriting.window.close();
                self.run_action(ctx, Action::SignDocument);
            }
        }
    }
}

impl Page {
    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(saved) = take(&mut self.listing) {
            self.cards = saved
                .into_iter()
                .map(|saved| Card {
                    saved,
                    texture: None,
                })
                .collect();
        }
        let Mode::Picture(picture) = &mut self.mode else {
            return;
        };
        if let Some(loaded) = take(&mut picture.loading) {
            match loaded {
                Ok(photo) => picture.photo = Some(Arc::new(photo)),
                Err(message) => self.error = Some(message),
            }
        }
        if let Some((strength, made)) = take(&mut picture.running) {
            picture.texture = made
                .as_ref()
                .ok()
                .map(|ink| texture(ctx, "signature.preview", ink));
            picture.result = Some((strength, made));
        }
        // A slider that moved while a job ran gets one more when that one is done.
        if picture.running.is_none()
            && let Some(photo) = &picture.photo
            && picture
                .result
                .as_ref()
                .is_none_or(|(made, _)| *made != picture.strength)
        {
            let (photo, strength) = (photo.clone(), picture.strength);
            picture.running = on_thread(ctx, move || (strength, photo.ink(strength).map(Arc::new)));
        }
    }
}

/// A change of the window itself, or something for the program.
enum Step {
    Go(Mode),
    Ask(Ask),
}

/// White ink on nothing: tinted with the colour when it is painted.
fn texture(ctx: &egui::Context, name: &str, ink: &Ink) -> TextureHandle {
    let size = [ink.width as usize, ink.height as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, &ink.rgba([255; 3]));
    let options = egui::TextureOptions {
        mipmap_mode: Some(egui::TextureFilter::Linear),
        ..egui::TextureOptions::LINEAR
    };
    ctx.load_texture(name, image, options)
}

/// Paints the signature as large as fits into `area`, in its middle.
fn paint_ink(painter: &egui::Painter, area: Rect, texture: &TextureHandle, ink: Color32) {
    let size = texture.size_vec2();
    let scale = (area.width() / size.x).min(area.height() / size.y);
    let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    let to = Rect::from_center_size(area.center(), size * scale);
    painter.image(texture.id(), to, whole, ink);
}

fn list_ui(ui: &mut egui::Ui, cards: &mut [Card], reading: bool, ink: Color32) -> Option<Step> {
    let mut step = None;
    ui.horizontal(|ui| {
        if ui.button(t!("handwriting.draw")).clicked() {
            step = Some(Step::Go(Mode::Draw(Drawing {
                strokes: Vec::new(),
                down: false,
                name: t!("handwriting.default_name"),
            })));
        }
        if ui.button(t!("handwriting.from_picture")).clicked() {
            step = Some(Step::Ask(Ask::PickPicture));
        }
    });
    ui.weak(t!("handwriting.folder_note"));
    ui.separator();
    if cards.is_empty() && !reading {
        ui.weak(t!("handwriting.none"));
    }
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (index, card) in cards.iter_mut().enumerate() {
                let name = &card.saved.name;
                let texture = card
                    .texture
                    .get_or_insert_with(|| texture(ui.ctx(), "signature.saved", &card.saved.ink));
                ui.horizontal(|ui| {
                    let size = Vec2::new(240.0, 72.0);
                    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                    response
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                    let response = response.on_hover_text(t!("handwriting.choose.tip"));
                    let frame = if response.hovered() || response.has_focus() {
                        ui.visuals().selection.stroke.color
                    } else {
                        Color32::GRAY
                    };
                    ui.painter().rect_filled(rect, 4.0, Color32::WHITE);
                    ui.painter().rect_stroke(
                        rect,
                        4.0,
                        Stroke::new(1.0, frame),
                        egui::StrokeKind::Inside,
                    );
                    paint_ink(ui.painter(), rect.shrink(6.0), texture, ink);
                    if response.clicked() {
                        step = Some(Step::Ask(Ask::Choose(index)));
                    }
                    ui.label(name);
                    if ui.button(t!("handwriting.delete")).clicked() {
                        let path = card.saved.path.clone();
                        step = Some(Step::Go(Mode::Delete(path, name.clone())));
                    }
                });
            }
        });
    step
}

fn delete_ui(ui: &mut egui::Ui, path: &std::path::Path, name: &str) -> Option<Step> {
    let mut step = None;
    ui.separator();
    ui.label(t!("handwriting.delete.ask", name = name));
    ui.horizontal(|ui| {
        if ui.button(t!("handwriting.delete")).clicked() {
            step = Some(Step::Ask(Ask::ConfirmDelete(path.to_owned())));
        }
        if ui.button(t!("handwriting.cancel")).clicked() {
            step = Some(Step::Go(Mode::List));
        }
    });
    step
}

/// The name, Save and Cancel under a new signature.
fn save_row(ui: &mut egui::Ui, name: &mut String, ready: bool) -> (bool, bool) {
    ui.horizontal(|ui| {
        ui.label(t!("handwriting.name"));
        ui.add(egui::TextEdit::singleline(name).desired_width(180.0));
        let save = ui
            .add_enabled(ready, egui::Button::new(t!("handwriting.save")))
            .clicked();
        let cancel = ui.button(t!("handwriting.cancel")).clicked();
        (save, cancel)
    })
    .inner
}

fn draw_ui(
    ui: &mut egui::Ui,
    drawing: &mut Drawing,
    width: &mut f32,
    ink: Color32,
) -> Option<Step> {
    ui.weak(t!("handwriting.draw.hint"));
    ui.horizontal(|ui| {
        let drawn = !drawing.strokes.is_empty();
        if ui
            .add_enabled(drawn, egui::Button::new(t!("handwriting.undo")))
            .clicked()
        {
            drawing.strokes.pop();
        }
        if ui
            .add_enabled(drawn, egui::Button::new(t!("handwriting.clear")))
            .clicked()
        {
            drawing.strokes.clear();
        }
        ui.label(t!("handwriting.width"));
        ui.add(egui::Slider::new(width, 1.0..=8.0).fixed_decimals(1));
    });
    let size = Vec2::new(
        ui.available_width(),
        (ui.available_width() * 0.4).min(260.0),
    );
    // Sensing the drag keeps it from moving the window inside the main one.
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    take_strokes(ui, drawing, rect, &response);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, Color32::WHITE);
    let base = rect.top() + rect.height() * 0.72;
    painter.hline(
        rect.left() + 16.0..=rect.right() - 16.0,
        base,
        Stroke::new(1.0, Color32::from_gray(190)),
    );
    for stroke in &drawing.strokes {
        let points: Vec<Pos2> = strokes::smooth(stroke)
            .into_iter()
            .map(|(x, y)| rect.min + Vec2::new(x, y))
            .collect();
        // Round ends.
        if let (Some(&first), Some(&last)) = (points.first(), points.last()) {
            painter.circle_filled(first, *width / 2.0, ink);
            painter.circle_filled(last, *width / 2.0, ink);
        }
        painter.add(egui::Shape::line(points, Stroke::new(*width, ink)));
    }
    ui.add_space(4.0);
    let ready = !drawing.strokes.is_empty();
    let (save, cancel) = save_row(ui, &mut drawing.name, ready);
    if save && let Some(made) = strokes::rasterise(&drawing.strokes, *width) {
        return Some(Step::Ask(Ask::Save(made, drawing.name.clone())));
    }
    cancel.then_some(Step::Go(Mode::List))
}

/// Follows every pointer event of the frame, not only where the pointer ended up: fast strokes
/// keep their shape, and a press and release in one frame is a dot.
fn take_strokes(ui: &egui::Ui, drawing: &mut Drawing, rect: Rect, response: &egui::Response) {
    let over =
        response.contains_pointer() || response.is_pointer_button_down_on() || response.clicked();
    let relative = |at: Pos2| {
        let at = rect.clamp(at) - rect.min;
        (at.x, at.y)
    };
    let events = ui.input(|i| i.events.clone());
    for event in events {
        match event {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                ..
            } => {
                if pressed && over && rect.contains(pos) {
                    drawing.strokes.push(vec![relative(pos)]);
                    drawing.down = true;
                } else if !pressed && drawing.down {
                    if let Some(stroke) = drawing.strokes.last_mut() {
                        stroke.push(relative(pos));
                    }
                    drawing.down = false;
                }
            }
            egui::Event::PointerMoved(pos) if drawing.down => {
                if let Some(stroke) = drawing.strokes.last_mut() {
                    stroke.push(relative(pos));
                }
            }
            egui::Event::PointerGone => drawing.down = false,
            _ => {}
        }
    }
    // A release that never arrived (another window took the pointer).
    if drawing.down && !ui.input(|i| i.pointer.primary_down()) {
        drawing.down = false;
    }
}

fn picture_ui(ui: &mut egui::Ui, picture: &mut FromPicture, ink: Color32) -> Option<Step> {
    let mut step = None;
    ui.weak(t!("handwriting.picture.hint"));
    let transparent = picture.photo.as_ref().is_some_and(|p| p.is_transparent());
    ui.horizontal(|ui| {
        ui.add_enabled_ui(!transparent, |ui| {
            ui.label(t!("handwriting.strength"))
                .on_hover_text(t!("handwriting.strength.tip"));
            ui.add(egui::Slider::new(&mut picture.strength, 0.0..=1.0).show_value(false));
        });
        if ui.button(t!("handwriting.other_picture")).clicked() {
            step = Some(Step::Ask(Ask::PickPicture));
        }
    });
    if transparent {
        ui.weak(t!("handwriting.transparent"));
    }
    let size = Vec2::new(
        ui.available_width(),
        (ui.available_width() * 0.4).min(260.0),
    );
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    checkerboard(ui, rect);
    if let Some(texture) = &picture.texture {
        paint_ink(ui.painter(), rect.shrink(8.0), texture, ink);
    }
    match &picture.result {
        Some((_, Err(NoInk::Nothing))) => {
            ui.colored_label(ui.visuals().warn_fg_color, t!("handwriting.error.nothing"));
        }
        Some((_, Err(NoInk::Everything))) => {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                t!("handwriting.error.everything"),
            );
        }
        _ if picture.loading.is_some() => {
            ui.weak(t!("handwriting.reading"));
        }
        _ if picture.running.is_some() => {
            ui.weak(t!("handwriting.working"));
        }
        _ => {}
    }
    // Only what is shown is saved.
    let made = match &picture.result {
        Some((strength, Ok(made))) if *strength == picture.strength => Some(made),
        _ => None,
    };
    let (save, cancel) = save_row(ui, &mut picture.name, made.is_some());
    if save && let Some(made) = made {
        return Some(Step::Ask(Ask::Save(Ink::clone(made), picture.name.clone())));
    }
    if cancel {
        return Some(Step::Go(Mode::List));
    }
    step
}

/// Grey and white squares, so that what is see-through shows.
fn checkerboard(ui: &egui::Ui, rect: Rect) {
    const SIDE: f32 = 12.0;
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::WHITE);
    let (columns, rows) = (
        (rect.width() / SIDE).ceil() as usize,
        (rect.height() / SIDE).ceil() as usize,
    );
    for row in 0..rows {
        for column in (row % 2..columns).step_by(2) {
            let min = rect.min + Vec2::new(column as f32, row as f32) * SIDE;
            let square = Rect::from_min_size(min, Vec2::splat(SIDE));
            painter.rect_filled(square, 0.0, Color32::from_gray(205));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One frame of a headless window with the drawing page and these events.
    fn frame(ctx: &egui::Context, drawing: &mut Drawing, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(560.0, 480.0))),
            events,
            ..Default::default()
        };
        let mut width = 3.0;
        let mut out = ctx.run_ui(input, |ui| {
            draw_ui(ui, drawing, &mut width, Color32::BLACK);
        });
        out.textures_delta.clear();
    }

    fn button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn every_pointer_position_of_a_frame_goes_into_the_stroke() {
        let ctx = egui::Context::default();
        let mut drawing = Drawing {
            strokes: Vec::new(),
            down: false,
            name: String::new(),
        };
        // The first frames lay the window out.
        let start = Pos2::new(100.0, 130.0);
        for _ in 0..2 {
            frame(&ctx, &mut drawing, vec![egui::Event::PointerMoved(start)]);
        }
        let moved = |x| egui::Event::PointerMoved(Pos2::new(x, 130.0));
        frame(
            &ctx,
            &mut drawing,
            vec![button(start, true), moved(120.0), moved(150.0)],
        );
        frame(
            &ctx,
            &mut drawing,
            vec![moved(170.0), button(Pos2::new(180.0, 130.0), false)],
        );
        assert_eq!(drawing.strokes.len(), 1);
        assert_eq!(drawing.strokes[0].len(), 5);
        assert!(!drawing.down);
        // A press and release within one frame is a dot, and a move without the button nothing.
        let at = Pos2::new(180.0, 130.0);
        frame(
            &ctx,
            &mut drawing,
            vec![button(at, true), button(at, false), moved(300.0)],
        );
        frame(&ctx, &mut drawing, vec![moved(310.0)]);
        assert_eq!(drawing.strokes.len(), 2);
        assert_eq!(drawing.strokes[1].len(), 2);
    }

    #[test]
    fn the_pages_of_the_window_are_drawn() {
        let ctx = egui::Context::default();
        let ink = Arc::new(Ink {
            width: 4,
            height: 2,
            alpha: vec![255; 8],
        });
        let mut cards = [Card {
            saved: Saved {
                name: "Initials".into(),
                path: PathBuf::new(),
                ink: ink.clone(),
            },
            texture: None,
        }];
        let mut picture = FromPicture {
            loading: None,
            photo: None,
            strength: 0.5,
            running: None,
            result: Some((0.5, Ok(ink))),
            texture: None,
            name: String::new(),
        };
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert!(list_ui(ui, &mut cards, false, Color32::BLACK).is_none());
            assert!(picture_ui(ui, &mut picture, Color32::BLACK).is_none());
            assert!(delete_ui(ui, std::path::Path::new("x"), "Initials").is_none());
        });
        out.textures_delta.clear();
        assert!(cards[0].texture.is_some());
    }
}
