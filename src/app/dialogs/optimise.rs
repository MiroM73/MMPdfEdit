//! The window of Convert → Optimise… (#120). It shows where the space of the file goes (read on
//! a thread, like Sanitize Document), takes the choices and makes a smaller copy through the path
//! of a cleaned copy; the open document is not changed.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::editing::Phase as Session;
use crate::pdf::edit::{self, OptimiseOptions, OptimiseProgress, Preset, Space};
use crate::pdf::fileinfo::size_text;
use crate::pdf::protocol::CancelToken;

/// The thread that reads the document; dropping it stops the wait for the worker.
struct Reading {
    result: Receiver<Result<Space, String>>,
    cancel: CancelToken,
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Default)]
enum Phase {
    /// The changes of the document are still on their way to the worker.
    #[default]
    Waiting,
    Reading(Reading),
    Ready(Space),
    Failed(String),
}

#[derive(Default)]
pub(in crate::app) struct OptimiseDialog {
    doc: Option<DocId>,
    /// `DocEdit::revision` the table was made for.
    revision: u64,
    phase: Phase,
    /// The copy being made, or the last one.
    run: Option<Arc<OptimiseProgress>>,
}

enum Request {
    Save,
    Cancel,
    Close,
}

impl App {
    /// Convert → Optimise…
    pub(in crate::app) fn open_optimise_dialog(&mut self) {
        let dlg = &self.optimise_dlg;
        let running = dlg.run.is_some() && dlg.doc.is_some_and(|id| self.saving.busy(id));
        if self.optimise_win.is_open() && running {
            // The copy goes on, with its progress and Cancel.
            self.optimise_win.open();
            return;
        }
        self.finish_typing();
        self.optimise_dlg = OptimiseDialog {
            doc: self.doc().map(|d| d.id),
            ..OptimiseDialog::default()
        };
        self.optimise_win.open_from(self.win.id, false);
    }

    pub(in crate::app) fn optimise_window(&mut self, ctx: &egui::Context) {
        if !self.optimise_win.is_open() {
            // A copy that is being made goes on; the status bar tells how it ended.
            if self.optimise_dlg.doc.is_some() {
                self.optimise_dlg = OptimiseDialog::default();
            }
            return;
        }
        // The table is about the document that is shown.
        if self.doc().map(|d| d.id) != self.optimise_dlg.doc {
            self.optimise_win.close();
            return;
        }
        self.optimise_step(ctx);

        let dlg = &self.optimise_dlg;
        let busy = dlg.run.is_some() && dlg.doc.is_some_and(|id| self.saving.busy(id));
        if busy {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("optimise.title"),
            default_size: [520.0, 640.0],
            min_size: [440.0, 480.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.optimise_win, ToolWindow::new("optimise"));
        let mut state = std::mem::take(&mut self.cfg.optimise_window);
        let before = state.clone();
        let dlg = std::mem::take(&mut self.optimise_dlg);
        let mut options = self.cfg.optimise_options;
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = optimise_ui(ui, &dlg, &mut options, busy);
        });
        self.optimise_win = window;
        self.optimise_dlg = dlg;
        if state != before || options != self.cfg.optimise_options {
            self.cfg_dirty = true;
        }
        self.cfg.optimise_window = state;
        self.cfg.optimise_options = options;
        match request {
            // The file dialog is modal; the copy starts when a file is chosen.
            Some(Request::Save) => {
                if let Some(run) = self.start_optimise(options) {
                    self.optimise_dlg.run = Some(run);
                }
            }
            Some(Request::Cancel) => self.stop_optimising(),
            Some(Request::Close) => self.optimise_win.close(),
            None => {}
        }
    }

    fn stop_optimising(&mut self) {
        if let Some(run) = &self.optimise_dlg.run {
            run.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Goes on with what the window is doing: waits for the changes, reads, takes the answer.
    fn optimise_step(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.doc() else {
            return;
        };
        let edit = &doc.edit;
        let settled = edit.settled() && !edit.has_queued() && edit.phase != Session::Preparing;
        let (id, revision) = (doc.id, edit.revision);
        let engine = self.pdf.engine();
        let dlg = &mut self.optimise_dlg;
        // The document was changed: the table is about another one.
        let old = revision != dlg.revision || !settled;
        if old && matches!(dlg.phase, Phase::Ready(_) | Phase::Reading(_)) {
            dlg.phase = Phase::Waiting;
            dlg.run = None;
        }
        if settled && matches!(dlg.phase, Phase::Waiting) {
            dlg.revision = revision;
            dlg.phase = match start_reading(engine, ctx, id) {
                Ok(reading) => Phase::Reading(reading),
                Err(e) => Phase::Failed(t!("optimise.err", error = e)),
            };
        }
        if let Phase::Reading(reading) = &dlg.phase {
            match reading.result.try_recv() {
                Ok(Ok(space)) => dlg.phase = Phase::Ready(space),
                Ok(Err(e)) => dlg.phase = Phase::Failed(t!("optimise.err", error = e)),
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                Err(TryRecvError::Disconnected) => {
                    dlg.phase = Phase::Failed(t!("optimise.err", error = "internal error"));
                }
            }
        }
    }
}

/// Reads the document on a thread of its own: asks the worker for the bytes and adds them up.
fn start_reading(
    engine: crate::pdf::inmemory::Engine,
    ctx: &egui::Context,
    id: DocId,
) -> std::io::Result<Reading> {
    let cancel = CancelToken::default();
    let (token, repaint) = (cancel.clone(), ctx.clone());
    let (tx, result) = channel();
    std::thread::Builder::new()
        .name("optimise-space".into())
        .spawn(move || {
            let made = || -> Result<Space, String> {
                let snapshot = engine.snapshot(id, &token).map_err(|e| e.to_string())?;
                let bytes = snapshot.bytes().map_err(|e| e.to_string())?;
                let password = snapshot.password.as_ref().map(|s| s.0.as_str());
                edit::space(&bytes, password).map_err(|e| e.to_string())
            };
            let _ = tx.send(made());
            repaint.request_repaint();
        })?;
    Ok(Reading { result, cancel })
}

/// The label of a preset.
fn preset_name(preset: Preset) -> &'static str {
    match preset {
        Preset::Screen => "optimise.preset.screen",
        Preset::Ebook => "optimise.preset.ebook",
        Preset::Print => "optimise.preset.print",
        Preset::Archive => "optimise.preset.archive",
    }
}

