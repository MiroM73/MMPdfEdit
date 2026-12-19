//! The Scan window (Convert → Scan…, #17): choose a scanner, the resolution and the colour mode,
//! scan a page at a time (the page is encoded on the scanning thread and shown as a thumbnail),
//! and put the pages into a new document or into the open one. Nothing of a document changes
//! before *Create* / *Add*, and the pages stay in the window when the file dialog is cancelled.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::dialogs::insert::Place;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::pdf::edit::{ImportSet, PageOp};
use crate::save::{self, Content};
use crate::scan::{
    self, ColorMode, ScanCaps, ScanControl, ScanDevice, ScanError, ScanSettings, ScannedPage,
};

/// What a thread of the window answers.
enum Answer {
    Devices(Result<Vec<ScanDevice>, String>),
    Caps(String, Result<ScanCaps, String>),
    Page(Result<ScannedPage, ScanError>),
    Written(Result<std::path::PathBuf, String>),
}

struct Entry {
    page: ScannedPage,
    thumb: egui::TextureHandle,
}

#[derive(Default)]
pub(in crate::app) struct ScanDialog {
    devices: Option<Vec<ScanDevice>>,
    /// The scanner whose resolutions are known (or asked for).
    caps: Option<(String, Vec<u32>)>,
    /// A thread is asking the system (devices or capabilities).
    asking: bool,
    scanning: Option<Arc<ScanControl>>,
    /// The new document is being built and written on a thread.
    writing: bool,
    rx: Option<Receiver<Answer>>,
    pages: Vec<Entry>,
    error: Option<String>,
    /// For the threads, to wake the window when they have answered (set by the window itself).
    ctx: Option<egui::Context>,
    /// The window was just opened and has not listed the scanners yet.
    want_list: bool,
}

impl ScanDialog {
    /// The scanner is asked, scans, or the document is written.
    pub(in crate::app) fn running(&self) -> bool {
        self.asking || self.scanning.is_some() || self.writing
    }
}

enum Request {
    Refresh,
    Scan,
    Cancel,
    Remove(usize),
    /// Turn a page clockwise by 90 degrees (+1) or back (-1).
    Turn(usize, i32),
    Clear,
    Finish,
    Close,
}

/// The settings the window edits, as they are kept in `Config`.
#[derive(Clone, PartialEq)]
struct Choice {
    device: String,
    dpi: u32,
    mode: u8,
    quality: u8,
    target: u8,
    paper: u8,
    custom: (f32, f32),
}

fn mode_name(mode: ColorMode) -> String {
    match mode {
        ColorMode::Colour => t!("scan.mode.colour"),
        ColorMode::Grey => t!("scan.mode.grey"),
        ColorMode::BlackWhite => t!("scan.mode.bw"),
    }
}

fn paper_name(paper: scan::Paper) -> String {
    match paper {
        scan::Paper::Whole => t!("scan.paper.whole"),
        scan::Paper::A4 => "A4 (210 × 297 mm)".to_owned(),
        scan::Paper::A5 => "A5 (148 × 210 mm)".to_owned(),
        scan::Paper::Letter => "Letter (8.5 × 11 in)".to_owned(),
        scan::Paper::Legal => "Legal (8.5 × 14 in)".to_owned(),
        scan::Paper::Custom => t!("scan.paper.custom"),
    }
}

impl App {
    /// Convert → Scan…
    pub(in crate::app) fn open_scan_dialog(&mut self) {
        self.scan_dlg.error = None;
        self.scan_win.open();
        self.scan_dlg.want_list = self.scan_dlg.devices.is_none();
    }

    /// Lists the scanners on a thread of its own.
    fn scan_ask_devices(&mut self) {
        let Some(ctx) = self.scan_dlg.ctx.clone() else {
            return;
        };
        let dlg = &mut self.scan_dlg;
        if dlg.asking || dlg.scanning.is_some() {
            return;
        }
        let Some(scanner) = scan::system_scanner() else {
            return;
        };
        dlg.asking = true;
        dlg.devices = None;
        dlg.caps = None;
        let (tx, rx) = channel();
        dlg.rx = Some(rx);
        let spawned = std::thread::Builder::new()
            .name("scan-list".into())
            .spawn(move || {
                let _ = tx.send(Answer::Devices(scanner.devices()));
                ctx.request_repaint();
            });
        if spawned.is_err() {
            dlg.asking = false;
            dlg.rx = None;
            dlg.error = Some(t!("scan.err.thread"));
        }
    }

