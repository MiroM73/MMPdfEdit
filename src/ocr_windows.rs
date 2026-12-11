//! The OCR engine of Windows (`Windows.Media.Ocr`, #20). It recognises the languages whose OCR
//! language pack is installed (Settings → Time & language → Language & region; or
//! `Add-WindowsCapability -Online -Name Language.OCR~~~sk-SK~0.0.1.0` as administrator): a
//! language that is not installed is not offered.
//!
//! WinRT goes through the `windows` crate (the exception to "no binding crate" in `CLAUDE.md`).
//! `recognize` blocks on the asynchronous call: run it on a thread of its own, never on the UI.

use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::HSTRING;

use crate::export::PageImage;
use crate::ocr::{MAX_SIDE, OcrLanguage, OcrLine, OcrPage, OcrWord};

pub struct WindowsOcr;

/// The calling thread joins the multithreaded apartment (a thread that is in another mode keeps it:
/// the error is the answer "already initialised").
fn apartment() {
    // SAFETY: plain initialisation of COM on the calling thread; the result only says whether the
    // thread was initialised before, in either mode, and every case is fine for the calls below.
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
}

fn message(e: windows::core::Error) -> String {
    format!("{} (0x{:08X})", e.message(), e.code().0)
}

impl crate::ocr::OcrEngine for WindowsOcr {
    fn languages(&self) -> Vec<OcrLanguage> {
        apartment();
        let Ok(languages) = OcrEngine::AvailableRecognizerLanguages() else {
            return Vec::new();
        };
        languages
            .into_iter()
            .filter_map(|l| {
                Some(OcrLanguage {
                    tag: l.LanguageTag().ok()?.to_string(),
                    name: l.DisplayName().ok()?.to_string(),
                })
            })
            .collect()
    }

    fn recognize(&self, image: &PageImage, language: &str) -> Result<OcrPage, String> {
        apartment();
        if image.width > MAX_SIDE || image.height > MAX_SIDE {
            return Err(format!(
                "the picture is larger than {MAX_SIDE} pixels on a side"
            ));
        }
        let run = || -> windows::core::Result<OcrPage> {
            let language = Language::CreateLanguage(&HSTRING::from(language))?;
            let engine = OcrEngine::TryCreateFromLanguage(&language)?;
            // The engine wants BGRA.
            let mut bgra = Vec::with_capacity(image.rgb().len() / 3 * 4);
            for pixel in image.rgb().as_chunks::<3>().0 {
                bgra.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
            }
            let writer = DataWriter::new()?;
            writer.WriteBytes(&bgra)?;
            let buffer = writer.DetachBuffer()?;
            let bitmap = SoftwareBitmap::Create(
                BitmapPixelFormat::Bgra8,
                image.width as i32,
                image.height as i32,
            )?;
            bitmap.CopyFromBuffer(&buffer)?;
            let result = engine.RecognizeAsync(&bitmap)?.join()?;
            let mut lines = Vec::new();
            for line in result.Lines()? {
                let mut words = Vec::new();
                for word in line.Words()? {
                    let rect = word.BoundingRect()?;
                    words.push(OcrWord {
                        text: word.Text()?.to_string(),
                        x: rect.X,
                        y: rect.Y,
                        w: rect.Width,
                        h: rect.Height,
                    });
                }
                lines.push(OcrLine { words });
            }
            Ok(OcrPage {
                width: image.width,
                height: image.height,
                lines,
            })
        };
        run().map_err(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::OcrEngine as _;

    /// A white picture: nothing to read, no error. Skipped where no language is installed.
    #[test]
    fn a_blank_page_has_no_words() {
        let engine = WindowsOcr;
        let Some(language) = engine.languages().into_iter().next() else {
            eprintln!("skipped, no OCR language installed");
            return;
        };
        let page = engine
            .recognize(&PageImage::new(300, 200), &language.tag)
            .unwrap();
        assert!(page.is_empty());
        assert_eq!((page.width, page.height), (300, 200));
    }

    #[test]
    fn an_unknown_language_is_an_error() {
        let engine = WindowsOcr;
        assert!(
            engine
                .recognize(&PageImage::new(10, 10), "xx-XX-nonsense")
                .is_err()
        );
    }
}
