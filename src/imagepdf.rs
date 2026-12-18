//! Create PDF from pictures (#119): the page layout and the PDF file. The pictures are read by
//! `imagepdf_read.rs`; here a page gets the size the options ask for, the picture is placed on it
//! (aspect ratio kept, centred) and the whole is written with `lopdf`. Pure and tested; the window
//! (`app/dialogs/create_pdf.rs`) and `--convert images` only call [`convert`].

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering as Atomic;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat};

use crate::imagepdf_read::{Data, Picture, ReadError, ReadOptions, Space};
use crate::pdf::picture::orientation_matrix;
use crate::scan::Paper;
use crate::splitmerge::Progress;

/// The size of the pages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageSize {
    /// As large as the picture is at its resolution (the margins are added around it).
    #[default]
    Own,
    A4,
    Letter,
}

impl PageSize {
    pub const ALL: [PageSize; 3] = [Self::Own, Self::A4, Self::Letter];

    pub fn from_number(n: u8) -> Self {
        Self::ALL.get(usize::from(n)).copied().unwrap_or_default()
    }

    pub fn number(self) -> u8 {
        Self::ALL.iter().position(|p| *p == self).unwrap_or(0) as u8
    }

    /// `own`, `a4`, `letter` in any case (`--page-size`).
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "own" | "picture" => Some(Self::Own),
            "a4" => Some(Self::A4),
            "letter" => Some(Self::Letter),
            _ => None,
        }
    }

    /// The portrait size in points; `None` for the picture's own size.
    pub fn points(self) -> Option<(f32, f32)> {
        let paper = match self {
            Self::Own => return None,
            Self::A4 => Paper::A4,
            Self::Letter => Paper::Letter,
        };
        paper
            .size_mm((0.0, 0.0))
            .map(|(w, h)| (w * 72.0 / 25.4, h * 72.0 / 25.4))
    }
}

/// Which way a picture lies on a page of a fixed size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Orientation {
    /// Landscape for a picture that is wider than tall, else portrait.
    #[default]
    Auto,
    Portrait,
    Landscape,
}

impl Orientation {
    pub const ALL: [Orientation; 3] = [Self::Auto, Self::Portrait, Self::Landscape];

    pub fn from_number(n: u8) -> Self {
        Self::ALL.get(usize::from(n)).copied().unwrap_or_default()
    }

    pub fn number(self) -> u8 {
        Self::ALL.iter().position(|p| *p == self).unwrap_or(0) as u8
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub size: PageSize,
    /// Only for the fixed sizes (the page of the own size follows the picture).
    pub orientation: Orientation,
    pub margin_mm: f32,
    /// A JPEG is embedded as it is; else it is encoded again at `quality`.
    pub keep_jpeg: bool,
    pub quality: u8,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            size: PageSize::Own,
            orientation: Orientation::Auto,
            margin_mm: 0.0,
            keep_jpeg: true,
            quality: 85,
        }
    }
}

impl Options {
    fn read(&self) -> ReadOptions {
        ReadOptions {
            keep_jpeg: self.keep_jpeg,
            quality: self.quality,
        }
    }

    fn margin_points(&self) -> f32 {
        if self.margin_mm.is_finite() {
            self.margin_mm.clamp(0.0, 100.0) * 72.0 / 25.4
        } else {
            0.0
        }
    }
}

/// The limits of a page a PDF reader still shows.
const MAX_PAGE: f32 = 14_400.0;
const MIN_PAGE: f32 = 3.0;

/// Where a picture goes: the page and the rectangle of the picture on it, in points (origin at
/// the bottom left corner).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub page_w: f32,
    pub page_h: f32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The page and the rectangle of a picture of `shown` pixels (as shown) at `dpi`.
pub fn place(shown: (u32, u32), dpi: (f32, f32), options: &Options) -> Placement {
    let margin = options.margin_points();
    // The size the picture has on paper at its resolution.
    let natural = (
        shown.0.max(1) as f32 * 72.0 / dpi.0.max(1.0),
        shown.1.max(1) as f32 * 72.0 / dpi.1.max(1.0),
    );
    let Some((pw, ph)) = options.size.points() else {
        // The own size: the margins go around the picture; very large or tiny results are brought
        // into the range readers show.
        let (mut w, mut h) = (natural.0, natural.1);
        let (mut m, mut total) = (margin, (w + 2.0 * margin, h + 2.0 * margin));
        let big = total.0.max(total.1);
        if big > MAX_PAGE {
            let k = MAX_PAGE / big;
            (w, h, m) = (w * k, h * k, m * k);
            total = (total.0 * k, total.1 * k);
        }
        let small = total.0.min(total.1);
        if small < MIN_PAGE {
            let k = (MIN_PAGE / small).min(MAX_PAGE / total.0.max(total.1));
            (w, h, m) = (w * k, h * k, m * k);
            total = (total.0 * k, total.1 * k);
        }
        return Placement {
            page_w: total.0,
            page_h: total.1,
            x: m,
            y: m,
            w,
            h,
        };
    };
    let landscape = match options.orientation {
        Orientation::Auto => shown.0 > shown.1,
        Orientation::Portrait => false,
        Orientation::Landscape => true,
    };
    let (page_w, page_h) = if landscape { (ph, pw) } else { (pw, ph) };
    // A margin never takes more than 45 % of the shorter side: something stays to show.
    let margin = margin.min(page_w.min(page_h) * 0.45);
    let (area_w, area_h) = (page_w - 2.0 * margin, page_h - 2.0 * margin);
    let scale = (area_w / natural.0).min(area_h / natural.1);
    let (w, h) = (natural.0 * scale, natural.1 * scale);
    Placement {
        page_w,
        page_h,
        x: (page_w - w) / 2.0,
        y: (page_h - h) / 2.0,
        w,
        h,
    }
}

