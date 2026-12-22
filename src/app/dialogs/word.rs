//! The window of Convert → Export to Word… (#121): the text flow of the chosen pages as a Word,
//! RTF or HTML file. The page texts are asked from the PDF worker one after the other (the answer
//! is taken by `word_text_received`, not put in the cache of the viewer); the layout analysis of
//! a page is a few milliseconds, the writing of the file runs on a thread.

use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use super::export::range_message;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::pdf::links::PageLink;
use crate::pdf::text::PageText;
use crate::print::parse_range;
use crate::textflow::FlowBuilder;
use crate::textflow_write::WordFormat;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Which {
    #[default]
    All,
    Current,
    Range,
}

/// What the writing thread tells: the pages without text, or the error.
type Written = Result<usize, String>;

/// An export on its way.
struct Job {
    doc: DocId,
    pages: Vec<usize>,
    /// Index into `pages` of the page whose text is asked.
    at: usize,
    asked: bool,
    /// The text of the page `at` has come and its links are asked (#194).
    text: Option<PageText>,
    links_asked: bool,
    builder: FlowBuilder,
    /// The size of each page of `pages` (width, height), for the headers and footers.
    sizes: Vec<Option<(f32, f32)>>,
    format: WordFormat,
    path: PathBuf,
    title: String,
    writing: Option<Receiver<Written>>,
}

#[derive(Default)]
pub(in crate::app) struct WordDialog {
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
    /// Convert → Export to Word…
    pub(in crate::app) fn open_word_dialog(&mut self) {
        self.word_dlg.error = None;
        self.word_win.open();
    }