    /// Asks the scanner which resolutions it has.
    fn scan_ask_caps(&mut self, device: String) {
        let Some(ctx) = self.scan_dlg.ctx.clone() else {
            return;
        };
        let dlg = &mut self.scan_dlg;
        if dlg.asking || dlg.scanning.is_some() {
            return;
        }
        let Some(scanner) = scan::system_scanner() else {
            return;
        };
        dlg.asking = true;
        dlg.caps = Some((device.clone(), Vec::new()));
        let (tx, rx) = channel();
        dlg.rx = Some(rx);
        let spawned = std::thread::Builder::new()
            .name("scan-caps".into())
            .spawn(move || {
                let answer = scanner.caps(&device);
                let _ = tx.send(Answer::Caps(device, answer));
                ctx.request_repaint();
            });
        if spawned.is_err() {
            dlg.asking = false;
            dlg.rx = None;
            dlg.error = Some(t!("scan.err.thread"));
        }
    }

    /// Scans one page on a thread of its own and encodes it there.
    fn scan_start(&mut self) {
        let Some(ctx) = self.scan_dlg.ctx.clone() else {
            return;
        };
        let (device, dpi) = (self.cfg.scan_device.clone(), self.cfg.scan_dpi);
        let area = scan::area_mil(
            scan::Paper::from_number(self.cfg.scan_paper),
            (self.cfg.scan_custom_w, self.cfg.scan_custom_h),
            None,
        );
        let (mode, quality) = (
            ColorMode::from_number(self.cfg.scan_mode),
            self.cfg.scan_quality,
        );
        let dlg = &mut self.scan_dlg;
        if dlg.scanning.is_some() || dlg.asking || device.is_empty() {
            return;
        }
        let Some(scanner) = scan::system_scanner() else {
            return;
        };
        dlg.error = None;
        let control = Arc::new(ScanControl::default());
        let (tx, rx) = channel();
        dlg.rx = Some(rx);
        dlg.scanning = Some(control.clone());
        let shared = control.clone();
        let spawned = std::thread::Builder::new()
            .name("scan-page".into())
            .spawn(move || {
                let result = scanner
                    .scan(&device, ScanSettings { dpi, area }, &shared)
                    .and_then(|image| {
                        shared.percent.store(100, Ordering::Relaxed);
                        scan::encode_page(&image, mode, quality).map_err(ScanError::Failed)
                    });
                let _ = tx.send(Answer::Page(result));
                ctx.request_repaint();
            });
        if spawned.is_err() {
            dlg.scanning = None;
            dlg.rx = None;
            dlg.error = Some(t!("scan.err.thread"));
        }
    }