/// Compares names the way a person sorts them: case does not matter and a run of digits counts
/// by its value (`page2` before `page10`).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(c) = it.next_if(char::is_ascii_digit) {
                        digits.push(c);
                    }
                    digits
                };
                let (da, db) = (take(&mut a), take(&mut b));
                let (ta, tb) = (da.trim_start_matches('0'), db.trim_start_matches('0'));
                let order = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Numbers as short text in a content stream.
fn num(v: f32) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" || s == "-0" {
        "0".into()
    } else {
        s.to_owned()
    }
}

fn round2(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

/// The PDF written page by page.
pub struct PdfBuilder {
    doc: Document,
    tree: ObjectId,
    kids: Vec<Object>,
    options: Options,
}

impl PdfBuilder {
    pub fn new(options: Options) -> Self {
        let mut doc = Document::with_version("1.5");
        let tree = doc.new_object_id();
        Self {
            doc,
            tree,
            kids: Vec::new(),
            options,
        }
    }

    pub fn pages(&self) -> usize {
        self.kids.len()
    }

    /// Adds a page showing the picture.
    pub fn add(&mut self, picture: &Picture) {
        let at = place(picture.shown_pixels(), picture.shown_dpi(), &self.options);
        let image = self.doc.add_object(image_object(picture));
        // The orientation matrix is applied to the unit square first, then the placement.
        let m = orientation_matrix(picture.orientation).map(f32::from);
        let matrix = [
            m[0] * at.w,
            m[1] * at.h,
            m[2] * at.w,
            m[3] * at.h,
            m[4] * at.w + at.x,
            m[5] * at.h + at.y,
        ];
        let draw = format!("q {} cm /Im0 Do Q", matrix.map(num).join(" "));
        let mut content = Stream::new(Dictionary::new(), draw.into_bytes());
        content.allows_compression = false;
        let content = self.doc.add_object(content);
        let mut xobjects = Dictionary::new();
        xobjects.set("Im0", Object::Reference(image));
        let mut resources = Dictionary::new();
        resources.set("XObject", xobjects);
        let mut page = Dictionary::new();
        page.set("Type", Object::Name(b"Page".to_vec()));
        page.set("Parent", Object::Reference(self.tree));
        page.set(
            "MediaBox",
            vec![
                0.into(),
                0.into(),
                Object::Real(round2(at.page_w)),
                Object::Real(round2(at.page_h)),
            ],
        );
        page.set("Resources", resources);
        page.set("Contents", Object::Reference(content));
        let id = self.doc.add_object(page);
        self.kids.push(Object::Reference(id));
    }

    /// The bytes of the file.
    pub fn finish(mut self) -> Result<Vec<u8>, String> {
        let mut node = Dictionary::new();
        node.set("Type", Object::Name(b"Pages".to_vec()));
        node.set("Count", self.kids.len() as i64);
        node.set("Kids", self.kids);
        self.doc.objects.insert(self.tree, Object::Dictionary(node));
        let mut catalog = Dictionary::new();
        catalog.set("Type", Object::Name(b"Catalog".to_vec()));
        catalog.set("Pages", Object::Reference(self.tree));
        let root = self.doc.add_object(catalog);
        self.doc.trailer.set("Root", Object::Reference(root));
        let mut out = Vec::new();
        self.doc.save_to(&mut out).map_err(|e| e.to_string())?;
        Ok(out)
    }
}

/// The image XObject of a picture.
fn image_object(picture: &Picture) -> Stream {
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"XObject".to_vec()));
    dict.set("Subtype", Object::Name(b"Image".to_vec()));
    dict.set("Width", i64::from(picture.width));
    dict.set("Height", i64::from(picture.height));
    let name = |n: &str| Object::Name(n.as_bytes().to_vec());
    let bytes = match &picture.data {
        Data::Jpeg {
            bytes,
            components,
            inverted,
        } => {
            dict.set(
                "ColorSpace",
                name(match components {
                    1 => "DeviceGray",
                    4 => "DeviceCMYK",
                    _ => "DeviceRGB",
                }),
            );
            dict.set("BitsPerComponent", 8);
            dict.set("Filter", name("DCTDecode"));
            if *inverted {
                dict.set(
                    "Decode",
                    [1, 0, 1, 0, 1, 0, 1, 0].map(Object::Integer).to_vec(),
                );
            }
            bytes.clone()
        }
        Data::Raw {
            space,
            bits,
            deflated,
        } => {
            let space = match space {
                Space::Gray => name("DeviceGray"),
                Space::Rgb => name("DeviceRGB"),
                Space::Cmyk => name("DeviceCMYK"),
                Space::Indexed { palette } => Object::Array(vec![
                    name("Indexed"),
                    name("DeviceRGB"),
                    Object::Integer((palette.len() / 3).max(1) as i64 - 1),
                    Object::String(palette.clone(), StringFormat::Hexadecimal),
                ]),
            };
            dict.set("ColorSpace", space);
            dict.set("BitsPerComponent", i64::from(*bits));
            dict.set("Filter", name("FlateDecode"));
            deflated.clone()
        }
    };
    let mut stream = Stream::new(dict, bytes);
    // The pixels are compressed already (a JPEG must stay the very stream of the file).
    stream.allows_compression = false;
    stream
}

