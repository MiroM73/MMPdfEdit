//! Command-line arguments (#11): `mmpdfedit [OPTIONS] [FILE]...`.
//!
//! [`parse`] is a small hand-written parser (no dependency) that only turns the arguments into
//! [`Options`]; [`check_lang`] checks the language code against the language files. Messages go
//! through `t!()`; the help and the errors are shown with [`show_message`] (a message box on
//! Windows, where the program has no console, and stdout / stderr).
//!
//! Compatibility: a plain `mmpdfedit.exe "C:\path\file.pdf"` (file association, drag and drop on
//! the exe, `mmpdfedit a.pdf b.pdf`) is just a list of FILEs.

use crate::pdf::edit::SplitBy;
use std::ffi::OsString;
use std::path::PathBuf;

/// A job of the PDF engine that takes longer is ended: nobody can be asked (#27).
pub const ENGINE_LIMIT: std::time::Duration = std::time::Duration::from_secs(300);

use crate::t;

/// The parsed command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub files: Vec<PathBuf>,
    /// `--page N`: the page (1-based) of the first FILE to show.
    pub page: Option<usize>,
    /// `--print`: print the FILEs on the default printer without a window and exit.
    pub print: bool,
    /// `--printer NAME`: the printer for `--print` (default: the system default printer).
    pub printer: Option<String>,
    /// `--output FILE`: print into this file instead of to a printer (needs `--print`).
    pub output: Option<PathBuf>,
    /// `--convert FORMAT`: write pages as pictures (`png`, `jpg`) or the text of the pages (`txt`)
    /// of the FILEs without a window and exit (#21).
    pub convert: Option<crate::export::Target>,
    /// `--split-every`, `--split-ranges`, `--split-bookmarks`, `--split-size`: how
    /// `--convert split` cuts the files.
    pub split: Option<SplitBy>,
    /// `--split-name`: the template of the names of the parts.
    pub split_name: Option<String>,
    /// `--no-bookmarks` and `--file-bookmarks` of `--convert merge`.
    pub no_bookmarks: bool,
    pub file_bookmarks: bool,
    /// `--keep-headers`: `--convert docx|rtf|html` keeps running headers, footers and page numbers.
    pub keep_headers: bool,
    /// `--no-pictures`: `--convert docx|rtf|html` leaves out the pictures of the pages (#193).
    pub no_pictures: bool,
    /// `--dpi N`: the resolution of the pictures of `--convert`.
    pub dpi: Option<u32>,
    /// `--ocr-lang TAG`: the language of `--convert ocr` (default: the first installed).
    pub ocr_lang: Option<String>,
    /// `--page-size own|a4|letter`: the page size of `--convert images`.
    pub page_size: Option<crate::imagepdf::PageSize>,
    /// `--form-data FILE`, `--fill-name TEMPLATE`, `--flatten` of `--convert fillform` (#197).
    pub form_data: Option<PathBuf>,
    pub fill_name: Option<String>,
    pub flatten: bool,
    /// UI language for this run only (not saved).
    pub lang: Option<String>,
    pub help: bool,
    pub version: bool,
    /// `--after-update PID` (not in the help): started by the updater of the process `PID`.
    pub after_update: Option<u32>,
    /// `--register-files`, `--unregister-files` (not in the help): run by setup and uninstaller
    /// (#128), handled before anything else is touched.
    pub register_files: bool,
    pub unregister_files: bool,
}

/// An invalid command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliError {
    UnknownOption(String),
    MissingValue(String),
    UnexpectedValue(String),
    InvalidPage(String),
    InvalidLanguage {
        value: String,
        available: String,
    },
    NeedsFile(String),
    NeedsPrint(String),
    /// `--convert` with a format that is not `png`, `jpg` or `txt`.
    InvalidFormat(String),
    /// `--dpi` that is not a number in the range of the export.
    InvalidDpi(String),
    /// `--dpi` without `--convert`, or `--convert` with `--print`.
    NeedsConvert(String),
    ConvertWithPrint,
    /// `--convert split` without a way to split.
    SplitNeedsMode,
    /// An option of `--convert split` or `merge` without it.
    NeedsSplit(String),
    NeedsMerge(String),
    InvalidSplit {
        option: String,
        value: String,
    },
    /// `--page` or `--dpi` with `--convert split` or `merge`.
    NotWithPages(String),
    /// `--page-size` with a value that is not `own`, `a4` or `letter`.
    InvalidPageSize(String),
    /// `--page-size` without `--convert images`.
    NeedsImages(String),
    /// `--keep-headers` without `--convert docx`, `rtf` or `html`.
    NeedsWord(String),
    /// An option of `--convert fillform` without it.
    NeedsFill(String),
    /// `--convert fillform` without `--form-data`.
    FillNeedsData,
    /// `--convert fillform` with more than one PDF.
    FillNeedsOneFile,
    /// `--page` with `--print`: the whole document would be printed.
    PageWithPrint,
    /// `--output` with more than one FILE: every file would overwrite the previous one.
    OutputNeedsOneFile,
}

