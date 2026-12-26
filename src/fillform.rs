//! `--convert fillform` (#197): one filled copy of a form per row of a CSV file, without a window.
//!
//! The rules that turn a value into a change of a widget are those of Form → Import… (`editing::plan_fill`);
//! every copy starts from the bytes of the original file, never from the previous copy. The names of the
//! copies come from a template (`{n}`, `{file}`, `{column}`) and are made safe and unique with the helpers
//! of Split Document. Nothing is written before every target has been checked, and an existing file is
//! never replaced.

use std::path::{Path, PathBuf};

use crate::cliconvert::{name_of, pdf_text, same_file};
use crate::editing::{groups_of, plan_fill, with_calculations};
use crate::pdf::annot::Annot;
use crate::pdf::appearance::Font;
use crate::pdf::edit::{
    Change, EditSession, Flatten, Security, clean_stem, rewrite_flattened_with, unique_pdf_names,
};
use crate::pdf::formdata::{self, FormData, FormDataError, Format, MAX_BYTES};
use crate::pdf::formdata_csv::{self, Table};
use crate::save::{self, Content};
use crate::splitmerge;
use crate::t;

/// The template of the names of the copies when none is given.
pub const DEFAULT_TEMPLATE: &str = "{file} - {n}";

/// The options of `--convert fillform`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FillOptions {
    /// `--form-data FILE`: the CSV, XFDF or FDF file.
    pub data: Option<PathBuf>,
    /// `--fill-name TEMPLATE`.
    pub name: Option<String>,
    /// `--flatten`: the fields are drawn into the pages of each copy.
    pub flatten: bool,
}

/// The records of the data file: the rows of a CSV, or the one record of an XFDF / FDF file.
pub(crate) enum Source {
    Table(Table),
    One(FormData),
}

impl Source {
    fn read(path: &Path) -> Result<Source, String> {
        use std::io::Read;
        let failed = |e: std::io::Error| t!("form.error.file", error = e.to_string());
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(failed)?
            // One more than allowed tells a file that is too large.
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(failed)?;
        let message = |e: FormDataError| match e {
            FormDataError::NotFormData => t!("form.error.not_form_data"),
            FormDataError::TooLarge => t!("form.error.too_large"),
            FormDataError::NoValues => t!("form.error.no_values"),
        };
        let format = Format::from_path(path).unwrap_or_else(|| Format::sniff(&bytes));
        if format == Format::Csv {
            if bytes.len() as u64 > MAX_BYTES {
                return Err(message(FormDataError::TooLarge));
            }
            return formdata_csv::read_table(&bytes)
                .map(Source::Table)
                .map_err(message);
        }
        let read = formdata::read(format, &bytes).map_err(message)?;
        Ok(Source::One(read.data))
    }

    fn len(&self) -> usize {
        match self {
            Source::Table(table) => table.rows.len(),
            Source::One(_) => 1,
        }
    }

    /// The names of the columns (of the entries of an XFDF or FDF file).
    fn columns(&self) -> Vec<&str> {
        match self {
            Source::Table(table) => table.header.iter().map(String::as_str).collect(),
            Source::One(data) => data.entries.iter().map(|e| e.name.as_str()).collect(),
        }
    }

    /// The text of the cell of column `col` in row `row` (several values joined by newlines).
    fn cell(&self, row: usize, col: usize) -> String {
        match self {
            Source::Table(table) => table.rows[row].get(col).cloned().unwrap_or_default(),
            Source::One(data) => data
                .entries
                .get(col)
                .map(|e| e.values.join("\n"))
                .unwrap_or_default(),
        }
    }

    fn record(&self, row: usize) -> FormData {
        match self {
            Source::Table(table) => formdata_csv::row_data(&table.header, &table.rows[row]),
            Source::One(data) => data.clone(),
        }
    }

    /// The first row that has more cells than the header: its number from 1 and its cells.
    fn long_row(&self) -> Option<(usize, usize)> {
        match self {
            Source::Table(table) => table
                .rows
                .iter()
                .position(|r| r.len() > table.header.len())
                .map(|i| (i + 1, table.rows[i].len())),
            Source::One(_) => None,
        }
    }
}

/// A piece of the template of the names.
#[derive(Debug, PartialEq, Eq)]
enum Piece {
    Text(String),
    /// `{n}`.
    Number,
    /// `{file}`.
    File,
    /// A column, by its place in the header.
    Column(usize),
}

