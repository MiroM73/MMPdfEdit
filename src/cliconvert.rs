//! `--convert png|jpg|txt|ocr` (#21, #20): writes the pages of PDF files as pictures or as text without a
//! window. The same PDF worker as the window is used; the pictures are rendered in strips and put
//! together by `export.rs`.
//!
//! Nothing here may wait for a click: errors (also a password protected file) end the run with a
//! message on the console and a non-zero exit code.

use std::path::{Path, PathBuf};

use crate::export::{self, ExportError, Format, PageImage, Target};
use crate::pdf::edit::{EditError, SplitBy, Splitter};
use crate::pdf::service::{PdfService, Priority, Response};
use crate::pdf::{DocInfo, PdfError, RenderSpec};
use crate::save::{self, Content};
use crate::splitmerge::{
    self, InputError, MergeError, MergeInput, MergeOptions, Progress, SplitSpec,
};
use crate::t;
use crate::tables_sheet::{self, Options, TableFormat};

/// What to write and where.
pub struct Job {
    pub files: Vec<PathBuf>,
    pub target: Target,
    /// The page (1-based) to write; `None`: every page.
    pub page: Option<usize>,
    pub dpi: u32,
    /// Pictures: the folder (default: the folder of the file). Text: the `.txt` file (default: next
    /// to the PDF).
    pub output: Option<PathBuf>,
    /// `--convert ocr`: the language tag (default: the first installed).
    pub ocr_language: Option<String>,
    /// `--convert split`: how to cut and how to name the parts.
    pub split: Option<SplitBy>,
    pub split_name: Option<String>,
    /// `--convert merge`: the bookmarks.
    pub merge: MergeOptions,
    /// `--convert images`: the page size.
    pub page_size: Option<crate::imagepdf::PageSize>,
    /// `--convert docx|rtf|html`: keep running headers, footers and page numbers (#196).
    pub keep_headers: bool,
    /// `--convert docx|rtf|html`: leave out the pictures of the pages (#193).
    pub no_pictures: bool,
    /// `--convert fillform`: the data file, the name template, flattening (#197).
    pub fill: crate::fillform::FillOptions,
}