impl CliError {
    /// The translated message, with a hint to `--help`.
    pub fn message(&self) -> String {
        let msg = match self {
            CliError::UnknownOption(o) => t!("cli.error.unknown", option = o),
            CliError::MissingValue(o) => t!("cli.error.missing_value", option = o),
            CliError::UnexpectedValue(o) => t!("cli.error.unexpected_value", option = o),
            CliError::InvalidPage(v) => t!("cli.error.page", value = v),
            CliError::InvalidLanguage { value, available } => {
                t!("cli.error.lang", value = value, languages = available)
            }
            CliError::NeedsFile(o) => t!("cli.error.needs_file", option = o),
            CliError::NeedsPrint(o) => t!("cli.error.needs_print", option = o),
            CliError::InvalidFormat(v) => t!("cli.error.format", value = v),
            CliError::InvalidDpi(v) => t!("cli.error.dpi", value = v),
            CliError::NeedsConvert(o) => t!("cli.error.needs_convert", option = o),
            CliError::ConvertWithPrint => t!("cli.error.convert_print"),
            CliError::SplitNeedsMode => t!("cli.error.split_mode"),
            CliError::NeedsSplit(o) => t!("cli.error.needs_split", option = o),
            CliError::NeedsMerge(o) => t!("cli.error.needs_merge", option = o),
            CliError::InvalidSplit { option, value } => {
                t!("cli.error.split_value", option = option, value = value)
            }
            CliError::NotWithPages(o) => t!("cli.error.split_pages", option = o),
            CliError::InvalidPageSize(v) => t!("cli.error.page_size", value = v),
            CliError::NeedsImages(o) => t!("cli.error.needs_images", option = o),
            CliError::NeedsWord(o) => t!("cli.error.needs_word", option = o),
            CliError::NeedsFill(o) => t!("cli.error.needs_fill", option = o),
            CliError::FillNeedsData => t!("cli.error.needs_form_data"),
            CliError::FillNeedsOneFile => t!("cli.error.fill_one_file"),
            CliError::PageWithPrint => t!("cli.error.page_print"),
            CliError::OutputNeedsOneFile => t!("cli.error.output_one_file"),
        };
        format!("{msg}\n\n{}", t!("cli.error.hint"))
    }
}

