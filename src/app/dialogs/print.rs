//! The Print window (Home -> Print, Ctrl+P): printer with its driver properties, page range,
//! copies, sides, colour, scaling and annotations. A tool window (`native_window.rs`); the job itself is
//! `app/printing.rs`.

mod device;

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::printing::{Device, PrintDialog};
use crate::app::*;
use crate::pdf::winprint;
use crate::print::{RangeError, RangeKind, Scaling, devmode, parse_range};

/// What the buttons of the window asked for.
enum Request {
    Print,
    Close,
}

impl App {
    pub(in crate::app) fn print_window(&mut self, ctx: &egui::Context) {
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: if self.print_summary.is_some() {
                t!("print.summary.title")
            } else {
                t!("print.title")
            },
            default_size: [520.0, 460.0],
            min_size: [440.0, 400.0],
            on_top: false,
        };
        // The comment summary is a file of its own (#136): its pages, not those of the tab.
        let summary = self
            .print_summary
            .as_ref()
            .map(|s| (s.file.pages, s.name.clone()));
        let (page_count, current) = match &summary {
            Some((pages, _)) => (*pages, 0),
            None => self
                .doc()
                .map_or((0, 0), |d| (d.pages.len(), d.view.current)),
        };
        let mut window = std::mem::replace(&mut self.print_win, ToolWindow::new("print"));
        let mut state = std::mem::take(&mut self.cfg.print_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.print_dlg);
        let cfg_before = (
            self.cfg.print_scaling,
            self.cfg.print_annotations,
            self.cfg.print_auto_rotate,
            self.cfg.print_collate,
        );
        let mut request = None;
        let cfg = &mut self.cfg;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = print_ui(ui, &mut dlg, cfg, page_count, current, summary.as_ref());
        });
        self.print_win = window;
        // Closed without printing (Cancel, Esc or the cross): the summary is not needed any more.
        // A running job keeps it until it ends.
        if !self.print_win.is_open() {
            dlg.device = Device::default();
            if self.print_job.is_none() {
                self.print_summary = None;
            }
        }
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.print_window = state;
        let cfg_after = (
            self.cfg.print_scaling,
            self.cfg.print_annotations,
            self.cfg.print_auto_rotate,
            self.cfg.print_collate,
        );
        self.cfg_dirty |= cfg_before != cfg_after;
        match request {
            Some(Request::Print) if self.other_document(&self.print_win).is_some() => {
                dlg.error = self.other_document(&self.print_win);
            }
            Some(Request::Print) => {
                let pages = match dlg.range {
                    RangeKind::All => Ok((0..page_count).collect()),
                    // The summary has no current page: the choice is not offered.
                    RangeKind::Current if summary.is_none() => Ok(vec![current]),
                    RangeKind::Current => Ok((0..page_count).collect()),
                    RangeKind::Custom => parse_range(&dlg.range_text, page_count),
                };
                match pages {
                    Ok(pages) => {
                        dlg.device = Device::default();
                        self.print_dlg = dlg;
                        self.start_print(&pages);
                        self.print_win.close();
                        return;
                    }
                    Err(e) => dlg.error = Some(range_error(&e)),
                }
            }
            Some(Request::Close) => {
                dlg.device = Device::default();
                self.print_win.close();
                if self.print_job.is_none() {
                    self.print_summary = None;
                }
            }
            None => {}
        }
        self.print_dlg = dlg;
    }
}

pub(super) fn range_error(e: &RangeError) -> String {
    match e {
        RangeError::Empty => t!("print.err.empty"),
        RangeError::Syntax(part) => t!("print.err.syntax", part = part),
        RangeError::OutOfRange { page, count } => {
            t!("print.err.out_of_range", page = page, count = count)
        }
        RangeError::Reversed(part) => t!("print.err.reversed", part = part),
    }
}

/// Shows the property box of the driver on a thread of its own, over the window that has the
/// focus; the window repaints when it is closed.
fn open_properties(
    ctx: &egui::Context,
    printer: &str,
    devmode: &[u8],
) -> Option<(String, std::sync::mpsc::Receiver<Option<Vec<u8>>>)> {
    let (tx, rx) = std::sync::mpsc::channel();
    let owner = winprint::active_window();
    let (name, current, ctx) = (printer.to_owned(), devmode.to_vec(), ctx.clone());
    let spawned = std::thread::Builder::new()
        .name("print-properties".into())
        .spawn(move || {
            // Before the box: does the driver keep black and white?
            let tried = (devmode::color(&current) == Some(false))
                .then(|| winprint::printer_properties_for(&name, &current, false, 0))
                .flatten();
            let answer = winprint::printer_properties_for(&name, &current, true, owner);
            let _ = tx.send(answer.map(|a| devmode::after_box(&current, tried.as_deref(), a)));
            ctx.request_repaint();
        });
    spawned.ok().map(|_| (printer.to_owned(), rx))
}