/// Where a picture comes from.
#[derive(Clone, Debug)]
pub enum Source {
    File(PathBuf),
    /// A picture that is read already (the clipboard).
    Picture(Box<Picture>),
}

impl Source {
    pub fn files(paths: &[PathBuf]) -> Vec<Source> {
        paths.iter().cloned().map(Source::File).collect()
    }
}

/// What went wrong with one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileError {
    pub path: PathBuf,
    pub error: ReadError,
}

/// How a conversion ended.
#[derive(Debug)]
pub enum Outcome {
    Done {
        pdf: Vec<u8>,
        pages: usize,
        /// Files that could not be read (only when `skip_failed` was asked for).
        skipped: Vec<FileError>,
    },
    Cancelled,
    /// Nothing to write: no file could be read.
    Empty,
    /// A file failed and `skip_failed` was off.
    Failed(FileError),
    Write(String),
}

/// Reads the files one after another (only one picture is decoded at a time) and makes the PDF.
/// `progress.total` is set to the number of sources, `done` counts them; `progress.cancel` stops.
pub fn convert(
    sources: &[Source],
    options: &Options,
    progress: &Progress,
    skip_failed: bool,
) -> Outcome {
    progress.total.store(sources.len(), Atomic::Relaxed);
    progress.done.store(0, Atomic::Relaxed);
    let mut builder = PdfBuilder::new(*options);
    let mut skipped = Vec::new();
    for source in sources {
        if progress.cancel.load(Atomic::Relaxed) {
            return Outcome::Cancelled;
        }
        let read = match source {
            Source::File(path) => read_file(path, options),
            Source::Picture(picture) => Ok(vec![(**picture).clone()]),
        };
        match read {
            Ok(pictures) => pictures.iter().for_each(|p| builder.add(p)),
            Err(error) => {
                let path = match source {
                    Source::File(path) => path.clone(),
                    Source::Picture(_) => PathBuf::new(),
                };
                let failure = FileError { path, error };
                if !skip_failed {
                    return Outcome::Failed(failure);
                }
                skipped.push(failure);
            }
        }
        progress.done.fetch_add(1, Atomic::Relaxed);
    }
    if builder.pages() == 0 {
        return Outcome::Empty;
    }
    let pages = builder.pages();
    match builder.finish() {
        Ok(pdf) => Outcome::Done {
            pdf,
            pages,
            skipped,
        },
        Err(e) => Outcome::Write(e),
    }
}

/// The pictures of one file.
pub fn read_file(path: &Path, options: &Options) -> Result<Vec<Picture>, ReadError> {
    let mut file = std::fs::File::open(path).map_err(|e| ReadError::Io(e.to_string()))?;
    crate::imagepdf_read::read_pictures(&mut file, options.read())
}

/// What a file of the list is (name, size, pages) or why it is not usable.
pub fn probe_file(path: &Path) -> Result<crate::imagepdf_read::Info, ReadError> {
    let mut file = std::fs::File::open(path).map_err(|e| ReadError::Io(e.to_string()))?;
    crate::imagepdf_read::probe(&mut file)
}

/// Whether the first bytes of the file are those of a picture this module reads.
pub fn is_picture_file(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 8];
    std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .is_ok_and(|n| crate::imagepdf_read::Kind::detect(&head[..n]).is_some())
}

#[cfg(test)]
#[path = "imagepdf_tests.rs"]
pub(crate) mod tests;
