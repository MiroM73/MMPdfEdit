//! Stamps and images in the program (#99): which stamp the Stamp tool places, the window that
//! offers them, the user's own pictures (the `stamps` folder next to the settings), and reading
//! pictures from files and the clipboard on a thread of their own.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use crate::app::*;
use crate::config::Config;
use crate::handwriting::{self, Ink};
use crate::pdf::picture::{EncodedImage, PictureError};
use crate::pdf::stamp::{StampLook, normalised, picture_size, same_angle, text_layout};
use crate::tools::stamps::StampChoice;

/// The text stamps: the key of the label and its colour.
const BUILT_IN: [(&str, [u8; 3]); 8] = [
    ("stamp.approved", [20, 130, 50]),
    ("stamp.rejected", [200, 30, 30]),
    ("stamp.draft", [110, 110, 110]),
    ("stamp.confidential", [200, 30, 30]),
    ("stamp.received", [30, 80, 190]),
    ("stamp.paid", [20, 130, 50]),
    ("stamp.copy", [30, 80, 190]),
    ("stamp.checked", [20, 130, 50]),
];

const OPACITIES: [f32; 4] = [1.0, 0.75, 0.5, 0.25];

#[derive(Clone)]
enum Chosen {
    /// Index into [`BUILT_IN`].
    Text(usize),
    Picture {
        name: String,
        image: Arc<EncodedImage>,
    },
    /// A saved handwritten signature (#259): placed like a picture, never see-through. `image`
    /// is `ink` in the colour chosen.
    Signature {
        name: String,
        path: PathBuf,
        ink: Arc<Ink>,
        image: Arc<EncodedImage>,
    },
}

/// What is done with a picture once it is read.
enum Purpose {
    /// The next clicks of the Stamp tool place it.
    Choose,
    /// It goes to the middle of the current page of the document.
    Paste(DocId),
}

type Read = (String, Result<EncodedImage, String>, Purpose);

pub(in crate::app) struct StampState {
    pub(in crate::app) window: native_window::ToolWindow,
    chosen: Option<Chosen>,
    reading: Option<Receiver<Read>>,
    /// The pictures of the stamps folder (read when the window opens).
    library: Vec<(String, PathBuf)>,
    /// The angle being dragged or typed in the bar; it is applied when the edit ends.
    angle_edit: Option<f32>,
}

impl Default for StampState {
    fn default() -> Self {
        Self {
            window: native_window::ToolWindow::new("stamps"),
            chosen: None,
            reading: None,
            library: Vec::new(),
            angle_edit: None,
        }
    }
}

impl StampState {
    /// The next clicks of the Stamp tool place this signature.
    pub(in crate::app) fn choose_signature(
        &mut self,
        name: String,
        path: PathBuf,
        ink: Arc<Ink>,
        blue: bool,
    ) -> Result<(), PictureError> {
        let image = Arc::new(ink.image(handwriting::colour(blue))?);
        // A picture still being read must not take its place.
        self.reading = None;
        self.chosen = Some(Chosen::Signature {
            name,
            path,
            ink,
            image,
        });
        Ok(())
    }

    /// The colour was changed: it holds for the chosen signature from now on.
    pub(in crate::app) fn recolour_signature(&mut self, blue: bool) {
        if let Some(Chosen::Signature { ink, image, .. }) = &mut self.chosen
            && let Ok(made) = ink.image(handwriting::colour(blue))
        {
            *image = Arc::new(made);
        }
    }

    /// The signature of this file was deleted.
    pub(in crate::app) fn forget_signature(&mut self, deleted: &Path) {
        if matches!(&self.chosen, Some(Chosen::Signature { path, .. }) if path == deleted) {
            self.chosen = None;
        }
    }
}

fn folder() -> Option<PathBuf> {
    Config::dir().map(|d| d.join("stamps"))
}

/// The PNG and JPEG files of a folder, by name.
fn pictures_in(folder: &Path) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                ["png", "jpg", "jpeg"]
                    .iter()
                    .any(|k| e.eq_ignore_ascii_case(k))
            })
        })
        .filter_map(|path| Some((path.file_stem()?.to_string_lossy().into_owned(), path)))
        .collect();
    found.sort_by_key(|(name, _)| name.to_lowercase());
    found
}

pub(in crate::app) fn error_text(error: PictureError) -> String {
    match error {
        PictureError::Unreadable => t!("stamp.error.unreadable"),
        PictureError::UnsupportedJpeg => t!("stamp.error.jpeg"),
        PictureError::TooBig => t!("stamp.error.big"),
    }
}

