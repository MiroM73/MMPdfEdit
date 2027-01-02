//! The Print window (Home -> Print, Ctrl+P): printer with its driver properties, page range,
//! copies, layout of the sheets (`layout.rs`), sides, colour, scaling and annotations, beside a
//! preview of the chosen pages (`preview.rs`) or of the finished sheets (`sheets.rs`). A tool
//! window (`native_window.rs`); the job itself is `app/printing.rs`.

mod device;
mod layout;
mod preview;
mod sheets;

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::printing::{Device, PrintDialog};
use crate::app::*;
use crate::pdf::winprint;
use crate::print::layout::{Layout, Order};
use crate::print::{RangeError, RangeKind, Scaling, devmode};
pub(in crate::app) use device::booklet_sides;
pub(in crate::app) use layout::Kind;
use preview::Paper;
pub(in crate::app) use preview::Preview;

/// The width of the column of the settings; the preview takes the rest.
const SETTINGS: f32 = 430.0;
const DEFAULT_SIZE: [f32; 2] = [860.0, 600.0];
const MIN_SIZE: [f32; 2] = [720.0, 540.0];

/// What the buttons of the window asked for.
enum Request {
    Print,
    Close,
}

/// The settings of the window that are kept in the configuration.
#[derive(Clone, Copy, PartialEq)]
struct Options {
    scaling: Scaling,
    annotations: bool,
    auto_rotate: bool,
    collate: bool,
    order: Order,
    border: bool,
}

/// What the window shows of the document it prints.
struct Shown<'a> {
    count: usize,
    /// `None` for the comment summary (#136), which has no current page.
    current: Option<usize>,
    /// The name of the document the summary is about.
    summary: Option<&'a str>,
    /// `None`: nothing to preview.
    paper: Option<Paper<'a>>,
    /// Why Print cannot work at all.
    blocked: Option<String>,
}

impl App {
    pub(in crate::app) fn print_window(&mut self, ctx: &egui::Context) {
        if !self.print_win.is_open() {
            // Also closed by Esc, its cross or with its main window.
            self.end_print_dialog();
            return;
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: if self.print_summary.is_some() {
                t!("print.summary.title")
            } else {
                t!("print.title")
            },
            default_size: DEFAULT_SIZE,
            min_size: MIN_SIZE,
            on_top: false,
        };
        let moved = self.other_document(&self.print_win);
        let mut window = std::mem::replace(&mut self.print_win, ToolWindow::new("print"));
        let mut state = std::mem::take(&mut self.cfg.print_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.print_dlg);
        let options_before = Options {
            scaling: self.cfg.print_scaling,
            annotations: self.cfg.print_annotations,
            auto_rotate: self.cfg.print_auto_rotate,
            collate: self.cfg.print_collate,
            order: self.cfg.print_order,
            border: self.cfg.print_border,
        };
        let mut options = options_before;
        // The comment summary is a file of its own (#136): its pages, not those of the tab.
        let shown = match &self.print_summary {
            Some(s) => Shown {
                count: s.file.pages,
                current: None,
                summary: Some(&s.name),
                paper: Some(Paper::Summary(s.file.id())),
                blocked: moved,
            },
            None => {
                let doc = self.doc();
                Shown {
                    count: doc.map_or(0, |d| d.pages.len()),
                    current: Some(doc.map_or(0, |d| d.view.current)),
                    summary: None,
                    paper: doc.filter(|_| moved.is_none()).map(Paper::Doc),
                    blocked: moved,
                }
            }
        };
        if shown.paper.is_none() {
            dlg.preview.view.release();
        }
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = print_ui(ui, &mut dlg, &mut options, &shown);
        });
        dlg.preview.view.ask(|spec| self.pdf.thumbnail(spec));
        let (count, current, blocked) = (shown.count, shown.current, shown.blocked.is_some());
        self.print_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.print_window = state;
        if options != options_before {
            self.cfg.print_scaling = options.scaling;
            self.cfg.print_annotations = options.annotations;
            self.cfg.print_auto_rotate = options.auto_rotate;
            self.cfg.print_collate = options.collate;
            self.cfg.print_order = options.order;
            self.cfg.print_border = options.border;
            self.cfg_dirty = true;
        }
        match request {
            // Why not is already said in the window.
            Some(Request::Print) if !blocked => {
                let range = (dlg.range, dlg.range_text.as_str());
                if let Ok(pages) = dlg.preview.pages(range, count, current) {
                    let pages = pages.to_vec();
                    self.print_dlg = dlg;
                    self.start_print(&pages);
                    self.print_win.close();
                    self.end_print_dialog();
                    return;
                }
            }
            Some(Request::Close) => self.print_win.close(),
            _ => {}
        }
        self.print_dlg = dlg;
        if !self.print_win.is_open() {
            self.end_print_dialog();
        }
    }

    /// What the closed window leaves: no process asks the driver, no picture is asked for, and the
    /// summary is closed unless a running job prints it.
    fn end_print_dialog(&mut self) {
        self.print_dlg.device = Device::default();
        self.print_dlg.preview.view.release();
        if self.print_job.is_none() {
            self.print_summary = None;
        }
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
    options: &mut Options,
    shown: &Shown,
) -> Option<Request> {
    let mut request = None;
    // The settings first: what is typed in this frame is previewed in it.
    egui::Panel::left("print_settings")
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            right: 8,
            ..Default::default()
        }))
        .resizable(false)
        .exact_size(uizoom::px(ui.ctx(), SETTINGS))
        .show(ui, |ui| request = settings_ui(ui, dlg, options, shown));
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 8,
            ..Default::default()
        }))
        .show(ui, |ui| {
            if let Some(paper) = &shown.paper {
                let layout = dlg.layout(options.order, options.border);
                let look = (layout != Layout::Single).then(|| sheets::Look {
                    layout,
                    auto_rotate: options.auto_rotate,
                    paper: devmode::paper_points(dlg.mode()),
                    two_sides: device::job_sides(dlg).two(),
                });
                dlg.preview.ui(ui, paper, look);
            }
        });
    request
}

