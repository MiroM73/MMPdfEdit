//! Split Document and Merge Files (#105) with files: what the window and `--convert split|merge`
//! share. The pure parts are in `pdf/edit/split.rs` and `merge.rs`. Everything here reads and
//! writes files, so never call it on the UI thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::pdf::edit::{EditError, Merger, Part, PlanError, Source, SplitBy, Splitter, part_names};
use crate::print::{RangeError, parse_range};
use crate::save::{self, Content, SaveError};
use crate::t;

/// The template of the file names when none is given.
pub const DEFAULT_TEMPLATE: &str = "{name} - {n}";

/// How far a split or a merge is, and the wish to stop it.
#[derive(Debug, Default)]
pub struct Progress {
    pub done: AtomicUsize,
    pub total: AtomicUsize,
    pub cancel: AtomicBool,
}

impl Progress {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// What a split makes.
#[derive(Clone, Debug, PartialEq)]
pub struct SplitSpec {
    pub by: SplitBy,
    pub template: String,
    /// The name of the document without its extension (`{name}`).
    pub stem: String,
    pub folder: PathBuf,
}

/// One file to write.
#[derive(Debug, PartialEq)]
pub struct Target {
    pub path: PathBuf,
    pub pages: Vec<usize>,
}

/// The files `spec` makes of the document.
pub fn targets(splitter: &Splitter, spec: &SplitSpec) -> Result<Vec<Target>, PlanError> {
    let parts: Vec<Part> = splitter.plan(&spec.by)?;
    let names = part_names(&spec.template, &spec.stem, &parts);
    Ok(names
        .into_iter()
        .zip(parts)
        .map(|(name, part)| Target {
            path: spec.folder.join(name),
            pages: part.pages,
        })
        .collect())
}

#[derive(Debug)]
pub enum SplitError {
    Pages(EditError),
    File(PathBuf, SaveError),
    Cancelled,
}

/// Writes the files; on a failure the count says how many were written (they stay).
pub fn write_parts(
    splitter: &Splitter,
    targets: &[Target],
    progress: &Progress,
    tick: &dyn Fn(),
) -> Result<usize, (usize, SplitError)> {
    progress.total.store(targets.len(), Ordering::Relaxed);
    for (written, target) in targets.iter().enumerate() {
        if progress.cancelled() {
            return Err((written, SplitError::Cancelled));
        }
        let bytes = splitter
            .part(&target.pages)
            .map_err(|e| (written, SplitError::Pages(e)))?;
        save::write(&target.path, &Content::Bytes(bytes), None)
            .map_err(|e| (written, SplitError::File(target.path.clone(), e)))?;
        progress.done.store(written + 1, Ordering::Relaxed);
        tick();
    }
    Ok(targets.len())
}

/// One file of a merge.
#[derive(Clone, Default)]
pub struct MergeInput {
    pub path: PathBuf,
    /// Page ranges; empty: all pages.
    pub range: String,
    pub password: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MergeOptions {
    pub keep_bookmarks: bool,
    pub file_bookmarks: bool,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            keep_bookmarks: true,
            file_bookmarks: false,
        }
    }
}

#[derive(Debug)]
pub enum InputError {
    Read(std::io::Error),
    Pdf(EditError),
    Range(RangeError),
}

#[derive(Debug)]
pub enum MergeError {
    /// The input with this index.
    Input(usize, InputError),
    Pages(EditError),
    Cancelled,
}

fn source(input: &MergeInput) -> Result<Source, InputError> {
    let bytes = std::fs::read(&input.path).map_err(InputError::Read)?;
    let source = Source::open(&bytes, input.password.as_deref()).map_err(InputError::Pdf)?;
    // As Split: a file whose permissions forbid it is not taken apart.
    if !source.may_assemble() {
        return Err(InputError::Pdf(EditError::PagesForbidden));
    }
    Ok(source)
}