fn pick_picture() -> Option<PathBuf> {
    crate::modal::pick_file(
        rfd::FileDialog::new()
            .set_title(t!("stamp.pick_file"))
            .add_filter(t!("stamp.filter"), &["png", "jpg", "jpeg"]),
    )
}

impl App {
    /// The ribbon's Stamp: the tool, and the window to choose from.
    pub(in crate::app) fn open_stamps(&mut self) {
        self.set_tool("stamp");
        self.stamps.library = folder().map(|f| pictures_in(&f)).unwrap_or_default();
        self.stamps.window.open();
    }

    /// Add Image: a picture file that the next click puts on the page.
    pub(in crate::app) fn add_image(&mut self, ctx: &egui::Context) {
        if let Some(path) = pick_picture() {
            self.read_picture(ctx, path);
        }
    }

    fn read_picture(&mut self, ctx: &egui::Context, path: PathBuf) {
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let max = self.cfg.stamp_max_px;
        self.on_reader(ctx, name, Purpose::Choose, move || {
            let bytes =
                std::fs::read(&path).map_err(|e| t!("stamp.error.file", error = e.to_string()))?;
            EncodedImage::from_file(bytes, max).map_err(error_text)
        });
    }

    /// Reads and encodes a picture on a thread of its own.
    fn on_reader(
        &mut self,
        ctx: &egui::Context,
        name: String,
        purpose: Purpose,
        read: impl FnOnce() -> Result<EncodedImage, String> + Send + 'static,
    ) {
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("picture".into())
            .spawn(move || {
                let _ = tx.send((name, read(), purpose));
                repaint.request_repaint();
            });
        if spawned.is_ok() {
            self.stamps.reading = Some(rx);
        }
    }

    /// The stamp a click would place; `None` while there is none, or the font of a text stamp is
    /// not read yet.
    pub(in crate::app) fn stamp_choice(&self) -> Option<StampChoice> {
        if self.cfg.tool != "stamp" {
            return None;
        }
        let opacity = self.cfg.stamp_opacity.clamp(0.05, 1.0);
        let angle = normalised(self.cfg.stamp_angle);
        match self.stamps.chosen.as_ref()? {
            Chosen::Picture { image, .. } => Some(StampChoice {
                look: StampLook::Image(image.clone()),
                natural: picture_size(image.shown_size()),
                opacity,
                angle,
            }),
            // Whatever the bar says about opacity.
            Chosen::Signature { image, .. } => Some(StampChoice {
                look: StampLook::Image(image.clone()),
                natural: handwriting::page_size(image.shown_size()),
                opacity: 1.0,
                angle,
            }),
            Chosen::Text(index) => {
                let (key, color) = *BUILT_IN.get(*index)?;
                let font = &self.typing.style.as_ref()?.font;
                let label = crate::i18n::tr(key).to_uppercase();
                let mut line = String::new();
                if self.cfg.stamp_dated {
                    line = chrono::Local::now().format("%Y-%m-%d").to_string();
                    let author = self.cfg.comment_author.trim();
                    if !author.is_empty() {
                        line = format!("{author}, {line}");
                    }
                }
                let layout = text_layout(font, &label, &line);
                Some(StampChoice {
                    look: StampLook::Text {
                        label,
                        line,
                        color,
                        font: font.name().to_owned(),
                    },
                    natural: (layout.width, layout.height),
                    opacity,
                    angle,
                })
            }
        }
    }

    /// Every frame: a picture that was read, a pasted one, and the window.
    pub(in crate::app) fn stamp_frame(&mut self, ctx: &egui::Context) {
        self.take_picture();
        self.stamps_window(ctx);
    }

    /// A picture from the clipboard: it goes to the middle of what is seen of the page.
    pub(in crate::app) fn paste_picture(
        &mut self,
        ctx: &egui::Context,
        image: Arc<egui::ColorImage>,
    ) {
        let Some(doc) = self.doc() else {
            return;
        };
        let id = doc.id;
        let max = self.cfg.stamp_max_px;
        self.on_reader(ctx, t!("stamp.pasted"), Purpose::Paste(id), move || {
            let [width, height] = image.size;
            let pixels = image
                .pixels
                .iter()
                .flat_map(|p| p.to_srgba_unmultiplied())
                .collect();
            let size = |v: usize| u32::try_from(v).map_err(|_| error_text(PictureError::TooBig));
            EncodedImage::from_pixels(size(width)?, size(height)?, 4, pixels, max)
                .map_err(error_text)
        });
    }