/// Parses the arguments (without the program name). Options may come before or after the
/// FILEs, values as `--page 5` or `--page=5`, `--` ends the options. A repeated option: the
/// last one counts.
pub fn parse<I: IntoIterator<Item = OsString>>(args: I) -> Result<Options, CliError> {
    let mut o = Options::default();
    let mut args = args.into_iter();
    let mut only_files = false;
    while let Some(arg) = args.next() {
        if only_files {
            o.files.push(PathBuf::from(arg));
            continue;
        }
        let text = arg.to_string_lossy();
        let is_option = (text.len() > 1 && text.starts_with('-')) || text == "/?";
        if !is_option {
            o.files.push(PathBuf::from(arg));
            continue;
        }
        if text == "--" {
            only_files = true;
            continue;
        }
        let (name, inline) = match text.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_owned(), Some(v.to_owned())),
            _ => (text.into_owned(), None),
        };
        let takes_value = matches!(
            name.as_str(),
            "--page"
                | "--printer"
                | "--output"
                | "--convert"
                | "--dpi"
                | "--ocr-lang"
                | "--page-size"
                | "--split-every"
                | "--split-ranges"
                | "--split-size"
                | "--split-name"
                | "--form-data"
                | "--fill-name"
                | "--lang"
                | crate::update::AFTER_UPDATE_ARG
        );
        let value = if takes_value {
            match inline {
                Some(v) => v,
                None => args
                    .next()
                    .map(|v| v.to_string_lossy().into_owned())
                    .ok_or_else(|| CliError::MissingValue(name.clone()))?,
            }
        } else if inline.is_some() {
            return Err(CliError::UnexpectedValue(name));
        } else {
            String::new()
        };
        match name.as_str() {
            "--page" => {
                o.page = Some(
                    value
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .filter(|&n| n >= 1)
                        .ok_or(CliError::InvalidPage(value))?,
                );
            }
            "--print" => o.print = true,
            "--register-files" => o.register_files = true,
            "--unregister-files" => o.unregister_files = true,
            "--convert" => {
                o.convert = Some(
                    crate::export::Target::parse(&value).ok_or(CliError::InvalidFormat(value))?,
                );
            }
            "--dpi" => {
                o.dpi = Some(
                    value
                        .trim()
                        .parse::<u32>()
                        .ok()
                        .filter(|d| crate::export::DPI_RANGE.contains(d))
                        .ok_or(CliError::InvalidDpi(value))?,
                );
            }
            "--ocr-lang" => o.ocr_lang = Some(value),
            "--page-size" => {
                o.page_size = Some(
                    crate::imagepdf::PageSize::parse(&value)
                        .ok_or(CliError::InvalidPageSize(value))?,
                );
            }
            "--split-every" => {
                let n = value.trim().parse::<usize>().ok().filter(|&n| n >= 1);
                o.split = Some(SplitBy::Every(n.ok_or(CliError::InvalidSplit {
                    option: name,
                    value,
                })?));
            }
            "--split-size" => {
                let bytes = parse_megabytes(&value);
                o.split = Some(SplitBy::Size(bytes.ok_or(CliError::InvalidSplit {
                    option: name,
                    value,
                })?));
            }
            "--split-ranges" => o.split = Some(SplitBy::Ranges(value)),
            "--split-bookmarks" => o.split = Some(SplitBy::Bookmarks),
            "--split-name" => o.split_name = Some(value),
            "--form-data" => o.form_data = Some(PathBuf::from(value)),
            "--fill-name" => o.fill_name = Some(value),
            "--flatten" => o.flatten = true,
            "--keep-headers" => o.keep_headers = true,
            "--no-pictures" => o.no_pictures = true,
            "--no-bookmarks" => o.no_bookmarks = true,
            "--file-bookmarks" => o.file_bookmarks = true,
            "--printer" => o.printer = Some(value),
            "--output" => o.output = Some(PathBuf::from(value)),
            "--lang" => o.lang = Some(value),
            "--help" | "-h" | "-?" | "/?" => o.help = true,
            "--version" | "-V" => o.version = true,
            // 0 = no process to wait for.
            crate::update::AFTER_UPDATE_ARG => o.after_update = Some(value.parse().unwrap_or(0)),
            _ => return Err(CliError::UnknownOption(name)),
        }
    }
    if o.print && o.convert.is_some() {
        return Err(CliError::ConvertWithPrint);
    }
    if !o.print {
        if o.printer.is_some() {
            return Err(CliError::NeedsPrint("--printer".into()));
        }
        // `--output` names the file or folder of `--convert` too.
        if o.output.is_some() && o.convert.is_none() {
            return Err(CliError::NeedsPrint("--output".into()));
        }
    }
    if o.dpi.is_some() && o.convert.is_none() {
        return Err(CliError::NeedsConvert("--dpi".into()));
    }
    if o.ocr_lang.is_some() && o.convert != Some(crate::export::Target::Ocr) {
        return Err(CliError::NeedsConvert("--ocr-lang".into()));
    }
    if o.page_size.is_some() && o.convert != Some(crate::export::Target::Images) {
        return Err(CliError::NeedsImages("--page-size".into()));
    }
    if o.keep_headers && !matches!(o.convert, Some(crate::export::Target::Word(_))) {
        return Err(CliError::NeedsWord("--keep-headers".into()));
    }
    if o.no_pictures && !matches!(o.convert, Some(crate::export::Target::Word(_))) {
        return Err(CliError::NeedsWord("--no-pictures".into()));
    }
    check_split(&o)?;
    if o.files.is_empty() && !o.help && !o.version {
        for (set, name) in [
            (o.page.is_some(), "--page"),
            (o.print, "--print"),
            (o.convert.is_some(), "--convert"),
        ] {
            if set {
                return Err(CliError::NeedsFile(name.into()));
            }
        }
    }
    if o.print && o.page.is_some() {
        return Err(CliError::PageWithPrint);
    }
    let one_output = matches!(
        o.convert,
        Some(crate::export::Target::Merge | crate::export::Target::Images)
    );
    if o.output.is_some() && o.files.len() > 1 && !one_output {
        return Err(CliError::OutputNeedsOneFile);
    }
    Ok(o)
}