/// Converts the files one after another. `Ok` = the report, `Err` = the message for the first
/// file that failed (the files before it were written).
pub fn run(job: &Job) -> Result<String, String> {
    // Neither needs the PDF engine.
    match job.target {
        Target::Split => return split(job),
        Target::Merge => return merge(job),
        Target::Images => return images(job),
        Target::FormData => return form_data(job),
        Target::FillForm => return fill_form(job),
        _ => {}
    }
    let mut pdf = PdfService::start_engine(|| {}, Some(crate::cli::ENGINE_LIMIT));
    let mut report = Vec::new();
    for file in &job.files {
        let name = file.file_name().map_or_else(
            || file.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let written = convert_file(&mut pdf, file, job)
            .map_err(|e| t!("cli.convert.failed", file = name, error = e))?;
        report.push(t!("cli.convert.done", file = name, count = written));
    }
    Ok(report.join("\n"))
}

pub(crate) fn name_of(file: &Path) -> String {
    file.file_name().map_or_else(
        || file.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Whether two paths name one file.
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// [`splitmerge::pdf_message`] for a console: a password cannot be asked for there.
pub(crate) fn pdf_text(error: &EditError) -> String {
    match error {
        EditError::Encrypted => t!("cli.convert.password"),
        e => splitmerge::pdf_message(e),
    }
}

fn split(job: &Job) -> Result<String, String> {
    let by = job
        .split
        .clone()
        .ok_or_else(|| t!("cli.error.split_mode"))?;
    let mut report = Vec::new();
    for file in &job.files {
        let name = name_of(file);
        let failed = |e: String| t!("cli.convert.failed", file = name, error = e);
        let bytes = std::fs::read(file).map_err(|e| failed(e.to_string()))?;
        let splitter = Splitter::open(&bytes, None).map_err(|e| failed(pdf_text(&e)))?;
        if !splitter.may_assemble() {
            return Err(failed(t!("split.err.denied")));
        }
        let folder = job
            .output
            .clone()
            .unwrap_or_else(|| file.parent().map(Path::to_path_buf).unwrap_or_default());
        let spec = SplitSpec {
            by: by.clone(),
            template: job
                .split_name
                .clone()
                .unwrap_or_else(|| splitmerge::DEFAULT_TEMPLATE.into()),
            stem: splitmerge::stem(file),
            folder,
        };
        let targets = splitmerge::targets(&splitter, &spec)
            .map_err(|e| failed(splitmerge::plan_message(&e)))?;
        if targets
            .iter()
            .any(|t| job.files.iter().any(|f| same_file(&t.path, f)))
        {
            return Err(failed(t!("cli.convert.input_file")));
        }
        if !spec.folder.as_os_str().is_empty() {
            std::fs::create_dir_all(&spec.folder).map_err(|e| failed(e.to_string()))?;
        }
        let written = splitmerge::write_parts(&splitter, &targets, &Progress::default(), &|| {})
            .map_err(|(_, e)| failed(splitmerge::split_message(&e)))?;
        report.push(t!("cli.convert.done", file = name, count = written));
    }
    Ok(report.join("\n"))
}

/// `--convert fillform`: one copy of the form per row of the data file (#197).
fn fill_form(job: &Job) -> Result<String, String> {
    let [file] = job.files.as_slice() else {
        return Err(t!("cli.error.fill_one_file"));
    };
    crate::fillform::run(file, &job.fill, job.output.as_deref())
}

/// `--convert formdata`: the values of the form fields of each file as an XFDF, FDF or CSV file
/// next to it (`name.xfdf`), or in `--output FILE` (one input), whose extension decides the format.
fn form_data(job: &Job) -> Result<String, String> {
    use crate::pdf::formdata::{self, Format};
    let mut report = Vec::new();
    for file in &job.files {
        let name = name_of(file);
        let failed = |e: String| t!("cli.convert.failed", file = name, error = e);
        let bytes = std::fs::read(file).map_err(|e| failed(e.to_string()))?;
        let data = crate::pdf::edit::form_data_for_export(&bytes, None).map_err(|e| {
            failed(match e {
                EditError::Forbidden => t!("cli.convert.denied"),
                other => pdf_text(&other),
            })
        })?;
        if data.entries.is_empty() {
            return Err(failed(t!("cli.convert.no_form")));
        }
        let target = job
            .output
            .clone()
            .unwrap_or_else(|| file.with_extension(Format::Xfdf.extension()));
        let format =
            Format::from_path(&target).ok_or_else(|| failed(t!("cli.convert.form_format")))?;
        if same_file(&target, file) {
            return Err(failed(t!("cli.convert.input_file")));
        }
        save::write(
            &target,
            &Content::Bytes(formdata::write(format, &data)),
            None,
        )
        .map_err(|e| failed(splitmerge::save_message(&e)))?;
        report.push(t!("cli.convert.done", file = name, count = 1));
    }
    Ok(report.join("\n"))
}

fn merge(job: &Job) -> Result<String, String> {
    let Some(first) = job.files.first() else {
        return Err(t!("merge.err.empty"));
    };
    let target = job.output.clone().unwrap_or_else(|| {
        first
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join(format!("{} (merged).pdf", splitmerge::stem(first)))
    });
    if job.files.iter().any(|f| same_file(&target, f)) {
        return Err(t!("cli.convert.input_file"));
    }
    let inputs: Vec<MergeInput> = job
        .files
        .iter()
        .map(|path| MergeInput {
            path: path.clone(),
            ..MergeInput::default()
        })
        .collect();
    let bytes = splitmerge::merge(&inputs, job.merge, &Progress::default(), &|| {}).map_err(
        |e| match e {
            MergeError::Input(i, e) => t!(
                "cli.convert.failed",
                file = name_of(&inputs[i].path),
                error = match &e {
                    InputError::Pdf(e) => pdf_text(e),
                    other => splitmerge::input_message(other),
                }
            ),
            other => splitmerge::merge_message(&other),
        },
    )?;
    save::write(&target, &Content::Bytes(bytes), None).map_err(|e| splitmerge::save_message(&e))?;
    Ok(t!(
        "cli.convert.merged",
        count = inputs.len(),
        file = target.display()
    ))
}

/// `--convert images`: one PDF of the pictures (JPEG, PNG, BMP, TIFF), a page each (a TIFF: a page
/// per image). The first picture that cannot be read ends the run and nothing is written.
fn images(job: &Job) -> Result<String, String> {
    use crate::imagepdf::{self, Options, Outcome, Source};
    let Some(first) = job.files.first() else {
        return Err(t!("merge.err.empty"));
    };
    let target = job.output.clone().unwrap_or_else(|| {
        first
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join(format!("{}.pdf", splitmerge::stem(first)))
    });
    if job.files.iter().any(|f| same_file(&target, f)) {
        return Err(t!("cli.convert.input_file"));
    }
    let options = Options {
        size: job.page_size.unwrap_or_default(),
        ..Options::default()
    };
    let (bytes, pages) = match imagepdf::convert(
        &Source::files(&job.files),
        &options,
        &Progress::default(),
        false,
    ) {
        Outcome::Done { pdf, pages, .. } => (pdf, pages),
        Outcome::Failed(f) => {
            return Err(t!(
                "cli.convert.failed",
                file = name_of(&f.path),
                error = f.error.message()
            ));
        }
        Outcome::Write(e) => return Err(e),
        Outcome::Cancelled | Outcome::Empty => return Err(t!("create_pdf.err.none")),
    };
    save::write(&target, &Content::Bytes(bytes), None).map_err(|e| splitmerge::save_message(&e))?;
    Ok(t!(
        "cli.convert.images",
        count = pages,
        file = target.display()
    ))
}

fn next(pdf: &PdfService) -> Result<Response, String> {
    pdf.recv()
        .ok_or_else(|| "the PDF worker stopped".to_owned())
}

fn failed(error: PdfError) -> String {
    match error {
        PdfError::Password => t!("cli.convert.password"),
        other => format!("{other:?}"),
    }
}

/// Opens the file, writes what the job asks for and returns how many files were written.
fn convert_file(pdf: &mut PdfService, file: &Path, job: &Job) -> Result<usize, String> {
    let doc = pdf.open(file.to_path_buf(), None);
    let info = loop {
        match next(pdf)? {
            Response::Unavailable(e) => return Err(failed(e)),
            Response::Opened { doc: d, result, .. } if d == doc => break result.map_err(failed)?,
            _ => {}
        }
    };
    // Pictures and text are "copying text and graphics"; the searchable copy of #20 writes a new
    // file, which the permissions of the original file do not cover.
    if !info.may_copy && job.target != Target::Ocr {
        pdf.close(doc);
        return Err(t!("cli.convert.denied"));
    }
    let pages: Vec<usize> = match job.page {
        Some(n) if n <= info.pages.len() => vec![n - 1],
        Some(n) => {
            return Err(t!(
                "cli.convert.no_page",
                page = n,
                count = info.pages.len()
            ));
        }
        None => (0..info.pages.len()).collect(),
    };
    let stem = file
        .file_stem()
        .map_or_else(|| "document".into(), |s| s.to_string_lossy().into_owned());
    let result = match job.target {
        Target::Image(format) => write_images(pdf, doc, &info, &pages, &stem, file, job, format),
        Target::Text => write_text(pdf, doc, &pages, &stem, file, job),
        Target::Ocr => write_ocr(pdf, doc, &info, &pages, &stem, file, job),
        Target::Word(format) => write_word(pdf, doc, &info, &pages, &stem, file, job, format),
        Target::Tables(format) => write_tables(pdf, doc, &info, &pages, &stem, file, job, format),
        Target::Split | Target::Merge | Target::Images | Target::FormData | Target::FillForm => {
            Err("not a page format".to_owned())
        }
    };
    pdf.close(doc);
    result
}

#[allow(clippy::too_many_arguments)]
fn write_images(
    pdf: &PdfService,
    doc: u64,
    info: &DocInfo,
    pages: &[usize],
    stem: &str,
    file: &Path,
    job: &Job,
    format: Format,
) -> Result<usize, String> {
    let folder = job
        .output
        .clone()
        .unwrap_or_else(|| file.parent().map(Path::to_path_buf).unwrap_or_default());
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    for &page in pages {
        let size = info.pages[page];
        let (width, height) =
            export::page_pixels(size.width, size.height, job.dpi).map_err(|e| match e {
                ExportError::TooLarge { width, height } => {
                    t!(
                        "cli.convert.too_large",
                        page = page + 1,
                        width = width,
                        height = height
                    )
                }
                ExportError::Encode(e) => e,
            })?;
        let mut image = PageImage::new(width, height);
        for tile in export::strips(width, height) {
            let spec = RenderSpec {
                doc,
                page,
                width,
                height,
                tile,
                dark: crate::pdf::dark::Dark::Off,
                revision: 0,
                turn: crate::pageview::Turn::R0,
            };
            pdf.render(spec, Priority::Normal);
            let bitmap = loop {
                match next(pdf)? {
                    Response::Rendered { spec: s, result } if s == spec => {
                        break result.map_err(failed)?;
                    }
                    _ => {}
                }
            };
            image.put(tile, &bitmap);
        }
        let bytes = image
            .encode(format, export::DEFAULT_QUALITY, Some(job.dpi))
            .map_err(|e| format!("{e:?}"))?;
        let name = export::file_name(stem, page, info.pages.len(), format);
        std::fs::write(folder.join(name), bytes).map_err(|e| e.to_string())?;
    }
    Ok(pages.len())
}

fn write_text(
    pdf: &PdfService,
    doc: u64,
    pages: &[usize],
    stem: &str,
    file: &Path,
    job: &Job,
) -> Result<usize, String> {
    let mut text = String::new();
    for (n, &page) in pages.iter().enumerate() {
        pdf.page_text(doc, page);
        let page_text = loop {
            match next(pdf)? {
                Response::PageText {
                    doc: d,
                    page: p,
                    result,
                } if d == doc && p == page => break result.map_err(failed)?,
                _ => {}
            }
        };
        if n > 0 {
            // A form feed between the pages, like `pdftotext`.
            text.push('\u{c}');
        }
        text.push_str(&page_text.all_text());
    }
    let target = job.output.clone().unwrap_or_else(|| {
        file.parent()
            .unwrap_or_else(|| Path::new(""))
            .join(format!("{stem}.txt"))
    });
    std::fs::write(&target, text).map_err(|e| e.to_string())?;
    Ok(1)
}

/// `--convert docx|rtf|html`: the text flow of the pages (#121).
#[allow(clippy::too_many_arguments)]
fn write_word(
    pdf: &PdfService,
    doc: u64,
    info: &DocInfo,
    pages: &[usize],
    stem: &str,
    file: &Path,
    job: &Job,
    format: crate::textflow_write::WordFormat,
) -> Result<usize, String> {
    let mut builder = crate::textflow::FlowBuilder::new();
    builder.set_leave_out_edges(!job.keep_headers);
    let (mut used, mut left_out) = (0usize, 0usize);
    for &page in pages {
        pdf.page_text_styled(doc, page);
        let page_text = loop {
            match next(pdf)? {
                Response::StyledText {
                    doc: d,
                    page: p,
                    result,
                } if d == doc && p == page => break result.map_err(failed)?,
                _ => {}
            }
        };
        // The links make hyperlinks; a page whose links cannot be read keeps its text.
        pdf.page_links(doc, page);
        let links = loop {
            match next(pdf)? {
                Response::PageLinks {
                    doc: d,
                    page: p,
                    result,
                } if d == doc && p == page => break result.unwrap_or_default(),
                _ => {}
            }
        };
        // The rules tell the ruled tables of the page; without them the text stays text.
        pdf.page_rules(doc, page);
        let rules = loop {
            match next(pdf)? {
                Response::PageRules {
                    doc: d,
                    page: p,
                    result,
                } if d == doc && p == page => break result.unwrap_or_default(),
                _ => {}
            }
        };
        let size = info.pages.get(page).map(|s| (s.width, s.height));
        builder.add_page_ruled(&page_text, &links, size, &rules);
        if !job.no_pictures {
            pdf.page_pictures(doc, page);
            let found = loop {
                match next(pdf)? {
                    Response::PagePictures {
                        doc: d,
                        page: p,
                        result,
                    } if d == doc && p == page => break result.unwrap_or_default(),
                    _ => {}
                }
            };
            // The encoding runs here, in place; the pixels of the page are dropped right after.
            let (encoded, left) = crate::textflow_pictures::encode_page(
                &found,
                crate::textflow_pictures::MAX_TOTAL_BYTES.saturating_sub(used),
            );
            drop(found);
            used += encoded.iter().map(|p| p.data.len()).sum::<usize>();
            left_out += left;
            builder.add_pictures(encoded);
        }
    }
    let flow = builder.finish();
    if flow.is_empty() {
        return Err(t!("cli.convert.no_text"));
    }
    if left_out > 0 {
        eprintln!("{}", t!("word.pictures_left_out", count = left_out));
    }
    let target = job.output.clone().unwrap_or_else(|| {
        file.parent()
            .unwrap_or_else(|| Path::new(""))
            .join(format!("{stem}.{}", format.extension()))
    });
    let bytes = format.write(&flow, stem)?;
    std::fs::write(&target, bytes).map_err(|e| e.to_string())?;
    Ok(1)
}

/// `--convert xlsx|csv`: the tables of the pages (#258). XLSX has a sheet per table, CSV all of
/// them below each other with semicolons.
#[allow(clippy::too_many_arguments)]
fn write_tables(
    pdf: &PdfService,
    doc: u64,
    info: &DocInfo,
    pages: &[usize],
    stem: &str,
    file: &Path,
    job: &Job,
    format: TableFormat,
) -> Result<usize, String> {
    let mut builder = crate::textflow::FlowBuilder::new();
    for &page in pages {
        pdf.page_text_styled(doc, page);
        let page_text = loop {
            match next(pdf)? {
                Response::StyledText {
                    doc: d,
                    page: p,
                    result,
                } if d == doc && p == page => break result.map_err(failed)?,
                _ => {}
            }
        };
        pdf.page_rules(doc, page);
        let rules = loop {
            match next(pdf)? {
                Response::PageRules {
                    doc: d,
                    page: p,
                    result,
                } if d == doc && p == page => break result.unwrap_or_default(),
                _ => {}
            }
        };
        let size = info.pages.get(page).map(|s| (s.width, s.height));
        builder.add_page_ruled(&page_text, &[], size, &rules);
    }
    let options = Options {
        format,
        one_sheet: format == TableFormat::Csv,
        separator: Default::default(),
    };
    let target = job.output.clone().unwrap_or_else(|| {
        file.parent()
            .unwrap_or_else(|| Path::new(""))
            .join(format!("{stem}.{}", format.extension()))
    });
    if same_file(&target, file) {
        return Err(t!("cli.convert.input_file"));
    }
    let outputs =
        tables_sheet::export(&builder.finish(), options).map_err(tables_sheet::message)?;
    for output in &outputs {
        save::write(
            &tables_sheet::part_path(&target, output.part),
            &Content::Bytes(output.bytes.clone()),
            None,
        )
        .map_err(|e| splitmerge::save_message(&e))?;
    }
    Ok(outputs.len())
}

/// Recognises the pages and writes a copy of the file with their text as an invisible layer.
fn write_ocr(
    pdf: &PdfService,
    doc: u64,
    info: &DocInfo,
    pages: &[usize],
    stem: &str,
    file: &Path,
    job: &Job,
) -> Result<usize, String> {
    use crate::ocr;
    let engine = ocr::system_engine().ok_or_else(|| t!("cli.convert.no_ocr"))?;
    let languages = engine.languages();
    let language = match &job.ocr_language {
        Some(tag) => languages
            .iter()
            .find(|l| l.tag.eq_ignore_ascii_case(tag))
            .map(|l| l.tag.clone())
            .ok_or_else(|| t!("cli.convert.ocr_language", language = tag))?,
        None => ocr::default_language(&languages, &crate::i18n::system_language())
            .ok_or_else(|| t!("cli.convert.no_ocr"))?,
    };
    let mut layers = Vec::new();
    for &page in pages {
        let size = info.pages[page];
        let dpi = ocr::dpi_for(size.width, size.height);
        let (width, height) =
            export::page_pixels(size.width, size.height, dpi).map_err(|e| format!("{e:?}"))?;
        let mut image = PageImage::new(width, height);
        for tile in export::strips(width, height) {
            let spec = RenderSpec {
                doc,
                page,
                width,
                height,
                tile,
                dark: crate::pdf::dark::Dark::Off,
                revision: 0,
                turn: crate::pageview::Turn::R0,
            };
            pdf.render(spec, Priority::Normal);
            let bitmap = loop {
                match next(pdf)? {
                    Response::Rendered { spec: s, result } if s == spec => {
                        break result.map_err(failed)?;
                    }
                    _ => {}
                }
            };
            image.put(tile, &bitmap);
        }
        layers.push((page, engine.recognize(&image, &language)?));
    }
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let cleaned = crate::pdf::edit::rewrite(
        &bytes,
        None,
        None,
        &crate::pdf::edit::Security::Keep,
        &layers,
        false,
    )
    .map_err(|e| format!("{e:?}"))?;
    let target = job.output.clone().unwrap_or_else(|| {
        file.parent()
            .unwrap_or_else(|| Path::new(""))
            .join(format!("{stem} (searchable).pdf"))
    });
    if target == file {
        return Err(t!("cli.convert.same_file"));
    }
    std::fs::write(&target, cleaned.bytes).map_err(|e| e.to_string())?;
    Ok(1)
}