fn space_table(ui: &mut egui::Ui, space: &Space) {
    ui.label(egui::RichText::new(t!("optimise.space", size = size_text(space.total))).strong());
    let rows = [
        ("optimise.space.images", space.images),
        ("optimise.space.fonts", space.fonts),
        ("optimise.space.content", space.content),
        ("optimise.space.metadata", space.metadata),
        ("optimise.space.thumbnails", space.thumbnails),
        ("optimise.space.other", space.other_streams),
        ("optimise.space.rest", space.rest()),
    ];
    egui::Grid::new("optimise_space")
        .num_columns(3)
        .spacing([14.0, 4.0])
        .show(ui, |ui| {
            for (label, bytes) in rows {
                if bytes == 0 {
                    continue;
                }
                ui.label(t!(label));
                ui.label(size_text(bytes));
                ui.label(format!("{} %", bytes * 100 / space.total.max(1)));
                ui.end_row();
            }
        });
}

fn choices(ui: &mut egui::Ui, options: &mut OptimiseOptions) {
    ui.horizontal(|ui| {
        ui.label(t!("optimise.preset"));
        for preset in Preset::ALL {
            let on = *options == preset.options();
            if ui.selectable_label(on, t!(preset_name(preset))).clicked() {
                *options = preset.options();
            }
        }
    });
    ui.add_space(4.0);
    egui::Grid::new("optimise_options")
        .num_columns(2)
        .spacing([14.0, 6.0])
        .show(ui, |ui| {
            for (label, value) in [
                ("optimise.colour_dpi", &mut options.colour_dpi),
                ("optimise.grey_dpi", &mut options.grey_dpi),
                ("optimise.mono_dpi", &mut options.mono_dpi),
            ] {
                ui.label(t!(label));
                let keep = t!("optimise.keep");
                ui.add(
                    egui::DragValue::new(value)
                        .range(0..=2400)
                        .speed(2.0)
                        .custom_formatter(move |v, _| {
                            if v == 0.0 {
                                keep.clone()
                            } else {
                                format!("{v:.0} dpi")
                            }
                        }),
                );
                ui.end_row();
            }
            ui.label(t!("optimise.jpeg_quality"));
            let off = t!("optimise.lossless");
            ui.add(
                egui::DragValue::new(&mut options.jpeg_quality)
                    .range(0..=100)
                    .custom_formatter(move |v, _| {
                        if v == 0.0 {
                            off.clone()
                        } else {
                            format!("{v:.0}")
                        }
                    }),
            );
            ui.end_row();
        });
    ui.checkbox(&mut options.ccitt, t!("optimise.ccitt"));
    ui.checkbox(&mut options.drop_thumbnails, t!("optimise.drop_thumbnails"));
    ui.checkbox(&mut options.drop_metadata, t!("optimise.drop_metadata"));
}

fn optimise_ui(
    ui: &mut egui::Ui,
    dlg: &OptimiseDialog,
    options: &mut OptimiseOptions,
    busy: bool,
) -> Option<Request> {
    let mut request = None;
    ui.label(t!("optimise.intro"));
    ui.add_space(8.0);
    match &dlg.phase {
        Phase::Waiting | Phase::Reading(_) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t!("optimise.reading"));
            });
        }
        Phase::Failed(error) => {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        Phase::Ready(space) => space_table(ui, space),
    }
    ui.separator();
    ui.add_enabled_ui(!busy, |ui| choices(ui, options));
    ui.add_space(8.0);
    if let Some(run) = &dlg.run {
        let total = run.total.load(Ordering::Relaxed);
        let done = run.done.load(Ordering::Relaxed);
        let after = run.after.load(Ordering::Relaxed);
        let before = run.before.load(Ordering::Relaxed);
        if busy {
            let part = if total == 0 {
                0.0
            } else {
                done as f32 / total as f32
            };
            ui.add(egui::ProgressBar::new(part).text(t!(
                "optimise.progress",
                done = done,
                total = total
            )));
        } else if after > 0 && after < before {
            ui.label(
                egui::RichText::new(t!(
                    "optimise.result",
                    before = size_text(before),
                    after = size_text(after),
                    percent = (before - after) * 100 / before
                ))
                .strong(),
            );
        }
    }
    ui.label(egui::RichText::new(t!("optimise.limits")).weak());
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
        ui.horizontal(|ui| {
            if busy {
                if ui.button(t!("optimise.cancel")).clicked() {
                    request = Some(Request::Cancel);
                }
            } else {
                let ready = matches!(dlg.phase, Phase::Ready(_));
                if ui
                    .add_enabled(ready, egui::Button::new(t!("optimise.save")))
                    .clicked()
                {
                    request = Some(Request::Save);
                }
            }
            if ui.button(t!("optimise.close")).clicked() {
                request = Some(Request::Close);
            }
        });
    });
    request
}