/// What goes with `--convert split` and `merge`, and what does not.
fn check_split(o: &Options) -> Result<(), CliError> {
    use crate::export::Target;
    let split = o.convert == Some(Target::Split);
    let merge = o.convert == Some(Target::Merge);
    let images = o.convert == Some(Target::Images);
    let formdata = o.convert == Some(Target::FormData);
    let fill = o.convert == Some(Target::FillForm);
    for (set, name) in [
        (o.form_data.is_some(), "--form-data"),
        (o.fill_name.is_some(), "--fill-name"),
        (o.flatten, "--flatten"),
    ] {
        if set && !fill {
            return Err(CliError::NeedsFill(name.into()));
        }
    }
    if fill && o.form_data.is_none() {
        return Err(CliError::FillNeedsData);
    }
    if fill && o.files.len() > 1 {
        return Err(CliError::FillNeedsOneFile);
    }
    if split && o.split.is_none() {
        return Err(CliError::SplitNeedsMode);
    }
    let mode = o.split.as_ref().map(|by| match by {
        SplitBy::Every(_) => "--split-every",
        SplitBy::Ranges(_) => "--split-ranges",
        SplitBy::Bookmarks => "--split-bookmarks",
        SplitBy::Size(_) => "--split-size",
    });
    let named = o.split_name.is_some().then_some("--split-name");
    if let Some(name) = mode.or(named).filter(|_| !split) {
        return Err(CliError::NeedsSplit(name.into()));
    }
    for (set, name) in [
        (o.no_bookmarks, "--no-bookmarks"),
        (o.file_bookmarks, "--file-bookmarks"),
    ] {
        if set && !merge {
            return Err(CliError::NeedsMerge(name.into()));
        }
    }
    if split || merge || images || formdata || fill {
        for (set, name) in [(o.page.is_some(), "--page"), (o.dpi.is_some(), "--dpi")] {
            if set {
                return Err(CliError::NotWithPages(name.into()));
            }
        }
    }
    Ok(())
}

/// `--split-size`: megabytes (`2`, `0.5`, `1,5`) as bytes.
pub fn parse_megabytes(value: &str) -> Option<u64> {
    let mb: f64 = value.trim().replace(',', ".").parse().ok()?;
    let bytes = mb * 1024.0 * 1024.0;
    (1.0..=1e15).contains(&bytes).then_some(bytes as u64)
}

/// The language code of `--lang` as the language files name it (case-insensitive match).
pub fn check_lang(value: &str, available: &[String]) -> Result<String, CliError> {
    available
        .iter()
        .find(|c| c.eq_ignore_ascii_case(value.trim()))
        .cloned()
        .ok_or_else(|| CliError::InvalidLanguage {
            value: value.to_owned(),
            available: available.join(", "),
        })
}

/// The help text (`--help`); `languages` = the codes `--lang` accepts. `tabs`: the option and
/// its description are separated by a tab (message box) instead of padding (console).
pub fn help_text(languages: &str, tabs: bool) -> String {
    let meta = |key: &str| format!("<{}>", t!(key));
    let opts: [(String, String); 24] = [
        ("--page <N>".into(), t!("cli.opt.page")),
        ("--print".into(), t!("cli.opt.print")),
        (
            "--convert <png|jpg|txt|docx|rtf|html|xlsx|csv|ocr|formdata|fillform|split|merge|images>".into(),
            t!("cli.opt.convert"),
        ),
        ("--split-every <N>".into(), t!("cli.opt.split_every")),
        ("--split-ranges <1-3;4->".into(), t!("cli.opt.split_ranges")),
        ("--split-bookmarks".into(), t!("cli.opt.split_bookmarks")),
        ("--split-size <MB>".into(), t!("cli.opt.split_size")),
        (
            format!("--split-name {}", meta("cli.meta.name")),
            t!(
                "cli.opt.split_name",
                name = "{name}",
                number = "{n}",
                title = "{title}"
            ),
        ),
        (
            format!("--form-data {}", meta("cli.meta.file")),
            t!("cli.opt.form_data"),
        ),
        (
            format!("--fill-name {}", meta("cli.meta.name")),
            t!("cli.opt.fill_name", file = "{file}", number = "{n}"),
        ),
        ("--flatten".into(), t!("cli.opt.flatten")),
        ("--no-bookmarks".into(), t!("cli.opt.no_bookmarks")),
        ("--file-bookmarks".into(), t!("cli.opt.file_bookmarks")),
        ("--dpi <N>".into(), t!("cli.opt.dpi")),
        ("--keep-headers".into(), t!("cli.opt.keep_headers")),
        ("--no-pictures".into(), t!("cli.opt.no_pictures")),
        (
            "--page-size <own|a4|letter>".into(),
            t!("cli.opt.page_size"),
        ),
        (
            format!("--ocr-lang {}", meta("cli.meta.name")),
            t!("cli.opt.ocr_lang"),
        ),
        (
            format!("--printer {}", meta("cli.meta.name")),
            t!("cli.opt.printer"),
        ),
        (
            format!("--output {}", meta("cli.meta.file")),
            t!("cli.opt.output"),
        ),
        (
            format!("--lang {}", meta("cli.meta.code")),
            t!("cli.opt.lang", languages = languages),
        ),
        ("--help".into(), t!("cli.opt.help")),
        ("--version".into(), t!("cli.opt.version")),
        ("--".into(), t!("cli.opt.end")),
    ];
    let width = opts
        .iter()
        .map(|(o, _)| o.chars().count())
        .max()
        .unwrap_or(0);
    let mut s = format!("{}\n\n{}\n\n", t!("cli.usage"), t!("cli.files"));
    for (opt, desc) in opts {
        if tabs {
            s.push_str(&format!("{opt}\t{desc}\n"));
        } else {
            s.push_str(&format!("  {opt:width$}  {desc}\n"));
        }
    }
    s.push('\n');
    s.push_str(&t!("cli.example"));
    s.push_str("\nmmpdfedit report.pdf --page 12");
    s.push_str("\nmmpdfedit invoice.pdf --print");
    s.push_str("\nmmpdfedit scan.pdf --convert png --dpi 200 --output pictures");
    s.push_str("\nmmpdfedit a.jpg b.png --convert images --page-size a4 --output album.pdf");
    s
}

