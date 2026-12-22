//! The text of *Help -> Report a Problem*: built by one pure function from a fixed set of facts, so
//! it cannot contain what it has no field for (no document text, title, search term, comment,
//! password, user name or folder). The producer and creator of the document and the log lines
//! (free text) go through the scrubber and are cut. The report is written in English: it goes into
//! a GitHub issue.

use super::{escape, scrub_report};

/// Longest producer / creator / log line shown.
const FIELD_CHARS: usize = 100;
const LOG_LINE_CHARS: usize = 300;

/// What is known about the active document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocFacts {
    /// "1.7"; empty when the file does not say.
    pub pdf_version: String,
    /// The program that made the file and the one that made the original: from the document
    /// information.
    pub producer: String,
    pub creator: String,
    pub pages: usize,
    /// "form", "xfa", "password", "printing denied", "copying denied".
    pub flags: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReportInput {
    pub version: String,
    pub build: String,
    pub windows: String,
    pub renderer: String,
    pub pdfium: String,
    pub language: String,
    pub scale: f32,
    /// A portable copy (settings next to the exe, #127).
    pub portable: bool,
    pub open_documents: usize,
    pub document: Option<DocFacts>,
    pub log_lines: Vec<String>,
}

/// A free text as one short, safe line.
fn clean(text: &str, max: usize) -> String {
    let text = escape(&scrub_report(text));
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}...", &text[..cut]),
        None => text,
    }
}

fn or_unknown(text: &str) -> String {
    if text.trim().is_empty() {
        "(none)".into()
    } else {
        clean(text, FIELD_CHARS)
    }
}

pub fn report_text(input: &ReportInput) -> String {
    let mut t = String::new();
    t.push_str("## Environment\n");
    t.push_str(&format!("- MM PdfEdit: {}\n", clean(&input.version, 40)));
    t.push_str(&format!("- Build: {}\n", clean(&input.build, 60)));
    t.push_str(&format!("- Windows: {}\n", clean(&input.windows, 60)));
    t.push_str(&format!("- Renderer: {}\n", or_unknown(&input.renderer)));
    t.push_str(&format!("- PDFium: {}\n", or_unknown(&input.pdfium)));
    t.push_str(&format!("- Language: {}\n", clean(&input.language, 20)));
    t.push_str(&format!(
        "- Portable: {}\n",
        if input.portable { "yes" } else { "no" }
    ));
    t.push_str(&format!("- UI scale: {:.0} %\n", input.scale * 100.0));
    t.push_str(&format!("- Open documents: {}\n", input.open_documents));
    match &input.document {
        Some(d) => {
            t.push_str("\n## Active document\n");
            t.push_str(&format!("- PDF version: {}\n", or_unknown(&d.pdf_version)));
            t.push_str(&format!("- Producer: {}\n", or_unknown(&d.producer)));
            t.push_str(&format!(
                "- Creator application: {}\n",
                or_unknown(&d.creator)
            ));
            t.push_str(&format!("- Pages: {}\n", d.pages));
            let flags = if d.flags.is_empty() {
                "(none)".to_owned()
            } else {
                d.flags
                    .iter()
                    .map(|f| clean(f, 30))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            t.push_str(&format!("- Flags: {flags}\n"));
        }
        None => t.push_str("\n## Active document\n- (no document open)\n"),
    }
    t.push_str("\n## Last log lines\n");
    if input.log_lines.is_empty() {
        t.push_str("(the log is empty)\n");
    }
    for line in &input.log_lines {
        t.push_str(&clean(line, LOG_LINE_CHARS));
        t.push('\n');
    }
    t
}
