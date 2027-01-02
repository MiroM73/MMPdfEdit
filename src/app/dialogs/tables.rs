//! The window of Convert → Export Tables… (#258): the tables of the chosen pages as an XLSX or CSV
//! file. Like Export to Word the worker is asked for one page at a time (its styled text, then its
//! rules); the layout of all pages and the files are made on a thread, and another one writes
//! them after the question about files that would be replaced.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use super::pages::{Which, chosen_pages, page_choice};
use crate::app::document::{lexical_key, path_key};
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::pdf::text::{PageText, TextRect};
use crate::save::{self, Content};
use crate::tables_sheet::{self, Options, Output, Separator, TableFormat};
use crate::textflow::FlowBuilder;

/// The files made, and the number of pages without text.
type Made = Result<(Vec<Output>, usize), String>;

enum Stage {
    /// Reading page `at` of the chosen ones: its text is asked, then its rules.
    Reading,
    Making(Receiver<Made>),
    Writing {
        rx: Receiver<Result<(), String>>,
        first: PathBuf,
        count: usize,
        unread: usize,
    },
}

struct Job {
    doc: DocId,
    pages: Vec<usize>,
    at: usize,
    /// The text of the page `at` is asked.
    asked: bool,
    /// The text of the page `at`, whose rules are asked.
    text: Option<PageText>,
    builder: FlowBuilder,
    sizes: Vec<Option<(f32, f32)>>,
    options: Options,
    path: PathBuf,
    stage: Stage,
}

#[derive(Default)]
pub(in crate::app) struct TablesDialog {
    which: Which,
    range_text: String,
    error: Option<String>,
    job: Option<Job>,
}

enum Request {
    Start,
    Cancel,
    Close,
}

impl App {
    /// Convert → Export Tables…
    pub(in crate::app) fn open_tables_dialog(&mut self) {
        self.tables_dlg.error = None;
        let busy = self.tables_dlg.job.is_some();
        self.tables_win.open_for(self.here(), busy);
    }