fn print_ui(
    ui: &mut egui::Ui,
    dlg: &mut PrintDialog,
    cfg: &mut Config,
    page_count: usize,
    current: usize,
    summary: Option<&(usize, String)>,
) -> Option<Request> {
    let mut request = None;
    if let Some((_, name)) = summary {
        ui.label(t!("print.summary.about", name = name));
        ui.add_space(6.0);
    }
    egui::Grid::new("print_grid")
        .num_columns(2)
        .spacing([14.0, 10.0])
        .show(ui, |ui| {
            ui.label(t!("print.printer"));
            ui.horizontal(|ui| {
                let none = t!("print.no_printer");
                let shown = if dlg.printer.is_empty() {
                    none.as_str()
                } else {
                    dlg.printer.as_str()
                };
                egui::ComboBox::from_id_salt("print_printer")
                    .selected_text(shown)
                    .width(uizoom::px(ui.ctx(), 250.0))
                    .show_ui(ui, |ui| {
                        for p in dlg.printers.clone() {
                            if ui
                                .selectable_value(&mut dlg.printer, p.clone(), &p)
                                .changed()
                            {
                                // The settings of the property box belong to one printer.
                                dlg.devmode.clear();
                            }
                        }
                    });
                // The answer of the box, if it was closed meanwhile.
                if let Some((printer, rx)) = &dlg.properties {
                    match rx.try_recv() {
                        Ok(answer) => {
                            let same = *printer == dlg.printer;
                            dlg.properties = None;
                            if let (true, Some(devmode)) = (same, answer) {
                                dlg.devmode = devmode;
                            }
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => {}
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => dlg.properties = None,
                    }
                }
                let enabled = !dlg.printer.is_empty() && dlg.properties.is_none();
                if ui
                    .add_enabled(enabled, egui::Button::new(t!("print.properties")))
                    .clicked()
                {
                    dlg.properties = open_properties(ui.ctx(), &dlg.printer, &dlg.devmode);
                }
            });
            ui.end_row();

            ui.label(t!("print.pages"));
            ui.vertical(|ui| {
                ui.radio_value(
                    &mut dlg.range,
                    RangeKind::All,
                    t!("print.range.all", count = page_count),
                );
                if summary.is_none() {
                    ui.radio_value(
                        &mut dlg.range,
                        RangeKind::Current,
                        t!("print.range.current", page = current + 1),
                    );
                }
                ui.horizontal(|ui| {
                    ui.radio_value(&mut dlg.range, RangeKind::Custom, t!("print.range.custom"));
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut dlg.range_text)
                            .hint_text("1-3, 5, 8-")
                            .desired_width(uizoom::px(ui.ctx(), 150.0)),
                    );
                    if edit.changed() || edit.gained_focus() {
                        dlg.range = RangeKind::Custom;
                    }
                });
            });
            ui.end_row();

            ui.label(t!("print.copies"));
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut dlg.copies).range(1..=999));
                ui.add_enabled(
                    dlg.copies > 1,
                    egui::Checkbox::new(&mut cfg.print_collate, t!("print.collate")),
                );
            });
            ui.end_row();

            device::rows(ui, dlg);

            ui.label(t!("print.scaling"));
            egui::ComboBox::from_id_salt("print_scaling")
                .selected_text(t!(cfg.print_scaling.label()))
                .show_ui(ui, |ui| {
                    for s in Scaling::ALL {
                        ui.selectable_value(&mut cfg.print_scaling, s, t!(s.label()));
                    }
                });
            ui.end_row();

            ui.label("");
            ui.vertical(|ui| {
                if summary.is_none() {
                    ui.checkbox(&mut cfg.print_annotations, t!("print.annotations"))
                        .on_hover_text(t!("print.annotations.hint"));
                }
                ui.checkbox(&mut cfg.print_auto_rotate, t!("print.auto_rotate"));
            });
            ui.end_row();
        });
    ui.add_space(8.0);
    if let Some(error) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
        ui.horizontal(|ui| {
            let print = egui::Button::new(t!("print.print"));
            if ui
                .add_enabled(!dlg.printer.is_empty() && dlg.properties.is_none(), print)
                .clicked()
            {
                request = Some(Request::Print);
            }
            if ui.button(t!("print.cancel")).clicked() {
                request = Some(Request::Close);
            }
        });
    });
    request
}
