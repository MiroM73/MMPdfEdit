//! Pages as pictures (#21): the pure parts of "export pages as images" and of `--convert`. The
//! pages are rendered by the PDF worker in strips (a page at 600 dpi must not be one request),
//! put together here and encoded as PNG or JPEG; the window (`app/exportimg.rs`) and the command
//! line (`cliconvert.rs`) drive the same pieces.

use crate::pdf::{Bitmap, Tile};
use crate::tables_sheet::TableFormat;
use crate::textflow_write::WordFormat;

/// The most pixels of one exported page. A4 at 600 dpi is 35 megapixels, A0 at 300 dpi 140.
pub const MAX_PIXELS: u64 = 150_000_000;
/// The pixels of one strip asked from the worker.
const STRIP_PIXELS: u64 = 6_000_000;
/// The dpi the window and `--dpi` accept.
pub const DPI_RANGE: std::ops::RangeInclusive<u32> = 36..=1200;
pub const DEFAULT_DPI: u32 = 150;
pub const DEFAULT_QUALITY: u8 = 90;

/// The picture formats of the export.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Png,
    Jpeg,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpeg => "jpg",
        }
    }

    /// `png`, `jpg` and `jpeg` in any case.
    pub fn parse(name: &str) -> Option<Format> {
        match name.trim().to_ascii_lowercase().as_str() {
            "png" => Some(Format::Png),
            "jpg" | "jpeg" => Some(Format::Jpeg),
            _ => None,
        }
    }
}

/// What `--convert` writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Image(Format),
    /// The text of the pages (`.txt`).
    Text,
    /// A copy of the document with the recognised text of its pages as an invisible layer (#20).
    Ocr,
    /// Several files made of one (#105).
    Split,
    /// One file made of several (#105).
    Merge,
    /// One PDF made of pictures (#119).
    Images,
    /// The text flow of the pages as a Word, RTF or HTML file (#121).
    Word(crate::textflow_write::WordFormat),
    /// The tables of the pages as an XLSX or CSV file (#258).
    Tables(crate::tables_sheet::TableFormat),
    /// The values of the form fields as XFDF, FDF or CSV (#123).
    FormData,
    /// One copy of a form per row of a CSV file (#197).
    FillForm,
}