    /// Takes what the threads answered.
    fn scan_poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.scan_dlg.rx.as_ref() else {
            return;
        };
        let answer = match rx.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Err(TryRecvError::Disconnected) => {
                let dlg = &mut self.scan_dlg;
                dlg.rx = None;
                dlg.asking = false;
                dlg.writing = false;
                if dlg.scanning.take().is_some() {
                    dlg.error = Some(t!("scan.err.scan", error = "the scan thread ended"));
                }
                return;
            }
        };
        self.scan_dlg.rx = None;
        match answer {
            Answer::Devices(result) => {
                self.scan_dlg.asking = false;
                match result {
                    Err(e) => {
                        self.scan_dlg.devices = Some(Vec::new());
                        self.scan_dlg.error = Some(t!("scan.err.devices", error = e));
                    }
                    Ok(devices) => {
                        let known = devices.iter().any(|d| d.id == self.cfg.scan_device);
                        if !known {
                            self.cfg.scan_device =
                                devices.first().map(|d| d.id.clone()).unwrap_or_default();
                            self.cfg_dirty = true;
                        }
                        self.scan_dlg.devices = Some(devices);
                        if !self.cfg.scan_device.is_empty() {
                            let device = self.cfg.scan_device.clone();
                            self.scan_ask_caps(device);
                        }
                    }
                }
            }
            Answer::Caps(device, result) => {
                self.scan_dlg.asking = false;
                match result {
                    Err(e) => {
                        self.scan_dlg.caps = Some((device, Vec::new()));
                        self.scan_dlg.error = Some(t!("scan.err.caps", error = e));
                    }
                    Ok(caps) => {
                        let dpi = scan::pick_dpi(&caps.dpis, self.cfg.scan_dpi);
                        if dpi != self.cfg.scan_dpi {
                            self.cfg.scan_dpi = dpi;
                            self.cfg_dirty = true;
                        }
                        self.scan_dlg.caps = Some((device, caps.dpis));
                    }
                }
            }
            Answer::Written(result) => {
                self.scan_dlg.writing = false;
                match result {
                    Ok(path) => {
                        if let Some(dir) = path.parent() {
                            self.cfg.scan_folder = dir.to_string_lossy().into_owned();
                            self.cfg_dirty = true;
                        }
                        self.info(t!("scan.created", path = path.display()));
                        self.scan_dlg.pages.clear();
                        self.scan_win.close();
                        self.open_file(path, true);
                    }
                    Err(e) => self.scan_dlg.error = Some(e),
                }
            }
            Answer::Page(result) => {
                self.scan_dlg.scanning = None;
                match result {
                    Ok(page) => {
                        let (w, h, rgb) = &page.thumb;
                        let image = egui::ColorImage::from_rgb([*w as usize, *h as usize], rgb);
                        let thumb = ctx.load_texture(
                            format!("scan-thumb-{}", self.scan_dlg.pages.len()),
                            image,
                            egui::TextureOptions::LINEAR,
                        );
                        self.scan_dlg.pages.push(Entry { page, thumb });
                    }
                    Err(ScanError::Cancelled) => self.info(t!("scan.cancelled")),
                    Err(ScanError::Failed(e)) => {
                        self.scan_dlg.error = Some(t!("scan.err.scan", error = e));
                    }
                }
            }
        }
    }

    pub(in crate::app) fn scan_window(&mut self, ctx: &egui::Context) {
        if self.scan_dlg.ctx.is_none() {
            self.scan_dlg.ctx = Some(ctx.clone());
        }
        self.scan_poll(ctx);
        if !self.scan_win.is_open() {
            return;
        }
        if std::mem::take(&mut self.scan_dlg.want_list) {
            self.scan_ask_devices();
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("scan.title"),
            default_size: [520.0, 600.0],
            min_size: [440.0, 460.0],
            on_top: false,
        };
        let has_doc = self.doc().is_some();
        let mut window = std::mem::replace(&mut self.scan_win, ToolWindow::new("scan"));
        let mut state = std::mem::take(&mut self.cfg.scan_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.scan_dlg);
        let mut choice = Choice {
            device: self.cfg.scan_device.clone(),
            dpi: self.cfg.scan_dpi,
            mode: self.cfg.scan_mode,
            quality: self.cfg.scan_quality,
            target: self.cfg.scan_target,
            paper: self.cfg.scan_paper,
            custom: (self.cfg.scan_custom_w, self.cfg.scan_custom_h),
        };
        let before_choice = choice.clone();
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = scan_ui(ui, &mut dlg, &mut choice, has_doc);
        });
        self.scan_win = window;
        if state != before || choice != before_choice {
            self.cfg_dirty = true;
        }
        self.cfg.scan_window = state;
        let device_changed = choice.device != before_choice.device;
        self.cfg.scan_device = choice.device;
        self.cfg.scan_dpi = choice.dpi;
        self.cfg.scan_mode = choice.mode;
        self.cfg.scan_quality = choice.quality;
        self.cfg.scan_target = choice.target;
        self.cfg.scan_paper = choice.paper;
        (self.cfg.scan_custom_w, self.cfg.scan_custom_h) = choice.custom;
        self.scan_dlg = dlg;
        if device_changed && !self.cfg.scan_device.is_empty() {
            let device = self.cfg.scan_device.clone();
            self.scan_ask_caps(device);
        }
        match request {
            Some(Request::Refresh) => self.scan_ask_devices(),
            Some(Request::Scan) => self.scan_start(),
            Some(Request::Cancel) => {
                if let Some(control) = &self.scan_dlg.scanning {
                    control.cancel.store(true, Ordering::Relaxed);
                }
            }
            Some(Request::Remove(i)) if i < self.scan_dlg.pages.len() && !self.scan_dlg.writing => {
                self.scan_dlg.pages.remove(i);
            }
            Some(Request::Turn(i, quarters)) if !self.scan_dlg.writing => {
                if let Some(entry) = self.scan_dlg.pages.get_mut(i) {
                    entry.page.turn =
                        ((i32::from(entry.page.turn) + 90 * quarters).rem_euclid(360)) as u16;
                    let (w, h, rgb) = &entry.page.thumb;
                    let (w, h, rgb) = scan::rotate_rgb(*w, *h, rgb, entry.page.turn);
                    let image = egui::ColorImage::from_rgb([w as usize, h as usize], &rgb);
                    entry.thumb.set(image, egui::TextureOptions::LINEAR);
                }
            }
            Some(Request::Clear) => self.scan_dlg.pages.clear(),
            Some(Request::Finish) => self.scan_finish(),
            Some(Request::Close) => {
                if let Some(control) = &self.scan_dlg.scanning {
                    control.cancel.store(true, Ordering::Relaxed);
                }
                self.scan_win.close();
            }
            _ => {}
        }
    }

    /// Create the document / add the pages to the open one.
    fn scan_finish(&mut self) {
        let dlg = &self.scan_dlg;
        if dlg.pages.is_empty() || dlg.scanning.is_some() || dlg.asking || dlg.writing {
            return;
        }
        // The encoded pages are copied once: they stay in the window until the result is sure.
        let pages: Vec<ScannedPage> = dlg.pages.iter().map(|e| e.page.clone()).collect();
        let count = pages.len();
        let target = self.cfg.scan_target;
        if target == 0 || self.doc().is_none() {
            self.scan_create(pages);
        } else {
            let Some(doc) = self.doc() else {
                self.scan_dlg.error = Some(t!("scan.err.moved"));
                return;
            };
            let place = if target == 1 {
                Place::End
            } else {
                Place::After
            };
            let at = place.index(doc.view.current, doc.pages.len());
            let set = Arc::new(ImportSet::from_scans(pages));
            // A refusal (printing, busy, no page changes allowed) was told to the user: the pages stay.
            if self.request_pages(PageOp::Insert { set, at }) {
                self.info(t!("scan.added", count = count));
                self.scan_dlg.pages.clear();
                self.scan_win.close();
            }
        }
    }

    /// Asks where the new document goes, then builds and writes it on a thread of its own.
    fn scan_create(&mut self, pages: Vec<ScannedPage>) {
        let Some(ctx) = self.scan_dlg.ctx.clone() else {
            return;
        };
        let name = format!(
            "{}.pdf",
            t!(
                "scan.save_name",
                date = chrono::Local::now().format("%Y-%m-%d %H%M")
            )
        );
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("scan.save"))
            .add_filter(t!("filter.pdf"), &["pdf"])
            .set_file_name(name);
        let folder = std::path::PathBuf::from(&self.cfg.scan_folder);
        if folder.is_dir() {
            dialog = dialog.set_directory(folder);
        } else if let Some(dir) = dirs::document_dir() {
            dialog = dialog.set_directory(dir);
        }
        let Some(mut path) = crate::modal::save_file(dialog) else {
            // The pages stay: nothing was lost.
            return;
        };
        if path.extension().is_none() {
            path.set_extension("pdf");
        }
        // Not over a document that is open.
        if self.open_elsewhere(&path) {
            self.scan_dlg.error = Some(t!("save.error.open"));
            return;
        }
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("scan-write".into())
            .spawn(move || {
                let written = ImportSet::from_scans(pages)
                    .into_pdf()
                    .map_err(|e| t!("scan.err.build", error = format!("{e:?}")))
                    .and_then(|bytes| {
                        save::write(&path, &Content::Bytes(bytes), None)
                            .map_err(|e| t!("scan.err.write", error = e))
                    })
                    .map(|_| path);
                let _ = tx.send(Answer::Written(written));
                ctx.request_repaint();
            });
        if spawned.is_err() {
            self.scan_dlg.error = Some(t!("scan.err.thread"));
            return;
        }
        self.scan_dlg.rx = Some(rx);
        self.scan_dlg.writing = true;
        self.scan_dlg.error = None;
    }
}