    pub(in crate::app) fn tables_window(&mut self, ctx: &egui::Context) {
        self.tables_step(ctx);
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("tables.title"),
            default_size: [480.0, 390.0],
            min_size: [420.0, 350.0],
            on_top: false,
        };
        let (pages, current) = self
            .doc()
            .map_or((0, 0), |d| (d.pages.len(), d.view.current));
        let mut window = std::mem::replace(&mut self.tables_win, ToolWindow::new("tables"));
        let mut state = std::mem::take(&mut self.cfg.tables_window);
        let mut choices = Options {
            format: self.cfg.tables_format,
            one_sheet: self.cfg.tables_one_sheet,
            separator: self.cfg.tables_separator,
        };
        let before = (state.clone(), choices);
        let mut dlg = std::mem::take(&mut self.tables_dlg);
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = tables_ui(ui, &mut dlg, &mut choices, pages, current);
        });
        self.tables_win = window;
        if before != (state.clone(), choices) {
            self.cfg_dirty = true;
        }
        self.cfg.tables_window = state;
        self.cfg.tables_format = choices.format;
        self.cfg.tables_one_sheet = choices.one_sheet;
        self.cfg.tables_separator = choices.separator;
        self.tables_dlg = dlg;
        match request {
            Some(Request::Start) => self.tables_start(ctx),
            Some(Request::Cancel) => {
                self.tables_dlg.job = None;
                self.info(t!("tables.cancelled"));
            }
            Some(Request::Close) => {
                // Files that are being written are finished by their thread.
                self.tables_dlg.job = None;
                self.tables_win.close();
            }
            None => {}
        }
    }

    fn tables_start(&mut self, ctx: &egui::Context) {
        if let Some(error) = self.other_document(&self.tables_win) {
            self.tables_dlg.error = Some(error);
            return;
        }
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(doc) = tab.doc.as_ref() else {
            return;
        };
        if doc.copy_denied {
            self.tables_dlg.error = Some(t!("convert.err.denied"));
            return;
        }
        let dlg = &self.tables_dlg;
        let pages = match chosen_pages(dlg.which, &dlg.range_text, doc) {
            Ok(pages) => pages,
            Err(e) => {
                self.tables_dlg.error = Some(e);
                return;
            }
        };
        let options = Options {
            format: self.cfg.tables_format,
            one_sheet: self.cfg.tables_one_sheet,
            separator: self.cfg.tables_separator,
        };
        let sizes = pages
            .iter()
            .map(|&p| doc.pages.get(p).map(|s| (s.width, s.height)))
            .collect();
        let stem = tab
            .path
            .file_stem()
            .map_or_else(|| "document".into(), |s| s.to_string_lossy().into_owned());
        let id = doc.id;
        let extension = options.format.extension();
        let filter = match options.format {
            TableFormat::Xlsx => "filter.xlsx",
            TableFormat::Csv => "filter.csv",
        };
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("tables.save"))
            .add_filter(t!(filter), &[extension])
            .set_file_name(format!("{stem}.{extension}"));
        if let Some(dir) = tab.path.parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = self.save_target_as(dialog, Some(extension)) else {
            return;
        };
        self.tables_dlg.error = None;
        self.tables_dlg.job = Some(Job {
            doc: id,
            pages,
            at: 0,
            asked: false,
            text: None,
            builder: FlowBuilder::new(),
            sizes,
            options,
            path,
            stage: Stage::Reading,
        });
        ctx.request_repaint();
    }

    /// Asks for the next page, or takes the answer of a thread.
    fn tables_step(&mut self, ctx: &egui::Context) {
        let Some(job) = self.tables_dlg.job.as_mut() else {
            return;
        };
        let wait = || ctx.request_repaint_after(Duration::from_millis(50));
        match &job.stage {
            Stage::Reading => {}
            Stage::Making(rx) => {
                match rx.try_recv() {
                    Ok(Ok((outputs, unread))) => self.tables_write(ctx, outputs, unread),
                    Ok(Err(e)) => {
                        self.tables_dlg.job = None;
                        self.tables_dlg.error = Some(e);
                    }
                    Err(TryRecvError::Empty) => wait(),
                    Err(TryRecvError::Disconnected) => {
                        self.tables_dlg.job = None;
                        self.tables_dlg.error = Some(t!("word.err.write", error = "-"));
                    }
                }
                return;
            }
            Stage::Writing {
                rx,
                first,
                count,
                unread,
            } => {
                let result = match rx.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => return wait(),
                    Err(TryRecvError::Disconnected) => Err(t!("word.err.write", error = "-")),
                };
                let mut message = if *count > 1 {
                    t!("tables.done_files", count = count, path = first.display())
                } else {
                    t!("tables.done", path = first.display())
                };
                if *unread > 0 {
                    message.push(' ');
                    message.push_str(&t!("tables.unread_pages", count = unread));
                }
                self.tables_dlg.job = None;
                match result {
                    Ok(()) => {
                        self.info(message);
                        self.tables_win.close();
                    }
                    Err(e) => self.tables_dlg.error = Some(e),
                }
                return;
            }
        }
        if !self
            .tabs
            .iter()
            .any(|t| t.doc.as_ref().is_some_and(|d| d.id == job.doc))
        {
            self.tables_dlg.job = None;
            self.tables_dlg.error = Some(t!("export.err.moved"));
            return;
        }
        if job.at >= job.pages.len() {
            // All pages read: lay out and make the files on a thread.
            let builder = std::mem::take(&mut job.builder);
            let options = job.options;
            let (tx, rx) = channel();
            job.stage = Stage::Making(rx);
            std::thread::spawn(move || {
                let flow = builder.finish();
                let made = tables_sheet::export(&flow, options)
                    .map(|outputs| (outputs, flow.empty_pages))
                    .map_err(tables_sheet::message);
                let _ = tx.send(made);
            });
            wait();
        } else if !job.asked && job.text.is_none() {
            self.pdf.page_text_styled(job.doc, job.pages[job.at]);
            job.asked = true;
        }
    }

    /// The files are made: asks before files are replaced that the save dialog did not name, and
    /// writes them on a thread.
    fn tables_write(&mut self, ctx: &egui::Context, outputs: Vec<Output>, unread: usize) {
        let Some(job) = self.tables_dlg.job.as_ref() else {
            return;
        };
        let files: Vec<(PathBuf, Vec<u8>)> = outputs
            .into_iter()
            .map(|o| (tables_sheet::part_path(&job.path, o.part), o.bytes))
            .collect();
        let open = self.kept_files();
        let kept = |path: &PathBuf| {
            open.contains(&lexical_key(path)) || (path.exists() && open.contains(&path_key(path)))
        };
        if files.iter().any(|(path, _)| kept(path)) {
            self.tables_dlg.job = None;
            self.tables_dlg.error = Some(t!("save.error.open"));
            return;
        }
        // The dialog has asked about the name it was given itself.
        let existing = files
            .iter()
            .filter(|(path, _)| *path != job.path && path.exists())
            .count();
        if existing > 0 {
            let go = crate::modal::message(
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Warning)
                    .set_title(t!("tables.exists.title"))
                    .set_description(t!("tables.exists.text", count = existing))
                    .set_buttons(rfd::MessageButtons::YesNo),
            ) == rfd::MessageDialogResult::Yes;
            if !go {
                self.tables_dlg.job = None;
                self.info(t!("tables.cancelled"));
                return;
            }
        }
        let Some(job) = self.tables_dlg.job.as_mut() else {
            return;
        };
        let Some(first) = files.first().map(|f| f.0.clone()) else {
            return;
        };
        let count = files.len();
        let (tx, rx) = channel();
        job.stage = Stage::Writing {
            rx,
            first,
            count,
            unread,
        };
        std::thread::spawn(move || {
            let written = files.into_iter().try_for_each(|(path, bytes)| {
                save::write(&path, &Content::Bytes(bytes), None)
                    .map(drop)
                    .map_err(|e| crate::splitmerge::save_message(&e))
            });
            let _ = tx.send(written);
        });
        ctx.request_repaint_after(Duration::from_millis(50));
    }

    /// The text of a page; `false` when this window did not ask for it (Export to Word may have).
    pub(in crate::app) fn tables_text_received(
        &mut self,
        doc: DocId,
        page: usize,
        result: &Result<PageText, PdfError>,
    ) -> bool {
        let Some(job) = self.tables_dlg.job.as_mut() else {
            return false;
        };
        if !job.asked || job.doc != doc || job.pages[job.at] != page {
            return false;
        }
        job.asked = false;
        match result {
            Ok(text) => {
                job.text = Some(text.clone());
                self.pdf.page_rules(doc, page);
            }
            // A page without readable text counts as a page without text.
            Err(_) => {
                let size = job.sizes.get(job.at).copied().flatten();
                job.builder.add_page_sized(&PageText::default(), &[], size);
                job.at += 1;
            }
        }
        true
    }

    /// The rules of the page; `false` when this window did not ask for them.
    pub(in crate::app) fn tables_rules_received(
        &mut self,
        ctx: &egui::Context,
        doc: DocId,
        page: usize,
        result: &Result<Vec<TextRect>, PdfError>,
    ) -> bool {
        let Some(job) = self.tables_dlg.job.as_mut() else {
            return false;
        };
        if job.text.is_none() || job.doc != doc || job.pages[job.at] != page {
            return false;
        }
        if let Some(text) = job.text.take() {
            let size = job.sizes.get(job.at).copied().flatten();
            let rules = result.as_deref().unwrap_or_default();
            job.builder.add_page_ruled(&text, &[], size, rules);
            job.at += 1;
        }
        ctx.request_repaint();
        true
    }
}