    pub(in crate::app) fn word_window(&mut self, ctx: &egui::Context) {
        self.word_step(ctx);
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("word.title"),
            default_size: [460.0, 360.0],
            min_size: [400.0, 310.0],
            on_top: false,
        };
        let (pages, current) = self
            .doc()
            .map_or((0, 0), |d| (d.pages.len(), d.view.current));
        let mut window = std::mem::replace(&mut self.word_win, ToolWindow::new("word"));
        let mut state = std::mem::take(&mut self.cfg.word_window);
        let before = (
            state.clone(),
            self.cfg.word_format,
            self.cfg.word_leave_out_edges,
        );
        let mut dlg = std::mem::take(&mut self.word_dlg);
        let mut format = self.cfg.word_format;
        let mut leave_out = self.cfg.word_leave_out_edges;
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = word_ui(ui, &mut dlg, &mut format, &mut leave_out, pages, current);
        });
        self.word_win = window;
        if before != (state.clone(), format, leave_out) {
            self.cfg_dirty = true;
        }
        self.cfg.word_window = state;
        self.cfg.word_format = format;
        self.cfg.word_leave_out_edges = leave_out;
        self.word_dlg = dlg;
        match request {
            Some(Request::Start) => self.word_start(ctx),
            Some(Request::Cancel) => {
                self.word_dlg.job = None;
                self.info(t!("word.cancelled"));
            }
            Some(Request::Close) => {
                self.word_dlg.job = None;
                self.word_win.close();
            }
            None => {}
        }
    }

    fn word_start(&mut self, ctx: &egui::Context) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let Some(doc) = tab.doc.as_ref() else {
            return;
        };
        let dlg = &self.word_dlg;
        let pages = match dlg.which {
            Which::All => (0..doc.pages.len()).collect(),
            Which::Current => vec![doc.view.current],
            Which::Range => match parse_range(&dlg.range_text, doc.pages.len()) {
                Ok(pages) => pages,
                Err(e) => {
                    self.word_dlg.error = Some(range_message(&e));
                    return;
                }
            },
        };
        let format = self.cfg.word_format;
        let mut builder = FlowBuilder::new();
        builder.set_leave_out_edges(self.cfg.word_leave_out_edges);
        let sizes = pages
            .iter()
            .map(|&p| doc.pages.get(p).map(|s| (s.width, s.height)))
            .collect();
        let stem = tab
            .path
            .file_stem()
            .map_or_else(|| "document".into(), |s| s.to_string_lossy().into_owned());
        let id = doc.id;
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("word.save"))
            .add_filter(t!(word_filter_key(format)), &[format.extension()])
            .set_file_name(format!("{stem}.{}", format.extension()));
        if let Some(dir) = tab.path.parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = crate::modal::save_file(dialog) else {
            return;
        };
        self.word_dlg.error = None;
        self.word_dlg.job = Some(Job {
            doc: id,
            pages,
            at: 0,
            asked: false,
            text: None,
            links_asked: false,
            builder,
            sizes,
            format,
            path,
            title: stem,
            writing: None,
        });
        ctx.request_repaint();
    }

    /// Asks for the next page, or takes the answer of the writing thread.
    fn word_step(&mut self, ctx: &egui::Context) {
        let Some(job) = self.word_dlg.job.as_mut() else {
            return;
        };
        if let Some(rx) = &job.writing {
            match rx.try_recv() {
                Ok(result) => {
                    let path = job.path.clone();
                    self.word_dlg.job = None;
                    match result {
                        Ok(empty) => {
                            let mut message = t!("word.done", path = path.display());
                            if empty > 0 {
                                message.push(' ');
                                message.push_str(&t!("word.empty_pages", count = empty));
                            }
                            self.info(message);
                            self.word_win.close();
                        }
                        Err(e) => self.word_dlg.error = Some(e),
                    }
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(50)),
                Err(TryRecvError::Disconnected) => {
                    self.word_dlg.job = None;
                    self.word_dlg.error = Some(t!("word.err.write", error = "-"));
                }
            }
            return;
        }
        if job.at >= job.pages.len() {
            // All pages read: lay out and write on a thread.
            let builder = std::mem::take(&mut job.builder);
            let (format, path, title) = (job.format, job.path.clone(), job.title.clone());
            let (tx, rx) = channel();
            job.writing = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(write_file(builder, format, &path, &title));
            });
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }
        if job.asked || job.links_asked {
            return;
        }
        let Some(pdf) = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .find(|d| d.id == job.doc)
            .map(|_| &self.pdf)
        else {
            self.word_dlg.job = None;
            self.word_dlg.error = Some(t!("export.err.moved"));
            return;
        };
        if job.text.is_some() {
            // The links of the page: its text is known, the links make hyperlinks of it.
            pdf.page_links(job.doc, job.pages[job.at]);
            job.links_asked = true;
        } else {
            pdf.page_text_styled(job.doc, job.pages[job.at]);
            job.asked = true;
        }
    }

    /// The answer to a page the job asked for (`Response::StyledText`, which the viewer never
    /// asks for); one that is not the job's any more (cancelled) is dropped.
    pub(in crate::app) fn word_text_received(
        &mut self,
        doc: DocId,
        page: usize,
        result: Result<PageText, PdfError>,
    ) {
        let Some(job) = self.word_dlg.job.as_mut() else {
            return;
        };
        if job.writing.is_some() || !job.asked || job.doc != doc || job.pages[job.at] != page {
            return;
        }
        job.asked = false;
        match result {
            // The links are asked next; the page is added when they have come.
            Ok(text) => job.text = Some(text),
            // A page without readable text counts as a page without text.
            Err(_) => {
                let size = job.sizes.get(job.at).copied().flatten();
                job.builder.add_page_sized(&PageText::default(), &[], size);
                job.at += 1;
            }
        }
    }

    /// The answer to the links of the page the job asked for; `false` when it is not the job's
    /// (the viewer's own request for the page, which is answered separately). A page whose links
    /// cannot be read has no hyperlinks, its text stays.
    pub(in crate::app) fn word_links_received(
        &mut self,
        doc: DocId,
        page: usize,
        result: &Result<Vec<PageLink>, PdfError>,
    ) -> bool {
        let Some(job) = self.word_dlg.job.as_mut() else {
            return false;
        };
        if job.writing.is_some() || !job.links_asked || job.doc != doc || job.pages[job.at] != page
        {
            return false;
        }
        if let Some(text) = job.text.take() {
            let links = result.as_deref().unwrap_or_default();
            let size = job.sizes.get(job.at).copied().flatten();
            job.builder.add_page_sized(&text, links, size);
        }
        job.links_asked = false;
        job.at += 1;
        true
    }
}