/// The template with `{x}` resolved: `{n}` and `{file}` first, then the column called `x`, else the
/// first one that differs only in case. `Err` = the first placeholder that is none of them. A `{`
/// without a `}` is text.
fn parse_template(template: &str, columns: &[&str]) -> Result<Vec<Piece>, String> {
    let mut pieces = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|c| open + c) else {
            break;
        };
        if open > 0 {
            pieces.push(Piece::Text(rest[..open].to_owned()));
        }
        let name = &rest[open + 1..close];
        pieces.push(match name {
            "n" => Piece::Number,
            "file" => Piece::File,
            _ => columns
                .iter()
                .position(|c| *c == name)
                .or_else(|| columns.iter().position(|c| c.eq_ignore_ascii_case(name)))
                .or_else(|| {
                    columns
                        .iter()
                        .position(|c| c.to_lowercase() == name.to_lowercase())
                })
                .map(Piece::Column)
                .ok_or_else(|| t!("cli.fill.placeholder", placeholder = &rest[open..=close]))?,
        });
        rest = &rest[close + 1..];
    }
    if !rest.is_empty() {
        pieces.push(Piece::Text(rest.to_owned()));
    }
    Ok(pieces)
}

/// The name of the file of row `row` (from 0) without `.pdf`: safe for a folder, never empty.
fn stem_of(pieces: &[Piece], default: &[Piece], source: &Source, row: usize, file: &str) -> String {
    let width = source.len().to_string().len();
    let build = |pieces: &[Piece]| -> String {
        let mut text = String::new();
        for piece in pieces {
            match piece {
                Piece::Text(t) => text.push_str(t),
                Piece::Number => text.push_str(&format!("{:0width$}", row + 1)),
                Piece::File => text.push_str(file),
                Piece::Column(col) => text.push_str(&source.cell(row, *col)),
            }
        }
        // `.pdf` is added below: not twice.
        let trimmed = text.trim_end();
        match trimmed
            .len()
            .checked_sub(4)
            .and_then(|at| trimmed.get(at..))
        {
            Some(end) if end.eq_ignore_ascii_case(".pdf") => {
                trimmed[..trimmed.len() - 4].to_owned()
            }
            _ => text,
        }
    };
    let stem = clean_stem(&build(pieces));
    if stem.is_empty() {
        clean_stem(&build(default))
    } else {
        stem
    }
}

/// The names of the copies, one per row, each different from the others.
pub(crate) fn names(template: &str, source: &Source, file: &str) -> Result<Vec<String>, String> {
    let columns = source.columns();
    let pieces = parse_template(template, &columns)?;
    let default = parse_template(DEFAULT_TEMPLATE, &columns)?;
    Ok(unique_pdf_names(
        (0..source.len()).map(|row| stem_of(&pieces, &default, source, row, file)),
    ))
}

/// What one copy came to.
pub(crate) struct Copy {
    pub(crate) bytes: Vec<u8>,
    skipped: Vec<String>,
}

/// The form of `original` filled with the record `data`; `flatten` draws the fields into the pages.
pub(crate) fn fill_copy(
    original: &[u8],
    data: &FormData,
    font: Option<&Font>,
    flatten: bool,
) -> Result<Copy, String> {
    let mut session = EditSession::load(original.to_vec(), None).map_err(|e| pdf_text(&e))?;
    if let Some(font) = font {
        session.add_font(font.clone());
    }
    let widgets = session
        .annotations()
        .into_iter()
        .filter_map(|l| match l.annot {
            Annot::Field(field) => Some((l.key, field, l.access)),
            _ => None,
        });
    let groups = groups_of(widgets);
    let font_name = font.map_or("", |f| f.name());
    let plan = plan_fill(&groups, data, font_name);
    // Without a font a text cannot be drawn: the totals stay, so that a copy that fills no text
    // is still made.
    let changes: Vec<Change> = match font {
        Some(_) => with_calculations(&groups, plan.changes, &|_| font_name.to_owned()),
        None => plan.changes,
    };
    session
        .apply_group(&changes)
        .map_err(|e| splitmerge::pdf_message(&e))?;
    let tail = session.tail().map_err(|e| splitmerge::pdf_message(&e))?;
    let mut bytes = session
        .base()
        .read_all(tail.bytes.len())
        .map_err(|e| e.to_string())?;
    bytes.extend(tail.bytes);
    // A flattened copy is written again, which encrypts what an appended one would not.
    if tail.text_readable && !flatten {
        return Err(t!("edit.error.text_readable"));
    }
    if flatten {
        let draw = || font.cloned();
        let cleaned = rewrite_flattened_with(
            &bytes,
            None,
            None,
            &Security::Keep,
            &[],
            Flatten::FORM,
            &draw,
        )
        .map_err(|e| splitmerge::pdf_message(&e))?;
        if cleaned.signatures > 0 {
            return Err(t!("cli.fill.signed"));
        }
        bytes = cleaned.bytes;
    }
    Ok(Copy {
        bytes,
        skipped: plan.skipped,
    })
}