impl Target {
    /// `png`, `jpg`, `jpeg`, `txt`, `ocr`, `split`, `merge`, `images`, `docx`, `rtf`, `html`,
    /// `xlsx`, `csv` in any case.
    pub fn parse(name: &str) -> Option<Target> {
        match name.trim().to_ascii_lowercase().as_str() {
            "txt" | "text" => Some(Target::Text),
            "ocr" => Some(Target::Ocr),
            "split" => Some(Target::Split),
            "merge" => Some(Target::Merge),
            "images" | "pictures" => Some(Target::Images),
            "docx" | "word" => Some(Target::Word(WordFormat::Docx)),
            "rtf" => Some(Target::Word(WordFormat::Rtf)),
            "html" | "htm" => Some(Target::Word(WordFormat::Html)),
            "xlsx" | "excel" => Some(Target::Tables(TableFormat::Xlsx)),
            "csv" => Some(Target::Tables(TableFormat::Csv)),
            "formdata" | "form" => Some(Target::FormData),
            "fillform" | "fill" => Some(Target::FillForm),
            other => Format::parse(other).map(Target::Image),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportError {
    /// The page would have more than [`MAX_PIXELS`] pixels at this resolution.
    TooLarge { width: u64, height: u64 },
    /// The picture could not be encoded.
    Encode(String),
}

/// The size in pixels of a page of `width` x `height` points at `dpi`.
pub fn page_pixels(width: f32, height: f32, dpi: u32) -> Result<(u32, u32), ExportError> {
    let scale = |points: f32| (f64::from(points) * f64::from(dpi) / 72.0).round().max(1.0) as u64;
    let (w, h) = (scale(width), scale(height));
    if w.saturating_mul(h) > MAX_PIXELS
        || w > u64::from(u32::MAX / 4)
        || h > u64::from(u32::MAX / 4)
    {
        return Err(ExportError::TooLarge {
            width: w,
            height: h,
        });
    }
    Ok((w as u32, h as u32))
}

/// The full-width strips a page of `width` x `height` pixels is rendered in, top to bottom.
pub fn strips(width: u32, height: u32) -> Vec<Tile> {
    let rows = (STRIP_PIXELS / u64::from(width.max(1))).clamp(1, u64::from(height.max(1))) as u32;
    let mut strips = Vec::new();
    let mut y = 0;
    while y < height {
        let h = rows.min(height - y);
        strips.push(Tile {
            x: 0,
            y,
            w: width,
            h,
        });
        y += h;
    }
    strips
}

/// A page put together from its strips (RGB, no alpha: the page is rendered on white).
pub struct PageImage {
    pub width: u32,
    pub height: u32,
    rgb: Vec<u8>,
}

impl PageImage {
    pub fn new(width: u32, height: u32) -> PageImage {
        PageImage {
            width,
            height,
            rgb: vec![255; width as usize * height as usize * 3],
        }
    }

    /// Puts a rendered strip at `tile`. A strip that does not fit is ignored.
    pub fn put(&mut self, tile: Tile, bitmap: &Bitmap) {
        if bitmap.width != tile.w
            || bitmap.height != tile.h
            || tile.x + tile.w > self.width
            || tile.y + tile.h > self.height
            || bitmap.rgba.len() < tile.w as usize * tile.h as usize * 4
        {
            return;
        }
        for row in 0..tile.h as usize {
            let from = row * tile.w as usize * 4;
            let to = ((tile.y as usize + row) * self.width as usize + tile.x as usize) * 3;
            let source = &bitmap.rgba[from..from + tile.w as usize * 4];
            let (pixels, _) = source.as_chunks::<4>();
            let (out, _) = self.rgb[to..to + tile.w as usize * 3].as_chunks_mut::<3>();
            for (pixel, out) in pixels.iter().zip(out) {
                out.copy_from_slice(&pixel[..3]);
            }
        }
    }

    /// The RGB bytes, row after row (read by the OCR engine of Windows, the clipboard and the tests).
    pub fn rgb(&self) -> &[u8] {
        &self.rgb
    }

    /// The RGB bytes, row after row, given away.
    pub fn into_rgb(self) -> Vec<u8> {
        self.rgb
    }

    /// The picture as a file. `quality` (1-100) is for JPEG only. `dpi` is the resolution written
    /// into the file (PNG `pHYs`, JFIF density), so that a PDF made of the picture has pages of the
    /// original size; `None` leaves it out.
    pub fn encode(
        &self,
        format: Format,
        quality: u8,
        dpi: Option<u32>,
    ) -> Result<Vec<u8>, ExportError> {
        let failed = |e: String| ExportError::Encode(e);
        let mut out = Vec::new();
        match format {
            Format::Png => {
                let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
                encoder.set_color(png::ColorType::Rgb);
                encoder.set_depth(png::BitDepth::Eight);
                encoder.set_compression(png::Compression::Fast);
                if let Some(dpi) = dpi {
                    let per_metre = (f64::from(dpi) / 0.0254).round() as u32;
                    encoder.set_pixel_dims(Some(png::PixelDimensions {
                        xppu: per_metre,
                        yppu: per_metre,
                        unit: png::Unit::Meter,
                    }));
                }
                let mut writer = encoder.write_header().map_err(|e| failed(e.to_string()))?;
                writer
                    .write_image_data(&self.rgb)
                    .map_err(|e| failed(e.to_string()))?;
                writer.finish().map_err(|e| failed(e.to_string()))?;
            }
            Format::Jpeg => {
                let (w, h) = (
                    u16::try_from(self.width).map_err(|_| failed("too wide for JPEG".into()))?,
                    u16::try_from(self.height).map_err(|_| failed("too high for JPEG".into()))?,
                );
                let mut encoder = jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100));
                if let Some(dpi) = dpi.and_then(|dpi| u16::try_from(dpi).ok()) {
                    encoder.set_density(jpeg_encoder::PixelDensity::dpi(dpi));
                }
                encoder
                    .encode(&self.rgb, w, h, jpeg_encoder::ColorType::Rgb)
                    .map_err(|e| failed(e.to_string()))?;
            }
        }
        Ok(out)
    }
}

/// The name of the file of a page: `report-03.png` (the number has as many digits as the document
/// has pages, so the files sort).
pub fn file_name(stem: &str, page: usize, pages: usize, format: Format) -> String {
    let digits = pages.max(1).to_string().len();
    format!(
        "{stem}-{:0digits$}.{}",
        page + 1,
        format.extension(),
        digits = digits
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_has_its_size_at_the_dpi() {
        // A4 at 72 dpi is 595 x 842 points; at 150 dpi it is about 1240 x 1754.
        assert_eq!(page_pixels(595.0, 842.0, 72), Ok((595, 842)));
        assert_eq!(page_pixels(595.0, 842.0, 150), Ok((1240, 1754)));
        assert!(matches!(
            page_pixels(5000.0, 5000.0, 1200),
            Err(ExportError::TooLarge { .. })
        ));
        // A page of almost no size still has a pixel.
        assert_eq!(page_pixels(0.1, 0.1, 72), Ok((1, 1)));
    }

    #[test]
    fn strips_cover_the_page_once() {
        for (w, h) in [(1, 1), (1240, 1754), (7000, 9900), (20, 100_000)] {
            let strips = strips(w, h);
            assert_eq!(
                strips.iter().map(|s| u64::from(s.h)).sum::<u64>(),
                u64::from(h)
            );
            let mut y = 0;
            for s in &strips {
                assert_eq!((s.x, s.y, s.w), (0, y, w));
                assert!(u64::from(s.w) * u64::from(s.h) <= STRIP_PIXELS.max(u64::from(w)));
                y += s.h;
            }
        }
    }

    fn picture(w: u32, h: u32) -> PageImage {
        let mut image = PageImage::new(w, h);
        // Two strips: a red top and a blue bottom.
        let half = h / 2;
        let strip = |h: u32, rgb: [u8; 3]| Bitmap {
            width: w,
            height: h,
            rgba: (0..w * h)
                .flat_map(|_| [rgb[0], rgb[1], rgb[2], 255])
                .collect(),
        };
        image.put(
            Tile {
                x: 0,
                y: 0,
                w,
                h: half,
            },
            &strip(half, [255, 0, 0]),
        );
        image.put(
            Tile {
                x: 0,
                y: half,
                w,
                h: h - half,
            },
            &strip(h - half, [0, 0, 255]),
        );
        image
    }

    #[test]
    fn png_and_jpeg_hold_the_picture() {
        let image = picture(40, 30);
        let png_bytes = image.encode(Format::Png, 90, None).unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(&png_bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut buffer = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buffer).unwrap();
        assert_eq!((info.width, info.height), (40, 30));
        assert_eq!(&buffer[..3], &[255, 0, 0]);
        assert_eq!(&buffer[buffer.len() - 3..], &[0, 0, 255]);
        let jpeg = image.encode(Format::Jpeg, 90, None).unwrap();
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
        assert_eq!(&jpeg[jpeg.len() - 2..], &[0xFF, 0xD9]);
    }

    /// #191: Create PDF with the *own* page size takes the resolution back from the file.
    #[test]
    fn the_resolution_gives_the_page_its_size_back() {
        let (width, height) = page_pixels(595.276, 841.89, 300).unwrap();
        let image = PageImage::new(width, height);
        for format in [Format::Png, Format::Jpeg] {
            let bytes = image.encode(format, 90, Some(300)).unwrap();
            let pictures = crate::imagepdf_read::read_pictures(
                &mut std::io::Cursor::new(bytes),
                crate::imagepdf_read::ReadOptions::default(),
            )
            .unwrap();
            let (x, y) = pictures[0].shown_dpi();
            let (w, h) = pictures[0].shown_pixels();
            let points = (w as f32 * 72.0 / x, h as f32 * 72.0 / y);
            assert!((points.0 - 595.276).abs() < 0.5, "{format:?} {points:?}");
            assert!((points.1 - 841.89).abs() < 0.5, "{format:?} {points:?}");
        }
    }

    #[test]
    fn a_strip_that_does_not_fit_is_ignored() {
        let mut image = PageImage::new(4, 4);
        let bitmap = Bitmap {
            width: 4,
            height: 4,
            rgba: vec![0; 64],
        };
        image.put(
            Tile {
                x: 0,
                y: 2,
                w: 4,
                h: 4,
            },
            &bitmap,
        );
        assert!(image.rgb().iter().all(|&b| b == 255));
    }

    #[test]
    fn files_are_numbered_to_sort() {
        assert_eq!(file_name("a", 2, 9, Format::Png), "a-3.png");
        assert_eq!(file_name("a", 2, 120, Format::Jpeg), "a-003.jpg");
        assert_eq!(Format::parse("JPEG"), Some(Format::Jpeg));
        assert_eq!(Format::parse("gif"), None);
    }
}
