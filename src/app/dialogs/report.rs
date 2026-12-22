//! Help → Report a Problem and Open Log Folder (#126). The window shows the whole text of the report
//! before anything leaves the program; the program itself sends nothing: the text is copied and
//! the page for a new issue is opened, where the user pastes it.

use std::sync::{Arc, Mutex};

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::diag::report::{DocFacts, ReportInput, report_text};
use crate::pdf::DocProperties;

/// How many log lines the report ends with.
const LOG_LINES: usize = 60;

/// What the Report window keeps.
pub(in crate::app) struct ReportDialog {
    /// The active document the properties were asked for.
    doc: Option<DocId>,
    /// Its answer: the producer comes from the document information.
    props: Option<Result<DocProperties, String>>,
    /// The last log lines, read on a thread of their own.
    log: Arc<Mutex<Option<Vec<String>>>>,
    log_lines: Option<Vec<String>>,
    /// The text shown; rebuilt when something arrived.
    text: String,
    dirty: bool,
}

impl App {
    /// Help → Open Log Folder: creates the folder when it is missing and opens it.
    pub(in crate::app) fn open_log_folder(&mut self) {
        let Some(dir) = crate::diag::log_dir() else {
            return;
        };
        let opened = std::fs::create_dir_all(&dir).and_then(|()| open::that_detached(&dir));
        if let Err(e) = opened {
            self.info(t!("report.folder_failed", error = crate::diag::io_kind(&e)));
        }
    }

    /// Help → Report a Problem.
    pub(in crate::app) fn open_report(&mut self, ctx: &egui::Context) {
        let doc = self
            .tabs
            .get(self.active)
            .and_then(|t| t.doc.as_ref())
            .map(|d| d.id);
        if let Some(id) = doc {
            self.pdf.properties(id);
        }
        let log = Arc::new(Mutex::new(None));
        let (slot, repaint) = (log.clone(), ctx.clone());
        let spawned = std::thread::Builder::new()
            .name("report-log".into())
            .spawn(move || {
                let lines = crate::diag::tail(LOG_LINES);
                *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(lines);
                repaint.request_repaint();
            });
        if spawned.is_err() {
            *log.lock().unwrap_or_else(|p| p.into_inner()) = Some(Vec::new());
        }
        self.report = Some(ReportDialog {
            doc,
            props: None,
            log,
            log_lines: None,
            text: String::new(),
            dirty: true,
        });
        self.report_win.open();
    }

    /// The properties of the document asked for by the report arrived.
    pub(in crate::app) fn report_properties(
        &mut self,
        doc: DocId,
        result: &Result<DocProperties, PdfError>,
    ) {
        if let Some(r) = self.report.as_mut()
            && r.doc == Some(doc)
        {
            r.props = Some(result.clone().map_err(|e| e.to_string()));
            r.dirty = true;
        }
    }

    /// What is known now, as the input of the pure text builder.
    fn report_input(&self, ctx: &egui::Context, dialog: &ReportDialog) -> ReportInput {
        let facts = crate::diag::facts();
        // The document the window was opened for: another tab may be active when its answer comes.
        let document = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .find(|d| Some(d.id) == dialog.doc)
            .map(|d| {
                let mut flags = Vec::new();
                for (on, name) in [
                    (d.has_form, "form"),
                    (d.xfa, "xfa"),
                    (d.print_denied, "printing denied"),
                    (d.copy_denied, "copying denied"),
                ] {
                    if on {
                        flags.push(name.to_owned());
                    }
                }
                let mut f = DocFacts {
                    pages: d.pages.len(),
                    flags,
                    ..Default::default()
                };
                if let Some(Ok(p)) = &dialog.props {
                    f.pdf_version = p.version.clone();
                    f.producer = p.producer.clone();
                    f.creator = p.creator.clone();
                }
                f
            });
        ReportInput {
            version: base_title(),
            build: super::build_info(),
            windows: crate::diag::windows_version(),
            renderer: facts.renderer,
            pdfium: facts.pdfium,
            language: self.lang_code.clone(),
            scale: uizoom::zoom(ctx, uizoom::Part::Interface),
            portable: crate::portable::is_on(),
            open_documents: self.tabs.iter().filter(|t| t.doc.is_some()).count(),
            document,
            log_lines: dialog.log_lines.clone().unwrap_or_default(),
        }
    }

    pub(in crate::app) fn report_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.report.take() else {
            return;
        };
        if dialog.log_lines.is_none()
            && let Some(lines) = dialog.log.lock().unwrap_or_else(|p| p.into_inner()).take()
        {
            dialog.log_lines = Some(lines);
            dialog.dirty = true;
        }
        if dialog.dirty {
            dialog.text = report_text(&self.report_input(ctx, &dialog));
            dialog.dirty = false;
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("report.title"),
            default_size: [640.0, 580.0],
            min_size: [460.0, 400.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.report_win, ToolWindow::new("report"));
        let mut state = std::mem::take(&mut self.cfg.report_window);
        let before = state.clone();
        let (mut copy, mut copy_open, mut folder) = (false, false, false);
        let has_document = dialog.doc.is_some();
        let waiting = has_document && dialog.props.is_none() || dialog.log_lines.is_none();
        window.show(ctx, native, &spec, &mut state, |ui| {
            ui.add(egui::Label::new(t!("report.intro")).wrap());
            ui.add(
                egui::Label::new(egui::RichText::new(t!("report.nothing_sent")).strong()).wrap(),
            );
            if has_document {
                ui.weak(t!("report.producer_note"));
            }
            ui.add_space(4.0);
            let height = (ui.available_height() - 40.0).max(120.0);
            egui::ScrollArea::vertical()
                .max_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let mut shown = dialog.text.as_str();
                    ui.add(
                        egui::TextEdit::multiline(&mut shown)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY),
                    );
                });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                copy = ui.button(t!("report.copy")).clicked();
                copy_open = ui
                    .button(t!("report.copy_open"))
                    .on_hover_text(t!("report.copy_open.hint"))
                    .clicked();
                folder = ui.button(t!("report.open_folder")).clicked();
                if waiting {
                    ui.spinner();
                }
            });
        });
        if copy || copy_open {
            ctx.copy_text(dialog.text.clone());
            self.info(t!("report.copied"));
        }
        if copy_open {
            // Only the page: the text is not put into the address (it is long and would be sent
            // to the server before the user has looked at it again).
            let url = format!("{}/issues/new", env!("CARGO_PKG_REPOSITORY"));
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        if folder {
            self.open_log_folder();
        }
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.report_window = state;
        self.report = window.is_open().then_some(dialog);
        self.report_win = window;
        if waiting {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
}