/// `--convert fillform`: one copy of `pdf` per row of the data file in the folder `output` (default:
/// the folder of the PDF). `Ok` = the report.
pub fn run(pdf: &Path, options: &FillOptions, output: Option<&Path>) -> Result<String, String> {
    let name = name_of(pdf);
    let failed = |e: String| t!("cli.convert.failed", file = name, error = e);
    let data_path = options
        .data
        .as_deref()
        .ok_or_else(|| t!("cli.error.needs_form_data"))?;
    let data_name = name_of(data_path);
    let data_failed = |e: String| t!("cli.convert.failed", file = data_name, error = e);

    let original = std::fs::read(pdf).map_err(|e| failed(e.to_string()))?;
    let session = EditSession::load(original.clone(), None).map_err(|e| failed(pdf_text(&e)))?;
    if !session.may_fill() {
        return Err(failed(t!("form.error.fill_denied")));
    }
    let has_fields = session
        .annotations()
        .iter()
        .any(|l| matches!(l.annot, Annot::Field(_)));
    drop(session);
    if !has_fields {
        return Err(failed(t!("cli.fill.no_fields")));
    }
    let source = Source::read(data_path).map_err(data_failed)?;
    if let Some((row, cells)) = source.long_row() {
        return Err(data_failed(t!(
            "cli.fill.long_row",
            row = row,
            cells = cells,
            columns = source.columns().len()
        )));
    }

    // The names and the places of all the copies, before the first is written.
    let stem = splitmerge::stem(pdf);
    let template = options.name.as_deref().unwrap_or(DEFAULT_TEMPLATE);
    let files = names(template, &source, &stem).map_err(failed)?;
    let folder = output
        .map(Path::to_path_buf)
        .unwrap_or_else(|| pdf.parent().map(Path::to_path_buf).unwrap_or_default());
    let targets: Vec<PathBuf> = files.iter().map(|f| folder.join(f)).collect();
    for target in &targets {
        if same_file(target, pdf) || same_file(target, data_path) {
            return Err(t!("cli.fill.input", file = target.display()));
        }
        // A link counts too, also one that points nowhere.
        if std::fs::symlink_metadata(target).is_ok() {
            return Err(t!("cli.fill.exists", file = target.display()));
        }
    }
    if !folder.as_os_str().is_empty() {
        std::fs::create_dir_all(&folder).map_err(|e| failed(e.to_string()))?;
    }

    // The fonts the values are drawn with: the typewriter font of the settings is not read here, the
    // default (empty) picks the first usual one that is installed, as the window does.
    let font = crate::fonts::load_wanted(&[], "");
    let mut report = Vec::new();
    for (row, target) in targets.iter().enumerate() {
        let written = row;
        let stopped = |e: String| {
            t!(
                "cli.fill.row_failed",
                row = row + 1,
                error = e,
                written = written
            )
        };
        let copy = fill_copy(
            &original,
            &source.record(row),
            font.as_ref(),
            options.flatten,
        )
        .map_err(|e| failed(stopped(e)))?;
        // Checked again: a file may have appeared while the copies were made.
        if std::fs::symlink_metadata(target).is_ok() {
            return Err(failed(stopped(t!(
                "cli.fill.exists",
                file = target.display()
            ))));
        }
        save::write(target, &Content::Bytes(copy.bytes), None)
            .map_err(|e| failed(stopped(splitmerge::save_message(&e))))?;
        if !copy.skipped.is_empty() {
            report.push(t!(
                "cli.fill.skipped",
                row = row + 1,
                fields = copy.skipped.join(", ")
            ));
        }
    }
    report.insert(
        0,
        t!(
            "cli.fill.done",
            file = name,
            count = targets.len(),
            folder = if folder.as_os_str().is_empty() {
                ".".into()
            } else {
                folder.display().to_string()
            }
        ),
    );
    Ok(report.join("\n"))
}