/// Shows a message: `console` on stdout / stderr (`error`) and, on Windows (the release build
/// has no console), `boxed` in a message box.
pub fn show_message(title: &str, console: &str, boxed: &str, error: bool) {
    if error {
        crate::console::err(console);
    } else {
        crate::console::out(console);
    }
    #[cfg(windows)]
    message_box(title, boxed, error);
    #[cfg(not(windows))]
    let _ = (title, boxed);
}

#[cfg(windows)]
fn message_box(title: &str, text: &str, error: bool) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    const MB_ICONERROR: u32 = 0x10;
    const MB_ICONINFORMATION: u32 = 0x40;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(text), wide(title));
    let icon = if error {
        MB_ICONERROR
    } else {
        MB_ICONINFORMATION
    };
    // SAFETY: both strings are NUL-terminated UTF-16 and live until the call returns.
    unsafe {
        MessageBoxW(0, text.as_ptr(), title.as_ptr(), icon);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Options, CliError> {
        parse(args.iter().map(OsString::from))
    }

    /// Guards an interface: older installed versions start newer ones like this.
    #[test]
    fn the_restart_of_the_updater() {
        let args = ["--after-update", "1234", "--", "a.pdf"].map(OsString::from);
        let o = parse(args).unwrap();
        assert_eq!(o.after_update, Some(1234));
        assert_eq!(o.files, vec![PathBuf::from("a.pdf")]);
        // Not an option for people: the help does not list it.
        assert!(!help_text("en", false).contains("after-update"));
        let args = ["--register-files", "--lang", "sk"].map(OsString::from);
        let o = parse(args).unwrap();
        assert!(o.register_files && !o.unregister_files);
        assert!(
            parse([OsString::from("--unregister-files")])
                .unwrap()
                .unregister_files
        );
        assert!(!help_text("en", false).contains("register-files"));
    }

    #[test]
    fn file_association_and_no_arguments() {
        assert_eq!(p(&[]).unwrap(), Options::default());
        let o = p(&[r"C:\Docs\My Report.pdf"]).unwrap();
        assert_eq!(o.files, vec![PathBuf::from(r"C:\Docs\My Report.pdf")]);
        assert!(!o.print && o.page.is_none());
        // A lone "-" and paths with "=" are files, not options.
        let o = p(&["-", r"C:\a=b.pdf"]).unwrap();
        assert_eq!(o.files.len(), 2);
    }

    #[test]
    fn page_and_print() {
        let o = p(&["a.pdf", "--page", "12"]).unwrap();
        assert_eq!(o.page, Some(12));
        let o = p(&["--page=3", "a.pdf", "b.pdf"]).unwrap();
        assert_eq!((o.page, o.files.len()), (Some(3), 2));
        let o = p(&["a.pdf", "--print", "--printer", "HP LaserJet"]).unwrap();
        assert!(o.print);
        assert_eq!(o.printer.as_deref(), Some("HP LaserJet"));
        let o = p(&["a.pdf", "--print", "--output=out.pdf"]).unwrap();
        assert_eq!(o.output, Some(PathBuf::from("out.pdf")));
        // The last repetition counts.
        assert_eq!(
            p(&["a.pdf", "--page", "2", "--page", "4"]).unwrap().page,
            Some(4)
        );
    }

    #[test]
    fn convert_images_takes_pictures_a_page_size_and_one_output() {
        use crate::export::Target;
        use crate::imagepdf::PageSize;
        let o = p(&[
            "a.jpg",
            "b.png",
            "--convert",
            "images",
            "--output",
            "out.pdf",
        ])
        .unwrap();
        assert_eq!(o.convert, Some(Target::Images));
        assert_eq!((o.files.len(), o.page_size), (2, None));
        assert_eq!(o.output, Some(PathBuf::from("out.pdf")));
        let o = p(&["a.jpg", "--convert=images", "--page-size", "A4"]).unwrap();
        assert_eq!(o.page_size, Some(PageSize::A4));
        let o = p(&["a.jpg", "--convert=images", "--page-size=letter"]).unwrap();
        assert_eq!(o.page_size, Some(PageSize::Letter));
        let o = p(&["a.jpg", "--convert=images", "--page-size=own"]).unwrap();
        assert_eq!(o.page_size, Some(PageSize::Own));
        assert_eq!(
            p(&["a.jpg", "--convert=images", "--page-size=a3"]),
            Err(CliError::InvalidPageSize("a3".into()))
        );
        assert_eq!(
            p(&["a.jpg", "--page-size=a4"]),
            Err(CliError::NeedsImages("--page-size".into()))
        );
        assert_eq!(
            p(&["a.pdf", "--convert=png", "--page-size=a4"]),
            Err(CliError::NeedsImages("--page-size".into()))
        );
        assert_eq!(
            p(&["--convert", "images"]),
            Err(CliError::NeedsFile("--convert".into()))
        );
        // The pages of a PDF and the resolution of its pictures mean nothing here.
        assert_eq!(
            p(&["a.jpg", "--convert=images", "--dpi", "200"]),
            Err(CliError::NotWithPages("--dpi".into()))
        );
        assert_eq!(
            p(&["a.jpg", "--convert=images", "--page", "2"]),
            Err(CliError::NotWithPages("--page".into()))
        );
        // The help knows both.
        let help = help_text("en, sk", false);
        assert!(help.contains("--page-size <own|a4|letter>") && help.contains("images"));
    }

    #[test]
    fn convert_takes_the_table_formats() {
        use crate::export::Target;
        use crate::tables_sheet::TableFormat;
        for (name, format) in [("xlsx", TableFormat::Xlsx), ("CSV", TableFormat::Csv)] {
            let o = p(&["a.pdf", "--convert", name, "--page", "2", "--output", "t"]).unwrap();
            assert_eq!(o.convert, Some(Target::Tables(format)));
            // The options of the Word export do not belong to it.
            assert!(p(&["a.pdf", "--convert", name, "--keep-headers"]).is_err());
            assert!(p(&["a.pdf", "--convert", name, "--no-pictures"]).is_err());
        }
        assert!(help_text("en, sk", false).contains("xlsx|csv"));
    }

    #[test]
    fn keep_headers_belongs_to_the_word_formats() {
        for name in ["docx", "rtf", "html"] {
            let o = p(&["a.pdf", "--convert", name, "--keep-headers"]).unwrap();
            assert!(o.keep_headers);
            assert!(!p(&["a.pdf", "--convert", name]).unwrap().keep_headers);
        }
        for args in [
            &["a.pdf", "--convert", "png", "--keep-headers"][..],
            &["a.pdf", "--convert", "txt", "--keep-headers"][..],
            &["a.pdf", "--keep-headers"][..],
        ] {
            assert_eq!(p(args), Err(CliError::NeedsWord("--keep-headers".into())));
        }
        assert!(p(&["a.pdf", "--convert=docx", "--keep-headers=1"]).is_err());
        assert!(help_text("en, sk", false).contains("--keep-headers"));
    }

    #[test]
    fn no_pictures_belongs_to_the_word_formats() {
        for name in ["docx", "rtf", "html"] {
            let o = p(&["a.pdf", "--convert", name, "--no-pictures"]).unwrap();
            assert!(o.no_pictures);
            assert!(!p(&["a.pdf", "--convert", name]).unwrap().no_pictures);
        }
        for args in [
            &["a.pdf", "--convert", "png", "--no-pictures"][..],
            &["a.pdf", "--no-pictures"][..],
        ] {
            assert_eq!(p(args), Err(CliError::NeedsWord("--no-pictures".into())));
        }
        assert!(help_text("en, sk", false).contains("--no-pictures"));
    }

    #[test]
    fn convert_fillform_takes_one_pdf_and_its_options() {
        use crate::export::Target;
        let o = p(&[
            "a.pdf",
            "--convert",
            "fillform",
            "--form-data",
            "p.csv",
            "--output",
            "out",
            "--fill-name={Name} {n}",
            "--flatten",
        ])
        .unwrap();
        assert_eq!(o.convert, Some(Target::FillForm));
        assert_eq!(o.form_data, Some(PathBuf::from("p.csv")));
        assert_eq!(o.output, Some(PathBuf::from("out")));
        assert_eq!(o.fill_name.as_deref(), Some("{Name} {n}"));
        assert!(o.flatten);
        let plain = p(&["a.pdf", "--convert=fillform", "--form-data=p.csv"]).unwrap();
        assert!(!plain.flatten && plain.fill_name.is_none());
        assert_eq!(
            p(&["a.pdf", "--convert=fillform"]),
            Err(CliError::FillNeedsData)
        );
        assert_eq!(
            p(&["a.pdf", "b.pdf", "--convert=fillform", "--form-data=p.csv"]),
            Err(CliError::FillNeedsOneFile)
        );
        for (option, name) in [("--page", "--page"), ("--dpi", "--dpi")] {
            assert_eq!(
                p(&[
                    "a.pdf",
                    "--convert=fillform",
                    "--form-data=p.csv",
                    option,
                    "200"
                ]),
                Err(CliError::NotWithPages(name.into()))
            );
        }
        assert_eq!(
            p(&[
                "a.pdf",
                "--convert=fillform",
                "--form-data=p.csv",
                "--split-every=2"
            ]),
            Err(CliError::NeedsSplit("--split-every".into()))
        );
        for args in [
            &["a.pdf", "--convert=formdata", "--form-data=p.csv"][..],
            &["a.pdf", "--fill-name=x"][..],
            &["a.pdf", "--convert=png", "--flatten"][..],
        ] {
            assert!(matches!(p(args), Err(CliError::NeedsFill(_))), "{args:?}");
        }
        let help = help_text("en, sk", false);
        for word in ["fillform", "--form-data", "--fill-name", "--flatten"] {
            assert!(help.contains(word), "{word}");
        }
        assert!(CliError::FillNeedsData.message().contains("--form-data"));
    }

    #[test]
    fn convert_formdata_takes_files_and_an_output_but_no_pages() {
        use crate::export::Target;
        let o = p(&["a.pdf", "b.pdf", "--convert", "formdata"]).unwrap();
        assert_eq!(o.convert, Some(Target::FormData));
        let o = p(&["a.pdf", "--convert=FormData", "--output", "a.csv"]).unwrap();
        assert_eq!(o.output, Some(PathBuf::from("a.csv")));
        assert_eq!(
            p(&["a.pdf", "--convert=formdata", "--page", "2"]),
            Err(CliError::NotWithPages("--page".into()))
        );
        assert_eq!(
            p(&["a.pdf", "--convert=formdata", "--dpi", "200"]),
            Err(CliError::NotWithPages("--dpi".into()))
        );
        assert_eq!(
            p(&["a.pdf", "b.pdf", "--convert=formdata", "--output", "x.xfdf"]),
            Err(CliError::OutputNeedsOneFile)
        );
        assert!(help_text("en, sk", false).contains("formdata"));
    }

    #[test]
    fn convert_takes_a_format_a_page_a_dpi_and_an_output() {
        use crate::export::{Format, Target};
        let o = p(&[
            "a.pdf",
            "--convert",
            "PNG",
            "--dpi",
            "200",
            "--output",
            "pics",
        ])
        .unwrap();
        assert_eq!(o.convert, Some(Target::Image(Format::Png)));
        assert_eq!((o.dpi, o.output), (Some(200), Some(PathBuf::from("pics"))));
        let o = p(&["a.pdf", "--convert=txt", "--page", "2"]).unwrap();
        assert_eq!((o.convert, o.page), (Some(Target::Text), Some(2)));
        for (name, format) in [
            ("docx", crate::textflow_write::WordFormat::Docx),
            ("RTF", crate::textflow_write::WordFormat::Rtf),
            ("html", crate::textflow_write::WordFormat::Html),
        ] {
            let o = p(&["a.pdf", "--convert", name]).unwrap();
            assert_eq!(o.convert, Some(Target::Word(format)));
        }
        assert_eq!(
            p(&["a.pdf", "--convert", "gif"]),
            Err(CliError::InvalidFormat("gif".into()))
        );
        for bad in ["0", "9999", "x"] {
            assert_eq!(
                p(&["a.pdf", "--convert", "png", "--dpi", bad]),
                Err(CliError::InvalidDpi(bad.into()))
            );
        }
        assert_eq!(
            p(&["a.pdf", "--dpi", "100"]),
            Err(CliError::NeedsConvert("--dpi".into()))
        );
        assert_eq!(
            p(&["a.pdf", "--convert", "png", "--print"]),
            Err(CliError::ConvertWithPrint)
        );
        assert_eq!(
            p(&["--convert", "png"]),
            Err(CliError::NeedsFile("--convert".into()))
        );
        // `--output` without `--print` or `--convert` stays an error.
        assert_eq!(
            p(&["a.pdf", "--output", "x"]),
            Err(CliError::NeedsPrint("--output".into()))
        );
    }

    #[test]
    fn split_and_merge() {
        use crate::export::Target;
        let o = p(&["a.pdf", "--convert", "split", "--split-every", "3"]).unwrap();
        assert_eq!(
            (o.convert, o.split),
            (Some(Target::Split), Some(SplitBy::Every(3)))
        );
        let o = p(&["a.pdf", "--convert=split", "--split-size=1,5"]).unwrap();
        assert_eq!(o.split, Some(SplitBy::Size(1_572_864)));
        let o = p(&[
            "a.pdf",
            "--convert=split",
            "--split-ranges",
            "1;2-",
            "--split-name",
            "{n}",
        ])
        .unwrap();
        assert_eq!(o.split, Some(SplitBy::Ranges("1;2-".into())));
        assert_eq!(o.split_name.as_deref(), Some("{n}"));
        let o = p(&[
            "a.pdf",
            "b.pdf",
            "--convert",
            "merge",
            "--output",
            "c.pdf",
            "--file-bookmarks",
        ])
        .unwrap();
        assert!(o.file_bookmarks && !o.no_bookmarks);
        assert_eq!(
            p(&["a.pdf", "--convert", "split"]),
            Err(CliError::SplitNeedsMode)
        );
        assert_eq!(
            p(&["a.pdf", "--split-bookmarks"]),
            Err(CliError::NeedsSplit("--split-bookmarks".into()))
        );
        assert_eq!(
            p(&["a.pdf", "--no-bookmarks"]),
            Err(CliError::NeedsMerge("--no-bookmarks".into()))
        );
        assert_eq!(
            p(&["a.pdf", "--convert", "merge", "--page", "1"]),
            Err(CliError::NotWithPages("--page".into()))
        );
        for bad in ["0", "x", "-1"] {
            assert!(p(&["a.pdf", "--convert=split", "--split-every", bad]).is_err());
            assert!(p(&["a.pdf", "--convert=split", "--split-size", bad]).is_err());
        }
    }

    #[test]
    fn language_help_version_and_end_of_options() {
        let o = p(&["--lang", "sk", "-h", "-V"]).unwrap();
        assert_eq!(o.lang.as_deref(), Some("sk"));
        assert!(o.help && o.version);
        assert!(p(&["/?"]).unwrap().help);
        // After `--` everything is a file, even a name that looks like an option.
        let o = p(&["--", "--print", "a.pdf"]).unwrap();
        assert!(!o.print);
        assert_eq!(o.files.len(), 2);
        // Help and version need no FILE even next to the other options.
        assert!(p(&["--page", "2", "--help"]).unwrap().help);
    }

    #[test]
    fn invalid_command_lines() {
        assert_eq!(
            p(&["--bogus"]),
            Err(CliError::UnknownOption("--bogus".into()))
        );
        assert_eq!(
            p(&["a.pdf", "--page"]),
            Err(CliError::MissingValue("--page".into()))
        );
        assert_eq!(
            p(&["a.pdf", "--print=yes"]),
            Err(CliError::UnexpectedValue("--print".into()))
        );
        for bad in ["0", "-1", "x", ""] {
            assert_eq!(
                p(&["a.pdf", "--page", bad]),
                Err(CliError::InvalidPage(bad.into()))
            );
        }
        assert_eq!(
            p(&["--page", "2"]),
            Err(CliError::NeedsFile("--page".into()))
        );
        assert_eq!(p(&["--print"]), Err(CliError::NeedsFile("--print".into())));
        assert_eq!(
            p(&["a.pdf", "--printer", "X"]),
            Err(CliError::NeedsPrint("--printer".into()))
        );
        assert_eq!(
            p(&["a.pdf", "--print", "--page", "3"]),
            Err(CliError::PageWithPrint)
        );
        assert_eq!(
            p(&["a.pdf", "b.pdf", "--print", "--output", "o.pdf"]),
            Err(CliError::OutputNeedsOneFile)
        );
    }

    #[test]
    fn language_codes_match_ignoring_case() {
        let langs = vec!["en".to_owned(), "sk".to_owned()];
        assert_eq!(check_lang(" SK ", &langs), Ok("sk".to_owned()));
        assert!(matches!(
            check_lang("de", &langs),
            Err(CliError::InvalidLanguage { .. })
        ));
    }
}
