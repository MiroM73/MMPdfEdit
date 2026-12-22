//! Comments as files (#102): *Import comments* reads an XFDF file on a thread of its own and hands
//! its comments to the document. Export, summary and flattening are copies of the document
//! (`saving/`).

use std::io::Read as _;
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::*;
use crate::pdf::edit::{EditError, Flatten, Security};
use crate::pdf::xfdf::{self, MAX_BYTES, XfdfError};

/// What is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum CopyOutput {
    /// A PDF file; `flatten`: with the comments or the form drawn into its pages (#102, #123).
    Pdf { flatten: Flatten },
    /// A PDF written again without the chosen items (Sanitize Document, #111).
    Sanitized(crate::pdf::edit::Items),
    /// A smaller PDF (Optimise, #120).
    Optimised(crate::pdf::edit::OptimiseOptions),
    /// The comments as an XFDF file.
    Xfdf,
    /// The list of the comments, a `.txt` or `.html` by the name of the file.
    Summary,
    /// The values of the form fields, as XFDF, FDF or CSV by the extension of the file (#123).
    FormData,
}

/// The word of the summary for a kind of comment (its XFDF name) or a review state.
fn word(name: &str) -> String {
    let key = match name {
        "text" => "comments.kind.note",
        "freetext" => "comments.kind.text",
        "callout" => "comments.kind.callout",
        "highlight" => "comments.kind.highlight",
        "underline" => "comments.kind.underline",
        "strikeout" => "comments.kind.strikeout",
        "square" => "comments.kind.rectangle",
        "circle" => "comments.kind.oval",
        "line" => "comments.kind.line",
        "ink" => "comments.kind.pencil",
        "distance" => "comments.kind.distance",
        "perimeter" => "comments.kind.perimeter",
        "area" => "comments.kind.area",
        "stamp" => "comments.kind.stamp",
        "fileattachment" => "comments.kind.attached",
        "Accepted" => "comments.state.accepted",
        "Rejected" => "comments.state.rejected",
        "Cancelled" => "comments.state.cancelled",
        "Completed" => "comments.state.completed",
        "" | "None" => return String::new(),
        _ => "comments.kind.other",
    };
    crate::i18n::tr(key)
}

/// The words of the summary in the language of the program.
pub(in crate::app) fn summary_labels() -> xfdf::Labels {
    xfdf::Labels {
        title: t!("summary.title"),
        page: t!("summary.page"),
        word,
    }
}

/// The comments of the document as the file of `output` (not a PDF), and how many of them an XFDF
/// file has without the data of their stamp, picture or file because it would be too large (#135).
pub(in crate::app) fn comment_file(
    bytes: &[u8],
    password: Option<&str>,
    output: CopyOutput,
    target: &Path,
) -> Result<(Vec<u8>, usize), EditError> {
    if output == CopyOutput::Xfdf {
        let (items, left_out) = crate::pdf::edit::comments_with_data(bytes, password)?;
        let (text, too_large) = xfdf::write_counted(&items);
        return Ok((text.into_bytes(), left_out + too_large));
    }
    let items = crate::pdf::edit::comments_of(bytes, password)?;
    let labels = summary_labels();
    let html = target
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"));
    let text = if html {
        xfdf::summary_html(&items, &labels)
    } else {
        xfdf::summary_text(&items, &labels)
    };
    Ok((text.into_bytes(), 0))
}

/// The file being read for a document.
pub(in crate::app) struct Importing {
    doc: DocId,
    file: Receiver<Result<xfdf::Read, String>>,
}

fn read_file(path: &Path) -> Result<xfdf::Read, String> {
    let failed = |e: std::io::Error| t!("xfdf.error.file", error = e.to_string());
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(failed)?
        // One more than allowed tells a file that is too large.
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    xfdf::read(&bytes).map_err(|e| match e {
        XfdfError::NotXfdf => t!("xfdf.error.not_xfdf"),
        XfdfError::TooLarge => t!("xfdf.error.too_large"),
    })
}

impl App {
    /// The comments of the document as another file (#102): XFDF, a summary, or a copy of the
    /// document with the comments drawn into its pages.
    pub(in crate::app) fn comment_copy(&mut self, output: CopyOutput) {
        let (title, name) = match output {
            CopyOutput::Pdf { .. } => ("dialog.flatten", "dialog.flatten_name"),
            CopyOutput::Sanitized(_) => ("dialog.sanitize", "dialog.sanitize_name"),
            CopyOutput::Optimised(_) => ("dialog.optimise", "dialog.optimise_name"),
            CopyOutput::Xfdf => ("dialog.export_xfdf", "dialog.comments_name"),
            CopyOutput::Summary => ("dialog.summary", "dialog.comments_name"),
            CopyOutput::FormData => ("dialog.export_form", "dialog.form_name"),
        };
        self.start_copy_with(None, Security::Keep, Vec::new(), title, name, output);
    }

    pub(in crate::app) fn import_comments(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.doc().map(|d| d.id) else {
            return;
        };
        if self.printing_active() || self.importing.is_some() {
            return;
        }
        let Some(path) = crate::modal::pick_file(
            rfd::FileDialog::new()
                .set_title(t!("xfdf.pick_file"))
                .add_filter(t!("filter.xfdf"), &["xfdf", "xml"]),
        ) else {
            return;
        };
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("xfdf-read".into())
            .spawn(move || {
                let _ = tx.send(read_file(&path));
                repaint.request_repaint();
            });
        if spawned.is_ok() {
            self.importing = Some(Importing { doc, file: rx });
        }
    }

    pub(in crate::app) fn import_frame(&mut self, ctx: &egui::Context) {
        let Some(importing) = &self.importing else {
            return;
        };
        let result = match importing.file.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => None,
        };
        let Some(Importing { doc, .. }) = self.importing.take() else {
            return;
        };
        match result {
            Some(Ok(read)) if read.items.is_empty() => {
                self.info(t!("xfdf.error.empty"));
            }
            Some(Ok(read)) => {
                if let Some(view) = self.doc_by_id(doc) {
                    view.edit.import(read.items);
                    // A file not prepared for editing yet is prepared in the next frame.
                    ctx.request_repaint();
                }
            }
            Some(Err(message)) => self.info(message),
            None => {}
        }
    }
}