fn settings_ui(
    ui: &mut egui::Ui,
    dlg: &mut PrintDialog,
    options: &mut Options,
    shown: &Shown,
) -> Option<Request> {
    let mut request = None;
    if let Some(name) = shown.summary {
        ui.label(t!("print.summary.about", name = name));
        ui.add_space(6.0);
    }
    egui::Grid::new("print_grid")
        .num_columns(2)
        .spacing([14.0, 10.0])
        .show(ui, |ui| {
            ui.label(t!("print.printer"));
            ui.horizontal(|ui| {
                let shown = if dlg.printer.is_empty() {
                    t!("print.no_printer")
                } else {
                    dlg.printer.clone()
                };
                // Bounded, so a long name is cut and the button stays in the column.
                let width = uizoom::px(ui.ctx(), 220.0);
                ui.scope(|ui| {
                    ui.set_max_width(width);
                    egui::ComboBox::from_id_salt("print_printer")
                        .selected_text(shown)
                        .width(width)
                        .truncate()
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
                    t!("print.range.all", count = shown.count),
                );
                if let Some(current) = shown.current {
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
                    egui::Checkbox::new(&mut options.collate, t!("print.collate")),
                );
            });
            ui.end_row();

            layout::rows(ui, dlg, &mut options.order, &mut options.border);

            device::rows(ui, dlg);

            ui.label(t!("print.scaling"));
            // A page in a cell of a sheet is always fitted.
            ui.add_enabled_ui(dlg.kind == Kind::Single, |ui| {
                egui::ComboBox::from_id_salt("print_scaling")
                    .selected_text(t!(options.scaling.label()))
                    .show_ui(ui, |ui| {
                        for s in Scaling::ALL {
                            ui.selectable_value(&mut options.scaling, s, t!(s.label()));
                        }
                    })
                    .response
                    .on_disabled_hover_text(t!("print.scaling.off"));
            });
            ui.end_row();

            ui.label("");
            ui.vertical(|ui| {
                if shown.summary.is_none() {
                    ui.checkbox(&mut options.annotations, t!("print.annotations"))
                        .on_hover_text(t!("print.annotations.hint"));
                }
                ui.checkbox(&mut options.auto_rotate, t!("print.auto_rotate"));
            });
            ui.end_row();
        });
    ui.add_space(8.0);
    // After the fields: what is typed in this frame counts.
    let range = (dlg.range, dlg.range_text.as_str());
    let pages = dlg.preview.pages(range, shown.count, shown.current);
    let wrong = || pages.err().map(range_error);
    if let Some(error) = shown.blocked.clone().or_else(wrong) {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
        ui.horizontal(|ui| {
            let print = egui::Button::new(t!("print.print"));
            // A booklet sets the sides from what the driver says: wait for it.
            let asking = dlg.kind == Kind::Booklet && dlg.device.support().is_none();
            let blocked = if dlg.printer.is_empty() {
                Some("print.no_printer")
            } else if dlg.properties.is_some() {
                Some("print.device.box_open")
            } else {
                asking.then_some("print.device.asking")
            };
            let mut response = ui.add_enabled(blocked.is_none(), print);
            if let Some(why) = blocked {
                response = response.on_disabled_hover_text(t!(why));
            }
            if response.clicked() {
                request = Some(Request::Print);
            }
            if ui.button(t!("print.cancel")).clicked() {
                request = Some(Request::Close);
            }
        });
    });
    request
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::printing::Device;
    use crate::print::layout::Part;

    #[test]
    fn the_error_and_the_buttons_fit_the_smallest_window() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, MIN_SIZE.into());
        let [width, height] = MIN_SIZE.map(f64::from);
        // The layouts with the most rows: the hint of a booklet is the longest.
        let cases = [
            ("9999", Kind::Single, Part::Both),
            ("1-2, page five and six", Kind::Grid(16), Part::Both),
            ("2-9", Kind::Booklet, Part::Both),
            ("2-9", Kind::Booklet, Part::Front),
            ("9999", Kind::Booklet, Part::Back),
        ];
        for (text, kind, part) in cases {
            let printer = "Microsoft Print to PDF (a rather long printer name)";
            let support = crate::pdf::PrinterSupport {
                duplex: Some(false),
                color: Some(true),
                defaults: devmode::tests::sample(),
            };
            let mut dlg = PrintDialog {
                printer: printer.into(),
                device: Device::pretend(printer, support),
                range: RangeKind::Custom,
                range_text: text.into(),
                kind,
                part,
                ..Default::default()
            };
            let mut options = Options {
                scaling: Scaling::ALL[0],
                annotations: true,
                auto_rotate: true,
                collate: true,
                order: Order::Across,
                border: true,
            };
            let shown = Shown {
                count: 5000,
                current: None,
                summary: Some("a fairly long name of a document.pdf"),
                paper: Some(Paper::Summary(7)),
                blocked: None,
            };
            let mut tree = None;
            for _ in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        print_ui(ui, &mut dlg, &mut options, &shown);
                    });
                });
                tree = out.platform_output.accesskit_update.take().or(tree);
                out.drop_without_applying_deltas();
            }
            let tree = tree.expect("the controls");
            let bounds = tree
                .nodes
                .iter()
                .filter_map(|(_, n)| Some((n.label().or(n.value()).unwrap_or(""), n.bounds()?)));
            let mut buttons = f64::MAX;
            let mut settings = 0.0f64;
            for (name, b) in bounds {
                let case = format!("{text} {kind:?} {part:?}: {name} {b:?}");
                assert!(b.x1 <= width && b.y1 <= height, "{case}");
                if name == t!("print.print") {
                    buttons = b.y0;
                } else if b.x0 < 100.0 && name != t!("print.cancel") {
                    settings = settings.max(b.y1);
                }
            }
            assert!(
                settings <= buttons && buttons < height,
                "{text} {kind:?} {part:?}: {settings} {buttons}"
            );
        }
    }
}