/// How many pages a file has (also tells whether it can be read with this password).
pub fn page_count(input: &MergeInput) -> Result<usize, InputError> {
    Ok(source(input)?.count())
}

/// The bytes of the merged file.
pub fn merge(
    inputs: &[MergeInput],
    options: MergeOptions,
    progress: &Progress,
    tick: &dyn Fn(),
) -> Result<Vec<u8>, MergeError> {
    let mut merger = Merger::new(options.keep_bookmarks, options.file_bookmarks);
    progress.total.store(inputs.len(), Ordering::Relaxed);
    for (i, input) in inputs.iter().enumerate() {
        if progress.cancelled() {
            return Err(MergeError::Cancelled);
        }
        let failed = |e| MergeError::Input(i, e);
        let source = source(input).map_err(failed)?;
        let count = source.count();
        let pages = if input.range.trim().is_empty() {
            (0..count).collect()
        } else {
            parse_range(&input.range, count).map_err(|e| failed(InputError::Range(e)))?
        };
        merger
            .add(&source, &pages, &stem(&input.path))
            .map_err(MergeError::Pages)?;
        progress.done.store(i + 1, Ordering::Relaxed);
        tick();
    }
    merger.finish().map_err(MergeError::Pages)
}

/// What a failure to read or write a PDF says.
pub fn pdf_message(error: &EditError) -> String {
    match error {
        EditError::Encrypted => t!("insert.err.password"),
        EditError::Undecrypted => t!("edit.error.undecrypted"),
        EditError::WrongPassword => t!("insert.err.wrong_password"),
        EditError::Damaged => t!("split.err.damaged"),
        EditError::PagesForbidden => t!("split.err.denied"),
        EditError::Changed => t!("save.error.changed"),
        e => t!("insert.err.unreadable", error = format!("{e:?}")),
    }
}

fn range_message(error: &RangeError) -> String {
    match error {
        RangeError::Empty => t!("print.err.empty"),
        RangeError::Syntax(part) => t!("print.err.syntax", part = part),
        RangeError::OutOfRange { page, count } => {
            t!("print.err.out_of_range", page = page, count = count)
        }
        RangeError::Reversed(part) => t!("print.err.reversed", part = part),
    }
}

pub fn plan_message(error: &PlanError) -> String {
    match error {
        PlanError::Range(e) => range_message(e),
        PlanError::Zero => t!("split.err.zero"),
        PlanError::NoBookmarks => t!("split.err.no_bookmarks"),
    }
}

pub fn save_message(error: &SaveError) -> String {
    match error {
        SaveError::Changed => t!("save.error.changed"),
        SaveError::ReadOnly => t!("save.error.read_only"),
        SaveError::TextReadable => t!("edit.error.text_readable"),
        SaveError::Io(e) => t!("save.error.io", error = e),
        SaveError::Stranded { temporary, error } => t!(
            "save.error.stranded",
            error = error,
            path = temporary.display()
        ),
    }
}

pub fn split_message(error: &SplitError) -> String {
    match error {
        SplitError::Pages(e) => pdf_message(e),
        SplitError::File(path, e) => format!("{}: {}", path.display(), save_message(e)),
        SplitError::Cancelled => t!("copy.cancelled"),
    }
}

pub fn input_message(error: &InputError) -> String {
    match error {
        InputError::Read(e) => t!("insert.err.read", error = e),
        InputError::Pdf(e) => pdf_message(e),
        InputError::Range(e) => range_message(e),
    }
}

pub fn merge_message(error: &MergeError) -> String {
    match error {
        MergeError::Input(_, e) => input_message(e),
        MergeError::Pages(e) => pdf_message(e),
        MergeError::Cancelled => t!("copy.cancelled"),
    }
}

/// The name of a file without folder and extension.
pub fn stem(path: &Path) -> String {
    path.file_stem()
        .map_or_else(|| "document".into(), |s| s.to_string_lossy().into_owned())
}