fn tables_ui(
    ui: &mut egui::Ui,
    dlg: &mut TablesDialog,
    choices: &mut Options,
    pages: usize,
    current: usize,
) -> Option<Request> {
    let mut request = None;
    let busy = dlg.job.is_some();
    ui.label(t!("tables.intro"));
    ui.add_space(6.0);
    egui::Grid::new("tables_grid")
        .num_columns(2)
        .spacing([14.0, 10.0])
        .show(ui, |ui| {
            ui.label(t!("export.pages"));
            page_choice(
                ui,
                busy,
                &mut dlg.which,
                &mut dlg.range_text,
                pages,
                current,
            );
            ui.end_row();

            ui.label(t!("tables.format"));
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut choices.format,
                        TableFormat::Xlsx,
                        t!("tables.format.xlsx"),
                    );
                    ui.radio_value(&mut choices.format, TableFormat::Csv, "CSV");
                });
            });
            ui.end_row();

            let csv = choices.format == TableFormat::Csv;
            ui.label(t!("tables.layout"));
            ui.add_enabled_ui(!busy, |ui| {
                ui.vertical(|ui| {
                    let (separate, together) = if csv {
                        (t!("tables.separate.csv"), t!("tables.together.csv"))
                    } else {
                        (t!("tables.separate.xlsx"), t!("tables.together.xlsx"))
                    };
                    ui.radio_value(&mut choices.one_sheet, false, separate);
                    ui.radio_value(&mut choices.one_sheet, true, together);
                });
            });
            ui.end_row();

            ui.label(t!("tables.separator"));
            ui.add_enabled_ui(!busy && csv, |ui| {
                ui.horizontal(|ui| {
                    for (value, key) in [
                        (Separator::Semicolon, "tables.separator.semicolon"),
                        (Separator::Comma, "tables.separator.comma"),
                        (Separator::Tab, "tables.separator.tab"),
                    ] {
                        ui.radio_value(&mut choices.separator, value, t!(key));
                    }
                });
            });
            ui.end_row();
        });
    ui.add_space(8.0);
    if let Some(error) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    if let Some(job) = &dlg.job {
        let text = if matches!(job.stage, Stage::Reading) {
            t!(
                "export.progress",
                page = (job.at + 1).min(job.pages.len()),
                count = job.pages.len()
            )
        } else {
            t!("tables.writing")
        };
        ui.add(egui::ProgressBar::new(job.at as f32 / job.pages.len().max(1) as f32).text(text));
    }
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
        ui.horizontal(|ui| {
            if busy {
                // Files that are being written cannot be taken back.
                let writing = dlg
                    .job
                    .as_ref()
                    .is_some_and(|j| matches!(j.stage, Stage::Writing { .. }));
                if ui
                    .add_enabled(!writing, egui::Button::new(t!("export.cancel")))
                    .clicked()
                {
                    request = Some(Request::Cancel);
                }
            } else if ui
                .add_enabled(pages > 0, egui::Button::new(t!("tables.start")))
                .clicked()
            {
                request = Some(Request::Start);
            }
            if ui.button(t!("insert.close")).clicked() {
                request = Some(Request::Close);
            }
        });
    });
    request
}