fn scan_ui(
    ui: &mut egui::Ui,
    dlg: &mut ScanDialog,
    choice: &mut Choice,
    has_doc: bool,
) -> Option<Request> {
    let mut request = None;
    let scanning = dlg.scanning.is_some();
    let writing = dlg.writing;
    let busy = scanning || dlg.asking || writing;
    ui.label(t!("scan.note"));
    ui.add_space(6.0);
    if let Some(devices) = &dlg.devices
        && devices.is_empty()
        && !dlg.asking
    {
        ui.colored_label(ui.visuals().error_fg_color, t!("scan.no_scanner"));
        ui.add_space(4.0);
    }
    egui::Grid::new("scan_grid")
        .num_columns(2)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            ui.label(t!("scan.scanner"));
            ui.horizontal(|ui| {
                let devices = dlg.devices.clone().unwrap_or_default();
                let shown = devices
                    .iter()
                    .find(|d| d.id == choice.device)
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| {
                        if dlg.asking && dlg.devices.is_none() {
                            t!("scan.searching")
                        } else {
                            String::new()
                        }
                    });
                ui.add_enabled_ui(!busy, |ui| {
                    egui::ComboBox::from_id_salt("scan_device")
                        .selected_text(shown)
                        .width(uizoom::px(ui.ctx(), 260.0))
                        .show_ui(ui, |ui| {
                            for d in &devices {
                                ui.selectable_value(&mut choice.device, d.id.clone(), &d.name);
                            }
                        });
                    if ui.button(t!("scan.refresh")).clicked() {
                        request = Some(Request::Refresh);
                    }
                });
            });
            ui.end_row();

            ui.label(t!("scan.resolution"));
            let dpis = dlg.caps.as_ref().map(|c| c.1.clone()).unwrap_or_default();
            ui.add_enabled_ui(!busy && !dpis.is_empty(), |ui| {
                egui::ComboBox::from_id_salt("scan_dpi")
                    .selected_text(t!("scan.dpi", dpi = choice.dpi))
                    .show_ui(ui, |ui| {
                        for &d in &dpis {
                            ui.selectable_value(&mut choice.dpi, d, t!("scan.dpi", dpi = d));
                        }
                    });
            });
            ui.end_row();

            ui.label(t!("scan.paper"));
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    egui::ComboBox::from_id_salt("scan_paper")
                        .selected_text(paper_name(scan::Paper::from_number(choice.paper)))
                        .show_ui(ui, |ui| {
                            for paper in scan::Paper::ALL {
                                ui.selectable_value(
                                    &mut choice.paper,
                                    paper.number(),
                                    paper_name(paper),
                                );
                            }
                        });
                    if scan::Paper::from_number(choice.paper) == scan::Paper::Custom {
                        let range = 10.0..=1000.0;
                        ui.add(
                            egui::DragValue::new(&mut choice.custom.0)
                                .range(range.clone())
                                .suffix(" mm"),
                        );
                        ui.label("×");
                        ui.add(
                            egui::DragValue::new(&mut choice.custom.1)
                                .range(range)
                                .suffix(" mm"),
                        );
                    }
                });
            });
            ui.end_row();

            ui.label(t!("scan.mode"));
            ui.add_enabled_ui(!scanning, |ui| {
                ui.horizontal(|ui| {
                    for mode in [ColorMode::Colour, ColorMode::Grey, ColorMode::BlackWhite] {
                        ui.selectable_value(&mut choice.mode, mode.number(), mode_name(mode));
                    }
                });
            });
            ui.end_row();

            // Always there (so the window does not jump); black and white has no JPEG.
            ui.label(t!("scan.quality"));
            ui.add_enabled(
                !scanning && ColorMode::from_number(choice.mode) != ColorMode::BlackWhite,
                egui::Slider::new(&mut choice.quality, 40..=100),
            );
            ui.end_row();

            ui.label(t!("scan.target"));
            ui.vertical(|ui| {
                ui.radio_value(&mut choice.target, 0, t!("scan.target.new"));
                ui.add_enabled_ui(has_doc, |ui| {
                    ui.radio_value(&mut choice.target, 1, t!("scan.target.end"));
                    ui.radio_value(&mut choice.target, 2, t!("scan.target.after"));
                });
            });
            ui.end_row();
        });
    if !has_doc && choice.target != 0 {
        choice.target = 0;
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let ready = !busy
            && !choice.device.is_empty()
            && dlg.caps.as_ref().is_some_and(|c| !c.1.is_empty());
        if let Some(control) = &dlg.scanning {
            let percent = control.percent.load(Ordering::Relaxed);
            let text = if percent >= 100 {
                t!("scan.processing")
            } else {
                t!("scan.scanning", percent = percent)
            };
            ui.add(
                egui::ProgressBar::new(percent as f32 / 100.0)
                    .text(text)
                    .desired_width(uizoom::px(ui.ctx(), 260.0)),
            );
            if ui.button(t!("scan.cancel")).clicked() {
                request = Some(Request::Cancel);
            }
        } else if writing {
            ui.spinner();
            ui.label(t!("scan.writing"));
        } else if ui
            .add_enabled(ready, egui::Button::new(t!("scan.scan")))
            .clicked()
        {
            request = Some(Request::Scan);
        }
    });
    if let Some(error) = &dlg.error {
        ui.add_space(4.0);
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    ui.separator();
    ui.strong(t!("scan.pages", count = dlg.pages.len()));
    egui::ScrollArea::vertical()
        .max_height((ui.available_height() - 44.0).max(60.0))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (i, entry) in dlg.pages.iter().enumerate() {
                ui.horizontal(|ui| {
                    let size = entry.thumb.size_vec2();
                    ui.add(egui::Image::new((entry.thumb.id(), size)));
                    ui.vertical(|ui| {
                        ui.label(t!("scan.page", number = i + 1));
                        ui.weak(format!(
                            "{} × {} px, {} dpi",
                            entry.page.width,
                            entry.page.height,
                            entry.page.dpi.round()
                        ));
                        ui.horizontal(|ui| {
                            if ui
                                .small_button("⟲")
                                .on_hover_text(t!("scan.turn_left"))
                                .clicked()
                            {
                                request = Some(Request::Turn(i, -1));
                            }
                            if ui
                                .small_button("⟳")
                                .on_hover_text(t!("scan.turn_right"))
                                .clicked()
                            {
                                request = Some(Request::Turn(i, 1));
                            }
                            if ui.small_button(t!("scan.remove")).clicked() {
                                request = Some(Request::Remove(i));
                            }
                        });
                    });
                });
            }
        });
    ui.separator();
    ui.horizontal(|ui| {
        let any = !dlg.pages.is_empty() && !busy;
        let adding = choice.target != 0 && has_doc;
        let label = if adding {
            t!("scan.done_add")
        } else {
            t!("scan.done_new")
        };
        if ui.add_enabled(any, egui::Button::new(label)).clicked() {
            request = Some(Request::Finish);
        }
        if ui
            .add_enabled(
                !dlg.pages.is_empty() && !scanning,
                egui::Button::new(t!("scan.clear")),
            )
            .clicked()
        {
            request = Some(Request::Clear);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(t!("scan.close")).clicked() {
                request = Some(Request::Close);
            }
        });
    });
    request
}
