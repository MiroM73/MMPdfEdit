//! The data of a form as files (#123): *Export* writes the values of the fields as XFDF, FDF or CSV
//! (a copy of the document made on a thread, `saving/copies.rs`), *Import* reads such a file on a
//! thread of its own and puts its values into the fields as one step of the history, *Reset Form*
//! and *Flatten Form*. What is imported and how a value is judged is in `editing/form_fill.rs`.

use std::io::Read as _;
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::comment_files::CopyOutput;
use crate::app::*;
use crate::editing::{Expected, FormFill, FormReport};
use crate::pdf::edit::{Flatten, Security};
use crate::pdf::formdata::{self, FormDataError, MAX_BYTES};

/// The file being read for a document.
pub(in crate::app) struct FormImporting {
    doc: DocId,
    file: Receiver<Result<formdata::Read, String>>,
}

fn read_file(path: &Path) -> Result<formdata::Read, String> {
    let failed = |e: std::io::Error| t!("form.error.file", error = e.to_string());
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(failed)?
        // One more than allowed tells a file that is too large.
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    formdata::read_file(path, &bytes).map_err(|e| match e {
        FormDataError::NotFormData => t!("form.error.not_form_data"),
        FormDataError::TooLarge => t!("form.error.too_large"),
        FormDataError::NoValues => t!("form.error.no_values"),
    })
}

/// What the info line says about the end of an import, a reset or a busy document.
pub(in crate::app) fn report_text(report: &FormReport) -> String {
    match report {
        FormReport::Imported {
            filled,
            skipped,
            extra_rows,
        } => {
            let mut text = t!("form.import.done", filled = filled, skipped = skipped);
            if *extra_rows > 0 {
                text.push(' ');
                text.push_str(&t!("form.import.rows", count = extra_rows));
            }
            text
        }
        FormReport::Reset { count } => t!("form.reset.done", count = count),
        FormReport::Busy => t!("form.busy"),
        FormReport::Refused { field, expected } => match expected {
            Expected::Number => t!("form.refused.number", field = field),
            Expected::Date(format) => {
                t!("form.refused.date", field = field, format = format)
            }
        },
    }
}

impl App {
    /// Form → Export…: the values of the fields as a file; its extension picks the format.
    pub(in crate::app) fn export_form_data(&mut self) {
        self.start_copy_with(
            None,
            Security::Keep,
            Vec::new(),
            "dialog.export_form",
            "dialog.form_name",
            CopyOutput::FormData,
        );
    }

    /// Form → Flatten Form…: a copy of the document with the fields drawn into its pages.
    pub(in crate::app) fn flatten_form(&mut self) {
        self.start_copy_with(
            None,
            Security::Keep,
            Vec::new(),
            "dialog.flatten_form",
            "dialog.flatten_form_name",
            CopyOutput::Pdf {
                flatten: Flatten::FORM,
            },
        );
    }

    /// Form → Reset: every field that can be changed goes back to its default. One step of the
    /// history; the session is prepared first when it is not there yet.
    pub(in crate::app) fn reset_form(&mut self) {
        let font = self.cfg.type_font.clone();
        if let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) {
            doc.edit.reset_form(&font);
        }
    }

    /// Form → Import…: asks for a file and reads it on a thread.
    pub(in crate::app) fn import_form_data(&mut self, ctx: &egui::Context) {
        let Some((id, may_fill)) = self.doc().map(|d| (d.id, d.rights.may_fill)) else {
            return;
        };
        if !may_fill {
            self.info(t!("form.error.fill_denied"));
            return;
        }
        if self.printing_active() || self.form_importing.is_some() {
            return;
        }
        let Some(path) = crate::modal::pick_file(
            rfd::FileDialog::new()
                .set_title(t!("form.pick_file"))
                .add_filter(t!("filter.formdata"), &["xfdf", "fdf", "csv", "xml"]),
        ) else {
            return;
        };
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("form-data-read".into())
            .spawn(move || {
                let _ = tx.send(read_file(&path));
                repaint.request_repaint();
            });
        if spawned.is_ok() {
            self.form_importing = Some(FormImporting { doc: id, file: rx });
        }
    }

    /// Every frame: hands a file that was read to its document, and tells what the documents did
    /// with the values they were given.
    pub(in crate::app) fn form_frame(&mut self, ctx: &egui::Context) {
        if let Some(importing) = &self.form_importing {
            let result = match importing.file.try_recv() {
                Err(TryRecvError::Empty) => None,
                Ok(result) => Some(Some(result)),
                Err(TryRecvError::Disconnected) => Some(None),
            };
            if let Some(result) = result {
                let doc = importing.doc;
                self.form_importing = None;
                match result {
                    Some(Ok(read)) if read.data.entries.is_empty() => {
                        self.info(t!("form.error.empty"));
                    }
                    Some(Ok(read)) => {
                        let font = self.cfg.type_font.clone();
                        if let Some(view) = self.doc_by_id(doc) {
                            view.edit.fill_form(FormFill {
                                data: read.data,
                                extra_rows: read.extra_rows,
                                font,
                            });
                            // A file not prepared for editing yet is prepared in the next frame.
                            ctx.request_repaint();
                        }
                    }
                    Some(Err(message)) => self.info(message),
                    None => {}
                }
            }
        }
        let mut said = None;
        for tab in &mut self.tabs {
            if let Some(report) = tab.doc.as_mut().and_then(|d| d.edit.take_form_report()) {
                said = Some(report_text(&report));
            }
        }
        if let Some(text) = said {
            self.info(text);
        }
    }
}