fn word_filter_key(format: WordFormat) -> &'static str {
    match format {
        WordFormat::Docx => "filter.docx",
        WordFormat::Rtf => "filter.rtf",
        WordFormat::Html => "filter.html",
    }
}

/// The layout and the file; `Ok` gives the number of pages without text.
fn write_file(builder: FlowBuilder, format: WordFormat, path: &Path, title: &str) -> Written {
    let flow = builder.finish();
    if flow.is_empty() {
        return Err(t!("word.err.no_text"));
    }
    let bytes = format.write(&flow, title)?;
    std::fs::write(path, bytes).map_err(|e| t!("word.err.write", error = e))?;
    Ok(flow.empty_pages)
}

fn word_ui(
    ui: &mut egui::Ui,
    dlg: &mut WordDialog,
    format: &mut WordFormat,
    leave_out: &mut bool,
    pages: usize,
    current: usize,
) -> Option<Request> {
    let mut request = None;
    let busy = dlg.job.is_some();
    ui.label(t!("word.intro"));
    ui.add_space(6.0);
    egui::Grid::new("word_grid")
        .num_columns(2)
        .spacing([14.0, 10.0])
        .show(ui, |ui| {
            ui.label(t!("export.pages"));
            ui.add_enabled_ui(!busy, |ui| {
                ui.vertical(|ui| {
                    ui.radio_value(&mut dlg.which, Which::All, t!("export.all", count = pages));
                    ui.radio_value(
                        &mut dlg.which,
                        Which::Current,
                        t!("export.current", page = current + 1),
                    );
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut dlg.which, Which::Range, t!("export.range"));
                        let edit = ui.add(
                            egui::TextEdit::singleline(&mut dlg.range_text)
                                .hint_text(t!("insert.pages.hint"))
                                .desired_width(uizoom::px(ui.ctx(), 150.0)),
                        );
                        if edit.changed() {
                            dlg.which = Which::Range;
                        }
                    });
                });
            });
            ui.end_row();

            ui.label(t!("export.format"));
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal(|ui| {
                    ui.radio_value(format, WordFormat::Docx, t!("word.format.docx"));
                    ui.radio_value(format, WordFormat::Rtf, "RTF");
                    ui.radio_value(format, WordFormat::Html, "HTML");
                });
            });
            ui.end_row();

            ui.label(t!("word.layout"));
            ui.add_enabled(
                !busy,
                egui::Checkbox::new(leave_out, t!("word.leave_out_edges")),
            )
            .on_hover_text(t!("word.leave_out_edges.hint"));
            ui.end_row();
        });
    ui.add_space(4.0);
    ui.label(egui::RichText::new(t!("word.note")).weak());
    ui.add_space(8.0);
    if let Some(error) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    if let Some(job) = &dlg.job {
        let text = if job.writing.is_some() {
            t!("word.writing")
        } else {
            t!(
                "export.progress",
                page = (job.at + 1).min(job.pages.len()),
                count = job.pages.len()
            )
        };
        ui.add(egui::ProgressBar::new(job.at as f32 / job.pages.len().max(1) as f32).text(text));
    }
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
        ui.horizontal(|ui| {
            if busy {
                if ui.button(t!("export.cancel")).clicked() {
                    request = Some(Request::Cancel);
                }
            } else if ui
                .add_enabled(pages > 0, egui::Button::new(t!("word.start")))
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
