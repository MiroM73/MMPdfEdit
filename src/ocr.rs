//! Optical character recognition (#20): what an engine returns and the trait the engines
//! implement. The engines (Windows.Media.Ocr in `ocr_windows.rs`; Tesseract later) get a page
//! picture and say where the words are; `pdf/edit/ocrlayer.rs` turns that into an invisible text
//! layer, and [`OcrPage::text`] into plain text.

use crate::export::PageImage;

/// A recognised word and its box in the pixels of the picture (the origin is its top left corner).
#[derive(Clone, Debug, PartialEq)]
pub struct OcrWord {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A line of text: its words from left to right.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OcrLine {
    pub words: Vec<OcrWord>,
}

/// What was recognised on one page, in the pixels of the picture of `width` x `height`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OcrPage {
    pub width: u32,
    pub height: u32,
    pub lines: Vec<OcrLine>,
}

impl OcrPage {
    /// The text of the page: the words of a line separated by spaces, one line per line.
    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(|line| {
                line.words
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("\r\n")
    }

    /// Whether anything was recognised.
    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|l| l.words.is_empty())
    }
}

/// A language the engine can recognise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OcrLanguage {
    /// BCP-47 tag: `sk`, `en-US`.
    pub tag: String,
    /// The name to show.
    pub name: String,
}

/// The longest side, in pixels, of a picture the engines are given.
pub const MAX_SIDE: u32 = 10_000;

/// The resolution pages are recognised at: 300 dpi reads normal print well, less is lost on
/// small type, more only costs time.
pub const OCR_DPI: u32 = 300;

/// The resolution for a page of `width` x `height` points so that its longer side stays within
/// [`MAX_SIDE`] pixels.
pub fn dpi_for(width: f32, height: f32) -> u32 {
    let longest = f64::from(width.max(height)).max(1.0);
    let limit = f64::from(MAX_SIDE - 1) * 72.0 / longest;
    (f64::from(OCR_DPI).min(limit).floor() as u32).max(36)
}

/// An engine that reads pictures. `recognize` blocks; call it on a thread of its own.
pub trait OcrEngine {
    /// The languages that can be recognised now (installed language packs); empty when the engine
    /// is not usable.
    fn languages(&self) -> Vec<OcrLanguage>;

    /// Recognises one page. `language` is a tag from [`languages`](Self::languages).
    fn recognize(&self, image: &PageImage, language: &str) -> Result<OcrPage, String>;
}

/// The engine of this system: Windows.Media.Ocr, or none where there is none.
pub fn system_engine() -> Option<Box<dyn OcrEngine + Send>> {
    #[cfg(windows)]
    {
        Some(Box::new(crate::ocr_windows::WindowsOcr))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// The tag to preselect: the language of the user interface when the engine has it, else the
/// first installed language.
pub fn default_language(languages: &[OcrLanguage], ui: &str) -> Option<String> {
    let ui = ui.to_ascii_lowercase();
    languages
        .iter()
        .find(|l| {
            let tag = l.tag.to_ascii_lowercase();
            tag == ui || tag.split('-').next() == Some(ui.as_str())
        })
        .or_else(|| languages.first())
        .map(|l| l.tag.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_resolution_keeps_the_picture_within_the_limit() {
        assert_eq!(dpi_for(595.0, 842.0), 300);
        // A0 (2384 x 3370 pt) at 300 dpi would be 14000 pixels.
        let dpi = dpi_for(2384.0, 3370.0);
        assert!(dpi < 300);
        assert!(3370.0 * dpi as f32 / 72.0 <= MAX_SIDE as f32);
        assert_eq!(dpi_for(1e9, 1.0), 36);
    }

    #[test]
    fn text_has_a_line_per_line() {
        let word = |t: &str| OcrWord {
            text: t.into(),
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        };
        let page = OcrPage {
            width: 10,
            height: 10,
            lines: vec![
                OcrLine {
                    words: vec![word("Ahoj"), word("svet")],
                },
                OcrLine {
                    words: vec![word("ľščť")],
                },
            ],
        };
        assert_eq!(page.text(), "Ahoj svet\r\nľščť");
        assert!(!page.is_empty());
        assert!(OcrPage::default().is_empty());
    }

    #[test]
    fn the_language_follows_the_interface_when_it_can() {
        let lang = |tag: &str| OcrLanguage {
            tag: tag.into(),
            name: tag.into(),
        };
        let all = [lang("cs"), lang("en-US"), lang("sk")];
        assert_eq!(default_language(&all, "sk").as_deref(), Some("sk"));
        assert_eq!(default_language(&all, "en").as_deref(), Some("en-US"));
        assert_eq!(default_language(&all, "de").as_deref(), Some("cs"));
        assert_eq!(default_language(&[], "sk"), None);
    }
}