    fn take_picture(&mut self) {
        let Some(rx) = &self.stamps.reading else {
            return;
        };
        let (name, read, purpose) = match rx.try_recv() {
            Ok(read) => read,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.stamps.reading = None;
                return;
            }
        };
        self.stamps.reading = None;
        let image = match read {
            Ok(image) => Arc::new(image),
            Err(message) => {
                self.info(message);
                return;
            }
        };
        match purpose {
            Purpose::Choose => {
                self.set_tool("stamp");
                self.stamps.chosen = Some(Chosen::Picture { name, image });
                self.stamps.window.close();
            }
            Purpose::Paste(id) => {
                let opacity = self.cfg.stamp_opacity.clamp(0.05, 1.0);
                // The tool that shows the handles of the new picture.
                self.set_tool("stamp");
                // The document it was pasted into, in whichever window it is shown.
                if self.window_showing(id).is_some()
                    && let Some(doc) = self.doc_by_id(id)
                {
                    let centre = doc.view.view_centre;
                    let page = centre.map_or(doc.view.current, |c| c.page);
                    let Some(&size) = doc.pages.get(page) else {
                        return;
                    };
                    let at = centre.map_or((size.width / 2.0, size.height / 2.0), |c| (c.x, c.y));
                    let choice = StampChoice {
                        natural: picture_size(image.shown_size()),
                        look: StampLook::Image(image),
                        opacity,
                        angle: 0.0,
                    };
                    doc.edit.place_stamp(page, at, size, choice);
                }
            }
        }
    }

    /// The bar under the tabs while the Stamp tool is chosen.
    pub(in crate::app) fn stamp_bar(&mut self, ui: &mut egui::Ui) {
        let before = (self.cfg.stamp_opacity, self.cfg.stamp_dated);
        ui.horizontal(|ui| {
            if ui.button(t!("stamp.open")).clicked() {
                self.open_stamps();
            }
            ui.separator();
            let signature = matches!(self.stamps.chosen, Some(Chosen::Signature { .. }));
            ui.add_enabled_ui(!signature, |ui| ui.label(t!("stamp.opacity")));
            let percent = |v: f32| format!("{} %", (v * 100.0).round());
            ui.add_enabled_ui(!signature, |ui| {
                let shown = if signature {
                    1.0
                } else {
                    self.cfg.stamp_opacity
                };
                egui::ComboBox::from_id_salt("stamp.opacity")
                    .selected_text(percent(shown))
                    .width(uizoom::px(ui.ctx(), 70.0))
                    .show_ui(ui, |ui| {
                        for v in OPACITIES {
                            ui.selectable_value(&mut self.cfg.stamp_opacity, v, percent(v));
                        }
                    });
            });
            ui.separator();
            self.angle_controls(ui);
            ui.separator();
            ui.checkbox(&mut self.cfg.stamp_dated, t!("stamp.dated"));
            ui.separator();
            let name = match &self.stamps.chosen {
                _ if self.stamps.reading.is_some() => None,
                Some(Chosen::Text(i)) => BUILT_IN.get(*i).map(|(key, _)| crate::i18n::tr(key)),
                Some(Chosen::Picture { name, .. } | Chosen::Signature { name, .. }) => {
                    Some(name.clone())
                }
                None => None,
            };
            ui.weak(match name {
                Some(name) => t!("stamp.chosen", name = name),
                None if self.stamps.reading.is_some() => t!("stamp.loading"),
                None => t!("stamp.none"),
            });
        });
        self.cfg_dirty |= before != (self.cfg.stamp_opacity, self.cfg.stamp_dated);
    }

    /// The rotation: a value in whole degrees and the steps of 15. It is the angle of the next
    /// stamp and, while one is picked, turns that one (one undo step per edit).
    fn angle_controls(&mut self, ui: &mut egui::Ui) {
        let picked = self
            .doc()
            .and_then(|d| d.edit.picked_stamp())
            .map(|(_, s)| (s.angle, s.can_turn()));
        let current = picked.map_or(self.cfg.stamp_angle, |(angle, _)| angle);
        let mut shown = self.stamps.angle_edit.unwrap_or(current);
        let mut commit = None;
        ui.add_enabled_ui(picked.is_none_or(|(_, can)| can), |ui| {
            ui.label(t!("stamp.angle"))
                .on_hover_text(t!("stamp.angle.tip"));
            let value = ui.add(
                egui::DragValue::new(&mut shown)
                    .speed(1.0)
                    .fixed_decimals(0)
                    .suffix("°"),
            );
            if value.changed() {
                self.stamps.angle_edit = Some(shown);
            }
            if (value.drag_stopped() || value.lost_focus())
                && let Some(edited) = self.stamps.angle_edit.take()
            {
                commit = Some(edited.round());
            }
            let steps = (0..24).map(|i| i as f32 * 15.0);
            egui::ComboBox::from_id_salt("stamp.angle")
                .selected_text("")
                .width(uizoom::px(ui.ctx(), 24.0))
                .show_ui(ui, |ui| {
                    for step in steps {
                        let chosen = same_angle(step, current);
                        if ui.selectable_label(chosen, format!("{step:.0}°")).clicked() {
                            commit = Some(step);
                        }
                    }
                });
            if ui.small_button("-15°").clicked() {
                commit = Some(current - 15.0);
            }
            if ui.small_button("+15°").clicked() {
                commit = Some(current + 15.0);
            }
        });
        if let Some(angle) = commit {
            self.turn_stamps(normalised(angle));
        }
    }

    /// Sets the angle of the next stamps and turns the picked one.
    fn turn_stamps(&mut self, angle: f32) {
        self.stamps.angle_edit = None;
        if !same_angle(self.cfg.stamp_angle, angle) {
            self.cfg.stamp_angle = angle;
            self.cfg_dirty = true;
        }
        if !self.printing_active()
            && let Some(doc) = self.doc_mut()
            && let Some((key, page)) = doc.edit.picked_stamp().map(|(k, s)| (k, s.page))
            && let Some(&size) = doc.pages.get(page)
        {
            doc.edit.turn_stamp(key, angle, size);
        }
    }

    fn stamps_window(&mut self, ctx: &egui::Context) {
        if !self.stamps.window.is_open() {
            return;
        }
        let spec = native_window::ToolSpec {
            title: t!("stamp.window"),
            default_size: [360.0, 420.0],
            min_size: [260.0, 200.0],
            on_top: true,
        };
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let mut window = std::mem::replace(
            &mut self.stamps.window,
            native_window::ToolWindow::new("stamps"),
        );
        let mut state = std::mem::take(&mut self.cfg.stamp_window);
        let before = state.clone();
        let library = self.stamps.library.clone();
        let (mut chosen, mut picture, mut add) = (None, None, false);
        window.show(ctx, native, &spec, &mut state, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.strong(t!("stamp.text"));
                    ui.horizontal_wrapped(|ui| {
                        for (index, (key, [r, g, b])) in BUILT_IN.into_iter().enumerate() {
                            let color = egui::Color32::from_rgb(r, g, b);
                            let text = egui::RichText::new(crate::i18n::tr(key).to_uppercase())
                                .color(color)
                                .strong()
                                .size(16.0);
                            let button = egui::Button::new(text)
                                .fill(egui::Color32::WHITE)
                                .stroke(egui::Stroke::new(2.0, color));
                            if ui.add(button).clicked() {
                                chosen = Some(index);
                            }
                        }
                    });
                    ui.separator();
                    ui.strong(t!("stamp.images"));
                    if library.is_empty() {
                        ui.weak(t!("stamp.no_images"));
                    }
                    for (name, path) in &library {
                        if ui.button(name).clicked() {
                            picture = Some(path.clone());
                        }
                    }
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(t!("stamp.add_library")).clicked() {
                            add = true;
                        }
                        if ui.button(t!("stamp.open_folder")).clicked()
                            && let Some(folder) = folder()
                            && std::fs::create_dir_all(&folder).is_ok()
                        {
                            let _ = open::that_detached(folder);
                        }
                    });
                });
        });
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.stamp_window = state;
        self.stamps.window = window;
        if let Some(index) = chosen {
            self.set_tool("stamp");
            self.stamps.chosen = Some(Chosen::Text(index));
            self.stamps.window.close();
        }
        if let Some(path) = picture {
            self.read_picture(ctx, path);
        }
        if add {
            self.add_to_library();
        }
    }

    /// Copies a picture into the stamps folder.
    fn add_to_library(&mut self) {
        let (Some(path), Some(folder)) = (pick_picture(), folder()) else {
            return;
        };
        let Some(name) = path.file_name() else {
            return;
        };
        let copied =
            std::fs::create_dir_all(&folder).and_then(|()| std::fs::copy(&path, folder.join(name)));
        if let Err(e) = copied {
            self.info(t!("stamp.error.file", error = e.to_string()));
        }
        self.stamps.library = pictures_in(&folder);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pictures_of_the_folder_are_listed_by_name() {
        let dir = std::env::temp_dir().join(format!("mmpdfedit-stamps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for file in ["b.PNG", "A.jpg", "note.txt", "c.jpeg"] {
            std::fs::write(dir.join(file), b"x").unwrap();
        }
        let names: Vec<String> = pictures_in(&dir).into_iter().map(|p| p.0).collect();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(names, ["A", "b", "c"]);
        assert!(pictures_in(Path::new("no-such-folder")).is_empty());
    }
}
